//! Node-local persistent volume (GH #348, ADR-0312, ADR-0317, ADR-0318): the
//! `VolumeBacking` port contract, exercised on its simulation twin. The same
//! scenarios run against `LvmVolumeBacking` at Tier 3
//! (`crates/overdrive-worker/tests/integration/volume_pool/`), so a divergence
//! between the twins surfaces as one failing pair (development.md, "The DST
//! equivalence test is the structural guard").
//!
//! Driving port: the `VolumeBacking` trait only (`ensure`, `claim_state`).
//! Faults enter through `SimVolumeBacking`'s scripting (`hold_claim`, `drain`,
//! `node_reboot`, a small pool, a failing `claim_state`). Every test is pending: the
//! sim is a RED scaffold whose `ensure` fails with a typed `PoolCommand` naming the scaffold,
//! whose `claim_state` reports `NotFound` and whose fault methods are ignored.
//!
//! Each pending marker names the assertion the test exists to make, or the precondition the
//! scaffold's failing `ensure` denies it. Sizes are built through `testing::volume`, never the
//! grammar, so no test here depends on a parser that is not written.
//!
//! Evidence tier: in-memory acceptance (layer 2) with a layer-1 model property.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use overdrive_core::id::WorkloadId;
use overdrive_core::testing::volume::volume_size_gib;
use overdrive_core::traits::volume_backing::{
    ClaimState, NoVolumePool, VolumeBacking, VolumeBackingError, VolumeFacts, VolumePresence,
};
use overdrive_core::volume::{ByteCount, VolumeOperation, VolumeSize};
use overdrive_sim::{ReclaimPhase, SimVolumeBacking};
use overdrive_testing::placement;
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;

placement!(host_pure);

fn gib(count: u64) -> VolumeSize {
    volume_size_gib(count)
}

fn workload(id: &str) -> WorkloadId {
    WorkloadId::new(id).expect("a valid workload id")
}

fn pool(capacity_gib: u64) -> SimVolumeBacking {
    SimVolumeBacking::with_capacity(gib(capacity_gib))
}

fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(f)
}

/// Gate available (boundary 1): a new volume is created, activated, returned, and unclaimed.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn ensure_creates_the_volume_and_leaves_the_claim_free() {
    let sim = pool(1024);
    let w = workload("dev-box");
    let device =
        run(sim.ensure(&w, gib(40))).expect("ensure on a pool with space must create the volume");
    assert!(device.starts_with("/dev/mapper"), "the device is a mapper node: {device:?}");
    assert_eq!(sim.volumes_created(), 1);
    assert_eq!(
        run(sim.claim_state(&w)).expect("a created volume has a claim state"),
        ClaimState::Free,
        "a new volume's claim is free"
    );
}

/// A repeat `ensure` (a relaunch, or the retry after a control-plane crash)
/// returns the same device and creates nothing new; the existing size is not compared.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn ensure_is_idempotent_and_does_not_compare_the_existing_size() {
    let sim = pool(1024);
    let w = workload("dev-box");
    let first = run(sim.ensure(&w, gib(40))).expect("the first ensure must create the volume");
    let again = run(sim.ensure(&w, gib(40))).expect("a repeat ensure must return the volume");
    let other_size =
        run(sim.ensure(&w, gib(80))).expect("an ensure with another size must return the volume");
    assert_eq!((first.clone(), first), (again, other_size));
    assert_eq!(sim.volumes_created(), 1, "one workload, one volume");
}

/// Two workloads get two distinct volumes.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn each_workload_gets_its_own_volume() {
    let sim = pool(1024);
    let a = run(sim.ensure(&workload("alpha"), gib(10)))
        .expect("each workload's ensure must create its own volume");
    let b = run(sim.ensure(&workload("beta"), gib(10)))
        .expect("each workload's ensure must create its own volume");
    assert_ne!(a, b);
    assert_eq!(sim.volumes_created(), 2);
}

/// Sad (boundary 2): not enough free extents fails typed, naming the declared
/// size, and creates nothing.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn sad_insufficient_space_fails_typed_and_creates_nothing() {
    let sim = pool(10);
    let err = run(sim.ensure(&workload("dev-box"), gib(40))).expect_err("40GiB does not fit 10GiB");
    assert!(
        matches!(err, VolumeBackingError::InsufficientSpace { needed, free }
            if needed == gib(40) && free == ByteCount::new(10 * 1024 * 1024 * 1024)),
        "an ensure that does not fit must fail InsufficientSpace naming both figures, got {err:?}"
    );
    assert_eq!(sim.volumes_created(), 0);
}

/// Sad (F-3): an `open(2)` failure other than `EBUSY` and `ENOENT` on the device node is
/// `PoolCommand { operation: Claim }`, not `NotFound` and not `Held`; the fault is one-shot, so
/// the volume's claim reads `Free` on the very next call.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn sad_a_claim_state_open_failure_is_a_claim_pool_command_error_and_the_next_call_recovers() {
    let sim = pool(1024);
    let w = workload("dev-box");
    run(sim.ensure(&w, gib(40)))
        .expect("ensure must create the volume whose claim_state fault is armed");
    sim.fail_next_claim_state();
    let err = run(sim.claim_state(&w))
        .expect_err("an armed claim_state fault must fail as a Claim pool command error");
    assert!(
        matches!(err, VolumeBackingError::PoolCommand { operation: VolumeOperation::Claim, .. }),
        "an armed claim_state fault must fail as a Claim pool command error, got {err:?}"
    );
    assert_eq!(
        run(sim.claim_state(&w)).expect("the fault was one-shot"),
        ClaimState::Free,
        "the call after the armed one answers normally"
    );
}

/// Sad: asking for the claim of a volume nobody created is `NotFound`.
/// CONTRACT_SHAPE: pure-function.
#[test]
fn sad_claim_state_of_an_absent_volume_is_not_found() {
    let sim = pool(1024);
    // The control: a sim that reports NotFound for everything also reports it for the ghost.
    let real = workload("dev-box");
    let created = run(sim.ensure(&real, gib(40))).and_then(|_| run(sim.claim_state(&real))).ok();
    assert_eq!(
        created,
        Some(ClaimState::Free),
        "a created volume's claim must be Free while an uncreated one's is NotFound"
    );
    let err = run(sim.claim_state(&workload("ghost"))).expect_err("no such volume");
    assert!(matches!(err, VolumeBackingError::NotFound { .. }), "got {err:?}");
}

/// The claim is `Held` while a VMM has the device open and `Free` once its
/// in-flight I/O drained (spike B2b: the claim outlives the process).
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn the_claim_is_held_until_the_old_writer_drains() {
    let sim = pool(1024);
    let w = workload("dev-box");
    run(sim.ensure(&w, gib(40))).expect("ensure must create the volume whose claim is read");
    sim.hold_claim(&w);
    assert_eq!(
        run(sim.claim_state(&w)).expect("a created volume has a claim state"),
        ClaimState::Held,
        "a held claim must read Held"
    );
    assert_eq!(
        run(sim.claim_state(&w)).expect("a created volume has a claim state"),
        ClaimState::Held,
        "reading the claim never releases it"
    );
    sim.drain(&w);
    assert_eq!(
        run(sim.claim_state(&w)).expect("a created volume has a claim state"),
        ClaimState::Free,
        "a drained claim must read Free"
    );
}

/// A claim linked to a VMM process (test support for a crashed control plane's orphan) reads
/// `Held` while the process is live and `Free` once it is gone, with no `drain` step.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn a_claim_linked_to_a_vmm_is_released_when_the_vmm_dies() {
    let sim = pool(1024);
    let w = workload("dev-box");
    run(sim.ensure(&w, gib(40)))
        .expect("ensure must create the volume whose claim is linked to a VMM");
    let process_live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let probe = std::sync::Arc::clone(&process_live);
    sim.hold_claim_while_live(&w, move || probe.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        run(sim.claim_state(&w)).expect("a created volume has a claim state"),
        ClaimState::Held,
        "a claim linked to a live VMM must read Held"
    );
    process_live.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        run(sim.claim_state(&w)).expect("a created volume has a claim state"),
        ClaimState::Free,
        "the death of the linked VMM must release its claim without a drain step"
    );
}

/// Node reboot (boundary 5): the volume is present but inactive, so it has no
/// device node and `claim_state` reports `NotFound`; `ensure` activates the same
/// volume without creating another.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn after_a_node_reboot_the_volume_is_inactive_until_ensure_reactivates_it() {
    let sim = pool(1024);
    let w = workload("dev-box");
    let before =
        run(sim.ensure(&w, gib(40))).expect("ensure must create the volume the reboot deactivates");
    sim.hold_claim(&w);
    sim.node_reboot();
    let err = run(sim.claim_state(&w)).expect_err("an inactive volume has no device node");
    assert!(matches!(err, VolumeBackingError::NotFound { .. }), "got {err:?}");
    let after =
        run(sim.ensure(&w, gib(40))).expect("ensure after a reboot must reactivate the volume");
    assert_eq!(before, after);
    assert_eq!(sim.volumes_created(), 1, "reactivation creates nothing");
    assert_eq!(
        run(sim.claim_state(&w)).expect("a reactivated volume has a claim state"),
        ClaimState::Free,
        "a reboot released every claim"
    );
}

#[derive(Debug, Clone)]
enum Op {
    Ensure(usize),
    Hold(usize),
    Drain(usize),
    Reboot,
}

fn op_strategy() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0usize..3).prop_map(Op::Ensure),
        (0usize..3).prop_map(Op::Hold),
        (0usize..3).prop_map(Op::Drain),
        Just(Op::Reboot),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, failure_persistence: Some(Box::new(FileFailurePersistence::Off)), ..ProptestConfig::default() })]

    /// For any sequence of ensure, hold, drain and reboot: a volume is created exactly once per
    /// ensured workload, a claim is `Held` only on an active volume (an inactive or never-created
    /// one reads `NotFound`, never `Held`), and a successful `ensure` always leaves an active,
    /// claimable volume.
    /// CONTRACT_SHAPE: bounded-change.
    #[test]
    fn model_volumes_are_created_once_and_claims_follow_activity(ops in prop::collection::vec(op_strategy(), 0..24)) {
        let sim = pool(1024);
        let ids = [workload("alpha"), workload("beta"), workload("gamma")];
        // The model: a volume is `ensured` once created, `active` while it has a device node (every
        // reboot clears it, `ensure` sets it), and `held` while a VMM has it open (a reboot or a
        // drain clears it; holding needs an active volume).
        let mut ensured = [false; 3];
        let mut active = [false; 3];
        let mut held = [false; 3];
        for op in ops {
            match op {
                Op::Ensure(i) => {
                    run(sim.ensure(&ids[i], gib(10))).expect("1TiB holds three 10GiB volumes");
                    ensured[i] = true;
                    active[i] = true;
                }
                Op::Hold(i) if active[i] && !held[i] => {
                    sim.hold_claim(&ids[i]);
                    held[i] = true;
                }
                Op::Drain(i) if ensured[i] => {
                    sim.drain(&ids[i]);
                    held[i] = false;
                }
                Op::Reboot => {
                    sim.node_reboot();
                    active = [false; 3];
                    held = [false; 3];
                }
                _ => {}
            }
            for i in 0..3 {
                let state = run(sim.claim_state(&ids[i]));
                if active[i] {
                    let expected = if held[i] { ClaimState::Held } else { ClaimState::Free };
                    prop_assert_eq!(
                        state.ok(),
                        Some(expected),
                        "an active volume reads Held iff a holder has it open, volume {}", i
                    );
                } else {
                    prop_assert!(
                        matches!(state, Err(VolumeBackingError::NotFound { .. })),
                        "a claim is held only on an active volume: volume {} is inactive or never created, got {:?}", i, state
                    );
                }
            }
            prop_assert_eq!(sim.volumes_created(), ensured.iter().filter(|e| **e).count());
        }
    }
}

// ----- S-VOL-39: the command failure and the deadline ---------------------------------------------

/// Sad: an `lvm` command that fails is `PoolCommand` naming the operation in progress, creates
/// nothing, and leaves the claim state untouched; the very next `ensure` (no fault armed) succeeds.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn sad_a_failing_command_is_a_pool_command_error_and_the_next_ensure_recovers() {
    let sim = pool(1024);
    let w = workload("dev-box");
    sim.fail_next_command();
    let err = run(sim.ensure(&w, gib(40))).expect_err("the armed command fails");
    assert!(
        matches!(err, VolumeBackingError::PoolCommand { operation, .. }
            if matches!(operation, VolumeOperation::Report | VolumeOperation::Create | VolumeOperation::Activate)),
        "got {err:?}"
    );
    assert_eq!(sim.volumes_created(), 0, "a failed command leaves nothing behind");
    run(sim.ensure(&w, gib(40))).expect("the fault was one-shot");
    assert_eq!(sim.volumes_created(), 1);
}

/// A failure after the create (the activate step) still leaves the volume: the retry reuses it
/// rather than creating a second one (`I_ENSURE_IDEMPOTENT_UNDER_CRASH`).
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn an_ensure_that_failed_after_the_create_is_reused_by_the_retry() {
    let sim = pool(1024);
    let w = workload("dev-box");
    sim.pause_ensure_after_create(&w);
    let (stopped, parked_after_create) = run(async {
        let mut ensure = Box::pin(sim.ensure(&w, gib(40)));
        let stopped = tokio::select! {
            result = &mut ensure => Some(result),
            () = tokio::time::sleep(std::time::Duration::from_millis(20)) => None,
        };
        // Observed while the ensure future is still alive, before it is dropped as a crash would.
        (stopped.is_none(), sim.ensure_parked(&w))
    });
    assert!(stopped && parked_after_create, "the first ensure is parked after its create");
    assert!(!sim.ensure_parked(&w), "dropping the parked ensure clears its parked state");
    sim.resume_ensure(&w);
    run(sim.ensure(&w, gib(40))).expect("the retry finds the volume and activates it");
    assert_eq!(sim.volumes_created(), 1, "never a second volume");
}

// ----- S-VOL-26b: the volume's name is a pure function of the workload id (ADR-0312) -------------
//
// The derivation has no shared core function: each adapter derives the name itself, so this golden
// (the same "dev-box" vector the host adapter's Tier-3 test pins) is the cross-adapter equivalence.

/// The ADR-0312 golden vectors: the logical volume is `ovd-` followed by the first 32 hexadecimal
/// characters of the SHA-256 of the workload id, and its device is the device-mapper node
/// `/dev/mapper/overdrive-ovd--<hex>` (dm name `<vg>-<lv>` with every `-` doubled; the hex has none).
/// CONTRACT_SHAPE: pure-function.
#[test]
fn the_volume_name_is_ovd_and_the_sha256_prefix_of_the_workload_id() {
    let sim = pool(1024);
    for (id, hex) in [
        ("dev-box", "8cc272549bf232c0ea5e367b6b44997d"),
        ("alpha", "8ed3f6ad685b959ead7022518e1af76c"),
        ("a", "ca978112ca1bbdcafac231b39a23dc4d"),
        ("payments-db", "5b3e0ea9e1f88fbab9173631e763409d"),
    ] {
        let device =
            run(sim.ensure(&workload(id), gib(1))).expect("ensure must return the volume's device");
        assert_eq!(
            device,
            std::path::PathBuf::from(format!("/dev/mapper/overdrive-ovd--{hex}")),
            "{id}"
        );
    }
}

// ----- workload deletion: `presence` and `reclaim` --------------------------------------------------
//
// The contract is the rustdoc on `VolumeFacts::presence` and `VolumeBacking::reclaim`. Both adapter
// bodies are RED scaffolds today and panic when polled, so every call here goes through `contract`,
// which catches the unwind and re-panics with the assertion the test exists to make. The Sim's
// public surface does not expose whether a volume's blocks were zeroed before its extents were
// released, nor a way to stop a `reclaim` mid-zero (CONTRACT GAP, see the DISTILL return): the
// observable postconditions here are the report (`presence`), the claim (`claim_state`), the freed
// extents (a later `ensure` that needs them) and the volumes created.

/// Run a port call whose adapter body is a RED scaffold: an unwind out of it re-panics with
/// `assertion`, the contract the call exists to prove.
fn contract<T>(assertion: &str, call: impl std::future::Future<Output = T>) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(call)))
        .unwrap_or_else(|_| panic!("{assertion}"))
}

fn presence_of(sim: &SimVolumeBacking, w: &WorkloadId) -> VolumePresence {
    contract(
        "presence must answer from the pool's report for every workload",
        VolumeFacts::presence(sim, w),
    )
    .expect("presence of a healthy pool answers Ok")
}

fn reclaim_of(sim: &SimVolumeBacking, w: &WorkloadId) -> Result<(), VolumeBackingError> {
    contract("reclaim must answer a typed result, never unwind", sim.reclaim(w))
}

/// Given an active volume, a volume made inactive by a reboot, and a workload that never had one,
/// When presence is asked, Then the report answers `Present` for both existing volumes (active or
/// not, whatever the claim says) and `Absent` for the unknown workload.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "presence must answer from the pool's report for every workload")]
fn presence_reports_present_for_active_and_inactive_volumes_and_absent_for_unknown() {
    let sim = pool(1024);
    let (active, inactive, ghost) =
        (workload("active-one"), workload("inactive-one"), workload("ghost"));
    run(sim.ensure(&inactive, gib(10)))
        .expect("ensure must create the volume the reboot deactivates");
    sim.node_reboot();
    run(sim.ensure(&active, gib(10))).expect("ensure must create the active volume");
    assert!(
        run(sim.claim_state(&inactive)).is_err(),
        "an inactive volume has no device node, so its claim is NotFound while presence is not"
    );
    assert_eq!(presence_of(&sim, &active), VolumePresence::Present);
    assert_eq!(
        presence_of(&sim, &inactive),
        VolumePresence::Present,
        "a present but inactive volume is Present: the answer is the report's, not a device node's"
    );
    assert_eq!(presence_of(&sim, &ghost), VolumePresence::Absent);
}

/// Given a pool, When presence is asked repeatedly, Then it changes nothing: the volumes created,
/// the claim and the answer are the same before and after.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "presence must answer from the pool's report for every workload")]
fn presence_is_read_only() {
    let sim = pool(1024);
    let w = workload("dev-box");
    run(sim.ensure(&w, gib(40))).expect("ensure must create the volume presence reads");
    sim.hold_claim(&w);
    let first = presence_of(&sim, &w);
    let second = presence_of(&sim, &w);
    assert_eq!((first, second), (VolumePresence::Present, VolumePresence::Present));
    assert_eq!(sim.volumes_created(), 1, "presence creates nothing");
    assert_eq!(run(sim.claim_state(&w)).ok(), Some(ClaimState::Held), "presence takes no claim");
}

/// Given a failing report command, When presence is asked, Then the error is
/// `PoolCommand { operation: Report }` and the very next call answers.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "a failing report command must be PoolCommand Report and one-shot")]
fn a_failing_report_is_a_report_pool_command_error_and_the_next_presence_recovers() {
    let sim = pool(1024);
    let w = workload("dev-box");
    run(sim.ensure(&w, gib(40))).expect("ensure must create the volume presence reads");
    sim.fail_next_command();
    let failed = contract(
        "a failing report command must be PoolCommand Report and one-shot",
        VolumeFacts::presence(&sim, &w),
    );
    assert!(
        matches!(
            failed,
            Err(VolumeBackingError::PoolCommand { operation: VolumeOperation::Report, .. })
        ),
        "a failing report command must be PoolCommand Report and one-shot, got {failed:?}"
    );
    assert_eq!(presence_of(&sim, &w), VolumePresence::Present, "the fault was one-shot");
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, failure_persistence: Some(Box::new(FileFailurePersistence::Off)), ..ProptestConfig::default() })]

    /// Given a node with no volume pool, When presence is asked of any workload, Then it is
    /// `PoolUnavailable`, never `Absent` (a node without a pool never reports a volume absent that
    /// it cannot see). GUARD: `NoVolumePool` is real today.
    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn a_node_without_a_pool_never_reports_a_volume_absent(id in "[a-z][a-z0-9]{0,30}") {
        let w = workload(&id);
        let answer = run(NoVolumePool.presence(&w)).expect("NoVolumePool never fails");
        prop_assert_eq!(answer, VolumePresence::PoolUnavailable, "the guard never says Absent");
    }
}

/// Given an active, unclaimed volume holding every extent of the pool, When it is reclaimed, Then
/// `reclaim` is `Ok`, the volume is absent from the report and has no device node, and its extents
/// are free again (another workload's volume of the same size now fits; a second volume was
/// created, not the first reused).
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaiming_an_active_volume_removes_it_and_releases_its_extents() {
    let sim = pool(40);
    let (w, other) = (workload("dev-box"), workload("successor"));
    run(sim.ensure(&w, gib(40))).expect("ensure must create the volume reclaim removes");
    assert!(
        matches!(
            run(sim.ensure(&other, gib(40))),
            Err(VolumeBackingError::InsufficientSpace { .. })
        ),
        "the control: a full pool holds no second volume before the reclaim"
    );
    reclaim_of(&sim, &w).expect("reclaim of an unclaimed active volume must succeed");
    assert_eq!(
        presence_of(&sim, &w),
        VolumePresence::Absent,
        "the volume must be absent from the report"
    );
    assert!(
        matches!(run(sim.claim_state(&w)), Err(VolumeBackingError::NotFound { .. })),
        "a removed volume has no device node"
    );
    run(sim.ensure(&other, gib(40)))
        .expect("the reclaimed extents must be free for the next volume");
    assert_eq!(sim.volumes_created(), 2);
}

/// Given an absent volume, When it is reclaimed, Then `Ok` with no effect: a neighbour's volume,
/// its claim and the volumes created are exactly as before.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaiming_an_absent_volume_is_ok_and_changes_nothing() {
    let sim = pool(1024);
    let (neighbour, ghost) = (workload("neighbour"), workload("ghost"));
    run(sim.ensure(&neighbour, gib(10))).expect("ensure must create the neighbour's volume");
    sim.hold_claim(&neighbour);
    reclaim_of(&sim, &ghost).expect("reclaim of an absent volume must be Ok");
    assert_eq!(presence_of(&sim, &ghost), VolumePresence::Absent);
    assert_eq!(presence_of(&sim, &neighbour), VolumePresence::Present);
    assert_eq!(run(sim.claim_state(&neighbour)).ok(), Some(ClaimState::Held));
    assert_eq!(sim.volumes_created(), 1);
}

/// Given a volume left inactive by a node reboot, When it is reclaimed, Then it is reclaimed like
/// any other (the adapter activates it first): `Ok` and absent from the report.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaiming_a_present_but_inactive_volume_removes_it() {
    let sim = pool(40);
    let (w, other) = (workload("dev-box"), workload("successor"));
    run(sim.ensure(&w, gib(40))).expect("ensure must create the volume the reboot deactivates");
    sim.node_reboot();
    assert!(
        matches!(run(sim.claim_state(&w)), Err(VolumeBackingError::NotFound { .. })),
        "the control: after a reboot the volume has no device node"
    );
    reclaim_of(&sim, &w).expect("reclaim of a present but inactive volume must succeed");
    assert_eq!(presence_of(&sim, &w), VolumePresence::Absent);
    run(sim.ensure(&other, gib(40)))
        .expect("the reclaimed extents must be free for the next volume");
}

/// Given a volume whose exclusive claim another opener holds, When it is reclaimed, Then
/// `Err(Held { workload })`, no removal (still `Present`, claim still `Held`, extents still taken),
/// and once the holder drains the next reclaim succeeds.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaiming_a_volume_whose_claim_is_held_fails_held_and_removes_nothing() {
    let sim = pool(40);
    let (w, other) = (workload("dev-box"), workload("successor"));
    run(sim.ensure(&w, gib(40))).expect("ensure must create the volume whose claim is held");
    sim.hold_claim(&w);
    let refused = reclaim_of(&sim, &w);
    assert!(
        matches!(&refused, Err(VolumeBackingError::Held { workload }) if *workload == w),
        "a held claim must be Err(Held) naming the workload, got {refused:?}"
    );
    assert_eq!(presence_of(&sim, &w), VolumePresence::Present, "a refused reclaim removes nothing");
    assert_eq!(
        run(sim.claim_state(&w)).ok(),
        Some(ClaimState::Held),
        "the holder's claim is untouched"
    );
    assert!(
        matches!(
            run(sim.ensure(&other, gib(40))),
            Err(VolumeBackingError::InsufficientSpace { .. })
        ),
        "a refused reclaim releases no extents"
    );
    sim.drain(&w);
    reclaim_of(&sim, &w).expect("a drained claim must let the reclaim succeed");
    assert_eq!(presence_of(&sim, &w), VolumePresence::Absent);
}

/// Given a claim linked to a VMM process, When the process dies, Then the next reclaim succeeds
/// with no drain step (the orphan a crashed control plane leaves behind).
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn a_claim_that_dies_with_its_vmm_no_longer_blocks_the_reclaim() {
    let sim = pool(1024);
    let w = workload("dev-box");
    run(sim.ensure(&w, gib(40))).expect("ensure must create the volume the VMM holds");
    let live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let probe = std::sync::Arc::clone(&live);
    sim.hold_claim_while_live(&w, move || probe.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        matches!(reclaim_of(&sim, &w), Err(VolumeBackingError::Held { .. })),
        "a claim held by a live VMM must refuse the reclaim with Held"
    );
    live.store(false, std::sync::atomic::Ordering::SeqCst);
    reclaim_of(&sim, &w).expect("the VMM's death released the claim, so the reclaim must succeed");
    assert_eq!(presence_of(&sim, &w), VolumePresence::Absent);
}

/// Given a failing lvm or zeroing step, When the volume is reclaimed, Then
/// `PoolCommand { operation: Zero | Remove }`, the volume is still present (no extent released
/// unzeroed, nothing removed past the failed step), and the next reclaim restarts and succeeds.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn a_failing_reclaim_step_is_a_pool_command_error_and_the_next_reclaim_restarts() {
    let sim = pool(40);
    let (w, other) = (workload("dev-box"), workload("successor"));
    run(sim.ensure(&w, gib(40))).expect("ensure must create the volume whose reclaim fails");
    sim.fail_next_command();
    let failed = reclaim_of(&sim, &w);
    assert!(
        matches!(&failed, Err(VolumeBackingError::PoolCommand { operation, .. })
            if matches!(operation, VolumeOperation::Zero | VolumeOperation::Remove)),
        "a failed reclaim step must be PoolCommand naming Zero or Remove, got {failed:?}"
    );
    assert_eq!(
        presence_of(&sim, &w),
        VolumePresence::Present,
        "a failed reclaim leaves the volume"
    );
    assert!(
        matches!(
            run(sim.ensure(&other, gib(40))),
            Err(VolumeBackingError::InsufficientSpace { .. })
        ),
        "no extent is released by a failed reclaim"
    );
    reclaim_of(&sim, &w).expect("the fault was one-shot: the next reclaim restarts and succeeds");
    assert_eq!(presence_of(&sim, &w), VolumePresence::Absent);
}

/// Given a reclaimed volume, When it is reclaimed again, Then `Ok` and the pool is unchanged
/// (idempotent: a delete retried after a crash converges).
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "reclaim must answer a typed result, never unwind")]
fn reclaim_is_idempotent() {
    let sim = pool(1024);
    let w = workload("dev-box");
    run(sim.ensure(&w, gib(40))).expect("ensure must create the volume reclaim removes");
    reclaim_of(&sim, &w).expect("the first reclaim must succeed");
    reclaim_of(&sim, &w).expect("a repeat reclaim must be Ok");
    assert_eq!(presence_of(&sim, &w), VolumePresence::Absent);
    assert_eq!(sim.volumes_created(), 1, "reclaim creates nothing");
}

#[derive(Debug, Clone, Copy)]
enum VolumeState {
    ActiveFree,
    ActiveHeld,
    Inactive,
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, failure_persistence: Some(Box::new(FileFailurePersistence::Off)), ..ProptestConfig::default() })]

    /// Given a pool of generated volumes in generated states (active and free, active and held,
    /// inactive), When one workload's volume is reclaimed, Then the diff of the universe (the
    /// presence and claim of every volume in the pool) is exactly that one volume: removed when its
    /// claim was free or the volume inactive, unchanged and `Held` when another opener holds it.
    /// CONTRACT_SHAPE: bounded-change.
    #[test]
    #[should_panic(expected = "presence must answer from the pool's report for every workload")]
    fn reclaim_changes_only_the_target_volume(
        states in prop::collection::vec(
            prop_oneof![
                Just(VolumeState::ActiveFree),
                Just(VolumeState::ActiveHeld),
                Just(VolumeState::Inactive),
            ],
            1..6,
        ),
        target_index in 0usize..6,
        size_gib in 1u64..8,
    ) {
        let sim = pool(1024);
        let ids: Vec<WorkloadId> = (0..states.len()).map(|i| workload(&format!("vol-{i}"))).collect();
        for id in &ids {
            run(sim.ensure(id, gib(size_gib))).expect("1TiB holds six small volumes");
        }
        // `node_reboot` is pool-wide: reboot once, then reactivate every volume that is not meant
        // to stay inactive.
        if states.iter().any(|s| matches!(s, VolumeState::Inactive)) {
            sim.node_reboot();
            for (id, state) in ids.iter().zip(&states) {
                if !matches!(state, VolumeState::Inactive) {
                    run(sim.ensure(id, gib(size_gib))).expect("reactivation");
                }
            }
        }
        for (id, state) in ids.iter().zip(&states) {
            if matches!(state, VolumeState::ActiveHeld) {
                sim.hold_claim(id);
            }
        }
        let target = &ids[target_index % ids.len()];
        let target_state = states[target_index % ids.len()];
        let snapshot = |sim: &SimVolumeBacking| -> Vec<(VolumePresence, Option<ClaimState>)> {
            ids.iter()
                .map(|id| (presence_of(sim, id), run(sim.claim_state(id)).ok()))
                .collect()
        };
        let before = snapshot(&sim);
        let outcome = reclaim_of(&sim, target);
        let after = snapshot(&sim);
        let held = matches!(target_state, VolumeState::ActiveHeld);
        match outcome {
            Ok(()) => {
                prop_assert!(!held, "a held claim must never be reclaimed");
                for (i, (b, a)) in before.iter().zip(&after).enumerate() {
                    if ids[i] == *target {
                        prop_assert_eq!(a.0, VolumePresence::Absent);
                    } else {
                        prop_assert_eq!(b, a, "reclaim must touch only the target's volume");
                    }
                }
            }
            Err(VolumeBackingError::Held { ref workload }) => {
                prop_assert!(held && workload == target, "Held only for the held target");
                prop_assert_eq!(&before, &after, "a refused reclaim changes nothing");
            }
            Err(other) => prop_assert!(false, "unexpected reclaim error {:?}", other),
        }
    }
}

// ----- the reclaim step gate (test support, user-approved 2026-12-07, H1 option a) ---------------------
//
// `step_reclaim` / `reclaim_parked_at` / `release_reclaim_phase` / `ungate_reclaim` let the
// conformance driver advance one `reclaim` phase per spec step. They are Sim-only test support: no
// port method and no production type carries them. The gate's state is real today; the pause
// points sit in the `reclaim` body, a RED scaffold, so the pause and resume tests are pending and
// proven RED, and the default (no gate) is a GUARD that holds today.

/// The most scheduler turns a test gives a spawned `reclaim` to reach its next park.
const PARK_TURNS: usize = 200;

/// Yield to the spawned `reclaim` until it parks after `phase`, or fail with `assertion`.
async fn until_parked_after(
    sim: &SimVolumeBacking,
    w: &WorkloadId,
    phase: ReclaimPhase,
    assertion: &str,
) {
    for _ in 0..PARK_TURNS {
        if sim.reclaim_parked_at(w) == Some(phase) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("{assertion}: the reclaim never parked after {phase:?}");
}

/// Yield until the spawned `reclaim` is no longer parked, or fail with `assertion`.
async fn until_unparked(sim: &SimVolumeBacking, w: &WorkloadId, assertion: &str) {
    for _ in 0..PARK_TURNS {
        if sim.reclaim_parked_at(w).is_none() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("{assertion}: the reclaim stayed parked");
}

const STEPPED: &str = "a stepped reclaim must park after each phase and resume one phase at a time";

/// GUARD (real today). Given no step gate, When ports are called and the gate calls are made on
/// workloads that never armed it, Then nothing parks, `ensure` and `claim_state` behave as before,
/// and arming one workload's gate leaves another workload's calls untouched.
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn with_no_step_gate_nothing_parks_and_arming_one_workload_leaves_another_unchanged() {
    let sim = pool(1024);
    let (gated, other) = (workload("gated"), workload("other"));
    assert_eq!(sim.reclaim_parked_at(&gated), None, "the default is no gate: nothing is parked");
    sim.release_reclaim_phase(&gated);
    sim.ungate_reclaim(&gated);
    assert_eq!(
        sim.reclaim_parked_at(&gated),
        None,
        "releasing or removing an absent gate is a no-op"
    );
    sim.step_reclaim(&gated);
    assert_eq!(sim.reclaim_parked_at(&gated), None, "an armed gate parks only a reclaim in flight");
    assert_eq!(sim.reclaim_parked_at(&other), None, "the gate is per workload");
    run(sim.ensure(&gated, gib(10))).expect("ensure is not gated");
    run(sim.ensure(&other, gib(10))).expect("ensure is not gated");
    assert_eq!(run(sim.claim_state(&gated)).ok(), Some(ClaimState::Free));
    assert_eq!(run(sim.claim_state(&other)).ok(), Some(ClaimState::Free));
    assert_eq!(sim.volumes_created(), 2);
    sim.ungate_reclaim(&gated);
    assert_eq!(sim.reclaim_parked_at(&gated), None);
}

/// Given a step gate on an active volume, When `reclaim` runs, Then it parks after `Begun`
/// (nothing taken), `Claimed` (claim held), `Zeroed` (claim held) and `Released` (claim free,
/// volume still present), runs exactly one phase per release, and the last release removes the
/// volume and ends the call `Ok`.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(
    expected = "a stepped reclaim must park after each phase and resume one phase at a time"
)]
fn a_stepped_reclaim_parks_after_each_phase_and_resumes_one_phase_per_release() {
    run(async {
        let sim = pool(40);
        let w = workload("dev-box");
        sim.ensure(&w, gib(40)).await.expect("ensure must create the volume the reclaim removes");
        sim.step_reclaim(&w);
        let call = tokio::spawn({
            let (sim, w) = (sim.clone(), w.clone());
            async move { sim.reclaim(&w).await }
        });
        let held_in = |phase| matches!(phase, ReclaimPhase::Claimed | ReclaimPhase::Zeroed);
        for phase in [
            ReclaimPhase::Begun,
            ReclaimPhase::Claimed,
            ReclaimPhase::Zeroed,
            ReclaimPhase::Released,
        ] {
            until_parked_after(&sim, &w, phase, STEPPED).await;
            let want = if held_in(phase) { ClaimState::Held } else { ClaimState::Free };
            assert_eq!(
                sim.claim_state(&w).await.ok(),
                Some(want),
                "{STEPPED}: claim after {phase:?}"
            );
            assert_eq!(
                presence_of_async(&sim, &w).await,
                VolumePresence::Present,
                "{STEPPED}: the volume stays present through {phase:?}"
            );
            assert!(!call.is_finished(), "{STEPPED}: the call ended before the removal ran");
            sim.release_reclaim_phase(&w);
        }
        let ended = call.await.expect("the reclaim task does not panic");
        assert!(
            ended.is_ok(),
            "{STEPPED}: the released removal must end the call Ok, got {ended:?}"
        );
        assert_eq!(presence_of_async(&sim, &w).await, VolumePresence::Absent, "{STEPPED}");
        assert_eq!(sim.reclaim_parked_at(&w), None, "{STEPPED}: nothing is parked after the end");
    });
}

async fn presence_of_async(sim: &SimVolumeBacking, w: &WorkloadId) -> VolumePresence {
    VolumeFacts::presence(sim, w).await.expect("presence of a healthy pool answers Ok")
}

/// Given a step gate and a claim another opener holds, When `reclaim` is released from `Begun`,
/// Then it ends `Err(Held)` with nothing parked after it, the claim still held and the volume
/// still present (the model's `ReclaimHeld`).
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(
    expected = "a stepped reclaim must park after each phase and resume one phase at a time"
)]
fn a_stepped_reclaim_released_from_begun_ends_held_when_another_opener_holds_the_claim() {
    run(async {
        let sim = pool(40);
        let w = workload("dev-box");
        sim.ensure(&w, gib(40)).await.expect("ensure must create the volume whose claim is held");
        sim.hold_claim(&w);
        sim.step_reclaim(&w);
        let call = tokio::spawn({
            let (sim, w) = (sim.clone(), w.clone());
            async move { sim.reclaim(&w).await }
        });
        until_parked_after(&sim, &w, ReclaimPhase::Begun, STEPPED).await;
        sim.release_reclaim_phase(&w);
        until_unparked(&sim, &w, STEPPED).await;
        let ended = call.await.expect("the reclaim task does not panic");
        assert!(
            matches!(&ended, Err(VolumeBackingError::Held { workload }) if *workload == w),
            "{STEPPED}: a held claim ends the stepped reclaim Err(Held), got {ended:?}"
        );
        assert_eq!(sim.claim_state(&w).await.ok(), Some(ClaimState::Held), "{STEPPED}");
        assert_eq!(presence_of_async(&sim, &w).await, VolumePresence::Present, "{STEPPED}");
    });
}

/// Given a step gate and a scripted lvm failure armed while `reclaim` is parked after `Released`,
/// When it is released, Then the removal fails `PoolCommand { Remove }` and the volume is left
/// present and inactive (the model's `LvKill`: no device node, so its claim is `NotFound`).
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(
    expected = "a stepped reclaim must park after each phase and resume one phase at a time"
)]
fn a_killed_removal_leaves_the_volume_present_and_inactive() {
    run(async {
        let sim = pool(40);
        let w = workload("dev-box");
        sim.ensure(&w, gib(40))
            .await
            .expect("ensure must create the volume whose removal is killed");
        sim.step_reclaim(&w);
        let call = tokio::spawn({
            let (sim, w) = (sim.clone(), w.clone());
            async move { sim.reclaim(&w).await }
        });
        for phase in [ReclaimPhase::Begun, ReclaimPhase::Claimed, ReclaimPhase::Zeroed] {
            until_parked_after(&sim, &w, phase, STEPPED).await;
            sim.release_reclaim_phase(&w);
        }
        until_parked_after(&sim, &w, ReclaimPhase::Released, STEPPED).await;
        sim.fail_next_command();
        sim.release_reclaim_phase(&w);
        let ended = call.await.expect("the reclaim task does not panic");
        assert!(
            matches!(
                &ended,
                Err(VolumeBackingError::PoolCommand { operation: VolumeOperation::Remove, .. })
            ),
            "{STEPPED}: a killed removal is PoolCommand Remove, got {ended:?}"
        );
        assert_eq!(presence_of_async(&sim, &w).await, VolumePresence::Present, "{STEPPED}");
        assert!(
            matches!(sim.claim_state(&w).await, Err(VolumeBackingError::NotFound { .. })),
            "{STEPPED}: the volume is left inactive, with no device node"
        );
    });
}

/// Given a step gate and a `reclaim` parked mid-call, When the call is dropped (the control plane
/// crashed), Then nothing reads as parked, the gate stays armed, and the next `reclaim` parks
/// again at `Begun`.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(
    expected = "a stepped reclaim must park after each phase and resume one phase at a time"
)]
fn a_dropped_stepped_reclaim_reads_as_not_parked_and_the_gate_stays_armed() {
    run(async {
        let sim = pool(40);
        let w = workload("dev-box");
        sim.ensure(&w, gib(40)).await.expect("ensure must create the volume");
        sim.step_reclaim(&w);
        let first = tokio::spawn({
            let (sim, w) = (sim.clone(), w.clone());
            async move { sim.reclaim(&w).await }
        });
        until_parked_after(&sim, &w, ReclaimPhase::Begun, STEPPED).await;
        first.abort();
        let _ = first.await;
        until_unparked(&sim, &w, STEPPED).await;
        let second = tokio::spawn({
            let (sim, w) = (sim.clone(), w.clone());
            async move { sim.reclaim(&w).await }
        });
        until_parked_after(&sim, &w, ReclaimPhase::Begun, STEPPED).await;
        second.abort();
    });
}
