//! Workload deletion (the `VolumeBacking` additions `presence` and `reclaim`): the production
//! `LvmVolumeBacking` against the real `lvm` tools and device-mapper of a `volume-pool` guest.
//! The same scenarios run on `SimVolumeBacking` in
//! `overdrive-sim/tests/acceptance/sim_volume_backing_contract.rs`.
//!
//! Driving port: `VolumePoolProbe::probe` -> the returned `Arc<dyn VolumeBacking>` ->
//! `VolumeFacts::presence` / `VolumeBacking::reclaim`. Faults enter at the kernel and the tools:
//! an `O_EXCL` opener (the claim), a non-exclusive opener (what makes `lvremove` fail `EBUSY`), a
//! `SIGKILL`ed reclaim, a deactivated volume, a device node left behind by a removed volume.
//!
//! Oracles are kernel-side: `lvs` for the report, the device's bytes read back for the zeroing
//! (a new volume built on the freed extents is read end to end), the claim for exclusion.
//!
//! The adapter bodies of `presence` and `reclaim` are RED scaffolds that panic when polled, so
//! every call goes through `contract`, which catches the unwind and re-panics with the assertion
//! the test exists to make.
//!
//! Evidence tier: Tier 3, real guest kernel and real `lvm`, example-only (Mandate 11).

#![allow(clippy::doc_markdown, reason = "the CONTRACT_SHAPE line is machine-read verbatim")]
#![allow(clippy::too_many_lines, reason = "a Tier-3 scenario reads top to bottom")]

use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use overdrive_core::id::WorkloadId;
use overdrive_core::testing::volume::{volume_size_gib, volume_size_of_bytes};
use overdrive_core::traits::volume_backing::{
    ClaimState, VolumeBacking, VolumeBackingError, VolumePresence,
};
use overdrive_core::volume::{VolumeOperation, VolumeSize};
use overdrive_testing::overdrive_test;
use tokio::runtime::Runtime;

use super::volume_pool_support::{
    free_bytes, logical_volumes, lv_active, lv_bytes, lvm, lvm_ok, probed_backing, runtime,
    workload,
};

const MIB: u64 = 1024 * 1024;
/// Every test volume: 16 four-MiB extents.
const VOLUME_BYTES: u64 = 64 * MIB;

fn volume_size() -> VolumeSize {
    volume_size_of_bytes(VOLUME_BYTES)
}

/// A port call whose adapter body is a RED scaffold: an unwind out of it re-panics with
/// `assertion`, the contract the call exists to prove.
fn contract<T>(assertion: &str, rt: &Runtime, call: impl std::future::Future<Output = T>) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.block_on(call)))
        .unwrap_or_else(|_| panic!("{assertion}"))
}

fn presence(rt: &Runtime, backing: &Arc<dyn VolumeBacking>, w: &WorkloadId) -> VolumePresence {
    contract(
        "presence must answer from lvs for every workload",
        rt,
        overdrive_core::traits::volume_backing::VolumeFacts::presence(backing.as_ref(), w),
    )
    .expect("presence of a healthy pool answers Ok")
}

fn reclaim(
    rt: &Runtime,
    backing: &Arc<dyn VolumeBacking>,
    w: &WorkloadId,
) -> Result<(), VolumeBackingError> {
    contract("reclaim must answer a typed result, never unwind", rt, backing.reclaim(w))
}

/// The logical volume behind a device-mapper node returned by `ensure`: the inverse of the node
/// name (`<vg>-<lv>` with every `-` doubled).
fn lv_name(device: &Path) -> String {
    let node = device.file_name().expect("a node name").to_string_lossy().into_owned();
    node.strip_prefix("overdrive-").expect("the node is in the overdrive group").replace("--", "-")
}

fn ensure(rt: &Runtime, backing: &Arc<dyn VolumeBacking>, id: &str) -> (WorkloadId, PathBuf) {
    let w = workload(id);
    let device = rt.block_on(backing.ensure(&w, volume_size())).expect("ensure creates the volume");
    (w, device)
}

/// The byte every position of `chunk` (1 MiB) carries: non-zero, different per chunk.
fn pattern_byte(chunk: u64) -> u8 {
    u8::try_from(chunk % 250).expect("under 250") + 1
}

/// Write the non-zero pattern across the whole device, head, middle and tail, and flush it.
fn write_pattern(device: &Path) {
    let mut file = std::fs::OpenOptions::new().write(true).open(device).expect("open to write");
    for chunk in 0..VOLUME_BYTES / MIB {
        let block = vec![pattern_byte(chunk); usize::try_from(MIB).expect("fits")];
        file.write_all(&block).expect("write the pattern");
    }
    file.sync_all().expect("flush the pattern to the device");
}

/// Whether head, middle and tail still carry the pattern.
fn pattern_intact(device: &Path) -> bool {
    let mut file = std::fs::File::open(device).expect("open to read");
    let chunks = VOLUME_BYTES / MIB;
    [0, chunks / 2, chunks - 1].into_iter().all(|chunk| {
        let mut block = vec![0u8; usize::try_from(MIB).expect("fits")];
        file.seek(SeekFrom::Start(chunk * MIB)).expect("seek");
        file.read_exact(&mut block).expect("read");
        block.iter().all(|byte| *byte == pattern_byte(chunk))
    })
}

/// The offset of the first non-zero byte of the whole device, if any.
fn first_nonzero_byte(device: &Path) -> Option<u64> {
    let mut file = std::fs::File::open(device).expect("open to read");
    let mut block = vec![0u8; usize::try_from(MIB).expect("fits")];
    for chunk in 0..VOLUME_BYTES / MIB {
        file.read_exact(&mut block).expect("read the whole device");
        if let Some(at) = block.iter().position(|byte| *byte != 0) {
            return Some(chunk * MIB + at as u64);
        }
    }
    None
}

/// Opens the device node exclusively, as a VMM would.
fn open_exclusive(device: &Path) -> std::fs::File {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_EXCL)
        .open(device)
        .expect("the exclusive open takes the claim")
}

/// Take every free extent of the pool with a volume the adapter never touches, so the next volume
/// can only be built on extents a reclaim releases.
fn fill_the_pool() {
    lvm_ok(&["lvcreate", "-l", "100%FREE", "-n", "filler", "overdrive"]);
    assert_eq!(free_bytes(), 0, "the filler takes every free extent");
}

/// Reclaim `target` (after `before_reclaim`), then build a new volume on the freed extents and read
/// it end to end.
fn reclaim_then_read_the_reused_extents(inactive: bool) {
    let rt = runtime();
    let backing = rt.block_on(probed_backing("reclaim_then_read_the_reused_extents"));
    let (target, device) = ensure(&rt, &backing, "dev-box");
    write_pattern(&device);
    assert!(pattern_intact(&device), "the premise: head, middle and tail are non-zero");
    let name = lv_name(&device);
    fill_the_pool();
    if inactive {
        lvm_ok(&["lvchange", "-an", &format!("overdrive/{name}")]);
        assert!(!lv_active(&name), "the premise: the volume is present but inactive");
    }
    reclaim(&rt, &backing, &target).expect("reclaim of an unclaimed volume must succeed");
    assert!(
        !logical_volumes().contains(&name),
        "the volume must be absent from lvs after reclaim, still listed: {:?}",
        logical_volumes()
    );
    assert_eq!(presence(&rt, &backing, &target), VolumePresence::Absent);
    let (_successor, reused) = ensure(&rt, &backing, "successor");
    assert_eq!(free_bytes(), 0, "the new volume is built on exactly the freed extents");
    assert_eq!(lv_bytes(&lv_name(&reused)), VOLUME_BYTES);
    assert_eq!(
        first_nonzero_byte(&reused),
        None,
        "every block of the released extents must read zero before they are reused"
    );
}

/// Given an active volume whose whole device (head, middle and tail) holds a non-zero pattern and
/// a pool with no other free extent, When the volume is reclaimed and a new volume of the same size
/// is created on the freed extents, Then the volume is absent from `lvs` and the new volume reads
/// zero across its whole device (no extent released unzeroed).
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaiming_an_active_volume_zeroes_every_block_before_its_extents_are_reused() {
    reclaim_then_read_the_reused_extents(false);
}

/// Given a present but inactive volume (the state after every node reboot, or a removal that was
/// killed after the deactivation) holding a non-zero pattern, When it is reclaimed, Then it is
/// reclaimed like any other: absent from `lvs`, and the extents it held read zero when reused.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaiming_a_present_but_inactive_volume_activates_zeroes_and_removes_it() {
    reclaim_then_read_the_reused_extents(true);
}

/// Given a volume another opener holds the exclusive claim on, When it is reclaimed, Then
/// `Err(Held)` with no zeroing and no removal (the pattern is intact, the volume is still listed,
/// the holder's claim is untouched), and once the holder is gone the next reclaim succeeds.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaiming_a_volume_whose_claim_is_held_fails_held_and_zeroes_nothing() {
    let rt = runtime();
    let backing = rt.block_on(probed_backing("reclaiming_a_volume_whose_claim_is_held"));
    let (w, device) = ensure(&rt, &backing, "dev-box");
    write_pattern(&device);
    let name = lv_name(&device);
    let holder = open_exclusive(&device);
    let refused = reclaim(&rt, &backing, &w);
    assert!(
        matches!(&refused, Err(VolumeBackingError::Held { workload }) if *workload == w),
        "a held claim must be Err(Held) naming the workload, got {refused:?}"
    );
    assert!(logical_volumes().contains(&name), "a refused reclaim removes nothing");
    assert!(pattern_intact(&device), "a refused reclaim zeroes nothing");
    assert_eq!(
        rt.block_on(backing.claim_state(&w)).expect("claim"),
        ClaimState::Held,
        "the holder's claim is untouched"
    );
    drop(holder);
    reclaim(&rt, &backing, &w).expect("with the holder gone the reclaim must succeed");
    assert!(!logical_volumes().contains(&name));
}

/// Given a reclaim in flight in another process, When that process is `SIGKILL`ed mid-zero, Then the
/// claim it held drops with its file descriptor, the volume is still listed, and the next reclaim
/// restarts from the beginning and succeeds, leaving the volume absent. While the reclaim is in
/// flight its claim reads `Held` (the claim is held across the whole zero pass).
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[test]
#[should_panic(expected = "a reclaim in flight must hold the volume's claim until it is killed")]
fn a_reclaim_killed_mid_zero_leaves_the_volume_and_the_next_reclaim_restarts() {
    let rt = runtime();
    let backing = rt.block_on(probed_backing("a_reclaim_killed_mid_zero"));
    // A 1 GiB volume, so the zero pass the kill lands in is as long as the pool's size allows.
    let w = workload("dev-box");
    let device =
        rt.block_on(backing.ensure(&w, volume_size_gib(1))).expect("ensure creates the volume");
    let name = lv_name(&device);
    // SAFETY: the child only builds a fresh runtime, runs one reclaim and `_exit`s; it returns
    // into no parent state and runs no destructor of the parent's test harness.
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork the reclaiming process");
    if pid == 0 {
        let child_rt = runtime();
        let child_backing = child_rt.block_on(probed_backing("the reclaiming child"));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            child_rt.block_on(child_backing.reclaim(&w))
        }));
        let code = match outcome {
            Ok(Ok(())) => 0,
            Ok(Err(_)) => 1,
            Err(_) => 2,
        };
        // SAFETY: `_exit` ends the forked child without unwinding into the parent's harness.
        unsafe { libc::_exit(code) };
    }
    // The claim reads Held for as long as the child's reclaim is inside its zero pass; the volume
    // was unclaimed before the fork, so a Held read is the reclaim's.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut saw_held = false;
    while Instant::now() < deadline {
        if matches!(rt.block_on(backing.claim_state(&w)), Ok(ClaimState::Held)) {
            saw_held = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // SAFETY: SIGKILL of the child this test forked.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let mut status = 0;
    // SAFETY: reaps the child this test forked.
    unsafe { libc::waitpid(pid, &raw mut status, 0) };
    assert!(
        saw_held,
        "a reclaim in flight must hold the volume's claim until it is killed (child status {status})"
    );
    assert!(libc::WIFSIGNALED(status), "the child was killed mid-reclaim, status {status}");
    assert_eq!(
        rt.block_on(backing.claim_state(&w)).expect("claim"),
        ClaimState::Free,
        "the killed reclaim's claim drops with its file descriptor"
    );
    assert!(logical_volumes().contains(&name), "a reclaim killed mid-zero leaves the volume");
    reclaim(&rt, &backing, &w).expect("the next reclaim restarts from the beginning and succeeds");
    assert!(!logical_volumes().contains(&name));
}

/// Given a reader holding the device open (non-exclusively) so `lvremove` fails `EBUSY`, When the
/// volume is reclaimed, Then the failure is `PoolCommand { operation: Remove }`, the volume is still
/// listed, and once the reader is gone the next reclaim succeeds.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn a_busy_removal_is_a_remove_pool_command_error_and_the_next_reclaim_succeeds() {
    let rt = runtime();
    let backing = rt.block_on(probed_backing("a_busy_removal"));
    let (w, device) = ensure(&rt, &backing, "dev-box");
    let name = lv_name(&device);
    let probe = std::fs::File::open(&device).expect("a non-exclusive opener");
    let failed = reclaim(&rt, &backing, &w);
    assert!(
        matches!(
            &failed,
            Err(VolumeBackingError::PoolCommand { operation: VolumeOperation::Remove, .. })
        ),
        "a removal refused as busy must be PoolCommand Remove, got {failed:?}"
    );
    assert!(logical_volumes().contains(&name), "a refused removal leaves the volume");
    drop(probe);
    reclaim(&rt, &backing, &w).expect("with the opener gone the next reclaim must succeed");
    assert!(!logical_volumes().contains(&name));
}

/// Given volumes of other workloads (one attached, its claim held and a pattern on it; one
/// detached; one inactive), When one workload's volume is reclaimed, Then the `lvs` universe
/// differs by exactly that one logical volume (`ovd-<hash(id)>`): every other volume keeps its
/// name, size and activation, and the attached and detached volumes keep their bytes.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaiming_one_volume_changes_only_that_logical_volume() {
    let rt = runtime();
    let backing =
        rt.block_on(probed_backing("reclaiming_one_volume_changes_only_that_logical_volume"));
    let (target, target_device) = ensure(&rt, &backing, "dev-box");
    let (_attached, attached_device) = ensure(&rt, &backing, "attached");
    let (_detached, detached_device) = ensure(&rt, &backing, "detached");
    let (_inactive, inactive_device) = ensure(&rt, &backing, "inactive");
    write_pattern(&target_device);
    write_pattern(&attached_device);
    write_pattern(&detached_device);
    let holder = open_exclusive(&attached_device);
    lvm_ok(&["lvchange", "-an", &format!("overdrive/{}", lv_name(&inactive_device))]);
    let universe = || -> Vec<(String, u64, bool)> {
        let mut volumes: Vec<_> = logical_volumes()
            .into_iter()
            .map(|name| (lv_bytes(&name), lv_active(&name), name))
            .map(|(bytes, active, name)| (name, bytes, active))
            .collect();
        volumes.sort();
        volumes
    };
    let before = universe();
    reclaim(&rt, &backing, &target).expect("reclaim of an unclaimed volume must succeed");
    let after = universe();
    let removed = lv_name(&target_device);
    let expected: Vec<_> = before.iter().filter(|(name, ..)| *name != removed).cloned().collect();
    assert_eq!(after, expected, "the universe diff must be exactly the one reclaimed volume");
    assert_eq!(before.len(), after.len() + 1);
    assert!(pattern_intact(&attached_device), "an attached volume's bytes are untouched");
    assert!(pattern_intact(&detached_device), "a detached volume's bytes are untouched");
    assert_eq!(
        rt.block_on(backing.claim_state(&workload("attached"))).expect("claim"),
        ClaimState::Held,
        "the attached volume's claim is untouched"
    );
    drop(holder);
}

/// Given an absent volume, When it is reclaimed, Then `Ok` with no effect: the `lvs` universe is
/// exactly as before.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaiming_an_absent_volume_is_ok_and_changes_nothing() {
    let rt = runtime();
    let backing = rt.block_on(probed_backing("reclaiming_an_absent_volume"));
    let (_neighbour, neighbour_device) = ensure(&rt, &backing, "neighbour");
    write_pattern(&neighbour_device);
    let before = logical_volumes();
    reclaim(&rt, &backing, &workload("ghost")).expect("reclaim of an absent volume must be Ok");
    assert_eq!(logical_volumes(), before, "nothing was created or removed");
    assert!(pattern_intact(&neighbour_device));
}

/// The arbiter pairing for `presence` and the claim: the real adapter reports, per volume state,
/// the same facts `SimVolumeBacking` reports. An active unclaimed volume is `Present` and `Free`;
/// one held by an `O_EXCL` opener is `Present` and `Held`; an inactive one is `Present` while its
/// claim is `NotFound` (it has no device node); a device node left behind by a removed volume is
/// `Absent` (presence reads `lvs`, never a node); a workload that never had a volume is `Absent`.
/// CONTRACT_SHAPE: pure-function.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[test]
#[should_panic(expected = "presence must answer from lvs for every workload")]
fn presence_and_the_claim_report_the_same_facts_as_the_sim_for_every_volume_state() {
    let rt = runtime();
    let backing = rt.block_on(probed_backing("presence_and_the_claim_report"));
    let (free, free_device) = ensure(&rt, &backing, "free-one");
    let (held, held_device) = ensure(&rt, &backing, "held-one");
    let (inactive, inactive_device) = ensure(&rt, &backing, "inactive-one");
    let (gone, gone_device) = ensure(&rt, &backing, "gone-one");
    let _holder = open_exclusive(&held_device);
    lvm_ok(&["lvchange", "-an", &format!("overdrive/{}", lv_name(&inactive_device))]);
    let node_device = std::fs::metadata(&gone_device).expect("the active node").rdev();
    lvm_ok(&["lvremove", "-f", &format!("overdrive/{}", lv_name(&gone_device))]);
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &gone_device,
        rustix::fs::FileType::BlockDevice,
        rustix::fs::Mode::from_raw_mode(0o600),
        node_device,
    )
    .expect("leave the node behind");
    assert!(free_device.exists(), "the premise: the free volume has its node");
    assert!(gone_device.exists(), "the premise: the removed volume's node is left behind");
    assert_eq!(presence(&rt, &backing, &free), VolumePresence::Present);
    assert_eq!(rt.block_on(backing.claim_state(&free)).expect("claim"), ClaimState::Free);
    assert_eq!(presence(&rt, &backing, &held), VolumePresence::Present);
    assert_eq!(rt.block_on(backing.claim_state(&held)).expect("claim"), ClaimState::Held);
    assert_eq!(
        presence(&rt, &backing, &inactive),
        VolumePresence::Present,
        "a present but inactive volume is Present"
    );
    assert!(matches!(
        rt.block_on(backing.claim_state(&inactive)),
        Err(VolumeBackingError::NotFound { .. })
    ));
    assert_eq!(
        presence(&rt, &backing, &gone),
        VolumePresence::Absent,
        "a node left behind by a removed volume is not the volume"
    );
    assert_eq!(presence(&rt, &backing, &workload("never-existed")), VolumePresence::Absent);
}

/// Given a failing `lvm` binary, When presence is asked, Then it is `PoolCommand { operation:
/// Report }` and nothing is created.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[test]
#[should_panic(expected = "a failing report must be PoolCommand Report")]
fn a_failing_lvs_is_a_report_pool_command_error() {
    let rt = runtime();
    let backing = rt.block_on(probed_backing("a_failing_lvs"));
    let binary = String::from_utf8_lossy(
        &std::process::Command::new("sh")
            .args(["-c", "command -v lvm"])
            .output()
            .expect("sh")
            .stdout,
    )
    .trim()
    .to_owned();
    let mounted = std::process::Command::new("mount")
        .args(["--bind", "/dev/null", &binary])
        .status()
        .expect("mount");
    assert!(mounted.success(), "the premise: lvm is replaced by a failing binary");
    let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rt.block_on(overdrive_core::traits::volume_backing::VolumeFacts::presence(
            backing.as_ref(),
            &workload("dev-box"),
        ))
    }));
    let _ = std::process::Command::new("umount").arg(&binary).status();
    let answer = answer.unwrap_or_else(|_| panic!("a failing report must be PoolCommand Report"));
    assert!(
        matches!(
            answer,
            Err(VolumeBackingError::PoolCommand { operation: VolumeOperation::Report, .. })
        ),
        "a failing report must be PoolCommand Report, got {answer:?}"
    );
    assert!(lvm(&["lvs"]).status.success(), "the premise: lvm works again");
    assert!(logical_volumes().is_empty());
}
