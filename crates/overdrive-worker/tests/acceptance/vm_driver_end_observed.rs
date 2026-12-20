//! The VM driver's end read is independent of the exit-event gate (feature
//! `guest-network-activation-bound`, ADR-0380 contract C-2, boundary scenario
//! "the exit read is independent of the gate").
//!
//! The shim's activation wait must learn that the VMM ended while the Running-confirmed gate is
//! still closed: the exit watcher parks at that gate after the guest report drains, and the shim
//! releases it only after activation. `Driver::await_end_observed` therefore resolves when the
//! watcher observed the end, without requiring or causing `release_for_exit_emission`, without
//! emitting, taking or reordering an `ExitEvent`, and without changing `status()`.
//!
//! Driven through the real `VmDriver` over `SimVmm` and the production beacon intake (the
//! established fixture of `netns_density_exec_release`): the VMM is killed at the `Vmm` port.
//! Oracle: the read's resolution, the exit receiver's emptiness, `status()`, and the exit event
//! that follows the gate's release. Evidence tier: layer 2, in-process, `host_pure`. The
//! real-VMM guest-placed variant of this obligation is reported as a fixture gap in
//! `docs/feature/guest-network-activation-bound/distill/test-scenarios.md` (T-14).

#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::panic,
    reason = "reasoned-pending acceptance bodies use exact diagnostics and real beacon fixtures"
)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;

use overdrive_core::SpiffeId;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::id::{AllocationId, NodeId};
use overdrive_core::traits::cgroup_accounting::{
    CgroupAccounting, CgroupAccountingError, CgroupAccountingProbeError,
};
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverPayload, EndObservation,
    ExitKind, ObservedExit, Resources, VmPayload,
};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::vm::config::{Gid, HostArch, KERNEL_MAGIC_WINDOW, VmConfinement, VmmIdentity};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
use overdrive_sim::{SimCgroupAccounting, SimCgroupFs, SimVmm};
use overdrive_worker::VmDriver;
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::vm_driver::VmHostLayout;
use tempfile::TempDir;
use tokio::sync::mpsc::error::TryRecvError;

use super::support::BeaconHarness;

fn probe_runner(board: &Arc<overdrive_worker::GuestListenerBoard>) -> Arc<ProbeRunner> {
    Arc::new(ProbeRunner::new(
        Arc::new(SimTcpProber::new()),
        Arc::new(SimHttpProber::new()),
        Arc::new(SimClock::new()),
        Arc::new(SimObservationStore::single_peer(NodeId::new("act-bound-end").expect("node id")))
            as Arc<dyn ObservationStore>,
        Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
        Arc::clone(board) as Arc<dyn overdrive_core::traits::GuestListenerReports>,
    ))
}

fn layout(tmp: &TempDir) -> VmHostLayout {
    let kernel = tmp.path().join("vmlinuz");
    let mut header = vec![0_u8; KERNEL_MAGIC_WINDOW];
    header[..4].copy_from_slice(b"\x7fELF");
    std::fs::write(&kernel, header).expect("stage kernel");
    std::fs::write(tmp.path().join("rootfs.img"), b"act-bound-rootfs").expect("stage rootfs");
    VmHostLayout {
        cgroup_root: tmp.path().join("cgroup"),
        run_dir_root: tmp.path().join("run"),
        clone_index_dir: tmp.path().join("clone-index"),
        clone_staging_dir: tmp.path().join("clone-staging"),
        arch: HostArch::X86_64,
        confinement: VmConfinement::confined(
            VmmIdentity { uid: 1000, gid: Gid::new(994), supplementary: vec![] },
            1024,
        ),
    }
}

fn spec(tmp: &TempDir, alloc: &AllocationId) -> AllocationSpec {
    AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: alloc.clone(),
        identity: SpiffeId::new("spiffe://overdrive.local/workload/act-bound").expect("SPIFFE ID"),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/bin/true".to_owned(),
            args: Vec::new(),
            kernel: tmp.path().join("vmlinuz"),
            rootfs: tmp.path().join("rootfs.img"),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        transport: Some(super::support::transport(
            "100.95.0.2".parse().expect("guest address"),
            "100.95.0.1".parse().expect("gateway"),
            0,
        )),
    }
}

async fn yields() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

/// Boots the real driver over `SimVmm`, starts `name` (the guest reports READY, so `start`
/// returns Running with the exit-event gate closed) and returns everything the scenarios read.
async fn started(
    tmp: &TempDir,
    name: &str,
) -> (VmDriver, SimVmm, AllocationHandle, GuestNetworkExecWiring) {
    started_with(tmp, name, SimClock::new(), Arc::new(SimCgroupAccounting::new())).await
}

/// As [`started`], with the driver's injected clock and cgroup accounting supplied by the caller.
async fn started_with(
    tmp: &TempDir,
    name: &str,
    driver_clock: SimClock,
    accounting: Arc<dyn CgroupAccounting>,
) -> (VmDriver, SimVmm, AllocationHandle, GuestNetworkExecWiring) {
    let wiring = GuestNetworkExecWiring::new(Arc::new(SimClock::new()));
    assert!(wiring.supervisor().open_after_boot());
    let vmm = SimVmm::new(Arc::new(SimClock::new()));
    let beacon = BeaconHarness::new(&vmm);
    let board = Arc::new(overdrive_worker::GuestListenerBoard::new());
    let driver = VmDriver::new(
        beacon.vmm(Arc::new(vmm.clone())),
        Arc::new(driver_clock),
        Arc::new(SimCgroupFs::new()),
        accounting,
        probe_runner(&board),
        wiring.gate(),
        layout(tmp),
        beacon.intake().await,
        board,
        None,
        Arc::new(overdrive_sim::SimVmHostState::new()),
        false,
    );
    let alloc = AllocationId::new(name).expect("allocation id");
    let assignment = spec(tmp, &alloc);
    let owned_driver = driver.clone();
    let owned_spec = assignment.clone();
    let start = tokio::spawn(async move {
        owned_driver
            .start(&owned_spec, &overdrive_sim::adapters::SimLaunchSupersession::new())
            .await
    });
    let _guest = beacon.dial_ready(&assignment).await;
    let handle = start.await.expect("start joins").expect("READY admits the VM");
    (driver, vmm, handle, wiring)
}

/// Cgroup-accounting double whose `memory.events` read never completes (a stalled cgroup
/// filesystem). Test support: it implements the existing port, nothing more.
struct StalledOomRead {
    entered: Arc<AtomicBool>,
}

#[async_trait]
impl CgroupAccounting for StalledOomRead {
    async fn oom_kill_count(&self, _path: &Path) -> Result<u64, CgroupAccountingError> {
        self.entered.store(true, Ordering::SeqCst);
        std::future::pending().await
    }

    async fn probe(&self) -> Result<(), CgroupAccountingProbeError> {
        Ok(())
    }

    fn kind(&self) -> &'static str {
        "acceptance::StalledOomRead"
    }
}

/// A VMM killed while the exit-event gate is closed resolves the end read at once: no exit event
/// was emitted, the gate was not released, and `status()` is unchanged. The exit event follows
/// only when the gate is released.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn the_end_of_the_vmm_is_observed_while_the_exit_gate_is_still_closed() {
    let tmp = TempDir::new().expect("tempdir");
    let (driver, vmm, handle, _wiring) = started(&tmp, "act-bound-end-observed").await;
    let mut exits = driver.take_exit_receiver().expect("the exit receiver is taken once");
    let status_before = driver.status(&handle).await.expect("status");
    assert_eq!(status_before, AllocationState::Running);

    let reader = {
        let driver = driver.clone();
        let handle = handle.clone();
        tokio::spawn(async move { driver.await_end_observed(&handle).await })
    };
    yields().await;
    assert!(!reader.is_finished(), "the VMM is up: its end is unresolved");

    assert!(vmm.kill(handle.pid.expect("the handle names the VMM")), "the VMM is killed");
    tokio::time::timeout(Duration::from_secs(1), reader)
        .await
        .expect("the end read resolves while the exit gate is closed")
        .expect("the read joins");
    yields().await;
    assert!(
        matches!(exits.try_recv(), Err(TryRecvError::Empty)),
        "no ExitEvent is emitted before the gate is released"
    );
    assert_eq!(
        driver.status(&handle).await.expect("status"),
        status_before,
        "the end read does not change status()"
    );

    driver.release_for_exit_emission(&handle).await;
    let event = tokio::time::timeout(Duration::from_secs(1), exits.recv())
        .await
        .expect("the exit event follows the gate's release")
        .expect("an exit event");
    assert_eq!(event.alloc, handle.alloc);
}

/// The read is a level: asked after the end was observed it resolves on its first poll, and for an
/// allocation the driver does not supervise (never started, stopped, reclaimed) it resolves on its
/// first poll too.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn the_end_read_is_a_level_and_resolves_for_an_unsupervised_allocation() {
    use futures::FutureExt;

    let tmp = TempDir::new().expect("tempdir");
    let (driver, vmm, handle, _wiring) = started(&tmp, "act-bound-end-level").await;
    assert!(vmm.kill(handle.pid.expect("the handle names the VMM")));
    tokio::time::timeout(Duration::from_secs(1), driver.await_end_observed(&handle))
        .await
        .expect("the end resolves");
    assert!(
        driver.await_end_observed(&handle).now_or_never().is_some(),
        "a level already true resolves on its first poll"
    );

    let stranger = AllocationHandle {
        alloc: AllocationId::new("act-bound-never-started").expect("id"),
        pid: None,
    };
    assert!(
        driver.await_end_observed(&stranger).now_or_never().is_some(),
        "an allocation the driver does not hold resolves on its first poll"
    );
}

/// A VMM that ends with no guest report while the cgroup's out-of-memory read never completes still
/// publishes its end once the 1 s read bound (on the injected clock) expires: the exit is
/// `Crashed` with no exit code, no out-of-memory facts, and the exit gate is still closed. Before
/// the bound the end is not published.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn a_stalled_oom_read_cannot_hold_the_end_of_the_vmm_past_one_second() {
    let tmp = TempDir::new().expect("tempdir");
    let clock = SimClock::new();
    let entered = Arc::new(AtomicBool::new(false));
    let (driver, vmm, handle, _wiring) = started_with(
        &tmp,
        "act-bound-end-stalled-oom",
        clock.clone(),
        Arc::new(StalledOomRead { entered: Arc::clone(&entered) }),
    )
    .await;
    let mut exits = driver.take_exit_receiver().expect("the exit receiver is taken once");

    let reader = {
        let driver = driver.clone();
        let handle = handle.clone();
        tokio::spawn(async move { driver.await_end_observed(&handle).await })
    };
    assert!(vmm.kill(handle.pid.expect("the handle names the VMM")), "the VMM is killed");

    // The watcher is parked in the stalled read, with the bound's timer registered, before time moves.
    for _ in 0..64 {
        if entered.load(Ordering::SeqCst) {
            break;
        }
        yields().await;
    }
    assert!(entered.load(Ordering::SeqCst), "the watcher reads the out-of-memory count");

    clock.tick(Duration::from_millis(999));
    yields().await;
    assert!(!reader.is_finished(), "before the 1 s bound the end is not published");

    clock.tick(Duration::from_millis(2));
    let end = tokio::time::timeout(Duration::from_secs(5), reader)
        .await
        .expect("the end is published once the read bound expires")
        .expect("the read joins");
    assert!(
        matches!(
            end,
            EndObservation::Exited(ObservedExit {
                kind: ExitKind::Crashed { exit_code: None, .. },
                oom: None,
            })
        ),
        "the stalled read yields no out-of-memory facts: {end:?}"
    );
    yields().await;
    assert!(
        matches!(exits.try_recv(), Err(TryRecvError::Empty)),
        "no ExitEvent is emitted while the gate is closed"
    );
}
