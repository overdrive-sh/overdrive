//! Tier-3 acceptance: every thread of the hypervisor `CloudHypervisorVmm::create` launches carries the
//! launch seccomp filter under Cloud Hypervisor's own filters (S-ND295-45, which retargets S-VM-09 after
//! D-295-R22 falsified its "the thread-group leader reports `SECCOMP_MODE_DISABLED`" claim).
//!
//! # Owner path, stimulus, oracle
//!
//! The production `CloudHypervisorVmm::create` over a real Cloud Hypervisor with the production launch
//! identity, in the cgroup scope the driver would have made, against a guest-kit guest whose control
//! channel proves it is up. The stimulus is the launch, then one host-to-guest and one guest-to-host
//! virtio-vsock packet through the VMM's queues. Oracle: every thread's `/proc/<pid>/task/<tid>/status`
//! (`NoNewPrivs`, `Seccomp`, `Seccomp_filters`) read through `overdrive_testing::vmm_process`, at READY
//! and again after the traffic.
//!
//! # Tier and placement
//!
//! Tier 3, `nested-launch` guest, `kvm-tests`. Example-only (Mandate 9).

#![allow(clippy::doc_markdown, reason = "contract-shape tags in the scenario docs")]

use std::collections::BTreeMap;
use std::num::NonZeroU8;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

use overdrive_core::AllocationId;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::guest_transport::{GUEST_CID_BASE, GuestCid};
use overdrive_core::traits::vmm::{VmProcess, Vmm};
use overdrive_core::vm::config::{
    HostArch, KERNEL_MAGIC_WINDOW, KernelCmdline, KernelImage, MemoryPlan, OVERDRIVE_VMM_UID,
    RootfsPlan, VmConfig, VmConfinement, VmRunDir,
};
use overdrive_host::CloudHypervisorVmm;
use overdrive_testing::guest_kit::{GuestImageSpec, GuestKit, SCRIPTED_BOOT_BOUND, WorkDir};
use overdrive_testing::guest_peer::{CONTROL_PORT_PARAM, GuestPeerControl};
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{VmFixture, default_staging_root};
use overdrive_testing::vmm_process::{proc_cmdline_args, thread_names, thread_seccomp_mode};
use overdrive_testing::vsock::VMADDR_PORT_ANY;
use serial_test::serial;

use super::VmScope;

const GUEST_BYTES: u64 = 128 * 1024 * 1024;

/// `SECCOMP_MODE_FILTER` — the `Seccomp:` mode a thread reports once at least one seccomp filter
/// confines it.
const SECCOMP_MODE_FILTER: u32 = 2;

/// The guest port the host connects to in [`drive_vsock_round_trip`]. Nothing in the guest listens on it.
const UNLISTENED_GUEST_VSOCK_PORT: u32 = 40_295;

fn cid(offset: u32) -> GuestCid {
    GuestCid::new(GUEST_CID_BASE + offset).expect("an in-range guest CID")
}

/// Sends `SIGKILL` to a VMM the case left running when it unwinds; a VMM the case ended is gone and the
/// signal is refused harmlessly.
struct KillOnDrop(u32);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Ok(pid) = libc::pid_t::try_from(self.0) {
            // SAFETY: `kill` takes plain integers and retains nothing.
            let _ = unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

/// A launch config over the fixture's kernel and `rootfs`, under the production launch identity.
fn launch_config(
    fixture: &VmFixture,
    rootfs: &Path,
    run_root: &Path,
    alloc: &str,
    control_port: u32,
) -> VmConfig {
    // The fixture owns this intermediate parent; `Vmm::create` prepares only its per-allocation child.
    std::fs::create_dir_all(run_root).expect("create invocation-owned run parent");
    std::os::unix::fs::chown(run_root, None, Some(OVERDRIVE_VMM_UID))
        .expect("give the production VMM group traversal through its run parent");
    std::fs::set_permissions(run_root, std::fs::Permissions::from_mode(0o710))
        .expect("set invocation-owned run parent traversal mode");
    let alloc = AllocationId::new(alloc).expect("valid alloc id");
    let header = {
        use std::io::Read as _;
        let mut buf = Vec::new();
        std::fs::File::open(&fixture.kernel_path)
            .expect("open staged kernel for header read")
            .take(KERNEL_MAGIC_WINDOW as u64)
            .read_to_end(&mut buf)
            .expect("read kernel header");
        buf
    };
    let kernel = KernelImage::validate(fixture.kernel_path.clone(), HostArch::X86_64, &header)
        .expect("fixture-staged kernel validates for x86_64");
    let master_bytes = std::fs::metadata(rootfs).expect("stat staged rootfs").len();
    let mut cmdline = KernelCmdline::platform_default(HostArch::X86_64);
    // The guest-kit image dials this host control port once it is up.
    let token = format!("{CONTROL_PORT_PARAM}{control_port}");
    assert!(cmdline.append_platform_token(&token), "control port parameter appends");
    let config = VmConfig {
        nested_virtualization: false,
        volume: None,
        alloc: alloc.clone(),
        kernel,
        rootfs: RootfsPlan::for_alloc(
            rootfs.to_path_buf(),
            master_bytes,
            &alloc,
            run_root,
            Path::new("/run/overdrive/vm/clone-index"),
        ),
        cmdline,
        memory: MemoryPlan::derive(GUEST_BYTES),
        vcpus: NonZeroU8::new(1).expect("1 is nonzero"),
        run_dir: VmRunDir::for_alloc(run_root, &alloc),
        confinement: VmConfinement::confined(super::production_vmm_identity(), 1024),
        cgroup_scope: CgroupPath::for_alloc(&alloc),
    };
    std::fs::create_dir_all(config.run_dir.path()).expect("create run dir");
    config
}

/// One numeric field (`NoNewPrivs:`, `Seccomp_filters:`) of `/proc/<pid>/task/<tid>/status`.
fn thread_status_number(vmm_pid: u32, tid: &str, field: &str) -> u32 {
    let path = format!("/proc/{vmm_pid}/task/{tid}/status");
    let status = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    status.lines().find_map(|line| line.strip_prefix(field)).map_or_else(
        || panic!("no {field} field found in {path}"),
        |value| {
            value.trim().parse::<u32>().unwrap_or_else(|e| panic!("parse {field} in {path}: {e}"))
        },
    )
}

/// The `Seccomp_filters` count one Cloud Hypervisor thread carries: the one launch filter every thread
/// inherits from the launch child, plus the filters Cloud Hypervisor installs on that thread itself
/// (increment-aa control table, FD § "[REF] Evidence-lane matrix (charter §4 and §5)" (row E21, case (e))).
///
/// - The thread-group leader carries 2: Cloud Hypervisor applies a main thread filter
///   (`cloud-hypervisor/src/main.rs:994`, upstream commit `ea4353254` "main: Apply new seccomp filter to
///   main thread", an ancestor of the pinned `vendors/cloud-hypervisor`), after spawning its workers so
///   they do not inherit it. A leader at 1 means the launch filter is absent from it, a leader at 0 means
///   no filter at all.
/// - `vmm` and `http-server` carry 2: the launch filter plus their own.
/// - The kernel vhost-vsock worker (`vhost-<tid>`) carries 2. The kernel creates it with `copy_process`
///   from the thread that issued `VHOST_SET_OWNER` (`kernel/vhost_task.c:119-146`,
///   `drivers/vhost/vhost.c:841` @ v7.0), which copies that thread's filters (`kernel/fork.c:1749-1762`
///   @ v7.0). Cloud Hypervisor opens the device on the `vmm` thread, which carries 2, and installs no
///   filter in the worker.
/// - Every other thread carries 3: the audited Cloud Hypervisor build's own count of 2 for those threads,
///   plus the launch filter.
fn expected_launch_filter_count(vmm_pid: u32, tid: &str, name: &str) -> u32 {
    if tid == vmm_pid.to_string()
        || name.starts_with("vhost-")
        || matches!(name, "vmm" | "http-server")
    {
        2
    } else {
        3
    }
}

/// Reads every thread of `vmm_pid` and asserts D-295-R22's per-thread table: `NoNewPrivs: 1`, `Seccomp: 2`,
/// and the pinned `Seccomp_filters` count. Requires the leader, `vmm`, `http-server`, `vcpu0`, and
/// vhost-vsock worker threads so each filter-count class is observed, never vacuously absent.
fn assert_every_thread_carries_the_launch_filter(vmm_pid: u32, phase: &str) {
    let names = thread_names(vmm_pid);
    let leader = vmm_pid.to_string();
    assert!(
        names.contains_key(&leader),
        "{phase}: the thread-group leader {leader} is listed in /proc/{vmm_pid}/task: {names:?}"
    );
    for required in ["vmm", "http-server", "vcpu0"] {
        assert!(
            names.values().any(|name| name == required),
            "{phase}: Cloud Hypervisor runs a thread named {required}; observed threads: {names:?}"
        );
    }
    assert!(
        names.values().any(|name| name.starts_with("vhost-")),
        "{phase}: the kernel vhost-vsock worker runs in the VMM's thread group; observed \
         threads: {names:?}"
    );
    let observed: BTreeMap<&String, (&String, u32, u32, u32, u32)> = names
        .iter()
        .map(|(tid, name)| {
            (
                tid,
                (
                    name,
                    thread_status_number(vmm_pid, tid, "NoNewPrivs:"),
                    thread_seccomp_mode(vmm_pid, tid),
                    thread_status_number(vmm_pid, tid, "Seccomp_filters:"),
                    expected_launch_filter_count(vmm_pid, tid, name),
                ),
            )
        })
        .collect();
    let violations: Vec<_> = observed
        .iter()
        .filter(|(_, (_, no_new_privs, mode, filters, expected))| {
            *no_new_privs != 1 || *mode != SECCOMP_MODE_FILTER || filters != expected
        })
        .collect();
    assert!(
        violations.is_empty(),
        "{phase}: every Cloud Hypervisor thread must report NoNewPrivs 1, Seccomp \
         {SECCOMP_MODE_FILTER}, and Seccomp_filters = leader 1 / vmm and http-server 2 / \
         every other thread 3; violations (tid -> (name, NoNewPrivs, Seccomp, Seccomp_filters, \
         expected filters)): {violations:?}; full table: {observed:?}"
    );
}

/// Drives one host-to-guest and one guest-to-host virtio-vsock packet through the VMM's vhost-vsock
/// queues, and returns once the guest has answered.
///
/// The host connects an `AF_VSOCK` stream socket to `cid` on a port the guest does not listen on. The
/// connection request is a host-to-guest packet; the guest kernel answers it with a reset, which is a
/// guest-to-host packet, so `connect` fails `ECONNRESET` exactly when both directions crossed the queues.
/// The guest NIC no longer exists (ADR-0145: the guest is NIC-less and vsock-only), so this is the traffic
/// the VMM serves.
fn drive_vsock_round_trip(cid: u32) -> std::io::Result<()> {
    // SAFETY: a plain socket(2) call; ownership moves into the OwnedFd at once.
    let raw = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `raw` is a freshly created descriptor owned by nothing else.
    let socket = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: zero is a valid initialization for sockaddr_vm before fields are populated.
    let mut address: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
    address.svm_family = u16::try_from(libc::AF_VSOCK).expect("AF_VSOCK fits u16");
    address.svm_cid = cid;
    address.svm_port = UNLISTENED_GUEST_VSOCK_PORT;
    // SAFETY: `address` is a live, fully initialized sockaddr_vm of the supplied length.
    let connected = unsafe {
        libc::connect(
            socket.as_raw_fd(),
            std::ptr::from_ref(&address).cast(),
            libc::socklen_t::try_from(std::mem::size_of::<libc::sockaddr_vm>())
                .expect("sockaddr_vm length fits socklen_t"),
        )
    };
    if connected == 0 {
        return Ok(());
    }
    Err(std::io::Error::last_os_error())
}

async fn ends_within(process: &mut VmProcess, bound: Duration) -> bool {
    tokio::time::timeout(bound, process.exit.recv()).await.is_ok()
}

/// Outcome anchor: OUT-ND295-BORN-CAPTURED
/// S-ND295-45 — Every Cloud Hypervisor thread carries the launch filter under its own filters
/// CONTRACT_SHAPE: bounded-change.
///
/// E21 native (e), per-thread half (D-295-R22, FD § "[REF] Driven port — VMM launch seccomp filter
/// (D-295-R22) — ACCEPTED 2026-09-24"; FD § "[REF] Evidence-lane matrix (charter §4 and §5)" (row E21)).
/// A VM launched through the production `Vmm::create` runs with the launch seccomp filter the launch
/// child installs before its first exec, so every thread, the thread-group leader included, reports
/// `NoNewPrivs: 1` and `Seccomp: 2`, and each thread's `Seccomp_filters` is the audited Cloud Hypervisor
/// build's own count plus one: leader 1, `vmm` and `http-server` 2, every other thread 3. D-295-R22 makes
/// the retired S-VM-09 claim (the leader reports `SECCOMP_MODE_DISABLED`) false.
///
/// The table is read once the guest's control channel is up (the guest is running) and again after
/// traffic, as E21 (e) requires. The guest is NIC-less and vsock-only (ADR-0145), so the traffic is vsock:
/// the host connects to a guest port nobody listens on, and the read repeats only once the guest's reset
/// has come back, which proves a host-to-guest and a guest-to-host packet both crossed the VMM's vsock
/// queues. The table does not depend on what the guest runs.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial(vhost_vsock)]
async fn every_cloud_hypervisor_thread_carries_the_launch_filter_under_its_own_filters() {
    let staging = default_staging_root();
    let kit = GuestKit::provision(&staging).expect("the prepared guest kit provisions");
    let work = WorkDir::create(&staging, "seccomp-launch-filter").expect("work dir");
    let mut image_spec = GuestImageSpec::scripted();
    image_spec.forwarder_module = false;
    let image = kit
        .image(work.path(), "seccomp-peer", &image_spec)
        .expect("the scripted image needs no future forwarder behavior");
    let fixture = VmFixture::provision(&staging).expect("the VM fixture provisions");

    let control = GuestPeerControl::bind(VMADDR_PORT_ANY).expect("bind a kernel-assigned port");
    let guest_cid = cid(0x0440);
    let config = launch_config(
        &fixture,
        &image.rootfs,
        &work.path().join("run"),
        "seccomp-launch",
        control.port(),
    );
    let _scope = VmScope::create(&config);
    let vmm = CloudHypervisorVmm::new().with_binary(fixture.cloud_hypervisor_bin);
    let mut process = vmm.create(&config, guest_cid).await.expect("create boots a confined VMM");
    let vmm_pid = process.control.pid;
    let _kill = KillOnDrop(vmm_pid);
    let peer = control
        .accept_peer(guest_cid.get(), SCRIPTED_BOOT_BOUND)
        .expect("the guest dials the host control channel once it is running");

    let argv = proc_cmdline_args(vmm_pid);
    let cid_number = guest_cid.get();
    assert!(
        argv.iter().any(|arg| arg.contains(&format!("cid={cid_number}"))),
        "the hypervisor carries the leased CID {cid_number}: {argv:?}"
    );

    assert_every_thread_carries_the_launch_filter(vmm_pid, "at READY");

    // Traffic: drive host-to-guest connection requests until the guest has answered one, so frames
    // have crossed the VMM's vsock queues in both directions.
    let traffic_deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match drive_vsock_round_trip(cid_number) {
            Err(error) if error.raw_os_error() == Some(libc::ECONNRESET) => break,
            outcome => assert!(
                Instant::now() < traffic_deadline,
                "the guest at CID {cid_number} answers a host vsock connection request within \
                 30 s (last outcome: {outcome:?})"
            ),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        proc_cmdline_args(vmm_pid),
        argv,
        "the same Cloud Hypervisor process serves the allocation after traffic"
    );

    assert_every_thread_carries_the_launch_filter(vmm_pid, "after traffic");

    peer.power_off().expect("the guest acknowledges poweroff");
    assert!(
        ends_within(&mut process, Duration::from_secs(10)).await,
        "the VMM exits after the guest powers off"
    );
}
