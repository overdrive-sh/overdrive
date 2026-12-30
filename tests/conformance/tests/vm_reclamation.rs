//! `VmReclamation` against real VMs (ADR-0083 §D7, `brief.md` §105a, GH #42): the boot-epoch pass and
//! the steady-state sweep reclaim the cgroup scope, run directory, rootfs clone and clone-index link a
//! VM leaves behind, and never rewrite a terminal row. S-VM-21, 22, 23, 25 (both shapes), 28, 30, 81
//! and 84 (all three without-stop endings).
//!
//! # Owner path, stimulus, oracle
//!
//! Each test boots the production server inside a disposable `cgroup-default` guest (`GuestWorld`, the
//! real adapters and the real dataplane), submits a `[vm]` job through `PublicApi`, and ends or strands
//! the VM: `GuestWorld::kill` abandons the server while the VMM survives, `GuestWorld::reboot` starts
//! the replacement over the same data directory, and the steady-state tests strand artifacts on the
//! real filesystem. Oracle: the allocation rows the public API describes, and the guest's cgroupfs,
//! run directories, clone staging and clone index read back from disk. The allocation id is always
//! read from a row, never derived from the workload name.
//!
//! # Fixture construction: a scope removal that fails
//!
//! `VmDriver::stop`'s host-footprint teardown is best-effort, so a substrate failure there is absorbed
//! and `stop` still returns. To reproduce "cgroup scope removal is made to fail" deterministically, the
//! steady-state tests create a REAL, empty child cgroup directory inside the allocation's scope before
//! stopping it: cgroup v2 refuses `rmdir` on a parent while any child exists. The test removes the
//! blocker before the sweep, standing for "the transient condition has cleared". The scope-only
//! leftover is unreclaimable by design (`plan_reclamation` row 6), so the tests also recreate the
//! VM-exclusive run directory, clone and clone-index link, the shape of "artifacts that survived a crash
//! between teardown steps".
//!
//! # Tier and placement
//!
//! Tier 3, `nested-launch-rustc` guest. Example-only (Mandate 9). The guest is the isolation boundary,
//! so no cross-test serialisation is declared.

#![cfg(feature = "integration-tests")]
#![allow(clippy::missing_panics_doc, clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse, AllocStatusRowBody};
use overdrive_core::TransitionReason;
use overdrive_core::transition_reason::StoppedBy;
use overdrive_core::vm::config::{clone_index_dir, clone_staging_dir};
use overdrive_host::CloudHypervisorVmm;
use overdrive_system_conformance::guest_world::{
    AdapterAdjust, BootOptions, GuestWorld, VM_RUN_ROOT, WORKLOAD_SCOPES,
    assert_vm_survived_server_loss,
};
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{
    VmFixture, build_exit_code_binary, build_spin_binary, default_staging_root,
    stage_rootfs_with_extra_binary,
};
use overdrive_testing::vmm_process::{find_cloud_hypervisor_pid, process_alive};
use tempfile::TempDir;

/// A directory the artificial-strand tests hold a stranded clone FILE in; the reclamation sweep finds
/// it through the clone-index link the test records under the server's data directory.
const STRAND_STAGING: &str = "/run/overdrive/vm-rootfs-staging";

/// How long a guest takes to reach `Running`, boot included.
const RUNNING_WAIT: Duration = Duration::from_secs(90);

/// How long a stopped or exited workload takes to settle every row terminal.
const TERMINAL_WAIT: Duration = Duration::from_secs(60);

/// How long the steady-state sweep (every 30 s) takes to reclaim, with headroom for its own I/O.
const SWEEP_WAIT: Duration = Duration::from_secs(50);

/// How long a replacement allocation takes to appear after a reclaim.
const REPLACEMENT_WAIT: Duration = Duration::from_secs(120);

/// A guest rootfs with one extra binary staged, beside the shared fixture's kernel.
struct StagedGuest {
    fixture: VmFixture,
    /// Holds the staged rootfs; removed when the test ends.
    _dir: TempDir,
    rootfs: PathBuf,
}

/// Stage the long-lived `/sbin/spin` guest.
fn stage_spin(prefix: &str) -> StagedGuest {
    stage_guest(prefix, "spin", build_spin_binary)
}

/// Stage the `/sbin/exit0` guest, which exits 0 at once.
fn stage_exit0(prefix: &str) -> StagedGuest {
    stage_guest(prefix, "exit0", |dir| build_exit_code_binary(dir, 0))
}

fn stage_guest(
    prefix: &str,
    guest_name: &str,
    build: impl FnOnce(&Path) -> PathBuf,
) -> StagedGuest {
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("provision the shared VM fixture");
    let dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(&staging_root)
        .expect("tempdir on the reflink-capable staging root");
    let binary = build(dir.path());
    let rootfs = stage_rootfs_with_extra_binary(dir.path(), &fixture, &binary, guest_name);
    StagedGuest { fixture, _dir: dir, rootfs }
}

/// The allocation id of the workload's first row.
fn first_alloc_id(out: &AllocStatusResponse) -> String {
    out.rows.first().expect("one allocation row for the deployed workload").alloc_id.clone()
}

/// The row of `alloc_id` in `out`.
fn row_of<'a>(out: &'a AllocStatusResponse, alloc_id: &str) -> &'a AllocStatusRowBody {
    out.rows
        .iter()
        .find(|row| row.alloc_id == alloc_id)
        .unwrap_or_else(|| panic!("allocation {alloc_id} has a row; rows={:?}", out.rows))
}

/// Abandon the server while its VMM survives (`kill_for_test`); the gateway is disabled on this node.
async fn kill_server(world: &mut GuestWorld) {
    let residue = world.kill().await;
    assert!(
        residue.gateway.is_none(),
        "the gateway is disabled on this node, so the killed server reports no gateway stage: \
         {residue:?}",
    );
}

/// The host adapters of a world that, once `hidden` is set, find no `cloud-hypervisor` at all: the
/// node's VMM probe fails and it boots without a `Vm` driver, as a node that uninstalled it does.
fn hide_hypervisor_once_set(hidden: Arc<AtomicBool>) -> AdapterAdjust {
    Arc::new(move |mut adapters| {
        if hidden.load(Ordering::SeqCst) {
            adapters.vm.vmm = Arc::new(
                CloudHypervisorVmm::new()
                    .with_binary(PathBuf::from("/nonexistent/hypervisor/cloud-hypervisor")),
            );
        }
        adapters
    })
}

fn scope_path(alloc_id: &str) -> PathBuf {
    Path::new(WORKLOAD_SCOPES).join(format!("{alloc_id}.scope"))
}

fn run_dir_path(alloc_id: &str) -> PathBuf {
    Path::new(VM_RUN_ROOT).join(alloc_id)
}

fn clone_path(staging_dir: &Path, alloc_id: &str) -> PathBuf {
    staging_dir.join(format!(".overdrive-vm-rootfs-{alloc_id}.img"))
}

/// The clone-index symlink the reclamation sweep enumerates (ADR-0083 §§D3f-D3h):
/// `<index_dir>/.overdrive-vm-rootfs-<alloc>.img`, resolving to the clone wherever it lives.
fn clone_link_path(index_dir: &Path, alloc_id: &str) -> PathBuf {
    index_dir.join(format!(".overdrive-vm-rootfs-{alloc_id}.img"))
}

fn artifact_path_is_absent(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => panic!("failed to inspect cleanup artifact {}: {error}", path.display()),
    }
}

/// The reflink-capable directory a stranded clone file is held in.
fn node_staging_dir() -> PathBuf {
    let dir = PathBuf::from(STRAND_STAGING);
    std::fs::create_dir_all(&dir).expect("create the reflink-capable strand-clone directory");
    dir
}

/// Create a REAL, empty child cgroup inside `scope`, so the scope's own `rmdir` refuses with
/// `ENOTEMPTY` until it is removed.
fn add_cgroup_child_blocker(scope: &Path) -> PathBuf {
    let blocker = scope.join("blocker");
    std::fs::create_dir(&blocker).expect("mkdir a real child cgroup inside the scope");
    blocker
}

fn remove_cgroup_child_blocker(blocker: &Path) {
    std::fs::remove_dir(blocker)
        .expect("rmdir the child cgroup blocker (clearing the induced fault)");
}

/// Recreate the run directory (empty), the clone (an empty file) and the clone-index link pointing at
/// it: the VM-exclusive artifacts of a crash between teardown steps. `VmDriver::stop` already removed
/// them, and a scope-only leftover is unreclaimable by design.
fn restrand_vm_exclusive_artifacts(alloc_id: &str, staging_dir: &Path, index_dir: &Path) {
    std::fs::create_dir_all(run_dir_path(alloc_id)).expect("recreate the stranded run dir");
    let clone = clone_path(staging_dir, alloc_id);
    std::fs::write(&clone, b"stranded-clone-placeholder")
        .expect("recreate the stranded clone file");
    std::fs::create_dir_all(index_dir).expect("create the clone-index dir");
    let link = clone_link_path(index_dir, alloc_id);
    match std::fs::remove_file(&link) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("clear the clone-index link {}: {error}", link.display()),
    }
    std::os::unix::fs::symlink(&clone, &link).expect("record the stranded clone in the index");
}

/// Poll until the scope, run directory, clone and clone-index link are all absent: the steady-state
/// sweep's reclaim postcondition. The link goes last, so its absence proves the whole
/// target-then-link disposal ran.
async fn poll_until_reclaimed(
    alloc_id: &str,
    staging_dir: &Path,
    index_dir: &Path,
    max_wait: Duration,
) {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let scope_gone = artifact_path_is_absent(&scope_path(alloc_id));
        let run_dir_gone = artifact_path_is_absent(&run_dir_path(alloc_id));
        let clone_gone = artifact_path_is_absent(&clone_path(staging_dir, alloc_id));
        let link_gone = artifact_path_is_absent(&clone_link_path(index_dir, alloc_id));
        if scope_gone && run_dir_gone && clone_gone && link_gone {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "reclamation did not complete within {max_wait:?} for {alloc_id}: \
             scope_gone={scope_gone} run_dir_gone={run_dir_gone} clone_gone={clone_gone} \
             link_gone={link_gone}"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Poll until the per-allocation exit watcher has removed the clone and its index link. The watcher is
/// owned by the VM driver, so server shutdown is not a completion signal for them.
async fn poll_until_vm_artifacts_reclaimed(
    staging_dir: &Path,
    index_dir: &Path,
    alloc_id: &str,
    max_wait: Duration,
) {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let clone_gone = artifact_path_is_absent(&clone_path(staging_dir, alloc_id));
        let link_gone = artifact_path_is_absent(&clone_link_path(index_dir, alloc_id));
        if clone_gone && link_gone {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "VM clone/index cleanup did not complete within {max_wait:?} for {alloc_id}: \
             clone_gone={clone_gone} link_gone={link_gone}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// What a boot-epoch pass over a VM that survived its server must have removed.
fn assert_scope_and_run_dir_reclaimed_at_boot(alloc_id: &str) {
    assert!(!scope_path(alloc_id).exists(), "the surviving scope must be reclaimed at boot");
    assert!(!run_dir_path(alloc_id).exists(), "the surviving run dir must be reclaimed at boot");
}

/// What the three without-stop endings must each leave: no platform-staged clone, no clone-index link,
/// no scope and no run directory.
fn assert_without_stop_ending_left_nothing(alloc_id: &str, staging_dir: &Path, index_dir: &Path) {
    assert!(
        !clone_path(staging_dir, alloc_id).exists(),
        "the per-launch rootfs clone must be reclaimed from the platform staging directory"
    );
    assert!(
        !clone_link_path(index_dir, alloc_id).exists(),
        "the clone-index link must hold no entry for the reclaimed allocation"
    );
    assert!(!scope_path(alloc_id).exists(), "the cgroup scope must be reclaimed at boot");
    assert!(!run_dir_path(alloc_id).exists(), "the run dir must be reclaimed at boot");
}

// ---------------------------------------------------------------------
// S-VM-30 (folded) — a node with no `Vm` registry entry still reclaims
// its VM survivors via `Observed(∅)`.
// ---------------------------------------------------------------------

/// A node that "uninstalled cloud-hypervisor" (no `[vm]` driver composed) still reclaims surviving VM
/// artifacts at boot, because `VmHostState` composes unconditionally and `Observed(∅)` (no registry
/// entry) authorises reclamation rather than blocking it (brief.md §105a.3's composition table).
///
/// The second boot is composed over a `cloud-hypervisor` that is not there, so its VMM probe fails and
/// the node boots without a `Vm` driver. The clone is not asserted here: S-VM-84 owns the clone-leak
/// claim.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_survivor_with_no_vm_registry_entry_is_reclaimed_via_observed_empty() {
    let guest = stage_spin("vm-reclaim-s30-");
    let hidden = Arc::new(AtomicBool::new(false));
    let mut world = GuestWorld::boot_with(BootOptions {
        node_file: None,
        adapters: Some(hide_hypervisor_once_set(Arc::clone(&hidden))),
    })
    .await;

    // Boot #1, with the `[vm]` driver: deploy, then abandon the server; the VMM survives it.
    let api = world.public_api();
    let workload =
        api.deploy_vm_job("vm-s30", "/sbin/spin", &guest.fixture.kernel_path, &guest.rootfs).await;
    let running = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let alloc_id = first_alloc_id(&running);
    assert!(scope_path(&alloc_id).exists(), "sanity: the scope must exist while Running");
    kill_server(&mut world).await;
    assert_vm_survived_server_loss(&alloc_id);

    // Boot #2 over the same data directory, with no hypervisor on the node. The boot-epoch drive runs
    // inside `run_server`, so reclamation has finished when the boot returns.
    hidden.store(true, Ordering::SeqCst);
    world.reboot().await;
    assert_scope_and_run_dir_reclaimed_at_boot(&alloc_id);

    world.shutdown().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------
// S-VM-23 (folded) — a restart under the production composition reclaims a
// surviving VM before serving.
// ---------------------------------------------------------------------

/// A restart whose boot-epoch `VmReclamation` drive reclaims a surviving VM allocation's cgroup scope
/// and run dir, under the production composition (`[vm]` driver composed, real dataplane and SVID/CA
/// machinery), must complete the boot rather than refuse it. Reclamation has finished before the second
/// boot returns: the scope and run dir are gone. (S-VM-30 covers the same reclamation on a node with no
/// `[vm]` driver; S-VM-84 owns the clone.)
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_under_the_production_composition_reclaims_a_surviving_vm_before_serving() {
    let guest = stage_spin("vm-reclaim-s23-");
    let mut world = GuestWorld::boot().await;

    let api = world.public_api();
    let workload =
        api.deploy_vm_job("vm-s23", "/sbin/spin", &guest.fixture.kernel_path, &guest.rootfs).await;
    let running = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let alloc_id = first_alloc_id(&running);
    kill_server(&mut world).await;
    assert_vm_survived_server_loss(&alloc_id);

    // Boot #2 over the same data directory, composed as production is, over the tree boot #1 left.
    world.reboot().await;
    assert_scope_and_run_dir_reclaimed_at_boot(&alloc_id);

    world.shutdown().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------
// S-VM-21 -- mid-run drift repairs without a `serve` restart.
// ---------------------------------------------------------------------

/// THE AC that distinguishes Bar 2 from Bar 1 (brief §105a.10 AC1): a SINGLE server session (no restart
/// anywhere in this test) whose boot-epoch drive finds nothing (the workload does not exist yet at
/// boot), then strands a scope WHILE ALREADY RUNNING, and the periodic `VM_RECLAMATION_SWEEP_INTERVAL`
/// tick, with NO manual nudge, reclaims it. Proves the wake mechanism (§105a.8) fires.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steady_state_sweep_reclaims_a_stranded_scope_without_restarting_serve() {
    let guest = stage_spin("vm-reclaim-s21-");
    // This test strands artifacts artificially, so it holds the stranded clone where it points the
    // clone-index link. A clone from a real boot lands in `clone_staging_dir(<data_dir>)` instead;
    // S-VM-84 owns that.
    let staging_dir = node_staging_dir();
    // ONE boot for the whole test; no restart anywhere below.
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();
    let index_dir = clone_index_dir(world.data_dir());

    let workload =
        api.deploy_vm_job("vm-s21", "/sbin/spin", &guest.fixture.kernel_path, &guest.rootfs).await;
    let running = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let alloc_id = first_alloc_id(&running);

    // Induce "scope removal is made to fail" BEFORE stopping: `VmDriver::stop`'s own teardown hits it.
    let blocker = add_cgroup_child_blocker(&scope_path(&alloc_id));
    api.stop_workload(&workload).await;
    let stopped = api.poll_until_every_row_terminal(&workload, TERMINAL_WAIT).await;
    assert_eq!(
        row_of(&stopped, &alloc_id).state,
        AllocStateWire::Terminated,
        "the stop must still author a Terminated row despite the scope surviving"
    );
    assert!(
        scope_path(&alloc_id).exists(),
        "sanity: the scope must have SURVIVED the stop (the induced fault worked)"
    );

    // `stop`'s teardown already removed the run dir and clone; restrand them so the leftover is
    // VM-exclusive, not scope-only (unreclaimable by design).
    restrand_vm_exclusive_artifacts(&alloc_id, &staging_dir, &index_dir);
    // Clear the induced fault: "the transient condition has cleared".
    remove_cgroup_child_blocker(&blocker);

    // WITHOUT restarting the server: the natural periodic sweep reclaims, with no manual submission.
    poll_until_reclaimed(&alloc_id, &staging_dir, &index_dir, SWEEP_WAIT).await;

    world.shutdown().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------
// S-VM-22 -- a live VMM whose allocation row is already terminal is
// killed at a later tick.
// ---------------------------------------------------------------------

/// Same fixture shape as S-VM-21 (one boot, no restart, `stop` writes a Terminated row while the
/// induced cgroup fault survives it). The emphasis is the surviving PID: `VmDriver::stop`'s
/// `Vmm::terminate` is unconditional, so the real `cloud-hypervisor` IS killed by the same `stop` that
/// authors the terminal row; no production path leaves the VMM alive under a terminal row without a
/// fault seam on `Vmm::terminate` itself. This test therefore proves the postcondition the AC's Then
/// asserts, "the surviving VMM process, its cgroup scope, run directory and rootfs clone are all gone
/// after the sweep", by capturing the real PID BEFORE the stop (proving a real VMM existed) and
/// asserting it is gone AFTER the sweep, beside the scope, run dir and clone.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steady_state_sweep_kills_a_surviving_vmm_at_a_later_tick() {
    let guest = stage_spin("vm-reclaim-s22-");
    let staging_dir = node_staging_dir();
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();
    let index_dir = clone_index_dir(world.data_dir());

    let workload =
        api.deploy_vm_job("vm-s22", "/sbin/spin", &guest.fixture.kernel_path, &guest.rootfs).await;
    let running = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let alloc_id = first_alloc_id(&running);

    let vmm_pid = find_cloud_hypervisor_pid();
    assert!(process_alive(vmm_pid), "sanity: the real VMM process must be alive before stop");

    let blocker = add_cgroup_child_blocker(&scope_path(&alloc_id));
    api.stop_workload(&workload).await;
    api.poll_until_every_row_terminal(&workload, TERMINAL_WAIT).await;
    restrand_vm_exclusive_artifacts(&alloc_id, &staging_dir, &index_dir);
    remove_cgroup_child_blocker(&blocker);

    poll_until_reclaimed(&alloc_id, &staging_dir, &index_dir, SWEEP_WAIT).await;
    assert!(
        !process_alive(vmm_pid),
        "the real cloud-hypervisor process must be gone after the sweep"
    );

    world.shutdown().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------
// S-VM-25 shape (a) -- the restart orphan: a terminal row survives a
// restart, byte-unchanged after reclamation.
// ---------------------------------------------------------------------

/// A row that reached Terminated via a NATURAL exit (the real exit observer, not reclamation) survives a
/// server restart. The next boot's reclamation drive discards any stranded artifacts
/// (`DiscardStrandedArtifacts`: no row write, no evaluation, structurally per DD-5) and the row is
/// BYTE-UNCHANGED at every field the wire surface exposes. The clone is not asserted here: S-VM-84 owns
/// it.
/// CONTRACT_SHAPE: unbounded-preservation.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_orphan_terminal_row_is_byte_unchanged_after_reclamation() {
    let guest = stage_exit0("vm-reclaim-s25a-");
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();

    let workload = api
        .deploy_vm_job("vm-s25a", "/sbin/exit0", &guest.fixture.kernel_path, &guest.rootfs)
        .await;
    api.poll_until_every_row_terminal(&workload, TERMINAL_WAIT).await;
    // The exit observer's Terminated row carries no terminal claim; the reconciler's
    // `FinalizeFailed` write follows with one. Snapshot only the settled row, or the comparison
    // races that second write.
    let settled = api
        .poll_first_row(&workload, TERMINAL_WAIT, Duration::from_millis(500), |row| {
            row.state == AllocStateWire::Terminated && row.terminal.is_some()
        })
        .await;
    assert!(
        settled.reached,
        "the natural exit must settle with the reconciler's terminal claim; observed {:?}, last \
         rows {:?}",
        settled.observed, settled.last.rows
    );
    let out = settled.last;
    let alloc_id = first_alloc_id(&out);
    let seeded_row: AllocStatusRowBody = row_of(&out, &alloc_id).clone();
    assert_eq!(
        seeded_row.state,
        AllocStateWire::Terminated,
        "a clean guest exit reaches Terminated"
    );
    world.shutdown().await.expect("shutdown boot #1 (no further action against this row)");

    // Boot #2: if a natural exit's artifacts survived to disk, the reclamation drive discards them.
    world.reboot().await;
    assert!(!scope_path(&alloc_id).exists(), "the scope must be reclaimed at boot");
    assert!(!run_dir_path(&alloc_id).exists(), "the run dir must be reclaimed at boot");

    let after = world.public_api().describe_once(&workload).await;
    // `network_cleanup_pending` is a describe-time projection of the lease, not a stored field, and on
    // the real dataplane it can flip between the seed read and this one; compare the stored row with it
    // normalised out.
    let mut seeded_stored = seeded_row.clone();
    let mut after_stored = row_of(&after, &alloc_id).clone();
    seeded_stored.network_cleanup_pending = false;
    after_stored.network_cleanup_pending = false;
    assert_eq!(
        after_stored, seeded_stored,
        "DiscardStrandedArtifacts writes no row at all (DD-5, structural: the executor takes no \
         ObservationStore parameter) -- the row observed on every field this wire surface \
         exposes (state, reason, restart_count, last_terminated, started_at, error) must be \
         byte-identical to what the natural exit wrote"
    );

    world.shutdown().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------
// S-VM-25 shape (b) -- the failed-stop orphan: an operator stop
// authored the terminal row but the scope removal failed; byte-unchanged
// after reclamation.
// ---------------------------------------------------------------------

/// An operator `stop` authors the terminal row (state: Terminated, `reason: Stopped { by: Reconciler }`,
/// the shim's own `StopAllocation` arm disposition) while the scope removal genuinely fails (the induced
/// cgroup-child fault). The later sweep's `DiscardStrandedArtifacts` reclaims the artifacts and writes
/// NO row: the STORED row is byte-unchanged, same shape as shape (a). `network_cleanup_pending` is not
/// stored: describe projects it from the guest pool's lease, so it reads `true` while the stop's lease is
/// still Admitted and `false` once reclamation releases it. It is excluded from the stored-row
/// comparison.
/// CONTRACT_SHAPE: unbounded-preservation.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_stop_orphan_terminal_row_is_byte_unchanged_after_reclamation() {
    let guest = stage_spin("vm-reclaim-s25b-");
    let staging_dir = node_staging_dir();
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();
    let index_dir = clone_index_dir(world.data_dir());

    let workload =
        api.deploy_vm_job("vm-s25b", "/sbin/spin", &guest.fixture.kernel_path, &guest.rootfs).await;
    let running = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let alloc_id = first_alloc_id(&running);

    let blocker = add_cgroup_child_blocker(&scope_path(&alloc_id));
    api.stop_workload(&workload).await;
    api.poll_until_every_row_terminal(&workload, TERMINAL_WAIT).await;
    // The exit observer can write an intentional-stop Terminated row before the shim's own
    // `StopAllocation` row; snapshot only the shim's, which is the last write.
    let settled = api
        .poll_first_row(&workload, TERMINAL_WAIT, Duration::from_millis(500), |row| {
            row.state == AllocStateWire::Terminated
                && matches!(
                    row.reason,
                    Some(TransitionReason::Stopped { by: StoppedBy::Reconciler })
                )
        })
        .await;
    let stopped = settled.last;
    let seeded_row: AllocStatusRowBody = row_of(&stopped, &alloc_id).clone();
    assert!(
        settled.reached
            && matches!(
                seeded_row.reason,
                Some(TransitionReason::Stopped { by: StoppedBy::Reconciler })
            ),
        "the shim's StopAllocation arm authors Stopped {{ by: Reconciler }}, got {:?}",
        seeded_row.reason
    );
    assert!(scope_path(&alloc_id).exists(), "sanity: the scope survived the failed removal");

    restrand_vm_exclusive_artifacts(&alloc_id, &staging_dir, &index_dir);
    remove_cgroup_child_blocker(&blocker);
    poll_until_reclaimed(&alloc_id, &staging_dir, &index_dir, SWEEP_WAIT).await;

    let after = world.public_api().describe_once(&workload).await;
    // `network_cleanup_pending` is a describe-time projection of the lease, not a stored field;
    // compare the stored row with it normalised out.
    let mut seeded_stored = seeded_row.clone();
    let mut after_stored = row_of(&after, &alloc_id).clone();
    seeded_stored.network_cleanup_pending = false;
    after_stored.network_cleanup_pending = false;
    assert_eq!(
        after_stored, seeded_stored,
        "the stored row must be byte-unchanged on every stored field -- \
         DiscardStrandedArtifacts writes no row at all"
    );

    world.shutdown().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------
// S-VM-81 -- reclaiming an SVID-holding allocation via a GENUINE
// `Action::ReclaimAllocation` (not `stop`); the durable reclaim occurrence
// survives the restart the intent still standing mandates.
// ---------------------------------------------------------------------

/// Drives a GENUINE `Action::ReclaimAllocation` through the boot-epoch drive: a VM that survives the
/// abandoned server keeps a non-terminal row, then a second boot's brand-new `VmDriver` has supervised
/// nothing (`Observed(∅)`), so `plan_reclamation` row 1 reclaims it. The workload's intent is never
/// withdrawn, so per S-VM-26's guard the SAME live server's `WorkloadLifecycle` re-drives it under a
/// fresh allocation identity once the restart backoff elapses. That loop runs concurrently with
/// `run_server`'s own mTLS/SVID boot sequence, so no window guarantees the reclaim's terminal row is
/// still the current one; per ADR-0078 the test asserts only the DURABLE occurrence proof that survives
/// the replacement: the retained `PlatformReclaimed` predecessor, once the cycle has settled. The fresh
/// row has `restart_count == 0` and `last_terminated == None`; predecessor history is never copied into
/// the new physical attempt. That the `svid_lifecycle` evaluation is the fourth submitted is proven
/// executor-direct at Tier 1 in `action_shim::reclamation::tests`; no production surface exposes
/// `IdentityMgr` state to this test.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reclaiming_an_svid_holding_allocation_submits_the_fourth_evaluation() {
    let guest = stage_spin("vm-reclaim-s81-");
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();

    // Boot #1: deploy and confirm a REAL SVID is issued and held.
    let workload =
        api.deploy_vm_job("vm-s81", "/sbin/spin", &guest.fixture.kernel_path, &guest.rootfs).await;
    let out = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let alloc_id = first_alloc_id(&out);
    assert!(
        !out.issued_certificates.is_empty(),
        "a Running mTLS-composed VM allocation must hold a real issued SVID -- \
         reclaiming it is the precondition S-VM-81 depends on"
    );
    assert!(scope_path(&alloc_id).exists(), "sanity: the scope must exist while Running");

    // Abandon the server WITHOUT stopping the workload: the VMM survives and the row stays Running.
    // The intent is never withdrawn, which is what makes the restart, not a stay-terminal finish, the
    // correct next act.
    kill_server(&mut world).await;
    assert_vm_survived_server_loss(&alloc_id);

    // Boot #2: the boot-epoch reclaim runs synchronously inside `run_server`.
    world.reboot().await;

    // Durable occurrence proof: the exact PlatformReclaimed row is retained while a distinct
    // replacement becomes current, with no inherited retry or failure history.
    let api = world.public_api();
    let restarted =
        api.poll_until_fresh_vm_running_after_reclaim(&workload, &alloc_id, REPLACEMENT_WAIT).await;
    let predecessor_row = row_of(&restarted, &alloc_id);
    assert!(
        matches!(
            predecessor_row.reason,
            Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed })
        ),
        "the SVID-holding predecessor retains its PlatformReclaimed disposition; got {:?}",
        predecessor_row.reason
    );
    let fresh_row = restarted
        .rows
        .iter()
        .find(|row| row.alloc_id != alloc_id && row.state == AllocStateWire::Running)
        .expect("distinct fresh VM row");
    assert_eq!(fresh_row.restart_count, 0);
    assert!(fresh_row.last_terminated.is_none());
    assert!(!restarted.issued_certificates.is_empty(), "the replacement remains SVID-covered");

    // Reap the restarted, still-live spin VM through the production stop path before shutdown: nothing
    // else kills a still-Running VM merely because the server goes away.
    api.stop_workload(&workload).await;
    api.poll_until_every_row_terminal(&workload, TERMINAL_WAIT).await;

    world.shutdown().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------
// S-VM-28 corrective preservation -- PlatformReclaimed predecessor history
// and a fresh replacement row are both retained.
// ---------------------------------------------------------------------

/// SAME boot-epoch-reclaim fixture shape as S-VM-81 (an abandoned server leaves a real, surviving VMM
/// and a non-terminal row; a second boot reclaims it via a GENUINE `Action::ReclaimAllocation`, never
/// `stop`), but without the SVID precondition. The workload is NEVER stopped, so its intent still stands
/// (DD-1) and the SAME live server's `WorkloadLifecycle` re-drives it once the boot-epoch drive's
/// terminal write lands (the guards S-VM-26/27 exist for). One scenario asserts both the predecessor
/// occurrence and the new physical attempt's empty restart/failure history.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reclaim_then_fresh_start_retains_predecessor_and_resets_history() {
    let guest = stage_spin("vm-reclaim-s28-");
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();

    // Boot #1: deploy and confirm the pre-reclaim baseline: a first start has never restarted and has
    // nothing to report yet.
    let workload =
        api.deploy_vm_job("vm-s28", "/sbin/spin", &guest.fixture.kernel_path, &guest.rootfs).await;
    let baseline = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let baseline_row = baseline.rows.first().expect("one row for the running alloc");
    let predecessor_id = baseline_row.alloc_id.clone();
    assert_eq!(baseline_row.restart_count, 0, "sanity: a first start is not a restart");
    assert_eq!(baseline_row.last_terminated, None, "sanity: nothing survived yet");

    // Abandon the server; NEVER stop the workload. The intent still stands and the row stays Running.
    kill_server(&mut world).await;
    assert_vm_survived_server_loss(&predecessor_id);

    // Boot #2: the boot-epoch drive reclaims the still-non-terminal row, synchronously inside
    // `run_server`.
    world.reboot().await;
    let api = world.public_api();
    let reclaimed = api.describe_once(&workload).await;
    let reclaimed_row = row_of(&reclaimed, &predecessor_id);
    assert_eq!(
        reclaimed_row.state,
        AllocStateWire::Terminated,
        "the boot-epoch drive must reclaim the surviving non-terminal allocation, got {reclaimed_row:?}"
    );
    assert!(
        matches!(
            reclaimed_row.reason,
            Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed })
        ),
        "Stopped {{ by: PlatformReclaimed }} is the reclamation disposition S-VM-28's Given \
         requires; got {:?}",
        reclaimed_row.reason
    );

    // The workload was never stopped, so the same live WorkloadLifecycle owner starts a fresh physical
    // VM while preserving the predecessor row as history.
    let restarted = api
        .poll_until_fresh_vm_running_after_reclaim(&workload, &predecessor_id, REPLACEMENT_WAIT)
        .await;
    let predecessor_row = row_of(&restarted, &predecessor_id);
    assert!(
        matches!(
            predecessor_row.reason,
            Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed })
        ),
        "predecessor must retain PlatformReclaimed; got {:?}",
        predecessor_row.reason
    );
    let fresh_row = restarted
        .rows
        .iter()
        .find(|row| row.alloc_id != predecessor_id && row.state == AllocStateWire::Running)
        .expect("fresh Running VM row");
    assert_eq!(fresh_row.restart_count, 0);
    assert!(fresh_row.last_terminated.is_none());

    // Reap the fresh, still-live spin VM through the production stop path before shutdown.
    api.stop_workload(&workload).await;
    api.poll_until_every_row_terminal(&workload, TERMINAL_WAIT).await;

    world.shutdown().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------
// S-VM-84 (DWD-26 / ADR-0083 §§D3f-D3h) — a VM that ends WITHOUT
// `VmDriver::stop` leaves no rootfs clone behind on all three without-stop
// endings. The exit observer performs the immediate cleanup; the boot-epoch
// `VmReclamation` pass is an idempotent recovery check for the same durable
// surfaces after a restart.
//
// `@contract-shape:bounded-change` on all three endings.
//
// ```gherkin
// Given a [job] + [vm] spec whose rootfs master sits in an
//   operator-chosen directory that is NOT any platform-owned directory
// And the VM has reached Running under a real server
// When the allocation ends WITHOUT VmDriver::stop being called
// Then the VmReclamation pass reclaims the per-launch rootfs clone
// And no .overdrive-vm-rootfs-<alloc>.img file remains in the platform
//   clone-staging directory
// And the clone index holds no entry for that allocation
// And the cgroup scope and run directory are reclaimed as they already were
// ```
//
// The rootfs master sits in a per-test OPERATOR-chosen directory, never a platform directory. A real
// boot FICLONEs the clone into the PLATFORM-owned `clone_staging_dir(<data_dir>)` (ADR-0082 2026-08-18
// fourth amendment (B1 fix)), records its location in the durable clone-index link, and the sweep reads
// the index to find it. `stop` must NOT stand in for any of the three: it holds the allocation's own
// in-memory plan and removes the exact clone it minted, so a fixture that calls it passes today and
// proves nothing.
// ---------------------------------------------------------------------

/// S-VM-84 ending (1) — the guest exits on its own. The guest execs and exits 0, and the exit watcher
/// emits an `ExitEvent` after reclaiming the per-launch clone and index entry. The boot-epoch pass then
/// runs again and must find nothing left. MUST NOT call `stop`.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guest_self_exit_without_stop_leaves_no_rootfs_clone_in_operator_dir() {
    let guest = stage_exit0("vm-reclaim-s84a-");
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();
    let index_dir = clone_index_dir(world.data_dir());
    let staging_dir = clone_staging_dir(world.data_dir());

    // Boot #1: an exit-0 guest reaches Terminated by the natural-exit path.
    let workload = api
        .deploy_vm_job("vm-s84a", "/sbin/exit0", &guest.fixture.kernel_path, &guest.rootfs)
        .await;
    let terminal = api.poll_until_every_row_terminal(&workload, TERMINAL_WAIT).await;
    let alloc_id = first_alloc_id(&terminal);
    // The exit observer owns the natural-exit cleanup, so the clone and its index link are already
    // gone though no `stop` ran.
    assert!(
        !clone_path(&staging_dir, &alloc_id).exists(),
        "a natural guest exit must not leave the platform-staged clone behind"
    );
    assert!(
        !clone_link_path(&index_dir, &alloc_id).exists(),
        "a natural guest exit must not leave a durable clone-index link behind"
    );
    world.shutdown().await.expect("shutdown boot #1 without stopping the workload");

    // Boot #2: the boot-epoch drive stays idempotent when the watcher already reclaimed.
    world.reboot().await;
    assert_without_stop_ending_left_nothing(&alloc_id, &staging_dir, &index_dir);

    world.shutdown().await.expect("clean shutdown");
}

/// S-VM-84 ending (2) — the hypervisor dies. A long-lived guest reaches Running, then the real
/// `cloud-hypervisor` is killed with `SIGKILL` so the allocation ends via a dead VMM rather than `stop`. The exit
/// observer reclaims the clone and index entry while preserving the terminal observation; the
/// boot-epoch pass then stays idempotent. MUST NOT call `stop`.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hypervisor_death_without_stop_leaves_no_rootfs_clone_in_operator_dir() {
    let guest = stage_spin("vm-reclaim-s84b-");
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();
    let index_dir = clone_index_dir(world.data_dir());
    let staging_dir = clone_staging_dir(world.data_dir());

    let workload =
        api.deploy_vm_job("vm-s84b", "/sbin/spin", &guest.fixture.kernel_path, &guest.rootfs).await;
    let running = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let alloc_id = first_alloc_id(&running);
    assert!(
        clone_path(&staging_dir, &alloc_id).exists()
            && clone_link_path(&index_dir, &alloc_id).exists(),
        "sanity: both the platform-staged clone and its durable index link exist while Running"
    );

    // The hypervisor dies out from under the platform.
    let vmm_pid = find_cloud_hypervisor_pid();
    let kill_status = Command::new("kill")
        .arg("-KILL")
        .arg(vmm_pid.to_string())
        .status()
        .expect("spawn kill -KILL against the allocation's hypervisor");
    assert!(kill_status.success(), "kill -KILL {vmm_pid} must succeed");
    // The per-allocation exit watcher owns VMM-death cleanup. Wait for its clone/index condition while
    // the server is alive: shutting the server down only joins the observer consumer, not this watcher.
    poll_until_vm_artifacts_reclaimed(&staging_dir, &index_dir, &alloc_id, Duration::from_secs(30))
        .await;
    world.shutdown().await.expect("shutdown boot #1 after the hypervisor died");
    assert!(!process_alive(vmm_pid), "the hypervisor process is genuinely gone");
    assert!(
        artifact_path_is_absent(&clone_path(&staging_dir, &alloc_id)),
        "a hypervisor death must not leave the platform-staged clone behind"
    );
    assert!(
        artifact_path_is_absent(&clone_link_path(&index_dir, &alloc_id)),
        "a hypervisor death must not leave a durable clone-index link behind"
    );

    // Boot #2: the boot-epoch drive stays idempotent after the death observer already reclaimed.
    world.reboot().await;
    assert_without_stop_ending_left_nothing(&alloc_id, &staging_dir, &index_dir);

    world.shutdown().await.expect("clean shutdown");
}

/// S-VM-84 ending (3) — the server restarts and loses the in-memory rootfs plan. The sharpest arm: the
/// only one that also proves the index survives the process. A long-lived guest reaches Running, the
/// server is abandoned (the VMM survives and the in-memory plan is dropped), and the second boot's
/// boot-epoch drive reclaims the clone SOLELY by reading the DURABLE clone index under
/// `<data_dir>/vm/clone-index/` (§D3g: `data_dir`, not `/run`; the index must survive the process).
/// MUST NOT call `stop`.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn serve_restart_losing_in_memory_rootfs_plan_leaves_no_rootfs_clone() {
    let guest = stage_spin("vm-reclaim-s84c-");
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();
    let index_dir = clone_index_dir(world.data_dir());
    let staging_dir = clone_staging_dir(world.data_dir());

    // Boot #1: a long-lived guest reaches Running; the only surviving record of the clone's location
    // after the abandon is the durable index link.
    let workload =
        api.deploy_vm_job("vm-s84c", "/sbin/spin", &guest.fixture.kernel_path, &guest.rootfs).await;
    let running = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let alloc_id = first_alloc_id(&running);
    assert!(
        clone_path(&staging_dir, &alloc_id).exists()
            && clone_link_path(&index_dir, &alloc_id).exists(),
        "sanity: both the platform-staged clone and its durable index link exist while Running"
    );
    kill_server(&mut world).await;
    assert_vm_survived_server_loss(&alloc_id);
    assert!(
        clone_path(&staging_dir, &alloc_id).exists()
            && clone_link_path(&index_dir, &alloc_id).exists(),
        "the clone and its index link must survive the loss of the server"
    );

    // Boot #2: the brand-new driver has no in-memory plan for this allocation.
    world.reboot().await;
    assert_without_stop_ending_left_nothing(&alloc_id, &staging_dir, &index_dir);

    world.shutdown().await.expect("clean shutdown");
}
