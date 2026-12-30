//! A host that cannot supply a required confinement control refuses the VM workload and never
//! starts its hypervisor unconfined (S-VM-51, ADR-0082 confinement; `@mandatory:mutation_target`).
//!
//! Driving path (composed system, production boot): the node file -> `run_server` -> `POST
//! /v1/workloads` of a VM workload -> `VmDriver::start` -> `classify_vmm_error`'s
//! `ConfinementUnavailable` arm -> the allocation row. The only replaced ports are the VMM and its
//! beacon (a `SimVmm` armed so `create` fails closed with `ConfinementUnavailable { Landlock }`),
//! the dataplane and the KEK.
//!
//! # Injected at the `Vmm` port, not organic
//!
//! The test envelope runs one kernel, so no Landlock-less host exists in it: a confinement
//! capability is a fixed-kernel property, not something a fixture toggles. The unavailable control
//! is injected at the `Vmm` port. `probe` stays clean, so the node boots and registers the VM
//! driver exactly as in production, and no hypervisor is ever launched.
//!
//! # Why the assertions kill the warn-and-continue mutation
//!
//! A `create` that returned a process instead of the refusal drives the allocation through
//! `Running` (the recorded states reject that). A classification arm collapsed into the
//! unclassified path lands `DriverInternalError` (the reason match rejects that).
//!
//! Fault stimulus: `ConfinementUnavailable(Landlock)` on every `create`. Outcome oracle: the
//! described rows' states over the whole run, and the final row's reason. Evidence tier: layer 3
//! in-process composition, example-only, guest-placed like every VM-fixture test.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]
#![cfg(feature = "kvm-tests")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::api::{AllocStateWire, AllocStatusRowBody};
use overdrive_core::TransitionReason;
use overdrive_core::aggregate::DriverInput;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::id::AllocationId;
use overdrive_core::traits::driver::ConfinementControl;
use overdrive_core::vm::config::{RootfsPlan, VmRunDir, clone_staging_dir};
use overdrive_sim::SimVmm;
use overdrive_sim::adapters::beacon_io::SimBeaconIo;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::VmFixture;
use serial_test::serial;

use super::node::{boot, deploy_job, vm_job};

/// S-VM-51 — a host that cannot supply the Landlock control makes the allocation
/// `Failed / VmConfinementUnavailable` naming that control, and the hypervisor is never started
/// unconfined.
///
/// ```gherkin
/// Given Ana has deployed a VM workload on a host that cannot supply the required confinement
/// When the platform attempts to start the allocation
/// Then the allocation is Failed with TransitionReason::VmConfinementUnavailable naming Landlock
/// And the hypervisor is NEVER started unconfined
/// ```
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn host_that_cannot_confine_refuses_the_workload_and_never_starts_unconfined() {
    let fixture = VmFixture::provision(&overdrive_testing::vm_fixture::default_staging_root())
        .expect("provision the shared VM fixture");
    let tmp = tempfile::Builder::new()
        .prefix("vm-confine-unavail-")
        .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
        .expect("tempdir on the reflink-capable staging root");
    let node_file = tmp.path().join("node.toml");
    std::fs::write(&node_file, "[node]\nregion = \"eu-west-1\"\n").expect("node file");

    // The Vmm port, bound to a SimVmm that fails create CLOSED because the host cannot supply the
    // Landlock control. A simulated VMM travels with the simulated beacon coupled to it.
    let vmm = SimVmm::new(Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    vmm.inject_persistent_confinement_unavailable(
        ConfinementControl::Landlock,
        "sim-injected: cloud-hypervisor below the --landlock version floor",
    );
    let beacon = Arc::new(SimBeaconIo::new(vmm.clone()));
    let node = boot(tmp.path(), &node_file, Arc::new(vmm), beacon).await;

    let id = "vm-confine-unavail";
    deploy_job(&node, id, vm_job(id, false, &fixture), "the workload the host will refuse").await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut observed: Vec<AllocStateWire> = Vec::new();
    let row = loop {
        let snapshot = node.describe(id).await;
        if let Some(row) = snapshot.rows.first() {
            if observed.last() != Some(&row.state) {
                observed.push(row.state);
            }
            if row.state == AllocStateWire::Failed {
                break row.clone();
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "workload {id} did not reach Failed within 30s; observed: {observed:?}",
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };

    // The hypervisor was NEVER started unconfined: fail-closed, not warn-and-continue.
    assert!(
        !observed.contains(&AllocStateWire::Running),
        "a host that cannot confine must NEVER start the hypervisor (fail-closed, not \
         warn-and-continue); the allocation passed through Running: {observed:?}",
    );

    // Failed, not degraded.
    assert_eq!(
        row.state,
        AllocStateWire::Failed,
        "an unconfinable host must Fail the allocation, never start it degraded; observed \
         {observed:?}, reason={:?}",
        row.reason,
    );

    // The cause NAMES the unavailable control, not the unclassified fallback.
    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");
    assert!(
        matches!(
            reason,
            TransitionReason::VmConfinementUnavailable {
                control: ConfinementControl::Landlock,
                ..
            }
        ),
        "the refusal must be VmConfinementUnavailable naming the unavailable control (Landlock), \
         never a generic/unclassified cause: {reason:?}",
    );
    assert!(
        !matches!(reason, TransitionReason::DriverInternalError { .. }),
        "an unavailable confinement control must be named, never demoted to the unclassified \
         driver-internal cause: {reason:?}",
    );

    // The complement terminal is never reached.
    assert_ne!(
        row.state,
        AllocStateWire::Terminated,
        "an unconfinable host must never reach a Terminated/completed terminal",
    );

    node.shutdown().await.expect("clean shutdown");
}

/// The unclassified cause's own wording prefix; a diagnostic that already spelt it would make the
/// verbatim-preservation assertions prove less.
const UNCLASSIFIED_LABEL: &str = "driver internal error";

/// Two upstream diagnostics that map to NO named `VmStartFailure` class, differing ONLY in wording.
/// Shaped like real hypervisor prose and deliberately NOT like any named cause's payload (no
/// configured path, searched-path vector, deadline or format finding), so anything that classified
/// them into a named cause would have to have guessed.
const UNMAPPED_DIAGNOSTIC_A: &str =
    "cloud-hypervisor: vmm control plane rejected the launch payload (response tag 0x5c)";
const UNMAPPED_DIAGNOSTIC_B: &str =
    "cloud-hypervisor: microvm refused to arm -- unexpected device-model state 0x91";

/// `true` when no Cloud Hypervisor process is alive for this allocation: no live `cloud-hypervisor`
/// argv references `run_dir`, where every per-VM socket path of the allocation lives. Scoped to the
/// allocation so a sibling test's hypervisor cannot fail it.
fn no_cloud_hypervisor_process_for_alloc(run_dir: &Path) -> bool {
    let needle = run_dir.to_string_lossy().into_owned();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return true;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().parse::<u32>().is_err() {
            continue;
        }
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let mut argv = cmdline.split(|&byte| byte == 0);
        let argv0 = String::from_utf8_lossy(argv.next().unwrap_or(&[])).into_owned();
        if Path::new(&argv0).file_name() != Some(std::ffi::OsStr::new("cloud-hypervisor")) {
            continue;
        }
        if String::from_utf8_lossy(&cmdline).contains(&needle) {
            return false;
        }
    }
    true
}

/// Every allocation-scoped VM resource a rejected start must leave behind: none (hypervisor
/// process, per-launch rootfs clone, run directory, cgroup scope).
pub(super) fn assert_no_allocation_scoped_vm_residue(
    alloc: &AllocationId,
    rootfs_master: &Path,
    data_dir: &Path,
) {
    let rootfs_plan = RootfsPlan::for_alloc(
        rootfs_master.to_path_buf(),
        0,
        alloc,
        &clone_staging_dir(data_dir),
        Path::new("/run/overdrive/vm/clone-index"),
    );
    let run_dir = VmRunDir::for_alloc(Path::new("/run/overdrive/vm"), alloc);
    let scope_dir = CgroupPath::for_alloc(alloc).resolve(Path::new("/sys/fs/cgroup"));

    assert!(
        no_cloud_hypervisor_process_for_alloc(run_dir.path()),
        "a rejected VM start must leave no hypervisor process behind for {}",
        run_dir.path().display(),
    );
    assert!(
        !rootfs_plan.clone_dest().exists(),
        "a rejected VM start must leave no per-launch rootfs clone at {}",
        rootfs_plan.clone_dest().display(),
    );
    assert!(
        !run_dir.path().exists(),
        "a rejected VM start must leave no run directory at {}",
        run_dir.path().display(),
    );
    assert!(
        !scope_dir.exists(),
        "a rejected VM start must leave no cgroup scope at {}",
        scope_dir.display(),
    );
}

/// One unclassified run: boot a node whose `Vmm` refuses EVERY `create` with `diagnostic`
/// verbatim, deploy a `[job]` + `[vm]` workload naming `kernel`, and wait for the `Failed` row.
///
/// `after_compose` runs between composition and deploy, the same post-composition window the named
/// causes use, so the anti-fallthrough case can replace the configured kernel. The refusal is
/// PERSISTENT: an unmappable substrate failure does not heal between restart attempts, and a
/// one-shot arming would let a restart succeed into a boot-deadline ending instead, making which row
/// is observed a race.
///
/// Returns the failed row plus the node (to shut down) and its directory.
async fn deploy_against_unclassifiable_vmm(
    id: &str,
    kernel: &Path,
    fixture: &VmFixture,
    diagnostic: &str,
    after_compose: impl FnOnce(),
) -> (AllocStatusRowBody, super::node::Node, tempfile::TempDir) {
    let tmp = tempfile::Builder::new()
        .prefix("vm-unclassified-")
        .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
        .expect("tempdir on the reflink-capable staging root");
    let node_file = tmp.path().join("node.toml");
    std::fs::write(&node_file, "[node]\nregion = \"eu-west-1\"\n").expect("node file");

    let vmm = SimVmm::new(Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    vmm.inject_persistent_create_failure(diagnostic);
    let beacon = Arc::new(SimBeaconIo::new(vmm.clone()));
    let node = boot(tmp.path(), &node_file, Arc::new(vmm), beacon).await;

    let mut spec = vm_job(id, false, fixture);
    let DriverInput::Vm(vm) = &mut spec.driver;
    vm.kernel = kernel.display().to_string();

    after_compose();

    deploy_job(&node, id, spec, "the workload whose start the VMM will refuse").await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let row = loop {
        let snapshot = node.describe(id).await;
        if let Some(row) = snapshot.rows.first()
            && row.state == AllocStateWire::Failed
        {
            break row.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "workload {id} did not reach Failed within 30s; last row: {:?}",
            snapshot.rows.first(),
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    (row, node, tmp)
}

/// Everything asserted about ONE unclassified run, named once so the verbatim-preservation and
/// wording-independence cases cannot drift apart. Returns the allocation id for the residue check.
fn assert_reads_as_unclassified_carrying(
    row: &AllocStatusRowBody,
    diagnostic: &str,
) -> AllocationId {
    let alloc = AllocationId::new(&row.alloc_id).expect("server allocation id is valid");
    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");
    let detail = row.error.clone().expect("the verbatim driver diagnostic must be preserved");

    // The EXISTING unclassified cause, carrying the upstream diagnostic: no variant is minted
    // (`DriverStartClass::Unclassified` maps onto the pre-existing `DriverInternalError`).
    assert_eq!(
        reason,
        TransitionReason::DriverInternalError { detail: diagnostic.to_owned() },
        "S-VM-37: an unmapped VM start failure must be the EXISTING unclassified cause carrying \
         its verbatim diagnostic",
    );

    // Defence in depth beside the equality: the outcome is NONE of the named VM causes. Kept
    // separate because the equality is the assertion most likely to be relaxed later, and a
    // weakening to "matches the DriverInternalError variant" would drop the named-vocabulary
    // exclusion this line still catches.
    assert!(
        !matches!(
            reason,
            TransitionReason::VmKernelNotFound { .. }
                | TransitionReason::VmRootfsNotFound { .. }
                | TransitionReason::VmHypervisorAbsent { .. }
                | TransitionReason::VmBootDeadlineExceeded { .. }
                | TransitionReason::VmKernelFormatUnsupported { .. }
        ),
        "an unmapped failure must never be dressed up as a named VM cause: {reason:?}",
    );

    // Byte-for-byte on its own channel: neither truncated nor reworded.
    assert_eq!(
        detail, diagnostic,
        "the verbatim upstream diagnostic must survive untruncated and unreworded",
    );
    alloc
}

/// S-VM-37 — a VM start failure the platform has no named variant for carries its verbatim upstream
/// diagnostic under the EXISTING unclassified cause, and is never dressed up as a named VM cause.
///
/// ```gherkin
/// Given a VM start fails for a reason the platform has no named variant for
/// Then the reason carries the verbatim hypervisor error text
/// And it is the unclassified cause rather than a known cause
/// ```
///
/// Three sub-cases: (1) verbatim preservation against diagnostic A; (2) wording independence, a
/// second run varying ONLY the wording, which a single run structurally cannot prove; (3)
/// anti-fallthrough, the configured kernel replaced with an image the host cannot load, driven
/// through the SAME unclassified-capable `Vmm` and asserting the outcome stays
/// `VmKernelFormatUnsupported`.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn unmapped_start_failure_reads_as_unclassified_and_preserves_its_verbatim_cause() {
    for diagnostic in [UNMAPPED_DIAGNOSTIC_A, UNMAPPED_DIAGNOSTIC_B] {
        assert!(
            !diagnostic.contains(UNCLASSIFIED_LABEL),
            "test integrity: a diagnostic that already spells {UNCLASSIFIED_LABEL:?} would make \
             the verbatim assertions prove less; diagnostic was {diagnostic:?}",
        );
    }
    assert_ne!(
        UNMAPPED_DIAGNOSTIC_A, UNMAPPED_DIAGNOSTIC_B,
        "wording independence is only provable against two DIFFERENT diagnostics",
    );

    let fixture = VmFixture::provision(&overdrive_testing::vm_fixture::default_staging_root())
        .expect("provision the shared VM fixture");
    let artifact_tmp = tempfile::Builder::new()
        .prefix("vm-unclassified-artifacts-")
        .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
        .expect("tempdir on the reflink-capable staging root");

    // ---- (1) Verbatim preservation. ----
    let (row_a, node_a, dir_a) = deploy_against_unclassifiable_vmm(
        "vm-unclassified-a",
        &fixture.kernel_path,
        &fixture,
        UNMAPPED_DIAGNOSTIC_A,
        || {},
    )
    .await;
    let alloc_a = assert_reads_as_unclassified_carrying(&row_a, UNMAPPED_DIAGNOSTIC_A);
    assert_no_allocation_scoped_vm_residue(
        &alloc_a,
        &fixture.rootfs_path,
        &dir_a.path().join("data"),
    );
    node_a.shutdown().await.expect("clean shutdown");

    // ---- (2) Wording independence: same class, different detail only. ----
    let (row_b, node_b, dir_b) = deploy_against_unclassifiable_vmm(
        "vm-unclassified-b",
        &fixture.kernel_path,
        &fixture,
        UNMAPPED_DIAGNOSTIC_B,
        || {},
    )
    .await;
    let alloc_b = assert_reads_as_unclassified_carrying(&row_b, UNMAPPED_DIAGNOSTIC_B);
    assert_no_allocation_scoped_vm_residue(
        &alloc_b,
        &fixture.rootfs_path,
        &dir_b.path().join("data"),
    );
    node_b.shutdown().await.expect("clean shutdown");

    // The two runs selected the SAME cause constructor and still differ, which, with each run's
    // whole cause already pinned, can only be in the preserved detail.
    let reason_a = row_a.reason.clone().expect("a structured reason");
    let reason_b = row_b.reason.clone().expect("a structured reason");
    assert_eq!(
        std::mem::discriminant(&reason_a),
        std::mem::discriminant(&reason_b),
        "varying ONLY the diagnostic wording must not change which cause class is selected",
    );
    assert_ne!(
        reason_a, reason_b,
        "...and the two runs must still differ, in the preserved detail, the only thing that \
         changed between them",
    );

    // ---- (3) Anti-fallthrough: a named cause is never surrendered to the unclassified arm. The
    // per-allocation verifier rejects this start before the VMM is reached. ----
    let kernel: PathBuf = artifact_tmp.path().join("kernel-to-replace");
    std::fs::copy(&fixture.kernel_path, &kernel).expect("copy the shared fixture kernel");
    let replacement = artifact_tmp.path().join("incompatible-image.staged");
    let (row_c, node_c, dir_c) = deploy_against_unclassifiable_vmm(
        "vm-unclassified-not-format",
        &kernel,
        &fixture,
        UNMAPPED_DIAGNOSTIC_A,
        || {
            std::fs::write(&replacement, b"NOT-A-KERNEL\n".repeat(512))
                .expect("stage an image cloud-hypervisor cannot load as a boot image");
            std::fs::rename(&replacement, &kernel)
                .expect("atomically replace the configured kernel after composition");
        },
    )
    .await;
    let alloc_c = AllocationId::new(&row_c.alloc_id).expect("server allocation id is valid");
    let reason_c =
        row_c.reason.clone().expect("a failed VM allocation must carry a structured reason");
    assert!(
        matches!(reason_c, TransitionReason::VmKernelFormatUnsupported { .. }),
        "an unloadable kernel image must stay VmKernelFormatUnsupported even when the VMM behind \
         it would have produced an unclassified failure: {reason_c:?}",
    );
    assert!(
        !matches!(reason_c, TransitionReason::DriverInternalError { .. }),
        "the unclassified fallthrough must never claim a failure a named cause already covers",
    );
    // The armed diagnostic is distinctive, so its ABSENCE from the row is direct evidence the VMM
    // was never reached rather than merely out-ranked.
    let detail_c = row_c.error.clone().unwrap_or_default();
    assert!(
        !detail_c.contains(UNMAPPED_DIAGNOSTIC_A),
        "the VMM's own diagnostic must not reach a row whose start never got that far: {detail_c}",
    );
    assert_no_allocation_scoped_vm_residue(
        &alloc_c,
        &fixture.rootfs_path,
        &dir_c.path().join("data"),
    );
    node_c.shutdown().await.expect("clean shutdown");
}
