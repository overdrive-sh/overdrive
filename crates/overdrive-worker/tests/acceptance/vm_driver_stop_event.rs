//! A `VmDriver` stop reports its own exit, and publishes the observed facts before it removes the
//! scope (feature `restart-history-across-replacement`, D13, D18; ADR-0439, ADR-0444; feature-delta
//! section 3.4c "Decided (D13)", Gate G-5 "Ordering"): every exit of a supervised execution,
//! including the one a `Driver::stop` causes, is reported as exactly one `ExitEvent`; `stop` awaits
//! the watcher's publication of the end's facts before `cleanup_driver_artifacts`, so the OOM
//! observation is read before the scope is removed.
//!
//! Driven through the real `VmDriver` over `SimVmm`, the production beacon intake and a
//! `VmHostState` double that records, at the instant the scope is removed, whether the end had been
//! published (`Driver::await_end_observed`). Oracle: the exit receiver and that record. Evidence
//! tier: layer 2, in-process, `host_pure` (the real-VMM variant of the order is the native-metal
//! case of V-17).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the exit receiver's events for the one allocation and
//! the publication state at scope removal.

#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::panic,
    reason = "acceptance bodies use exact diagnostics and real beacon fixtures"
)]

use futures::FutureExt as _;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use overdrive_core::SpiffeId;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::id::{AllocationId, NodeId};
use overdrive_core::traits::cgroup_accounting::CgroupAccounting;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, Driver, DriverPayload, Resources, VmPayload,
};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::traits::vm_host_state::{
    VmHostObservation, VmHostState, VmHostStateProbeError,
};
use overdrive_core::vm::config::{Gid, HostArch, KERNEL_MAGIC_WINDOW, VmConfinement, VmmIdentity};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
use overdrive_sim::{SimCgroupAccounting, SimCgroupFs, SimVmHostState, SimVmm};
use overdrive_worker::VmDriver;
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::vm_driver::VmHostLayout;
use tempfile::TempDir;
use tokio::sync::mpsc::error::TryRecvError;

use super::support::{BeaconHarness, GuestSession};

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
async fn started(tmp: &TempDir, name: &str) -> Started {
    started_with(
        tmp,
        name,
        SimClock::new(),
        Arc::new(SimCgroupAccounting::new()),
        Arc::new(SimVmHostState::new()),
    )
    .await
}

/// Everything a scenario reads of a started VM.
struct Started {
    driver: VmDriver,
    vmm: SimVmm,
    handle: AllocationHandle,
    guest: GuestSession,
    _wiring: GuestNetworkExecWiring,
}

/// As [`started`], with the driver's injected clock and cgroup accounting supplied by the caller.
async fn started_with(
    tmp: &TempDir,
    name: &str,
    driver_clock: SimClock,
    accounting: Arc<dyn CgroupAccounting>,
    host: Arc<dyn VmHostState>,
) -> Started {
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
        host,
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
    let guest = beacon.dial_ready(&assignment).await;
    let handle = start.await.expect("start joins").expect("READY admits the VM");
    Started { driver, vmm, handle, guest, _wiring: wiring }
}

/// The exit the watcher observed is published when `stop` removes the scope.
struct OrderProbe {
    inner: SimVmHostState,
    watched: std::sync::Mutex<Option<(VmDriver, AllocationHandle)>>,
    published_at_removal: std::sync::Mutex<Option<bool>>,
}

#[async_trait]
impl VmHostState for OrderProbe {
    async fn probe(&self) -> Result<(), VmHostStateProbeError> {
        self.inner.probe().await
    }

    async fn observe(&self) -> std::io::Result<VmHostObservation> {
        self.inner.observe().await
    }

    async fn kill_scope(&self, scope: &overdrive_core::cgroup::CgroupPath) -> std::io::Result<()> {
        let watched = self.watched.lock().expect("watched slot").clone();
        if let Some((driver, handle)) = watched {
            let published = driver.await_end_observed(&handle).now_or_never().is_some();
            let mut slot = self.published_at_removal.lock().expect("record");
            if slot.is_none() {
                *slot = Some(published);
            }
        }
        self.inner.kill_scope(scope).await
    }

    async fn discard_artifacts(&self, alloc: &AllocationId) -> std::io::Result<()> {
        self.inner.discard_artifacts(alloc).await
    }

    fn kind(&self) -> &'static str {
        "acceptance::OrderProbe"
    }
}

/// Given a started VM whose gate is released
/// When `Driver::stop` ends it
/// Then exactly one `ExitEvent` for the allocation is reported; at HEAD the stop emits none (the
/// watcher returns without sending for an `EndingInFlight` entry).
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
#[should_panic(expected = "a VmDriver stop emitted no exit event for the stop it caused")]
async fn a_stop_is_reported_as_exactly_one_exit_event() {
    let tmp = TempDir::new().expect("tempdir");
    let s = started(&tmp, "stop-event").await;
    let mut exits = s.driver.take_exit_receiver().expect("the exit receiver is taken once");
    s.driver.release_for_exit_emission(&s.handle).await;

    tokio::time::timeout(Duration::from_secs(5), s.driver.stop(&s.handle))
        .await
        .expect("the stop returns")
        .expect("the stop lands");
    let event = tokio::time::timeout(Duration::from_millis(500), exits.recv())
        .await
        .ok()
        .flatten()
        .expect("a VmDriver stop emitted no exit event for the stop it caused");
    assert_eq!(event.alloc, s.handle.alloc);
    yields().await;
    assert!(
        matches!(exits.try_recv(), Err(TryRecvError::Empty)),
        "a stop produced more than one exit event"
    );
    drop(s.guest);
    drop(s.vmm);
}

/// Given a started VM over a host state that records the publication state when its scope is removed
/// When `Driver::stop` ends it
/// Then the end's facts were published before the scope was removed. GUARD: this holds at HEAD under
/// the in-process schedule, where the watcher runs before `stop` reaches its cleanup; the contract
/// (`stop` awaits the publication, so no schedule can reorder it) is proven on the real VMM by the
/// native-metal case of V-17, and this test keeps the order from regressing in process.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
async fn a_stop_publishes_the_exit_before_it_removes_the_scope() {
    let tmp = TempDir::new().expect("tempdir");
    let probe = Arc::new(OrderProbe {
        inner: SimVmHostState::new(),
        watched: std::sync::Mutex::new(None),
        published_at_removal: std::sync::Mutex::new(None),
    });
    let s = started_with(
        &tmp,
        "stop-order",
        SimClock::new(),
        Arc::new(SimCgroupAccounting::new()),
        Arc::clone(&probe) as Arc<dyn VmHostState>,
    )
    .await;
    *probe.watched.lock().expect("watched slot") = Some((s.driver.clone(), s.handle.clone()));
    let _exits = s.driver.take_exit_receiver().expect("the exit receiver is taken once");
    s.driver.release_for_exit_emission(&s.handle).await;

    tokio::time::timeout(Duration::from_secs(5), s.driver.stop(&s.handle))
        .await
        .expect("the stop returns")
        .expect("the stop lands");
    let at_removal = *probe.published_at_removal.lock().expect("record");
    assert_eq!(
        at_removal,
        Some(true),
        "the exit was not published when the scope was removed on a stop: {at_removal:?}"
    );
    drop(s.guest);
}
