//! Tier-3 acceptance: the hypervisor `CloudHypervisorVmm::create` launches is confined, and the
//! confinement never touches the operator's own artifacts (AC-13 / US-VM-7, ADR-0082 §(b) and its
//! fourth amendment; S-VM-49, S-VM-50, S-VM-53 and the B1 regression guard).
//!
//! # Owner path, stimulus, oracle
//!
//! The production `CloudHypervisorVmm::create` over a real Cloud Hypervisor with the production
//! launch identity (`production_vmm_identity`), in the cgroup scope the driver would have made.
//! The stimulus is the launch itself; there is no fault. Oracle: the confined process's own
//! `/proc/<pid>/{status,limits,cmdline}` read through `overdrive_testing::vmm_process`, the run
//! directory's entries, and the mode and bytes of the operator's artifacts.
//!
//! # Tier and placement
//!
//! Tier 3, `nested-launch` guest, `kvm-tests`. Example-only (Mandate 9).
//!
//! Two cases (S-VM-50 and the B1 guard) launch a guest-kit guest that dials a host control channel
//! once it is up, and wait for that dial before asserting. Cloud Hypervisor creates its API socket
//! before it opens the disk, so the socket proves only that the confined process exists; the guest's
//! dial proves the confined hypervisor reached its kernel and rootfs.

#![allow(clippy::doc_markdown, reason = "contract-shape tags in the scenario docs")]
// real_uid/eff_uid/real_gid/eff_gid mirror /proc/<pid>/status's own real/effective columns.
#![allow(clippy::similar_names)]

use std::num::NonZeroU8;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use overdrive_core::AllocationId;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::guest_transport::{GUEST_CID_BASE, GuestCid};
use overdrive_core::traits::vmm::{VmProcess, Vmm};
use overdrive_core::vm::config::{
    HostArch, KERNEL_MAGIC_WINDOW, KernelCmdline, KernelImage, MemoryPlan, RootfsPlan, VmConfig,
    VmConfinement, VmRunDir,
};
use overdrive_host::CloudHypervisorVmm;
use overdrive_testing::guest_kit::{GuestImageSpec, GuestKit, SCRIPTED_BOOT_BOUND, WorkDir};
use overdrive_testing::guest_peer::{CONTROL_PORT_PARAM, GuestPeer, GuestPeerControl};
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{VmFixture, default_staging_root};
use overdrive_testing::vmm_process::{proc_cmdline_args, proc_limit, proc_status_ids};
use overdrive_testing::vsock::VMADDR_PORT_ANY;
use serial_test::serial;
use tempfile::TempDir;

use super::VmScope;

const GUEST_BYTES: u64 = 128 * 1024 * 1024;

fn cid(offset: u32) -> GuestCid {
    GuestCid::new(GUEST_CID_BASE + offset).expect("an in-range guest CID")
}

fn validated_kernel(kernel: &Path) -> KernelImage {
    use std::io::Read as _;
    let mut header = Vec::new();
    std::fs::File::open(kernel)
        .expect("open the kernel")
        .take(KERNEL_MAGIC_WINDOW as u64)
        .read_to_end(&mut header)
        .expect("read the kernel header");
    KernelImage::validate(kernel.to_path_buf(), HostArch::X86_64, &header)
        .expect("the kernel validates for x86_64")
}

/// Where a launch finds its operator artifacts and puts its platform-owned ones.
struct Layout {
    /// The operator's kernel master.
    kernel: PathBuf,
    /// The operator's rootfs master.
    rootfs: PathBuf,
    /// The platform-owned directory the rootfs clone is staged in.
    clone_staging: PathBuf,
    /// The root the allocation's run directory is made under.
    run_root: PathBuf,
}

fn config(layout: &Layout, name: &str, control_port: Option<u32>) -> VmConfig {
    let alloc = AllocationId::new(name).expect("valid alloc id");
    let index_dir = layout.run_root.join("clone-index");
    let master_bytes = std::fs::metadata(&layout.rootfs).expect("stat the rootfs").len();
    let mut cmdline = KernelCmdline::platform_default(HostArch::X86_64);
    if let Some(port) = control_port {
        // The guest-kit image dials this host control port once it is up.
        let token = format!("{CONTROL_PORT_PARAM}{port}");
        assert!(cmdline.append_platform_token(&token), "control port parameter appends");
    }
    VmConfig {
        nested_virtualization: false,
        volume: None,
        alloc: alloc.clone(),
        kernel: validated_kernel(&layout.kernel),
        rootfs: RootfsPlan::for_alloc(
            layout.rootfs.clone(),
            master_bytes,
            &alloc,
            &layout.clone_staging,
            &index_dir,
        ),
        cmdline,
        memory: MemoryPlan::derive(GUEST_BYTES),
        vcpus: NonZeroU8::new(1).expect("1 is nonzero"),
        run_dir: VmRunDir::for_alloc(&layout.run_root.join("run"), &alloc),
        confinement: VmConfinement::confined(super::production_vmm_identity(), 1024),
        cgroup_scope: CgroupPath::for_alloc(&alloc),
    }
}

/// A per-test tempdir on the reflink-capable staging root (never tmpfs: Cloud Hypervisor's disk
/// I/O needs `O_DIRECT`).
fn staging_tempdir(prefix: &str) -> TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(default_staging_root())
        .expect("tempdir on the reflink-capable staging root")
}

/// The layout over the shared fixture's own artifacts, the clone staged in a platform directory.
fn fixture_layout(fixture: &VmFixture, root: &Path) -> Layout {
    let clone_staging = root.join("clone-staging");
    std::fs::create_dir_all(&clone_staging).expect("create the clone staging dir");
    Layout {
        kernel: fixture.kernel_path.clone(),
        rootfs: fixture.rootfs_path.clone(),
        clone_staging,
        run_root: root.to_path_buf(),
    }
}

/// Launch a confined VMM for `config` in the scope the driver would have made.
async fn launch(
    layout: &Layout,
    config: &VmConfig,
    offset: u32,
) -> (CloudHypervisorVmm, VmProcess, VmScope) {
    std::fs::create_dir_all(config.run_dir.path().parent().expect("run dir has a parent"))
        .expect("create the run root");
    std::fs::create_dir_all(layout.run_root.join("clone-index")).expect("create the index dir");
    std::fs::create_dir_all(config.run_dir.path()).expect("create the run dir");
    let scope = VmScope::create(config);
    let vmm = CloudHypervisorVmm::default();
    vmm.probe().await.expect("Vmm::probe succeeds on this host");
    let process = vmm.create(config, cid(offset)).await.expect("create boots a confined VMM");
    // `create` returns once the launch child exists, before its `prlimit` -> `setpriv` -> Cloud
    // Hypervisor `exec` chain has finished. The hypervisor creates its API socket only once it
    // runs, so the socket is the observable that the confined process is the one to read.
    let ready_by = tokio::time::Instant::now() + Duration::from_secs(30);
    while !config.run_dir.api_socket().exists() {
        assert!(
            tokio::time::Instant::now() < ready_by,
            "the hypervisor never created its API socket {}",
            config.run_dir.api_socket().display(),
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    (vmm, process, scope)
}

/// A guest-kit image whose guest dials a host control channel once it is running.
struct UpGuest {
    /// Keeps the image's work directory alive for the test's duration.
    _work: WorkDir,
    /// The image's rootfs.
    rootfs: PathBuf,
    control: GuestPeerControl,
}

impl UpGuest {
    fn stage(staging: &Path, label: &str) -> Self {
        let kit = GuestKit::provision(staging).expect("the prepared guest kit provisions");
        let work = WorkDir::create(staging, label).expect("work dir");
        let mut image_spec = GuestImageSpec::scripted();
        image_spec.forwarder_module = false;
        let image = kit
            .image(work.path(), "confinement-peer", &image_spec)
            .expect("the scripted image needs no future forwarder behavior");
        let control = GuestPeerControl::bind(VMADDR_PORT_ANY).expect("bind a kernel-assigned port");
        Self { rootfs: image.rootfs, _work: work, control }
    }
}

/// [`launch`], then wait for the guest to dial the control channel: the confined hypervisor
/// reached its kernel and rootfs and the guest booted. Holding the returned peer keeps the channel
/// open for the rest of the case.
async fn launch_until_guest_up(
    layout: &Layout,
    config: &VmConfig,
    guest: &UpGuest,
    offset: u32,
) -> (CloudHypervisorVmm, VmProcess, VmScope, GuestPeer) {
    let (vmm, process, scope) = launch(layout, config, offset).await;
    let peer = guest
        .control
        .accept_peer(cid(offset).get(), SCRIPTED_BOOT_BOUND)
        .expect("the guest dials the host control channel once the confined hypervisor runs it");
    (vmm, process, scope, peer)
}

/// Every value that immediately FOLLOWS a `--landlock-rules` token in `args` — the EXPLICIT
/// Landlock grants the platform passed (CH's auto-derived kernel/disk/serial/api grants are
/// internal and never appear here).
fn explicit_landlock_rules(args: &[String]) -> Vec<String> {
    args.windows(2).filter(|w| w[0] == "--landlock-rules").map(|w| w[1].clone()).collect()
}

/// S-VM-49 / `@kpi:K7` — an untrusted VM workload runs with a bounded, non-root, Landlock-confined
/// hypervisor. The confined process reports a non-zero real AND effective uid/gid, resource limits
/// strictly below the NAMED launching process (by explicit numeric pid, never `/proc/self`), and
/// exactly the run-directory read-write grant.
///
/// ```gherkin
/// Given Ana has deployed a VM workload on a host that supports the required confinement
/// When the allocation reaches Running
/// Then /proc/<vmm-pid>/status reports a non-zero real AND effective Uid and Gid
/// And /proc/<vmm-pid>/limits reports Max file size and Max open files strictly
///   below the SAME fields on the launching process
/// And the hypervisor was launched under a Landlock ruleset granting read-write
///   access to that allocation's run directory, with no other explicit grant
/// ```
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
#[serial(cgroup)]
async fn hypervisor_runs_bounded_nonroot_and_landlock_confined() {
    let fixture = VmFixture::provision(&default_staging_root()).expect("provision the fixture");
    let tmp = staging_tempdir("vm-confined-");
    let layout = fixture_layout(&fixture, tmp.path());
    let config = config(&layout, "vm-confined", None);
    let (vmm, process, _scope) = launch(&layout, &config, 0x0340).await;
    let vmm_pid = process.control.pid;

    // --- non-zero real AND effective uid/gid (never root) ---
    let (real_uid, eff_uid, real_gid, eff_gid) = proc_status_ids(vmm_pid);
    assert!(
        real_uid != 0 && eff_uid != 0 && real_gid != 0 && eff_gid != 0,
        "the confined hypervisor must run non-root real AND effective uid/gid; got \
         ruid={real_uid} euid={eff_uid} rgid={real_gid} egid={eff_gid}",
    );

    // --- limits strictly below the NAMED launching process (never /proc/self) ---
    let serve_pid = std::process::id();
    let (_, vmm_fsize_hard) = proc_limit(vmm_pid, "Max file size");
    let (_, serve_fsize_hard) = proc_limit(serve_pid, "Max file size");
    assert!(
        vmm_fsize_hard < serve_fsize_hard,
        "confined Max file size must be strictly below serve's; vmm={vmm_fsize_hard} \
         serve={serve_fsize_hard}",
    );
    let (_, vmm_nofile_hard) = proc_limit(vmm_pid, "Max open files");
    let (_, serve_nofile_hard) = proc_limit(serve_pid, "Max open files");
    assert!(
        vmm_nofile_hard < serve_nofile_hard,
        "confined Max open files must be strictly below serve's; vmm={vmm_nofile_hard} \
         serve={serve_nofile_hard}",
    );

    // --- Landlock: exactly the run-directory write grant ---
    let args = proc_cmdline_args(vmm_pid);
    assert!(
        args.iter().any(|a| a == "--landlock"),
        "the hypervisor must be launched with --landlock; argv={args:?}",
    );
    let expected_run_dir_rule = format!("path={},access=rw", config.run_dir.path().display());
    assert_eq!(
        explicit_landlock_rules(&args),
        vec![expected_run_dir_rule],
        "the explicit Landlock rules must be exactly the allocation run directory read-write; \
         no sysfs path, glob, alternate path, or extra rule is allowed; argv={args:?}",
    );

    let _killed = vmm.terminate(&process.control, Duration::ZERO).await;
}

/// S-VM-50 — the confinement ruleset follows the operator's declared artifact paths, never a
/// hardcoded directory. A rootfs declared OUTSIDE the platform's own directories still boots under
/// confinement: were the disk Landlock grant hardcoded to a default dir, the confined hypervisor
/// could not reach THIS path and the launch would fail. CH auto-derives the `--disk` grant from the
/// actual disk path, so a declared path just works.
///
/// ```gherkin
/// Given Ana's rootfs lives outside the default artifact directory
/// When the allocation starts
/// Then the VM boots successfully (the guest dials the host control channel)
/// And the hypervisor can reach the declared kernel and rootfs and nothing else
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial(cgroup)]
async fn confinement_ruleset_follows_declared_rootfs_path_not_a_hardcoded_dir() {
    let fixture = VmFixture::provision(&default_staging_root()).expect("provision the fixture");
    let guest = UpGuest::stage(&default_staging_root(), "confinement-outside-dir");
    let tmp = staging_tempdir("vm-outside-artifact-dir-");
    // Staged under a distinctly-named subtree on the same reflink-capable filesystem (FICLONE is
    // intra-filesystem). The guest dialling the control channel IS part of the assertion: the
    // confined hypervisor reached the declared rootfs and booted it despite the non-default path.
    let declared_dir = tmp.path().join("outside-artifact-dir");
    std::fs::create_dir_all(&declared_dir).expect("create the declared artifact dir");
    let declared_rootfs = declared_dir.join("rootfs.ext4");
    std::fs::copy(&guest.rootfs, &declared_rootfs).expect("stage the declared rootfs");
    let mut layout = fixture_layout(&fixture, tmp.path());
    layout.rootfs = declared_rootfs;
    let config = config(&layout, "vm-outside", Some(guest.control.port()));
    let (vmm, process, _scope, _peer) =
        launch_until_guest_up(&layout, &config, &guest, 0x0341).await;
    let vmm_pid = process.control.pid;

    // The boot is genuinely confined (not an unconfined root fall-through that would boot any
    // path): --landlock is present, and the --disk clone lives in the PLATFORM-OWNED staging dir,
    // NEVER beside the operator's declared rootfs (ADR-0082 fourth amendment: the confined
    // identity never traverses the operator's dir).
    let args = proc_cmdline_args(vmm_pid);
    assert!(
        args.iter().any(|a| a == "--landlock"),
        "the boot must be confined (--landlock present), not an unconfined root boot; argv={args:?}",
    );
    let staging_dir = &layout.clone_staging;
    let disk_arg = args
        .windows(2)
        .find(|w| w[0] == "--disk")
        .map(|w| w[1].clone())
        .expect("a --disk argument in the hypervisor argv");
    assert!(
        disk_arg.contains(&staging_dir.display().to_string()),
        "the --disk clone must live in the platform-owned staging dir {staging_dir:?}, proving \
         the ruleset follows the actual disk path; disk={disk_arg}",
    );
    assert!(
        !disk_arg.contains(&declared_dir.display().to_string()),
        "the --disk clone must NOT sit beside the operator's declared rootfs {declared_dir:?} -- \
         the B1 fix stages it in a platform dir so the confined identity never traverses the \
         operator's directory; disk={disk_arg}",
    );

    // The confined hypervisor is not root — the same bound S-VM-49 pins, here proving the
    // non-default path did not silently disable confinement.
    let (real_uid, eff_uid, ..) = proc_status_ids(vmm_pid);
    assert!(
        real_uid != 0 && eff_uid != 0,
        "a non-default rootfs path must not disable confinement; ruid={real_uid} euid={eff_uid}",
    );

    let _killed = vmm.terminate(&process.control, Duration::ZERO).await;
}

/// S-VM-53 / `@correction:C-4` — a VM's explicit Landlock rules are exactly the run directory
/// read-write grant. The run directory holds nothing but this VM's own sockets, logs, and its own
/// kernel copy (ADR-0082 fourth amendment (c-fix.1)). The directory-exclusivity property (SD-2)
/// keeps the writable grant bounded.
///
/// ```gherkin
/// Given Ana has deployed a VM workload
/// When the hypervisor is launched
/// Then the run directory holds nothing but this VM's own sockets and logs
/// And the Landlock ruleset grants read-write on that run directory, with no
///   other rule
/// ```
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
#[serial(cgroup)]
async fn vm_landlock_rules_are_exactly_the_exclusive_run_dir_write() {
    let fixture = VmFixture::provision(&default_staging_root()).expect("provision the fixture");
    let tmp = staging_tempdir("vm-vsock-grant-");
    let layout = fixture_layout(&fixture, tmp.path());
    let config = config(&layout, "vm-vsock-grant", None);
    let (vmm, process, _scope) = launch(&layout, &config, 0x0342).await;
    let run_dir = &config.run_dir;

    // The run directory holds NOTHING but this VM's own sockets and logs.
    let entries: Vec<String> = std::fs::read_dir(run_dir.path())
        .expect("read the allocation's run directory")
        .filter_map(std::result::Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !entries.is_empty(),
        "the run directory must hold this VM's own sockets/logs, it is empty: {}",
        run_dir.path().display(),
    );
    for name in &entries {
        // This VM's own files: the API socket (`api`) and the lock CH writes beside it
        // (`api.lock`), the serial capture (`console.log`), and THIS allocation's own `kernel`
        // copy (ADR-0082 fourth amendment (c-fix.1)). All belong to THIS allocation — nothing
        // foreign shares the directory (SD-2).
        let is_own = matches!(name.as_str(), "api" | "api.lock" | "console.log" | "kernel");
        assert!(
            is_own,
            "the run directory must hold ONLY this VM's own sockets and logs; found a foreign \
             entry {name:?} among {entries:?}",
        );
    }

    // The complete explicit rule set is the read-write DIRECTORY grant on the run directory
    // (C-4). Exact equality rejects sysfs paths, globs, alternate paths/aliases, and any extra
    // rule.
    let args = proc_cmdline_args(process.control.pid);
    let expected_run_dir_rule = format!("path={},access=rw", run_dir.path().display());
    assert_eq!(
        explicit_landlock_rules(&args),
        vec![expected_run_dir_rule],
        "the rules must contain only the allocation run directory read-write; this forbids \
         sysfs paths, globs, alternate paths, and a second rule; argv={args:?}",
    );

    let _killed = vmm.terminate(&process.control, Duration::ZERO).await;
}

/// A compact `(length, content-hash)` fingerprint of a file, STREAMED through a hasher so a 64 MiB
/// ext4 image never lands two full copies in memory. A real mutation changes the fingerprint; a
/// byte-identical file preserves it.
fn file_fingerprint(path: &Path) -> (u64, u64) {
    use std::hash::Hasher;
    use std::io::Read;
    let mut file = std::fs::File::open(path).expect("open the operator artifact to fingerprint");
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut buf = [0u8; 8192];
    let mut len: u64 = 0;
    loop {
        let read = file.read(&mut buf).expect("read the operator artifact while fingerprinting");
        if read == 0 {
            break;
        }
        len = len.saturating_add(read as u64);
        hasher.write(&buf[..read]);
    }
    (len, hasher.finish())
}

/// `(mode_bits, len, content_hash)` of a file — the permission mode PLUS the byte identity, so a
/// guard proves an operator artifact is unchanged in BOTH its permission bits and its bytes.
fn artifact_mode_and_bytes(path: &Path) -> (u32, u64, u64) {
    let mode =
        std::fs::metadata(path).expect("stat operator artifact").permissions().mode() & 0o7777;
    let (len, hash) = file_fingerprint(path);
    (mode, len, hash)
}

/// The permission mode bits of a path (file or directory).
fn path_mode(path: &Path) -> u32 {
    std::fs::metadata(path).expect("stat path for mode").permissions().mode() & 0o7777
}

/// B1 regression guard (`@security` / ADR-0082 fourth amendment) — a confined launch leaves the
/// operator's OWN kernel and rootfs masters, AND their containing directories, byte-identical AND
/// mode-identical. The prior impl reached the uid-dropped hypervisor's artifacts by adding `o+r` to
/// the operator kernel FILE and `o+x` to the operator kernel/image DIRECTORIES — a world-widening
/// DAC regression that leaked across allocations and survived teardown. The amendment forbids ALL
/// operator-artifact mutation: the kernel is COPIED into the per-alloc run dir and `chown`'d there,
/// and the rootfs clone is FICLONE'd into a platform-owned staging dir.
///
/// ```gherkin
/// Given Ana's kernel and rootfs are 0o600 operator-owned files
/// When she deploys a VM workload whose guest boots under confinement
/// Then her kernel and rootfs files, and their directories, are unchanged in
///   both bytes and permission mode
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial(cgroup)]
async fn confined_deploy_leaves_operator_kernel_and_rootfs_mode_and_bytes_unchanged() {
    let fixture = VmFixture::provision(&default_staging_root()).expect("provision the fixture");
    let guest = UpGuest::stage(&default_staging_root(), "confinement-operator-artifacts");
    let tmp = staging_tempdir("vm-operator-artifacts-");

    // Per-test OPERATOR artifacts at the common `0o600` operator posture: byte-for-byte copies of
    // the kernel and the rootfs the confined hypervisor must reach WITHOUT the platform touching
    // their mode or bytes.
    let operator_dir = tmp.path().join("operator");
    std::fs::create_dir_all(&operator_dir).expect("create the operator artifact dir");
    let kernel = operator_dir.join("operator-kernel");
    std::fs::copy(&fixture.kernel_path, &kernel).expect("stage a per-test operator kernel copy");
    std::fs::set_permissions(&kernel, std::fs::Permissions::from_mode(0o600))
        .expect("set the operator kernel to the common 0o600 posture");
    let rootfs = operator_dir.join("rootfs.ext4");
    std::fs::copy(&guest.rootfs, &rootfs).expect("stage a per-test operator rootfs copy");
    std::fs::set_permissions(&rootfs, std::fs::Permissions::from_mode(0o600))
        .expect("set the operator rootfs to the common 0o600 posture");

    let kernel_before = artifact_mode_and_bytes(&kernel);
    let rootfs_before = artifact_mode_and_bytes(&rootfs);
    let kernel_dir_before = path_mode(kernel.parent().expect("kernel has a parent dir"));
    let rootfs_dir_before = path_mode(rootfs.parent().expect("rootfs has a parent dir"));

    let mut layout = fixture_layout(&fixture, tmp.path());
    layout.kernel = kernel.clone();
    layout.rootfs = rootfs.clone();
    let config = config(&layout, "vm-operator-artifacts", Some(guest.control.port()));
    // The guest dialling the control channel proves the confined hypervisor DID reach its kernel
    // and rootfs -- via platform-owned copies/clones, not by widening the operator's. The API
    // socket alone would not: Cloud Hypervisor creates it before it opens the disk.
    let (vmm, process, _scope, _peer) =
        launch_until_guest_up(&layout, &config, &guest, 0x0343).await;

    assert_eq!(
        artifact_mode_and_bytes(&kernel),
        kernel_before,
        "the operator's KERNEL master must be byte- AND mode-unchanged across a confined launch \
         (the fourth amendment COPIES it into the run dir; the prior impl widened it o+r)",
    );
    assert_eq!(
        artifact_mode_and_bytes(&rootfs),
        rootfs_before,
        "the operator's ROOTFS master must be byte- AND mode-unchanged across a confined launch \
         (FICLONE only READS it; the clone is staged in a platform dir, never beside it)",
    );
    assert_eq!(
        path_mode(kernel.parent().expect("kernel dir")),
        kernel_dir_before,
        "the operator's KERNEL directory mode must be unchanged (the prior impl widened it o+x)",
    );
    assert_eq!(
        path_mode(rootfs.parent().expect("rootfs dir")),
        rootfs_dir_before,
        "the operator's ROOTFS directory mode must be unchanged (the prior impl widened it o+x)",
    );

    let _killed = vmm.terminate(&process.control, Duration::ZERO).await;
}
