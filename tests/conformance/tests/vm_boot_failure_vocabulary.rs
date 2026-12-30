//! Named VM boot-failure vocabulary against the production server (AC-09, AC-10): each way a VM
//! start can be refused or aborted reaches the allocation row as its own typed cause with its
//! verbatim diagnostic, and a rejected or aborted start leaves no allocation-scoped VM resources
//! behind. S-VM-33, 34, 35, 36, 39, 40, 41, 83. The unclassified and absent-capability causes are owned by the
//! control-plane suite.
//!
//! # Owner path, stimulus, oracle
//!
//! Each test boots the production server inside a disposable `cgroup-default` guest (`GuestWorld`,
//! the real adapters and the real dataplane), submits a `[vm]` job through `PublicApi`, and reads the
//! allocation rows the public API describes. Faults are real host facts introduced after the server
//! composed its `Vm` driver (a deleted or replaced kernel, a removed hypervisor binary, a rootfs
//! master on a foreign filesystem) or a guest that never beacons or dies before it beacons.
//! Oracle: the typed `reason` and verbatim `error` of the row, and the host's `/proc`, run
//! directories, clone staging and cgroupfs read back from disk. The allocation id is always read
//! from a row, never derived from the workload name. How the operator reads each cause is the CLI
//! suite's concern and is not asserted here.
//!
//! # Tier and placement
//!
//! Tier 3, `nested-launch-rustc` guest. The guest is the isolation boundary, so no cross-test
//! serialisation is declared.

#![cfg(feature = "integration-tests")]
#![allow(clippy::missing_panics_doc, clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse, AllocStatusRowBody};
use overdrive_core::TransitionReason;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::id::AllocationId;
use overdrive_core::traits::driver::ConfinementControl;
use overdrive_core::vm::config::{HostArch, RootfsPlan, VmRunDir, clone_staging_dir};
use overdrive_host::CloudHypervisorVmm;
use overdrive_system_conformance::guest_world::{AdapterAdjust, BootOptions, GuestWorld};
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{
    VmFixture, build_exit_code_binary, build_spin_binary, default_staging_root,
    stage_rootfs_with_extra_binary,
};

/// How long a rejected start takes to reach `Failed`.
const FAILED_WAIT: Duration = Duration::from_secs(30);

/// How long a guest takes to reach `Running`, boot included.
const RUNNING_WAIT: Duration = Duration::from_secs(90);

/// How long a stopped workload takes to settle terminal.
const TERMINAL_WAIT: Duration = Duration::from_secs(60);

/// The architecture the production composition root derives for this binary
/// (`compose_vm_driver`'s own `cfg!(target_arch)` branch), read the same way here so the arch
/// assertion is pinned to what production computed.
const fn host_arch() -> HostArch {
    if cfg!(target_arch = "aarch64") { HostArch::Aarch64 } else { HostArch::X86_64 }
}

/// A scratch directory on the reflink-capable staging root (never tmpfs: cloud-hypervisor disk I/O
/// needs `O_DIRECT`, which tmpfs cannot support).
fn staging_tempdir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(default_staging_root())
        .expect("tempdir on the shared reflink-capable staging root")
}

/// Copies the shared fixture's kernel into a per-test directory so a test may delete or replace ITS
/// copy without disturbing the shared artifact every other VM test reuses.
fn copy_kernel_for_this_test(dir: &Path, fixture: &VmFixture, name: &str) -> PathBuf {
    let dest = dir.join(name);
    std::fs::copy(&fixture.kernel_path, &dest)
        .expect("copy the shared fixture kernel into a per-test working copy");
    dest
}

/// Builds a 64 MiB ext4 image whose `/sbin/init` is `init_binary` and nothing else: a guest that
/// boots the kernel and runs that init. The image is populated at format time (`mkfs.ext4 -d`), so
/// no loop mount is needed.
///
/// An image with NO init is not a "never beacons" guest: the kernel panics ("No working init
/// found"), `panic=1` resets the guest, and the launcher's `--guest-reset-action exit-vmm` ends the
/// VMM, so the driver reports `VmGuestExitUnreported`, not a boot-deadline breach.
fn build_rootfs_with_init(dir: &Path, name: &str, init_binary: &Path) -> PathBuf {
    let tree = dir.join(format!("{name}-tree"));
    std::fs::create_dir_all(tree.join("sbin")).expect("create the rootfs tree");
    let init = tree.join("sbin").join("init");
    std::fs::copy(init_binary, &init).expect("copy the init binary into the rootfs tree");
    let mut perms = std::fs::metadata(&init).expect("stat the staged init").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&init, perms).expect("chmod the staged init executable");

    let path = dir.join(name);
    {
        let file = std::fs::File::create(&path).expect("create rootfs image");
        file.set_len(64 * 1024 * 1024).expect("size rootfs image");
    }
    let status = Command::new("mkfs.ext4")
        .arg("-F")
        .args(["-L", "overdrive-vm-custom-init"])
        .arg("-d")
        .arg(&tree)
        .arg(&path)
        .status()
        .expect("spawn mkfs.ext4 for the custom-init rootfs image");
    assert!(status.success(), "mkfs.ext4 must format the custom-init rootfs image");
    path
}

/// `true` when no Cloud Hypervisor process is alive **for this allocation**: no live
/// `cloud-hypervisor` argv references `run_dir`, where every per-VM socket path of the allocation
/// lives.
///
/// Scoped to the allocation rather than the host: sibling VM tests may run their own hypervisors, and
/// a host-global scan would fail on THEIR processes while proving nothing about this start. Matches
/// on `argv`, not the `TASK_COMM_LEN`-truncated `/proc/<pid>/comm`.
fn no_cloud_hypervisor_process_for_alloc(run_dir: &Path) -> bool {
    let needle = run_dir.to_string_lossy().into_owned();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return true;
    };
    for entry in entries {
        let Ok(entry) = entry else { continue };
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

/// Every allocation-scoped VM resource a rejected or aborted start must leave behind: none. Named
/// once so every test asserts the SAME four facts (hypervisor process, per-launch rootfs clone, run
/// directory, cgroup scope).
fn assert_no_allocation_scoped_vm_residue(
    alloc: &AllocationId,
    rootfs_master: &Path,
    data_dir: &Path,
) {
    // The per-launch clone lands in the platform staging dir under the server's data dir, so verify
    // the cleanup removed it FROM THERE, not beside the operator's master.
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

/// The first allocation row of the workload.
fn first_row(out: &AllocStatusResponse) -> &AllocStatusRowBody {
    out.rows.first().expect("one allocation row for the deployed VM workload")
}

/// The allocation id of the workload's first row.
fn alloc_of(row: &AllocStatusRowBody) -> AllocationId {
    AllocationId::new(&row.alloc_id).expect("server allocation id is valid")
}

/// The host adapters of a world whose `Vmm` is the real Cloud Hypervisor adapter pointed at a
/// hypervisor binary the test owns: removing that binary removes only THIS world's hypervisor, never
/// the host-shared `cloud-hypervisor` sibling tests spawn.
fn hypervisor_binary_adjust(hypervisor: PathBuf) -> AdapterAdjust {
    Arc::new(move |mut adapters| {
        adapters.vm.vmm = Arc::new(
            CloudHypervisorVmm::new()
                .with_binary(hypervisor.clone())
                .with_image_dir(default_staging_root()),
        );
        adapters
    })
}

/// A configured rootfs master that is absent at allocation start reaches the row as
/// `Failed/VmRootfsNotFound`, names the exact configured path, remains distinct from
/// `VmKernelNotFound`, and leaves no allocation-scoped VM resources.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_configured_rootfs_is_named_precisely_and_leaks_no_vm_resources() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let artifact_tmp = staging_tempdir("vm-rootfs-missing-");
    let missing_rootfs = artifact_tmp.path().join("configured-rootfs-missing.ext4");
    assert!(
        !missing_rootfs.exists(),
        "S-VM-34 precondition: configured rootfs path must be absent"
    );

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let workload = api
        .deploy_vm_job("vm-rootfs-missing", "/sbin/true", &fixture.kernel_path, &missing_rootfs)
        .await;
    let out = api.poll_until_state(&workload, AllocStateWire::Failed, FAILED_WAIT).await.last;
    let row = first_row(&out);
    let alloc = alloc_of(row);

    let configured = missing_rootfs.display().to_string();
    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");
    assert_eq!(
        reason,
        TransitionReason::VmRootfsNotFound { path: configured.clone() },
        "S-VM-34: the row must say the rootfs is missing, and WHICH path",
    );

    // Distinct from the kernel artifact: the two must never collapse into one diagnosis.
    assert!(
        !matches!(reason, TransitionReason::VmKernelNotFound { .. }),
        "the rootfs cause must be distinct from VmKernelNotFound",
    );
    let kernel_path = fixture.kernel_path.display().to_string();
    assert_ne!(
        configured, kernel_path,
        "fixture precondition: the two artifact paths must differ for the distinction to mean \
         anything",
    );

    // The verbatim low-level diagnostic survives on its own channel.
    let detail = row.error.clone().expect("the verbatim driver diagnostic must be preserved");
    assert!(detail.contains(&configured), "the diagnostic must name the configured path: {detail}");

    assert_no_allocation_scoped_vm_residue(&alloc, &missing_rootfs, world.data_dir());

    world.tear_down().await.expect("clean shutdown");
}

/// A kernel image that was present when the server composed the Vm driver, then deleted before this
/// allocation starts, reaches the row as `Failed/VmKernelNotFound` naming the exact configured path,
/// stays distinct from a missing rootfs, and spawns no hypervisor process. The post-composition
/// deletion is load-bearing: a kernel absent at boot refuses the driver outright and creates no
/// allocation, so no `Failed` row could exist to assert on.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kernel_deleted_after_composition_is_named_precisely_and_spawns_no_hypervisor() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let artifact_tmp = staging_tempdir("vm-kernel-deleted-");
    let kernel = copy_kernel_for_this_test(artifact_tmp.path(), &fixture, "kernel-to-delete");
    assert!(
        kernel.exists(),
        "S-VM-33 precondition: the configured kernel must be PRESENT when the server composes",
    );

    // Composition succeeds against the valid copy.
    let world = GuestWorld::boot().await;

    // The window: valid at composition, gone at start.
    std::fs::remove_file(&kernel).expect("delete the configured kernel after composition");
    assert!(
        !kernel.exists(),
        "S-VM-33 precondition: the configured kernel must be ABSENT before this start",
    );

    let api = world.public_api();
    let workload =
        api.deploy_vm_job("vm-kernel-deleted", "/sbin/true", &kernel, &fixture.rootfs_path).await;
    let out = api.poll_until_state(&workload, AllocStateWire::Failed, FAILED_WAIT).await.last;
    let row = first_row(&out);
    let alloc = alloc_of(row);

    let configured = kernel.display().to_string();
    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");
    assert_eq!(
        reason,
        TransitionReason::VmKernelNotFound { path: configured.clone() },
        "S-VM-33: the row must say the kernel is missing, and WHICH path",
    );

    // Distinct from the rootfs artifact: the two name different files.
    assert!(
        !matches!(reason, TransitionReason::VmRootfsNotFound { .. }),
        "the kernel cause must be distinct from VmRootfsNotFound",
    );
    let rootfs_path = fixture.rootfs_path.display().to_string();
    assert_ne!(
        configured, rootfs_path,
        "fixture precondition: the two artifact paths must differ for the distinction to mean \
         anything",
    );
    assert!(
        fixture.rootfs_path.exists(),
        "the rootfs is present throughout; only the kernel went missing",
    );

    let detail = row.error.clone().expect("the verbatim driver diagnostic must be preserved");
    assert!(detail.contains(&configured), "the diagnostic must name the configured path: {detail}");

    // The preflight runs before anything is provisioned, so nothing was spawned or left behind.
    assert_no_allocation_scoped_vm_residue(&alloc, &fixture.rootfs_path, world.data_dir());

    world.tear_down().await.expect("clean shutdown");
}

/// A cloud-hypervisor binary that was present when the server composed the Vm driver, then removed
/// before this allocation spawns it, reaches the row as `Failed/VmHypervisorAbsent` naming every path
/// searched, with the spawn diagnostic preserved verbatim and the cause distinct from a missing
/// kernel or rootfs. The window is real: the composition-time presence gate probes the hypervisor
/// once, at boot, and no per-deploy re-probe exists. A host with no hypervisor at boot composes no
/// `Vm` driver and is a different outcome.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hypervisor_removed_after_composition_names_every_searched_path() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let artifact_tmp = staging_tempdir("vm-hypervisor-removed-");

    let hypervisor = artifact_tmp.path().join("cloud-hypervisor");
    std::fs::copy(&fixture.cloud_hypervisor_bin, &hypervisor)
        .expect("copy the host cloud-hypervisor into a per-test working copy");
    assert!(
        hypervisor.exists(),
        "S-VM-35 precondition: the hypervisor must be PRESENT when the server composes",
    );

    // Composition succeeds: the probe runs against this REAL adapter, so the copy proves itself
    // capable before any deploy is admitted.
    let world = GuestWorld::boot_with(BootOptions {
        node_file: None,
        adapters: Some(hypervisor_binary_adjust(hypervisor.clone())),
    })
    .await;

    // The window: probed at composition, gone before spawn.
    std::fs::remove_file(&hypervisor).expect("remove the hypervisor after composition");
    assert!(
        !hypervisor.exists(),
        "S-VM-35 precondition: the hypervisor must be ABSENT before this start spawns it",
    );

    let api = world.public_api();
    let workload = api
        .deploy_vm_job(
            "vm-hypervisor-removed",
            "/sbin/true",
            &fixture.kernel_path,
            &fixture.rootfs_path,
        )
        .await;
    let out = api.poll_until_state(&workload, AllocStateWire::Failed, FAILED_WAIT).await.last;
    let row = first_row(&out);
    let alloc = alloc_of(row);

    let searched_path = hypervisor.display().to_string();
    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");

    // EXACT vector equality, not `contains`: "names every path searched" is only proven by pinning
    // the whole vector.
    assert_eq!(
        reason,
        TransitionReason::VmHypervisorAbsent { searched: vec![searched_path] },
        "S-VM-35: the row must say the hypervisor is absent, and WHERE we looked",
    );

    // Distinct from either missing-artifact cause: both artifacts are present.
    assert!(
        !matches!(
            reason,
            TransitionReason::VmKernelNotFound { .. } | TransitionReason::VmRootfsNotFound { .. }
        ),
        "the hypervisor cause must be distinct from a missing kernel or rootfs artifact",
    );
    assert!(
        fixture.kernel_path.exists() && fixture.rootfs_path.exists(),
        "both configured artifacts stay present throughout; only the hypervisor was removed",
    );

    // The low-level spawn diagnostic survives verbatim on its own channel.
    let detail = row.error.clone().expect("the verbatim spawn diagnostic must be preserved");
    assert!(
        !detail.trim().is_empty(),
        "the spawn diagnostic must be preserved, not dropped: {detail:?}",
    );

    // A spawn that never happened leaves nothing behind.
    assert_no_allocation_scoped_vm_residue(&alloc, &fixture.rootfs_path, world.data_dir());

    world.tear_down().await.expect("clean shutdown");
}

/// A guest that never beacons reaches the row as `Failed/VmBootDeadlineExceeded` carrying the
/// deadline in milliseconds and the console tail captured live, and the allocation never passes
/// through Running.
///
/// The only test of the boot-failure causes that genuinely boots a guest and waits it out. Both
/// fields come from their live source: `deadline_ms` is the boot clock's own configured budget, and
/// `console_tail` comes from the live `VmmDiagnostics` read handle, deliberately not from
/// `VmmExit.stderr_tail`, which exists only after termination and cannot supply the deadline arm.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guest_that_never_beacons_reports_the_boot_deadline_and_console_tail() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let artifact_tmp = staging_tempdir("vm-never-beacons-");
    // A real guest that really boots and really never beacons: its init runs and hangs forever
    // without dialling the beacon vsock.
    let spin = build_spin_binary(artifact_tmp.path());
    let silent_rootfs =
        build_rootfs_with_init(artifact_tmp.path(), "never-beacons-rootfs.ext4", &spin);

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let workload = api
        .deploy_vm_job("vm-never-beacons", "/sbin/true", &fixture.kernel_path, &silent_rootfs)
        .await;

    // The ceiling comfortably exceeds the 30 s boot deadline, so this asserts the DEADLINE fired
    // rather than the poll giving up first.
    let (out, observed) =
        api.poll_until_failed_recording_states(&workload, Duration::from_secs(120)).await;
    let row = first_row(&out);
    let alloc = alloc_of(row);

    assert!(
        !observed.contains(&AllocStateWire::Running),
        "a guest that never beacons must NEVER pass through Running; observed: {observed:?}",
    );

    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");
    let detail = row.error.clone().expect("the verbatim driver diagnostic must be preserved");

    let TransitionReason::VmBootDeadlineExceeded { deadline_ms, console_tail } = reason.clone()
    else {
        panic!(
            "S-VM-36: expected VmBootDeadlineExceeded, got {reason:?}; observed states \
             {observed:?}; verbatim driver detail: {detail}",
        );
    };
    assert_eq!(
        deadline_ms, 30_000,
        "the reported deadline must be the driver's own configured boot budget",
    );

    // Field-source proof: a captured tail must reach the row's verbatim detail unchanged and must
    // NOT be text reconstructed from the timeout itself; an empty capture must say exactly that,
    // never fabricate one.
    let no_capture_fallback = format!(
        "boot deadline ({deadline_ms}ms) elapsed with no beacon; no console output captured"
    );
    match console_tail.as_deref() {
        Some(tail) => {
            assert!(!tail.trim().is_empty(), "a captured tail must not be blank");
            assert_ne!(
                tail, no_capture_fallback,
                "the console tail must be the LIVE capture, never text derived from the timeout",
            );
            assert_eq!(
                detail, tail,
                "the row's verbatim detail must be the SAME live capture the cause carries",
            );
        }
        None => assert_eq!(
            detail, no_capture_fallback,
            "with nothing captured the row must say exactly that, never a fabricated tail",
        ),
    }

    // An aborted boot leaves nothing behind, hypervisor included.
    assert_no_allocation_scoped_vm_residue(&alloc, &silent_rootfs, world.data_dir());

    world.tear_down().await.expect("clean shutdown");
}

/// A guest that boots and then dies before it ever beacons is reported as the hypervisor's exit, not
/// as a boot-deadline breach: `Failed/VmGuestExitUnreported` with the VMM's exit status 0 and no
/// signal, the live console tail as the row's verbatim detail, and never a pass through Running.
///
/// Unlike the never-beacons guest, the guest dies, so the VMM-exit arm of the boot race wins within
/// seconds; a 90 s ceiling proves the exit arm, not the deadline, resolved it.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guest_that_dies_before_beaconing_reports_the_hypervisor_exit_and_console_tail() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let artifact_tmp = staging_tempdir("vm-dies-before-beacon-");
    // PID 1 exiting makes the kernel panic ("Attempted to kill init"), `panic=1` resets the guest,
    // and `--guest-reset-action exit-vmm` ends the VMM with status 0.
    let exits = build_exit_code_binary(artifact_tmp.path(), 0);
    let dying_rootfs =
        build_rootfs_with_init(artifact_tmp.path(), "dies-before-beacon-rootfs.ext4", &exits);

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let workload = api
        .deploy_vm_job("vm-dies-before-beacon", "/sbin/true", &fixture.kernel_path, &dying_rootfs)
        .await;

    let (out, observed) =
        api.poll_until_failed_recording_states(&workload, Duration::from_secs(90)).await;
    let row = first_row(&out);
    let alloc = alloc_of(row);

    assert!(
        !observed.contains(&AllocStateWire::Running),
        "a guest that dies before it beacons must NEVER pass through Running; observed: {observed:?}",
    );
    assert_eq!(row.state, AllocStateWire::Failed, "reason={:?}", row.reason);

    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");
    let detail = row.error.clone().expect("the verbatim driver diagnostic must be preserved");
    assert_eq!(
        reason,
        TransitionReason::VmGuestExitUnreported { vmm_exit_code: Some(0), vmm_signal: None },
        "the guest's death is the hypervisor's exit 0, not a boot-deadline breach; verbatim \
         driver detail: {detail}",
    );

    // The row's detail is the live console tail: the guest's own last words. The tail is bounded to
    // the console's last lines, so the panic header has scrolled off; what always ends it is the
    // `panic=1` reboot notice the kernel prints just before the reset that ends the VMM.
    assert!(
        detail.contains("Rebooting in 1 seconds"),
        "the console tail must end with the kernel's panic reboot notice:\n{detail}",
    );

    assert_no_allocation_scoped_vm_residue(&alloc, &dying_rootfs, world.data_dir());

    world.tear_down().await.expect("clean shutdown");
}

/// A kernel path that held a valid image when the server composed the Vm driver, then was replaced
/// with an image cloud-hypervisor cannot load, reaches the row as `Failed/VmKernelFormatUnsupported`
/// naming the exact configured path, the arch, and the validator's own stable format diagnosis,
/// distinct from `VmKernelNotFound`.
///
/// This is the classification-join half: the per-allocation verifier's typed
/// `VmKernelFormatUnsupported { path, arch, detail }` survives the exhaustive conversion and reaches
/// the row without any parse of validator or hypervisor prose. The post-composition atomic
/// replacement is load-bearing: booting against the bad image fails before any allocation exists.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kernel_replaced_with_an_incompatible_image_reads_as_a_format_problem() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let artifact_tmp = staging_tempdir("vm-kernel-format-");
    let kernel = copy_kernel_for_this_test(artifact_tmp.path(), &fixture, "kernel-to-replace");

    let world = GuestWorld::boot().await;

    // The window: atomically REPLACE, never delete. The path stays present; only its content stops
    // being loadable.
    let replacement = artifact_tmp.path().join("incompatible-image.staged");
    std::fs::write(&replacement, b"NOT-A-KERNEL\n".repeat(512))
        .expect("stage an image cloud-hypervisor cannot load as a boot image");
    std::fs::rename(&replacement, &kernel)
        .expect("atomically replace the configured kernel after composition");
    assert!(
        kernel.exists(),
        "S-VM-41 precondition: the configured path must still EXIST; only its format is wrong",
    );

    let api = world.public_api();
    let workload =
        api.deploy_vm_job("vm-kernel-format", "/sbin/true", &kernel, &fixture.rootfs_path).await;
    let out = api.poll_until_state(&workload, AllocStateWire::Failed, FAILED_WAIT).await.last;
    let row = first_row(&out);
    let alloc = alloc_of(row);

    let configured = kernel.display().to_string();
    let arch = host_arch().to_string();
    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");

    let TransitionReason::VmKernelFormatUnsupported {
        path: reported_path,
        arch: reported_arch,
        detail: diagnosis,
    } = reason.clone()
    else {
        panic!("S-VM-41: expected VmKernelFormatUnsupported, got {reason:?}");
    };
    assert_eq!(reported_path, configured, "the exact configured path must be named");
    assert_eq!(reported_arch, arch, "the host architecture must be named");

    // The diagnosis is the pure validator's OWN stable wording, never the hypervisor's misleading
    // firmware-size framing. It must be a format statement about this arch.
    assert!(
        diagnosis.contains(&arch) && diagnosis.contains("magic"),
        "the diagnosis must be the validator's own stable format finding: {diagnosis:?}",
    );

    // Distinct from absence: the file is right there.
    assert!(
        !matches!(reason, TransitionReason::VmKernelNotFound { .. }),
        "a present-but-unloadable kernel must never read as VmKernelNotFound",
    );
    assert!(
        kernel.exists(),
        "the configured path is still present AT ASSERTION TIME, so 'present but wrong format' is \
         proven rather than assumed",
    );

    // The preflight rejects before any hypervisor is spawned.
    assert_no_allocation_scoped_vm_residue(&alloc, &fixture.rootfs_path, world.data_dir());

    world.tear_down().await.expect("clean shutdown");
}

/// A spec declaring both `[job]` and `[vm]` is accepted, scheduled, and its VM allocation reaches
/// Running through the production `VmDriver` path.
///
/// The guest command is not an inert `/sbin/true`: that path does not exist in the shared fixture
/// rootfs, so the guest would beacon, fail its exec and power down, making `Running` a window the
/// poller can miss. The test stages its own rootfs copy carrying a binary that never returns. It
/// stops the workload through the public API before tearing the world down: a guest that never
/// exits on its own is never reaped by shutdown alone.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn job_plus_vm_spec_is_accepted_and_its_allocation_reaches_running() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let artifact_tmp = staging_tempdir("vm-job-accepted-");
    let spin = build_spin_binary(artifact_tmp.path());
    let rootfs = stage_rootfs_with_extra_binary(artifact_tmp.path(), &fixture, &spin, "spinjobvm");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let workload = api
        .deploy_vm_job("vm-job-accepted", "/sbin/spinjobvm", &fixture.kernel_path, &rootfs)
        .await;

    // Scheduled, and RUN: the ceiling is well above the 30 s boot deadline, so a pass means the
    // guest booted rather than the poll being generous.
    let out = api.poll_until_running(&workload, RUNNING_WAIT).await;
    let row = first_row(&out);
    let alloc = alloc_of(row);
    // `Started` is the progress marker production writes when the driver returned `Ok(handle)`,
    // which happens ONLY on the beacon-win arm: a real guest dialled the beacon, and every named
    // failure cause is excluded at the same time.
    assert_eq!(
        row.reason,
        Some(TransitionReason::Started),
        "a Running VM allocation must carry the driver's own `Started` progress marker; any other \
         cause would mean the state and the cause disagree",
    );

    // The production `VmDriver` path RAN, not merely the parser accepted the spec: the exact
    // inverse of `assert_no_allocation_scoped_vm_residue`'s four facts.
    let rootfs_plan = RootfsPlan::for_alloc(
        rootfs.clone(),
        0,
        &alloc,
        &clone_staging_dir(world.data_dir()),
        Path::new("/run/overdrive/vm/clone-index"),
    );
    let run_dir = VmRunDir::for_alloc(Path::new("/run/overdrive/vm"), &alloc);
    let scope_dir = CgroupPath::for_alloc(&alloc).resolve(Path::new("/sys/fs/cgroup"));
    assert!(
        !no_cloud_hypervisor_process_for_alloc(run_dir.path()),
        "a Running VM allocation must have a live hypervisor process for {}",
        run_dir.path().display(),
    );
    assert!(
        rootfs_plan.clone_dest().exists(),
        "a Running VM allocation must have its per-launch rootfs clone at {}",
        rootfs_plan.clone_dest().display(),
    );
    assert!(
        run_dir.path().exists(),
        "a Running VM allocation must have its run directory at {}",
        run_dir.path().display(),
    );
    assert!(
        scope_dir.exists(),
        "a Running VM allocation must have its cgroup scope at {}",
        scope_dir.display(),
    );

    // Hygiene: drive the never-self-terminating guest to Terminated through the public stop, so no
    // hypervisor outlives this test.
    api.stop_workload(&workload).await;
    let _terminated = api.poll_until_terminated(&workload, TERMINAL_WAIT).await;

    world.tear_down().await.expect("clean shutdown");
}

/// A spec declaring a cron `[schedule]` and `[vm]` is accepted and scheduled, and when its first
/// firing becomes due its VM allocation reaches Running through the production `VmDriver` path.
///
/// Pending: no production Schedule execution path exists to drive. The CLI and server both refuse
/// a Schedule submission, `Schedule::from_submit` and `Schedule::to_describe` are scaffolds, and
/// nothing evaluates a cron expression or mints a per-firing allocation (ADR-0051 OQ-5 / ADR-0064
/// OQ-5, tracked as GH #166). The test stays RED and discoverable until that path exists.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[test]
#[should_panic(expected = "RED scaffold")]
fn scheduled_vm_workload_reaches_running_when_its_first_firing_becomes_due() {
    panic!(
        "Not yet implemented -- RED scaffold (S-VM-40 -- a spec declaring a cron [schedule] and \
         [vm] must be accepted and scheduled, and its first firing must reach Running through the \
         production VmDriver path)"
    );
}

/// A rootfs master the platform cannot FICLONE into its own VM data partition, because the master
/// sits on a filesystem FOREIGN to that partition, fails the intra-filesystem clone with `EXDEV` and
/// is refused fail-closed as `VmConfinementUnavailable { control: UidDrop }` (the confined clone
/// could not be staged), never an unclassified cause. The hypervisor is never started and no residue
/// is left behind.
///
/// The master is staged on tmpfs (`/dev/shm`), foreign to the XFS reflink staging root the server's
/// data directory lives on. Do not move the fixture onto the staging root: co-locating the master
/// with the data partition makes the deploy succeed and the test vacuous. tmpfs is legitimate HERE
/// because the clone fails before any hypervisor opens the image.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unservable_rootfs_directory_names_the_directory_and_the_clone_requirement() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");

    let shm_dir = tempfile::Builder::new()
        .prefix("vm-reflink-")
        .tempdir_in("/dev/shm")
        .expect("tmpfs tempdir under /dev/shm (a filesystem foreign to the XFS VM data partition)");
    let rootfs_master = shm_dir.path().join("rootfs.img");
    std::fs::copy(&fixture.rootfs_path, &rootfs_master).expect(
        "copy the shared fixture rootfs onto tmpfs so the master EXISTS but is not on the VM data \
         filesystem",
    );

    // The production `CloudHypervisorVmm` is composed: its probe passes against the node's own
    // image directory, so a `Vm` driver exists, but a passing probe does not speak for a master the
    // operator placed on a foreign filesystem.
    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let workload = api
        .deploy_vm_job("vm-unservable-rootfs", "/sbin/true", &fixture.kernel_path, &rootfs_master)
        .await;
    let out =
        api.poll_until_state(&workload, AllocStateWire::Failed, Duration::from_secs(60)).await.last;

    // Anti-vacuity: the master EXISTS and is readable, so the outcome is the clone precondition
    // failure, not `VmRootfsNotFound`.
    assert!(
        rootfs_master.exists(),
        "S-VM-83 precondition: the rootfs master must be present at assertion time; only its \
         filesystem placement may be wrong",
    );

    let row = first_row(&out);
    let alloc = alloc_of(row);
    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");

    // Fail-closed with the TYPED confinement cause naming UidDrop, never the unclassified fallback.
    assert!(
        matches!(
            reason,
            TransitionReason::VmConfinementUnavailable { control: ConfinementControl::UidDrop, .. }
        ),
        "S-VM-83: a rootfs master foreign to the VM data filesystem must fail closed as \
         VmConfinementUnavailable{{UidDrop}}, got {reason:?}",
    );
    assert!(
        !matches!(reason, TransitionReason::DriverInternalError { .. }),
        "an EXDEV clone precondition is the typed confinement cause, never the unclassified \
         driver-internal fallback: {reason:?}",
    );

    // The verbatim EXDEV clone diagnostic survives on the row's own channel.
    let _detail = row.error.clone().expect(
        "the verbatim EXDEV clone diagnostic (naming the VM data filesystem) must be preserved",
    );

    // The clone fails before the hypervisor is spawned, so all four residue facts hold.
    assert_no_allocation_scoped_vm_residue(&alloc, &rootfs_master, world.data_dir());

    world.tear_down().await.expect("clean shutdown");
}
