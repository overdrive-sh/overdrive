//! GH #295 — the guest transport through the action shim: EXEC only after
//! forwarding is Active (P6-S12, G-V2; the G-V3 rows `QuiescenceLatched`,
//! `ControlSessionPending` and a Retiring lease's refused activation), VMM
//! death and the pre-READY exit
//! (P6-S10, G-V4 rows 4/5, ATTR-TOKEN).
//!
//! Driven through the action shim's dispatch with the production guest-flow
//! owner (`HostSharedGuestNetworkOwner::with_flow_io` over `SimGuestFlowIo`),
//! the production `GuestAddressPool`, the production EXEC gate wiring and the
//! production `MtlsInterceptWorker` over `SimMtlsIntercept`. The driver is a
//! recording VM driver (the test's own `Driver` double at the driver port):
//! it reports READY at `start` and records the EXEC release hook. Faults enter
//! at driven ports only: the guest's control session and flows at the owner
//! seam, a VMM death at the seam (`vm_stop`), a pre-READY exit as the
//! driver's typed start failure. Quiescence in P6-S12 is a hold the test
//! takes through the owner's own `quiesce()` port (the test plays the
//! supervisor, which is the subject of `crate::shared_network_recovery_acceptance`).
//!
//! # Universe (port-exposed)
//!
//! The dispatch result; the recording driver's started specs and EXEC
//! releases; the owner's QPROJ-3 `flow_observation()` (CID phase, session,
//! held flows); the pool's QPROJ-2 `lease_observation()`; the seam's QPROJ-7
//! `socket_observation().closed_by_owner`; the allocation's status row.

#![allow(
    clippy::significant_drop_in_scrutinee,
    clippy::unnecessary_get_then_check,
    clippy::expect_used,
    clippy::panic,
    clippy::doc_markdown,
    clippy::too_many_lines,
    reason = "acceptance bodies fail at once on a broken precondition, naming it"
)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::guest_transport::dial::{GuestAllocationDial, GuestDialError};
use overdrive_core::guest_transport::wire::{ControlOpen, FlowId, FlowOrigin, FlowRequest};
use overdrive_core::guest_transport::{
    GUEST_NODE_GATEWAY, GUEST_NODE_PREFIX, GuestCid, GuestFlowPorts, LaunchToken, VsockListenPort,
};
use overdrive_core::id::{AllocationId, NodeId, SpiffeId, WorkloadId};
use overdrive_core::net::ListenPort;
use overdrive_core::reconcilers::{Action, TickContext};
use overdrive_core::traits::GuestAttachmentLease;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverPayload,
    DriverStartClass, DriverStartFailure, DriverType, EndObservation, LaunchSupersession,
    Resources, VmPayload, VmStartFailure,
};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::mtls_resolve::{MtlsResolution, MtlsResolve};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, ObservationStoreError,
};
use overdrive_core::vm::config::VsockPort;
use overdrive_dataplane::allocators::VipRange;
use overdrive_netlink::FibRouteType;
use overdrive_sim::adapters::ca::SimCa;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::{SimMtlsIntercept, SimMtlsResolve};
use overdrive_store_local::LocalIntentStore;
use parking_lot::Mutex;
use tempfile::TempDir;

use super::{
    AllocStateWire, MtlsInterceptLifecycle, ShimError, TransitionReason, TransitionSource,
    build_alloc_status_row, cleanup_restart_successor,
    dispatch_with_guest_network_provisioner_for_test, fail_closed_on_guest_network_activation,
    fail_closed_on_mtls_install_with_guest,
};
use crate::guest_network::flow_io::FlowListener;
use crate::guest_network::flow_io::sim::{SimEffectKind, SimGuestFlowIo};
use crate::guest_network::{
    CidPhase, GuestAddressPool, GuestConnKey, GuestFlowOwnerPorts, GuestNetworkError,
    GuestNetworkOperation, HostSharedGuestNetworkOwner, SharedGuestNetworkOwner,
};
use crate::shared_network_test_ports::worker_over;

use overdrive_testing::placement;

placement!(host_pure);

const LISTEN_PORT: u16 = 8080;
const DESTINATION: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 9), 443);
/// Bounded scheduler polls for the already-observable pre-activation state.
const ACTIVATION_PENDING_POLLS: usize = 256;

// ---------------------------------------------------------------------------
// The recording VM driver (the test's driver-port double)
// ---------------------------------------------------------------------------

/// How `start` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartScript {
    /// The guest reached READY.
    Ready,
    /// The hypervisor ended before the guest reported READY (the existing
    /// pre-READY VMM-exit start failure).
    ExitBeforeReady,
}

/// What the driver observes through the production ports at the moment its
/// `stop` runs (feature `operator-tcp-tunnel`, G-2): the allocation's lease
/// phase in the pool, the outcome of a tunnel dial of its declared port, and
/// its allocation row.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StopSample {
    alloc: AllocationId,
    lease: Option<GuestAttachmentLease>,
    /// `None`: the dial was still waiting for the guest when the probe gave up.
    dial: Option<Result<(), GuestDialError>>,
    row: Option<AllocState>,
}

/// The production ports the recording driver reads while it stops a VM.
struct StopProbe {
    pool: Arc<GuestAddressPool>,
    owner: Arc<HostSharedGuestNetworkOwner>,
    obs: Arc<dyn ObservationStore>,
}

struct RecordingVmDriver {
    script: Mutex<StartScript>,
    started: Mutex<Vec<AllocationSpec>>,
    exec_released: Mutex<Vec<AllocationId>>,
    stopped: Mutex<Vec<AllocationId>>,
    probe: OnceLock<StopProbe>,
    samples: Mutex<Vec<StopSample>>,
    /// Armed by a test: the next `start` makes the observation store refuse the
    /// next write (the allocation's `Running` row, which follows `start`).
    refuse_next_write: Mutex<Option<Arc<SimObservationStore>>>,
    /// Allocations whose VMM a test ended (the scripted end the exit watcher
    /// observes, independent of the exit-event gate).
    vmm_ended: Mutex<std::collections::BTreeSet<AllocationId>>,
    vmm_end_raised: tokio::sync::Notify,
    /// The exit facts a test scripted for an allocation's end; an allocation with
    /// none resolves `NotObserved` (a double has no scripted exit facts).
    ends: Mutex<std::collections::BTreeMap<AllocationId, EndObservation>>,
    /// Allocations the shim registered as running (`on_alloc_running`).
    running_hooks: Mutex<Vec<AllocationId>>,
}

impl RecordingVmDriver {
    fn new() -> Self {
        Self {
            script: Mutex::new(StartScript::Ready),
            started: Mutex::new(Vec::new()),
            exec_released: Mutex::new(Vec::new()),
            stopped: Mutex::new(Vec::new()),
            probe: OnceLock::new(),
            samples: Mutex::new(Vec::new()),
            refuse_next_write: Mutex::new(None),
            vmm_ended: Mutex::new(std::collections::BTreeSet::new()),
            vmm_end_raised: tokio::sync::Notify::new(),
            ends: Mutex::new(std::collections::BTreeMap::new()),
            running_hooks: Mutex::new(Vec::new()),
        }
    }

    /// The VMM of `alloc` ends (a test stimulus at the driver port).
    fn raise_vmm_end(&self, alloc: &AllocationId) {
        self.vmm_ended.lock().insert(alloc.clone());
        self.vmm_end_raised.notify_waiters();
    }

    /// What the end read of `alloc` resolves with once its VMM ends.
    fn script_end(&self, alloc: &AllocationId, end: EndObservation) {
        self.ends.lock().insert(alloc.clone(), end);
    }

    fn running_hooks(&self) -> Vec<AllocationId> {
        self.running_hooks.lock().clone()
    }

    fn samples(&self) -> Vec<StopSample> {
        self.samples.lock().clone()
    }

    /// The `StopSample` of the one stop of `alloc`, which must have happened.
    fn sample_of(&self, alloc: &AllocationId) -> StopSample {
        let samples = self.samples();
        let mut of_alloc = samples.iter().filter(|sample| &sample.alloc == alloc);
        let first = of_alloc.next().unwrap_or_else(|| panic!("the driver never stopped {alloc}"));
        assert!(of_alloc.next().is_none(), "the driver stopped {alloc} more than once");
        first.clone()
    }

    fn script(&self, script: StartScript) {
        *self.script.lock() = script;
    }

    fn started(&self) -> Vec<AllocationSpec> {
        self.started.lock().clone()
    }

    fn exec_released(&self) -> Vec<AllocationId> {
        self.exec_released.lock().clone()
    }
}

#[async_trait::async_trait]
impl Driver for RecordingVmDriver {
    /// Resolves once the VMM of `handle` ended, on its first poll if it
    /// already has.
    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        loop {
            let raised = self.vmm_end_raised.notified();
            tokio::pin!(raised);
            raised.as_mut().enable();
            if self.vmm_ended.lock().contains(&handle.alloc) {
                return self
                    .ends
                    .lock()
                    .get(&handle.alloc)
                    .cloned()
                    .unwrap_or(EndObservation::NotObserved);
            }
            raised.await;
        }
    }

    fn r#type(&self) -> DriverType {
        DriverType::Vm
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        _supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        self.started.lock().push(spec.clone());
        if let Some(store) = self.refuse_next_write.lock().take() {
            store.inject_write_failure(ObservationStoreError::Unreachable {
                peer: "nd295-stop-order-peer".to_owned(),
            });
        }
        match *self.script.lock() {
            StartScript::Ready => {
                Ok(AllocationHandle { alloc: spec.alloc.clone(), pid: Some(4242) })
            }
            StartScript::ExitBeforeReady => Err(DriverError::StartRejected {
                failure: DriverStartFailure {
                    class: DriverStartClass::Vm(VmStartFailure::GuestExitUnreported {
                        vmm_exit_code: None,
                        vmm_signal: Some(9),
                    }),
                    detail: "scripted: the VMM exited before READY".to_owned(),
                },
            }),
        }
    }

    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        self.exec_released.lock().push(handle.alloc.clone());
    }

    fn on_alloc_running(&self, spec: &AllocationSpec) {
        self.running_hooks.lock().push(spec.alloc.clone());
    }

    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
        self.stopped.lock().push(handle.alloc.clone());
        if let Some(probe) = self.probe.get() {
            let lease = probe
                .pool
                .lease_observation()
                .leases
                .get(&handle.alloc)
                .map(crate::guest_network::GuestLeaseView::state);
            let port = ListenPort::new(LISTEN_PORT).expect("non-zero listener port");
            // A dial held by a Retiring lease is refused at once; a dial of a
            // lease that is still Active parks on the guest's reply, so it is
            // bounded and dropped (the dial's cancellation contract).
            let dial = tokio::time::timeout(
                Duration::from_millis(1),
                probe.owner.dial_allocation(&handle.alloc, port),
            )
            .await
            .ok()
            .map(|outcome| outcome.map(|_| ()));
            let row = probe
                .obs
                .alloc_status_row(&handle.alloc)
                .await
                .expect("row readable")
                .map(|row| row.state);
            self.samples.lock().push(StopSample { alloc: handle.alloc.clone(), lease, dial, row });
        }
        Ok(())
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        Err(DriverError::NotFound { alloc: handle.alloc.clone() })
    }

    async fn resize(
        &self,
        _handle: &AllocationHandle,
        _resources: Resources,
    ) -> Result<(), DriverError> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The shim fixture
// ---------------------------------------------------------------------------

struct ShimFixture {
    clock: Arc<SimClock>,
    state: crate::AppState,
    driver: Arc<RecordingVmDriver>,
    owner: Arc<HostSharedGuestNetworkOwner>,
    io: Arc<SimGuestFlowIo>,
    pool: Arc<GuestAddressPool>,
    obs: Arc<SimObservationStore>,
    _wiring: GuestNetworkExecWiring,
    _tmp: TempDir,
}

impl ShimFixture {
    /// The production owner booted through its own driving ports
    /// (`probe_startup`, `converge_shared`: boot steps 1 and 9), the EXEC gate
    /// opened as `run_server` does after boot (`open_after_boot`), and an
    /// `AppState` over them.
    async fn build() -> Self {
        Self::build_registering(false).await
    }

    /// As [`Self::build`]; `lifecycle` registers the production
    /// `workload-lifecycle` reconciler so a convergence tick of a workload
    /// declared through the operator handlers drives the shim.
    async fn build_registering(lifecycle: bool) -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let clock = Arc::new(SimClock::new());
        let intercept = Arc::new(SimMtlsIntercept::new());
        let worker = worker_over(Arc::clone(&intercept), Arc::clone(&clock));
        worker.start_shared_owner().await.expect("the shared mTLS owner starts over the sim");
        let io = SimGuestFlowIo::new(0x0295_0612);
        io.auto_release(SimEffectKind::ProbeForwarder);
        let owner = Arc::new(HostSharedGuestNetworkOwner::with_flow_io(
            GuestFlowOwnerPorts {
                clock: clock.clone(),
                resolve: Arc::new(SimMtlsResolve::new(BTreeMap::new(), MtlsResolution::NonMesh))
                    as Arc<dyn MtlsResolve>,
                mtls: Arc::clone(&worker),
                vip_range: VipRange::default(),
                node_prefix: GUEST_NODE_PREFIX,
                gateway: GUEST_NODE_GATEWAY,
                stream_port: VsockListenPort::KernelAssigned,
                control_port: VsockListenPort::KernelAssigned,
            },
            Arc::clone(&io) as Arc<dyn crate::guest_network::flow_io::GuestFlowIo>,
        ));
        owner.probe_startup().await.expect("the owner's startup probe passes over the sim");
        owner.converge_shared().await.expect("the owner's boot convergence");
        io.settled().await;
        let wiring = GuestNetworkExecWiring::new(clock.clone());
        assert!(wiring.supervisor().open_after_boot(), "the EXEC gate opens after boot");
        let pool = Arc::new(GuestAddressPool::new(
            GUEST_NODE_PREFIX,
            GUEST_NODE_GATEWAY,
            Arc::new(SimEntropy::new(0x0295_0012)),
        ));
        let driver = Arc::new(RecordingVmDriver::new());

        let mut runtime =
            crate::reconciler_runtime::ReconcilerRuntime::new_with_redb_view_store_for_test(
                tmp.path(),
            )
            .expect("runtime");
        if lifecycle {
            runtime
                .register(crate::workload_lifecycle())
                .await
                .expect("register workload-lifecycle");
        } else {
            runtime.register(crate::noop_heartbeat()).await.expect("register reconciler");
        }
        let store_path = tmp.path().join("intent.redb");
        let store = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
        let obs_sim = Arc::new(SimObservationStore::single_peer(node_id()));
        let obs: Arc<dyn ObservationStore> = Arc::clone(&obs_sim) as Arc<dyn ObservationStore>;
        let allocator = crate::test_default_allocator(Arc::clone(&store) as Arc<dyn IntentStore>);
        let state = crate::AppState::new(
            store,
            store_path,
            obs,
            Arc::new(runtime),
            Arc::clone(&driver) as Arc<dyn Driver>,
            clock.clone(),
            Arc::new(SimDataplane::new()),
            Arc::new(SimCa::new(Arc::new(SimEntropy::new(295)))),
            Arc::new(crate::identity_mgr::IdentityMgr::new(None)),
            node_id(),
            allocator,
            crate::test_empty_listener_facts(),
            Ipv4Addr::LOCALHOST,
            worker,
            Arc::clone(&owner) as Arc<dyn SharedGuestNetworkOwner>,
            wiring.gate(),
            Arc::clone(&pool),
            false,
        );
        Self { clock, state, driver, owner, io, pool, obs: obs_sim, _wiring: wiring, _tmp: tmp }
    }

    #[allow(clippy::used_underscore_binding, reason = "the wiring is held for its gate's lifetime")]
    fn wiring_supervisor(&self) -> Arc<overdrive_core::guest_network::GuestNetworkExecSupervisor> {
        self._wiring.supervisor()
    }

    /// From here the driver samples the production ports each time it stops a
    /// VM ([`StopSample`]); the other tests leave it off.
    fn sample_stops(&self) {
        let probe = StopProbe {
            pool: Arc::clone(&self.pool),
            owner: Arc::clone(&self.owner),
            obs: Arc::clone(&self.state.obs),
        };
        assert!(self.driver.probe.set(probe).is_ok(), "the probe is set once");
    }

    fn tick() -> TickContext {
        let now = Instant::now();
        TickContext {
            now,
            now_unix: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_200)),
            tick: 1,
            deadline: now + Duration::from_secs(1),
        }
    }

    async fn dispatch(&self, action: Action) -> Result<(), ShimError> {
        Box::pin(dispatch_with_guest_network_provisioner_for_test(
            vec![action],
            &self.state,
            &Self::tick(),
            self.owner.as_ref(),
        ))
        .await
    }

    /// PORTS-CONFIG: the ports the owner's listeners bound at boot step 9;
    /// every connection key names them, never a number.
    fn flow_ports(&self) -> GuestFlowPorts {
        self.owner.flow_ports().expect("boot step 9's converge_shared bound the owner's listeners")
    }

    /// The lease the pool holds for `alloc`: its CID and launch token.
    fn lease(&self, alloc: &AllocationId) -> Option<(GuestCid, LaunchToken)> {
        self.pool.lease_observation().leases.get(alloc).map(|lease| {
            let launch = lease.launch().expect("a lease assign made is launched, never Reserved");
            (lease.cid(), launch)
        })
    }

    /// Wait until the concurrent start has provisioned and started the VM but
    /// cannot activate it because no control session exists. This uses the
    /// fixture's existing owner/driver/pool observations rather than the Sim
    /// seam's paused-time idle signal: the production activation retry is
    /// intentionally runnable while it waits for the session.
    async fn activation_pending(&self, alloc: &AllocationId) -> (GuestCid, LaunchToken) {
        for _ in 0..ACTIVATION_PENDING_POLLS {
            if let Some((cid, launch)) = self.lease(alloc) {
                let started = self.driver.started().iter().any(|spec| &spec.alloc == alloc);
                let exec_released = self.driver.exec_released().contains(alloc);
                let observed = self.owner.flow_observation().await;
                let pending = observed
                    .cids
                    .get(&cid)
                    .is_some_and(|cid| cid.phase == CidPhase::Provisioned && cid.session.is_none());
                if started && pending && !exec_released {
                    return (cid, launch);
                }
            }
            tokio::task::yield_now().await;
        }
        panic!(
            "the concurrent start did not reach session-pending activation within \
             {ACTIVATION_PENDING_POLLS} scheduler polls; lease={:?}, started={:?}, exec={:?}",
            self.lease(alloc),
            self.driver.started(),
            self.driver.exec_released(),
        );
    }

    /// The guest of `cid` opens its control session with `launch`.
    async fn open_control_session(&self, cid: GuestCid, launch: LaunchToken) {
        let key = GuestConnKey {
            listener: self.flow_ports().control(),
            peer_cid: cid,
            peer_port: VsockPort::new(49_100),
        };
        self.io.queue_connection(
            FlowListener::Control,
            key,
            Some(ControlOpen { launch }.encode().to_vec()),
            Some(launch),
        );
        self.io.settled().await;
    }

    /// The guest of `cid` opens a TCP flow to [`DESTINATION`] carrying
    /// `launch`; returns its connection key.
    async fn open_flow(&self, cid: GuestCid, launch: LaunchToken, peer_port: u32) -> GuestConnKey {
        self.io.set_route_type(*DESTINATION.ip(), FibRouteType::Unicast);
        let key = GuestConnKey {
            listener: self.flow_ports().stream(),
            peer_cid: cid,
            peer_port: VsockPort::new(peer_port),
        };
        let request = FlowRequest::TcpConnect {
            flow: FlowId::new(FlowOrigin::Guest, peer_port).expect("guest flow id"),
            destination: DESTINATION,
            launch,
        };
        self.io.queue_connection(
            FlowListener::Stream,
            key,
            Some(request.encode().to_vec()),
            Some(launch),
        );
        self.io.settled().await;
        key
    }

    async fn cid_phase(&self, cid: GuestCid) -> Option<CidPhase> {
        self.owner.flow_observation().await.cids.get(&cid).map(|observed| observed.phase)
    }
}

fn node_id() -> NodeId {
    NodeId::new("nd295-shim-node").expect("node id")
}

fn workload_id() -> WorkloadId {
    WorkloadId::new("nd295-shim-service").expect("workload id")
}

fn alloc_id(name: &str) -> AllocationId {
    AllocationId::new(name).expect("allocation id")
}

fn spec(name: &str) -> AllocationSpec {
    AllocationSpec {
        alloc: alloc_id(name),
        identity: SpiffeId::new("spiffe://overdrive.local/workload/nd295").expect("SPIFFE ID"),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/bin/true".to_owned(),
            args: Vec::new(),
            kernel: PathBuf::from("/nd295/kernel"),
            rootfs: PathBuf::from("/nd295/rootfs.ext4"),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        transport: None,
        declared_listeners: vec![overdrive_core::aggregate::Listener {
            protocol: overdrive_core::dataplane::Proto::Tcp,
            port: NonZeroU16::new(LISTEN_PORT).expect("non-zero listener port"),
        }],
    }
}

fn start(name: &str) -> Action {
    Action::StartAllocation {
        alloc_id: alloc_id(name),
        workload_id: workload_id(),
        node_id: node_id(),
        spec: spec(name),
        kind: WorkloadKind::Service,
    }
}

// ---------------------------------------------------------------------------
// P6-S12 — EXEC only after Active
// ---------------------------------------------------------------------------

/// P6-S12 — The workload command is released only after forwarding is Active
/// for the allocation; activation waits out quiescence and a pending control
/// session under the EXEC claim.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a recovery holds quiescence. When the allocation is started through
/// the shim, then it is leased and provisioned, the driver starts it with the
/// lease's transport (CID and launch token), and while the hold remains its
/// CID stays Provisioned and EXEC is not released. When the hold is restored
/// with no control session yet, then EXEC is still not released. When the
/// guest opens its control session with the live launch token, then the CID
/// becomes Active and EXEC is released exactly once.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn exec_is_released_only_after_the_allocation_is_active() {
    let fixture = ShimFixture::build().await;
    let (hold, _quiescence) = fixture.owner.quiesce().await;
    let name = "nd295-p6-s12";

    let (dispatched, ()) = tokio::join!(fixture.dispatch(start(name)), async {
        let (cid, launch) = fixture.activation_pending(&alloc_id(name)).await;
        let started = fixture.driver.started();
        assert_eq!(started.len(), 1, "the VM is started once");
        let transport = started[0].transport.as_ref().expect("the spec carries the transport");
        assert_eq!(
            (transport.cid(), transport.launch()),
            (cid, launch),
            "the lease's CID and token"
        );
        assert_eq!(
            fixture.cid_phase(cid).await,
            Some(CidPhase::Provisioned),
            "quiesced: not Active"
        );
        assert!(fixture.driver.exec_released().is_empty(), "no EXEC while quiesced");

        let restored = fixture.owner.restore(hold).await;
        assert_eq!(
            restored,
            Ok(crate::guest_network::ForwardingRestore::Reopened),
            "the owner's own hold is redeemed at its ledger and reopens at zero"
        );
        let (pending_cid, pending_launch) = fixture.activation_pending(&alloc_id(name)).await;
        assert_eq!((pending_cid, pending_launch), (cid, launch), "the pending lease is stable");
        assert_eq!(
            fixture.cid_phase(cid).await,
            Some(CidPhase::Provisioned),
            "no session: not Active"
        );
        assert!(fixture.driver.exec_released().is_empty(), "no EXEC before the session is live");

        fixture.open_control_session(cid, launch).await;
    });
    dispatched.expect("the start completes once activated");

    let (cid, _) = fixture.lease(&alloc_id(name)).expect("still leased");
    assert_eq!(fixture.cid_phase(cid).await, Some(CidPhase::Active));
    assert_eq!(fixture.driver.exec_released(), vec![alloc_id(name)], "EXEC released exactly once");
    fixture
        .dispatch(Action::StopAllocation { alloc_id: alloc_id(name), terminal: None })
        .await
        .expect("fixture cleanup tears down the active allocation");
}

/// P6-S12 (row 4) — An activation after teardown began never releases EXEC:
/// `activate` of a Retiring CID is refused and changes nothing.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given an Active allocation whose control session is live. When it is
/// stopped through the shim (teardown), then a later `activate` of its plan
/// is refused with `PostconditionMismatch { operation: ForwardingActivate }`,
/// the owner holds no CID for it, and no second EXEC is released.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_activation_after_teardown_is_refused_and_releases_no_exec() {
    let fixture = ShimFixture::build().await;
    let name = "nd295-p6-s12-row4";
    let (dispatched, ()) = tokio::join!(fixture.dispatch(start(name)), async {
        let (cid, launch) = fixture.activation_pending(&alloc_id(name)).await;
        fixture.open_control_session(cid, launch).await;
    });
    dispatched.expect("the start completes");
    let plan = fixture.pool.snapshot().remove(&alloc_id(name)).expect("the Admitted plan");
    let (cid, _) = fixture.lease(&alloc_id(name)).expect("leased");

    fixture
        .dispatch(Action::StopAllocation { alloc_id: alloc_id(name), terminal: None })
        .await
        .expect("the stop completes");
    let late =
        crate::guest_network::GuestNetworkProvisioner::activate(fixture.owner.as_ref(), &plan)
            .await;
    assert!(
        matches!(
            late,
            Err(GuestNetworkError::PostconditionMismatch {
                operation: GuestNetworkOperation::ForwardingActivate,
                ..
            })
        ),
        "a late activation of a torn-down CID is refused: {late:?}"
    );
    assert_eq!(fixture.cid_phase(cid).await, None, "the owner holds no CID for it");
    assert_eq!(fixture.driver.exec_released(), vec![alloc_id(name)], "no second EXEC");
}

// ---------------------------------------------------------------------------
// P6-S10 — VMM death and the pre-READY exit
// ---------------------------------------------------------------------------

/// P6-S10 — A VMM exit before READY is the existing non-terminal start
/// failure: no EXEC, the owner holds no CID for the allocation and its lease
/// is released.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given the driver's VMM exits before READY. When the allocation is started
/// through the shim, then no EXEC is released, the allocation's row is not
/// Running, the owner holds no CID for it, and the pool holds no lease for
/// it.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_vmm_exit_before_ready_releases_no_exec_and_no_lease_survives() {
    let fixture = ShimFixture::build().await;
    fixture.driver.script(StartScript::ExitBeforeReady);
    let name = "nd295-p6-s10-preready";

    let _non_terminal = fixture.dispatch(start(name)).await;

    assert!(fixture.driver.exec_released().is_empty(), "no EXEC after a pre-READY exit");
    let row = fixture.state.obs.alloc_status_row(&alloc_id(name)).await.expect("row readable");
    assert!(
        row.as_ref().is_none_or(|row| row.state != AllocState::Running),
        "a pre-READY exit is never Running: {row:?}"
    );
    assert!(fixture.lease(&alloc_id(name)).is_none(), "the lease is released after the VMM exited");
    assert!(
        fixture.owner.flow_observation().await.cids.values().all(|cid| cid.alloc != alloc_id(name)),
        "the owner holds no CID for the failed allocation"
    );
}

/// P6-S10 — A VMM death aborts every flow of its CID; after teardown a flow
/// request of the dead launch is closed unattributed and registers nothing.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given an Active allocation with a live control session and one paired
/// guest-opened flow. When its VMM dies, then the owner holds no flow of the
/// CID. When the allocation is stopped through the shim and a flow request
/// carrying the dead launch's token reaches the flow listener from its CID,
/// then the owner closes it, holds no CID and registers no flow for it.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_vmm_death_aborts_its_flows_and_a_stale_launch_flow_is_closed_unattributed() {
    let fixture = ShimFixture::build().await;
    let name = "nd295-p6-s10-death";
    let (dispatched, ()) = tokio::join!(fixture.dispatch(start(name)), async {
        let (cid, launch) = fixture.activation_pending(&alloc_id(name)).await;
        fixture.open_control_session(cid, launch).await;
    });
    dispatched.expect("the start completes");
    let (cid, launch) = fixture.lease(&alloc_id(name)).expect("leased");
    fixture.open_flow(cid, launch, 51_000).await;
    let flows = |observed: &crate::guest_network::GuestOwnerObservation| {
        observed.cids.get(&cid).map_or(0, |observed| observed.guest_flows.len())
    };
    assert_eq!(flows(&fixture.owner.flow_observation().await), 1, "precondition: one paired flow");

    fixture.io.vm_stop(cid);
    fixture.io.settled().await;
    assert_eq!(
        flows(&fixture.owner.flow_observation().await),
        0,
        "the VMM death aborts the CID's flows"
    );

    fixture
        .dispatch(Action::StopAllocation { alloc_id: alloc_id(name), terminal: None })
        .await
        .expect("the stop completes");
    let stale = fixture.open_flow(cid, launch, 51_001).await;
    let observed = fixture.owner.flow_observation().await;
    assert!(observed.cids.get(&cid).is_none(), "nothing registers for the torn-down CID");
    // conformance-lint: sim-arbiter-ok QPROJ-7 owner-seam socket arbiter (connections the owner closed), Tier-3 R5-16 / R5-41
    assert!(
        fixture.io.socket_observation().closed_by_owner.contains(&stale),
        "the stale launch's connection is closed by the owner"
    );
}

// ---------------------------------------------------------------------------
// G-2 / DD-11 — the lease retires before `driver.stop` in every stop arm
// ---------------------------------------------------------------------------
//
// Feature `operator-tcp-tunnel`, C6 step order: (1) retire the guest-network
// lease, (2) `driver.stop`, (3) teardown (owner abort, release), (4) the
// terminal row. The recording driver samples the production ports at the
// moment `stop` runs: the allocation's lease phase in the pool, the outcome
// of a tunnel dial of its declared port through the owner's
// `GuestAllocationDial`, and its allocation row. The arms are every
// `driver.stop` call site of the shim that holds a guest-network lease:
//
// | Arm | Driven through |
// |---|---|
// | `StopAllocation` | the shim's dispatch |
// | Running row write refused after `start` | the shim's dispatch, the observation store refusing the write |
// | `fail_closed_on_mtls_install_with_guest` | the arm itself, over the production owner and pool |
// | `fail_closed_on_guest_network_activation` | the arm itself |
// | `cleanup_restart_successor` | the arm itself |
// | `reclaim_guest_network`, `cleanup_restart_predecessor` | already retire first; the unchanged order is held by the last test of this section |

const RETIRE_BEFORE_STOP: &str = "retire the lease before driver.stop";

fn running_row(name: &str) -> AllocStatusRow {
    // No prior row exists at this key, so `dominating` yields `tick_floor + 1`;
    // the floor is 1 to land counter 2.
    build_alloc_status_row(
        alloc_id(name),
        workload_id(),
        node_id(),
        AllocState::Running,
        LogicalTimestamp::dominating(1, node_id(), None),
        Some(TransitionReason::Started),
        None,
        None,
        None,
        WorkloadKind::Service,
        Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        Some(Ipv4Addr::new(10, 42, 0, 2)),
        None,
    )
}

impl ShimFixture {
    /// Dispatches the start of `name` and opens its control session, so the
    /// allocation is Active with a Running row.
    async fn started(&self, name: &str) {
        let (dispatched, ()) = tokio::join!(self.dispatch(start(name)), async {
            let (cid, launch) = self.activation_pending(&alloc_id(name)).await;
            self.open_control_session(cid, launch).await;
        });
        dispatched.expect("the start completes");
    }

    /// An Admitted, provisioned lease for `name` declaring the tunnel port, and
    /// its Running row in the observation store: the state a fail-closed arm
    /// or a restart's unwind starts from.
    async fn leased_and_running(&self, name: &str) -> (AllocStatusRow, AllocationHandle) {
        let port = ListenPort::new(LISTEN_PORT).expect("non-zero listener port");
        let plan = self
            .pool
            .assign(alloc_id(name), &[port], self.flow_ports())
            .expect("the pool admits the lease");
        crate::guest_network::GuestNetworkProvisioner::provision(self.owner.as_ref(), &plan)
            .await
            .expect("provision registers the CID");
        let row = running_row(name);
        self.state
            .obs
            .write_alloc_lifecycle(row.clone(), TransitionSource::Reconciler)
            .await
            .expect("the Running row is written");
        (row, AllocationHandle { alloc: alloc_id(name), pid: Some(4242) })
    }

    fn guest_network(
        &self,
    ) -> (
        &dyn crate::guest_network::GuestNetworkProvisioner,
        &GuestAddressPool,
        Option<overdrive_core::guest_transport::GuestFlowPorts>,
    ) {
        (self.owner.as_ref(), self.pool.as_ref(), self.state.guest_flow_ports.get().copied())
    }

    /// The oracle of G-2: what the driver saw at the moment it stopped `name`.
    fn assert_lease_retired_before_the_vm_was_stopped(&self, name: &str, arm: &str) {
        let sample = self.driver.sample_of(&alloc_id(name));
        assert_eq!(
            sample.lease,
            Some(GuestAttachmentLease::Retiring),
            "{arm}: {RETIRE_BEFORE_STOP}: the lease was {:?} when the driver stopped the VM",
            sample.lease
        );
        assert_eq!(
            sample.dial,
            Some(Err(GuestDialError::NotServing)),
            "{arm}: a tunnel dial while the instance stops is NotServing, not {:?}",
            sample.dial
        );
    }
}

/// G-2 / DD-11 / C6 step 1: `StopAllocation` retires the allocation's lease
/// before `driver.stop` runs, so a tunnel dial during the stop is `NotServing`.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given an Active allocation with a live control session and a Running row.
/// When it is stopped through the shim, then at the moment the driver stops
/// the VM its lease is Retiring and a dial of its declared port is answered
/// `NotServing`.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn stop_allocation_retires_the_lease_before_the_driver_stops_the_vm() {
    let fixture = ShimFixture::build().await;
    fixture.sample_stops();
    let name = "nd295-g2-stop";
    fixture.started(name).await;

    fixture
        .dispatch(Action::StopAllocation { alloc_id: alloc_id(name), terminal: None })
        .await
        .expect("the stop completes");

    fixture.assert_lease_retired_before_the_vm_was_stopped(name, "StopAllocation");
}

/// G-2 / C6 steps 2 to 4 are unchanged: the driver stops the VM while the
/// allocation's row is still Running, and only after it do teardown, release
/// and the terminal row follow: the lease is released, the owner holds no CID
/// for it, and the row is Terminated.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn stop_allocation_keeps_the_teardown_release_and_terminal_row_order() {
    let fixture = ShimFixture::build().await;
    fixture.sample_stops();
    let name = "nd295-g2-order";
    fixture.started(name).await;
    let (cid, _) = fixture.lease(&alloc_id(name)).expect("leased");

    fixture
        .dispatch(Action::StopAllocation { alloc_id: alloc_id(name), terminal: None })
        .await
        .expect("the stop completes");

    let sample = fixture.driver.sample_of(&alloc_id(name));
    assert_eq!(sample.row, Some(AllocState::Running), "the terminal row follows the VM stop");
    assert_eq!(fixture.driver.stopped.lock().clone(), vec![alloc_id(name)], "one stop");
    assert!(fixture.lease(&alloc_id(name)).is_none(), "the lease is released");
    assert_eq!(fixture.cid_phase(cid).await, None, "the owner holds no CID for it");
    let row = fixture.state.obs.alloc_status_row(&alloc_id(name)).await.expect("row readable");
    assert_eq!(row.map(|row| row.state), Some(AllocState::Terminated));
}

/// G-2 / DD-11: the arm that stops the VM when the `Running` row write is
/// refused (the VM was started, so it is torn down) also retires the lease
/// first.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_refused_running_row_write_retires_the_lease_before_the_vm_is_stopped() {
    let fixture = ShimFixture::build().await;
    fixture.sample_stops();
    *fixture.driver.refuse_next_write.lock() = Some(Arc::clone(&fixture.obs));
    let name = "nd295-g2-running-write";

    let outcome = fixture.dispatch(start(name)).await;

    assert!(outcome.is_err(), "the refused write is the dispatch's outcome: {outcome:?}");
    fixture.assert_lease_retired_before_the_vm_was_stopped(name, "refused Running write");
}

/// G-2 / DD-11: the fail-closed arm of a refused mTLS install stops the VM
/// only after the lease is retired.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_failed_mtls_install_retires_the_lease_before_the_vm_is_stopped() {
    let fixture = ShimFixture::build().await;
    fixture.sample_stops();
    let name = "nd295-g2-mtls";
    let (row, handle) = fixture.leased_and_running(name).await;
    let (bus, _events) = tokio::sync::broadcast::channel(16);
    let cause =
        overdrive_worker::mtls_intercept_worker::MtlsInterceptInstallError::GenerationExhausted {
            next: u64::MAX,
        };

    fail_closed_on_mtls_install_with_guest(
        fixture.driver.as_ref(),
        &fixture.state.mtls_worker as &dyn MtlsInterceptLifecycle,
        Some(fixture.guest_network()),
        fixture.state.vm_host_state.as_ref(),
        fixture.state.obs.as_ref(),
        &bus,
        &ShimFixture::tick(),
        &row,
        AllocStateWire::Running,
        Some(&handle),
        &cause,
    )
    .await
    .expect("the fail-closed arm completes");

    fixture.assert_lease_retired_before_the_vm_was_stopped(name, "fail-closed mTLS install");
}

/// G-2 / DD-11: the fail-closed arm of a refused guest-network activation
/// stops the VM only after the lease is retired.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_refused_activation_retires_the_lease_before_the_vm_is_stopped() {
    let fixture = ShimFixture::build().await;
    fixture.sample_stops();
    let name = "nd295-g2-activation";
    let (row, handle) = fixture.leased_and_running(name).await;
    let (bus, _events) = tokio::sync::broadcast::channel(16);
    let cause = ShimError::GuestNetwork(GuestNetworkError::Io {
        operation: GuestNetworkOperation::ForwardingActivate,
        source: std::io::Error::other("scripted: the activation was refused"),
    });

    fail_closed_on_guest_network_activation(
        fixture.driver.as_ref(),
        &fixture.state.mtls_worker as &dyn MtlsInterceptLifecycle,
        fixture.guest_network(),
        fixture.state.vm_host_state.as_ref(),
        fixture.state.obs.as_ref(),
        &bus,
        &ShimFixture::tick(),
        &row,
        Some(&handle),
        &cause,
    )
    .await
    .expect("the fail-closed arm completes");

    fixture.assert_lease_retired_before_the_vm_was_stopped(name, "fail-closed activation");
}

/// G-2 / DD-11: unwinding a restart's successor that did not reach Running
/// stops its VM only after its lease is retired.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_restart_successors_unwind_retires_the_lease_before_the_vm_is_stopped() {
    let fixture = ShimFixture::build().await;
    fixture.sample_stops();
    let name = "nd295-g2-successor";
    let (_row, handle) = fixture.leased_and_running(name).await;

    cleanup_restart_successor(
        Some((fixture.driver.as_ref(), &handle)),
        &fixture.state.mtls_worker as &dyn MtlsInterceptLifecycle,
        &alloc_id(name),
        Some(fixture.guest_network()),
        fixture.state.vm_host_state.as_ref(),
    )
    .await
    .expect("the unwind completes");

    fixture.assert_lease_retired_before_the_vm_was_stopped(name, "restart successor unwind");
}

/// The bound on the activation attempt (feature `guest-network-activation-bound`).
mod bound;

/// The typed ends of the attempt and the precedence of its select.
mod typed;
