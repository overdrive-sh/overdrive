//! The VM driver's end read over a REAL hypervisor, with the exit-event gate closed (feature
//! `guest-network-activation-bound`, ADR-0380 contract C-2; obligation T-14 of
//! `docs/feature/guest-network-activation-bound/distill/test-scenarios.md`).
//!
//! The lower-tier complement is `overdrive-worker`
//! `acceptance::vm_driver_end_observed` (real `VmDriver` over `SimVmm`). What `SimVmm` cannot
//! show, and this file does: the real vsock reset gives the guest-report beacon the EOF that
//! `drain_guest_report` waits for, the real reaper feeds the driver's exit watch, and the exit
//! ordering of a real process is the one the activation wait will see.
//!
//! No hung-guest fixture is needed. The test builds `VmDriver` directly over `CloudHypervisorVmm`
//! (no `serve`, no shim), so nothing calls `release_for_exit_emission`: the exit gate stays closed
//! by construction, and the stock guest only has to report READY. Everything the driver is
//! composed from is public API: the node setup `compose_vm_driver` performs (the cgroup slices,
//! the clone-staging root's confined-identity posture) is repeated here as test setup.
//!
//! Driving path: `VmDriver::start` over the real VMM (the stock guest reports READY, so the
//! allocation is Running with the gate closed) -> `Driver::await_end_observed` parked -> the
//! hypervisor process is SIGKILLed. Oracle: the read's resolution within a bound, the exit
//! receiver's emptiness (`TryRecvError::Empty`), `status()`, and the exit event that follows the
//! gate's release. Evidence tier: layer 3, example-only, guest-placed (never `native_launcher`).
//! Contract shape: pure-function.
//!
//! PENDING: the test function is gated off until `Driver::await_end_observed` exists (ADR-0380
//! C-2), because its body names that method; the trait has no way to carry a `should_panic` body
//! over a method that does not compile. The fixture below compiles today. The work that adds the
//! method removes the one gate line on the test and nothing else. Semantic RED once active, before
//! any production change beyond the method's addition: "the end read resolves while the exit gate
//! is closed" (the read stays parked, because the observed end is what resolves it).
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]
#![allow(
    dead_code,
    reason = "the fixture is used only by the pending test, which the gate below keeps out of the build until Driver::await_end_observed exists"
)]
#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use overdrive_core::SpiffeId;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::guest_transport::{
    GUEST_CID_BASE, GUEST_FLOW_CONTROL_PORT, GUEST_FLOW_STREAM_PORT, GUEST_NODE_GATEWAY, GuestCid,
    GuestFlowPorts, GuestTransportAssignment, LaunchToken, NodeVsockPortConfig,
};
use overdrive_core::id::{AllocationId, NodeId};
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, Driver, DriverPayload, Resources, VmPayload,
};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::traits::vmm::Vmm;
use overdrive_core::vm::config::{
    Gid, HostArch, OVERDRIVE_VMM_UID, VmConfinement, VmmIdentity, clone_index_dir,
    clone_staging_dir,
};
use overdrive_host::{
    CloudHypervisorVmm, RealCgroupAccounting, RealCgroupFs, RealVmHostState, SystemClock,
    VsockBeaconIo,
};
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
use overdrive_testing::vm_fixture::{VmFixture, default_staging_root};
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::vm_driver::VmHostLayout;
use overdrive_worker::{BeaconIntake, CgroupManager, GuestListenerBoard, VmDriver};
use tempfile::TempDir;

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const VM_RUN_ROOT: &str = "/run/overdrive/vm";
/// The confined hypervisor group `compose_vm_driver` runs the VMM under (a private constant there,
/// numerically the confined uid's twin).
const CONFINED_GID: u32 = 4_200;
/// `compose_vm_driver`'s `RLIMIT_NOFILE` cap for the confined hypervisor.
const CONFINED_RLIMIT_NOFILE: u64 = 256;
/// The traverse-only mode of the clone-staging root (`0710`).
const STAGING_MODE: u32 = 0o710;

/// A started real VM: the driver, its handle, and what must outlive them.
struct RunningVm {
    driver: VmDriver,
    handle: AllocationHandle,
    _data: TempDir,
    _wiring: GuestNetworkExecWiring,
}

/// Node setup `compose_vm_driver` performs before it builds the driver, repeated as test setup:
/// the control-plane and workloads cgroup slices with their controllers, and the clone-staging
/// root with the confined-identity traverse posture.
async fn node_setup(data_dir: &Path) -> VmHostLayout {
    let root = PathBuf::from(CGROUP_ROOT);
    overdrive_control_plane::cgroup_manager::create_and_enrol_control_plane_slice_at(
        &root,
        std::process::id(),
    )
    .expect("the control-plane slice is created and enrolled");
    CgroupManager::new(root.clone(), Arc::new(RealCgroupFs::new()))
        .create_workloads_slice_with_controllers()
        .await
        .expect("the workloads slice delegates its controllers");

    let staging = clone_staging_dir(data_dir);
    let parent = staging.parent().expect("the staging root has a parent").to_path_buf();
    std::fs::create_dir_all(&staging).expect("create the clone-staging root");
    for path in [&parent, &staging] {
        std::os::unix::fs::chown(path, Some(0), Some(CONFINED_GID)).expect("chown the staging root");
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(STAGING_MODE))
            .expect("chmod the staging root");
    }
    let kvm_gid = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/dev/kvm").expect("/dev/kvm is present").gid()
    };
    VmHostLayout {
        cgroup_root: root,
        run_dir_root: PathBuf::from(VM_RUN_ROOT),
        clone_index_dir: clone_index_dir(data_dir),
        clone_staging_dir: staging,
        arch: if cfg!(target_arch = "aarch64") { HostArch::Aarch64 } else { HostArch::X86_64 },
        confinement: VmConfinement::confined(
            VmmIdentity {
                uid: OVERDRIVE_VMM_UID,
                gid: Gid::new(CONFINED_GID),
                supplementary: vec![Gid::new(kvm_gid)],
            },
            CONFINED_RLIMIT_NOFILE,
        ),
    }
}

fn probe_runner(board: &Arc<GuestListenerBoard>) -> Arc<ProbeRunner> {
    Arc::new(ProbeRunner::new(
        Arc::new(SimTcpProber::new()),
        Arc::new(SimHttpProber::new()),
        Arc::new(SystemClock),
        Arc::new(SimObservationStore::single_peer(
            NodeId::new("end-observed-real").expect("node id"),
            0,
        )) as Arc<dyn ObservationStore>,
        Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
        Arc::clone(board) as Arc<dyn overdrive_core::traits::GuestListenerReports>,
    ))
}

fn spec(fixture: &VmFixture, alloc: &AllocationId) -> AllocationSpec {
    let ports = GuestFlowPorts::new(GUEST_FLOW_STREAM_PORT, GUEST_FLOW_CONTROL_PORT)
        .expect("two distinct ports above the reserved range");
    AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: alloc.clone(),
        identity: SpiffeId::new("spiffe://overdrive.local/workload/end-observed")
            .expect("SPIFFE ID"),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/sbin/true".to_owned(),
            args: Vec::new(),
            kernel: fixture.kernel_path.clone(),
            rootfs: fixture.rootfs_path.clone(),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        transport: Some(GuestTransportAssignment::new(
            "100.95.0.2".parse().expect("guest address"),
            GUEST_NODE_GATEWAY,
            GuestCid::new(GUEST_CID_BASE).expect("a CID in the guest range"),
            LaunchToken::from_bytes([0x5a; 16]).expect("non-zero launch token"),
            ports,
        )),
    }
}

/// Builds `VmDriver` over the real hypervisor and starts one allocation: the stock guest reports
/// READY, so `start` returns Running with the exit-event gate closed (nothing here, and no shim,
/// calls `release_for_exit_emission`).
async fn start_real_vm(fixture: &VmFixture, name: &str) -> RunningVm {
    let data = tempfile::Builder::new()
        .prefix("end-observed-")
        .tempdir_in(default_staging_root())
        .expect("data directory on the reflink-capable staging root");
    let layout = node_setup(data.path()).await;

    let vmm: Arc<dyn Vmm> = Arc::new(CloudHypervisorVmm::new());
    vmm.probe().await.expect("the hypervisor probe passes on this host");
    let wiring = GuestNetworkExecWiring::new(Arc::new(SystemClock));
    assert!(wiring.supervisor().open_after_boot());
    let board = Arc::new(GuestListenerBoard::new());
    let beacon =
        BeaconIntake::bind(Arc::new(VsockBeaconIo::new()), NodeVsockPortConfig::default().beacon())
            .await
            .expect("the beacon intake binds");
    let host_state = Arc::new(RealVmHostState::new(
        PathBuf::from(CGROUP_ROOT),
        PathBuf::from(VM_RUN_ROOT),
        clone_index_dir(data.path()),
    ));
    let driver = VmDriver::new(
        vmm,
        Arc::new(SystemClock),
        Arc::new(RealCgroupFs::new()),
        Arc::new(RealCgroupAccounting::new()),
        probe_runner(&board),
        wiring.gate(),
        layout,
        beacon,
        board,
        None,
        host_state,
        false,
    );
    let alloc = AllocationId::new(name).expect("allocation id");
    let handle = tokio::time::timeout(
        Duration::from_secs(120),
        driver.start(&spec(fixture, &alloc), &overdrive_sim::adapters::SimLaunchSupersession::new()),
    )
    .await
    .expect("the stock guest reports READY within the launch bound")
    .expect("READY admits the VM");
    RunningVm { driver, handle, _data: data, _wiring: wiring }
}

/// A real hypervisor killed while the exit-event gate is closed resolves the end read: the guest
/// report's beacon sees the real vsock reset, the real reaper feeds the exit watch, and the read
/// resolves without the gate being released, an `ExitEvent` emitted, or `status()` changing. The
/// exit event follows only when the gate is released.
/// CONTRACT_SHAPE: pure-function.
// pending-owner-api: Driver::await_end_observed (ADR-0380 contract C-2). The work that adds the
// method removes the next line and nothing else.
#[cfg(any())]
#[overdrive_testing::overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial_test::serial(cgroup)]
async fn the_end_of_a_real_vmm_is_observed_while_the_exit_gate_is_still_closed() {
    let fixture = VmFixture::provision(&default_staging_root()).expect("fixture");
    let vm = start_real_vm(&fixture, "end-observed-real").await;
    let mut exits = vm.driver.take_exit_receiver().expect("the exit receiver is taken once");
    let status_before = vm.driver.status(&vm.handle).await.expect("status");
    assert_eq!(status_before, overdrive_core::traits::driver::AllocationState::Running);

    let reader = {
        let driver = vm.driver.clone();
        let handle = vm.handle.clone();
        tokio::spawn(async move { driver.await_end_observed(&handle).await })
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!reader.is_finished(), "the VMM is up: its end is unresolved");

    let pid = vm.handle.pid.expect("the handle names the VMM");
    let killed = std::process::Command::new("kill").arg("-KILL").arg(pid.to_string()).status().expect("kill");
    assert!(killed.success(), "kill -KILL {pid} must succeed");
    tokio::time::timeout(Duration::from_secs(30), reader)
        .await
        .expect("the end read resolves while the exit gate is closed")
        .expect("the read joins");
    assert!(
        matches!(exits.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty)),
        "no ExitEvent is emitted before the gate is released"
    );
    assert_eq!(
        vm.driver.status(&vm.handle).await.expect("status"),
        status_before,
        "the end read does not change status()"
    );

    vm.driver.release_for_exit_emission(&vm.handle).await;
    let event = tokio::time::timeout(Duration::from_secs(30), exits.recv())
        .await
        .expect("the exit event follows the gate's release")
        .expect("an exit event");
    assert_eq!(event.alloc, vm.handle.alloc);
}
