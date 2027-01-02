// conformance-lint: pending-owner-api AllocStatusResponse.terminations and .placement_refusals (feature-delta section 3.3), WorkloadHead.incarnation (ADR-0437), TerminationRecord.stop_intent, TransitionReason::LaunchDispositionLost and ExecutionLost, Action::EndLaunch and Action::WithdrawStopIntent (sections 3.1, 3.3, 3.4a, 3.4d, 3.4g); the DELIVER step that adds the last of them removes this gate and the marker, and the first step that wires the planner marks every run still diverging `#[should_panic(expected = "<semantic RED from a real run>")]`
#![cfg(any())]
//! Quint conformance driver for `specs/quint/termination-history` (feature
//! `restart-history-across-replacement`; feature-delta sections 3.6 and "Formal protocol model").
//!
//! Spec: `th_conf_main` of `termination_history.qnt` (`REC = true`, `RET = 2`, `MAXORD = 5`,
//! `MAXC = 4`, `MAXREF = 2`, `MAXREC = 5`, `MAXINC = 3`). The driver drives the PRODUCTION owner:
//! `ReconcilerRuntime` ticks over the real `workload-lifecycle`, `service-lifecycle` and
//! `vm-reclamation` reconcilers, the real action shim, the production exit observer, the handlers for
//! submit, stop and delete, the boot reclamation (`vm_reclamation_boot::converge`) and the completion
//! executor. Faults and scripts enter only at driven ports: `SimDriver`, `SimVmHostState`,
//! `SimObservationStore` fault injection, the guest-address pool, the intent store (the test-local
//! `FaultIntent` decorator) and the injected `SimClock`.
//!
//! Lane: `integration-tests` (it spawns the quint CLI through quint-connect).
//!
//! # The execution model of the driver (README "Execution model", units of work)
//!
//! One tick of `run_convergence_tick` is one evaluation: hydrate, plan, persist the View, dispatch.
//! The spec splits a tick's dispatch at the points a `Crash` or a failure can fall between, so the
//! driver pauses the dispatched arm at the same points, with gates at the DRIVEN PORTS it owns:
//!
//! * `FaultIntent` (the node's intent store) parks the arm at each write of a `stopping/` key: the
//!   first write is `RecordIntent` (a probe kill's `record`, or any other destroyer's `commit`), the
//!   second write of a probe kill is `CommitIntent`. The release carries the fault: `ok = false`
//!   fails that write.
//! * `ScopedDriver` (the node's `Driver`) parks the arm at `Driver::stop`: the release is
//!   `DestroyRunning` (or the cleanup of `EndLaunch`, or the fail-closed helper's effects); `ok =
//!   false` fails the destroying effects after `Driver::stop` ran, `clean = false` leaves the host
//!   surfaces standing.
//!
//! An evaluation that does not reach a gate runs to completion (the mint modes, a planner that emits
//! nothing). A gate the model does not enable is never released: an action the spec enables while the
//! arm is not at the matching gate fails the step by name.
//!
//! | spec action | production |
//! |---|---|
//! | `init` | fresh node and `serve`-shaped composition, boot reclamation, `submit_workload` of a Service |
//! | `Evaluate(none)` | `run_convergence_tick` of `workload-lifecycle`, the launch parked (`SimDriver::park_next_start`) |
//! | `Evaluate(direct)` | the same tick with `SimDriver::script_next_start_rejection`: the first row is a terminal `Failed` |
//! | `Evaluate(c2)` | the same tick with a row-write failure scripted on the observation store, then a process crash (View written, no row) |
//! | `Evaluate(pending)` | the tick over a stuck `Pending` current: `Action::EndLaunch`, parked at the first `launch` intent write |
//! | `Evaluate(stop)` | the tick over a `Running` current owed a stop: `Action::StopAllocation`, parked at its first intent write or at `Driver::stop` over a standing intent |
//! | `Evaluate(kill)` | `run_convergence_tick` of `service-lifecycle` over a failing liveness result: the probe kill's `record` |
//! | `SetIntent(Stopped)`, `SetIntent(Withdrawn)` | `handlers::stop_workload`; the withdrawal of the workload's declared intent (the operator's withdraw) |
//! | `Refuse` | the tick with the guest-address pool filled to its cap through its own admission |
//! | `Launch(ord, ok)` | release the parked launch, scripted accepted or rejected |
//! | `DispatchReturnsErr(ord, recorded)` | release the parked launch rejected with the end write failing at the failing site; `recorded = false` also fails the site's intent commit |
//! | `EndLaunch(ord, ok)` | release the parked `EndLaunch` arm; `ok = false` fails its cleanup |
//! | `RecordIntent(ord, cause, ok)` | release the arm's first intent write; `ok = false` fails it |
//! | `CommitIntent(ord, ok)` | release the probe kill's second intent write |
//! | `WithdrawIntent(ord)` | the `service-lifecycle` tick that emits `Action::WithdrawStopIntent` and its shim arm |
//! | `DestroyRunning(ord, ok, clean)` | release the arm at `Driver::stop` |
//! | `ObserverWrite(ord, kind, ok, clean)` | the exit observer fed the execution's exit event (the stop's own, or a natural exit `kind`), with an observation-store write fault for `ok = false`; a retry is the same action after the injected clock passes the round's deadline |
//! | `BackoffElapses` | `SimClock::tick` past the pacing deadline, then the next tick |
//! | `EndBy(ord, "reclaim", confirmed)` | the `vm-reclamation` tick over a scope that is present |
//! | `FailClosedStop(ord, recorded, clean)` | the activation failing over a `Running` row: the Start arm's fail-closed helper |
//! | `ReclaimLost(ord)` | the `vm-reclamation` tick over a scope that is absent |
//! | `Restamp(ord)` | a second exit event for an allocation whose row ended, through the observer |
//! | `Crash` | the process runtime is dropped: its tasks, the parked arm and the observer's retained event die with it; stores, View and clock survive |
//! | `Boot` | a new runtime over the same stores, then `vm_reclamation_boot::converge` |
//! | `DeleteBegin`, `Redeclare` | `handlers::delete_workload`, `handlers::submit_workload` |
//! | `DeleteComplete` | the `workload-lifecycle` tick whose plan is `Action::CompleteWorkloadDeletion`, its executor stopped before the history reclaim (the reclaim fails at the intent-store handle) |
//! | `ReclaimHistory` | the completion executor's reclaim (`retire_workload_history`) re-asked through the boot step, with the reclaim failure lifted |
//! | `AppendRec`, `RetireFirst` | hazard-only actions (`recordInSeparateStep`, `deleteBeforeTransaction`): enabled only when the main's `OFF` set names a hazard, which `th_conf_main` never does; the driver fails the step by name |
//!
//! # Projection (feature-delta section 3.6; accessor per model variable)
//!
//! `rows` = `ObservationStore::alloc_status_rows()` filtered to the workload (`.ordinal`, `.state`);
//! `recs` = `ObservationStore::workload_terminations(&WorkloadId, head incarnation)` (`.ordinal`);
//! `refCnt`, `lastRefShown` = `AllocStatusResponse.placement_refusals` from `handlers::alloc_status`;
//! `phase`, `floor`, `inc` = `handlers::read_head` (`WorkloadHead.phase`, `.alloc_floor`,
//! `.incarnation`); `termCnt`, `restartCnt` = `AllocStatusResponse.terminations` (`restarts` compared
//! only while the head is `Declared`); `stopIntent` = `StopIntentView::standing`; `intentAlong`,
//! `endCause` = the `stop_intent` and the state, reason, terminal claim and `observed_exit` of each
//! visible `TerminationRecord`. The model-only variables and ghosts of section 3.6 are not projected:
//! no `Sim*` adapter feeds a projected variable and the driver reads none of its own bookkeeping.
//! The spec's `cells` is the physical set of the store, read only through `refCnt` and
//! `lastRefShown`; the spec's physical `recs` are read through the head's incarnation only, so the
//! driver compares the spec's `visRecs` with the production accessor.
//!
//! Allocation ids are random in production: the driver maps the spec's ordinal `n` to the id of the
//! row whose `ordinal` is `n`, read from `alloc_status_rows()`.
//!
//! CONTRACT_SHAPE: bounded-change.

#![allow(
    clippy::expect_used,
    clippy::doc_markdown,
    clippy::too_many_lines,
    clippy::large_futures,
    reason = "conformance driver: fixture preconditions panic with their cause; the run table is long"
)]
#![allow(
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_value,
    clippy::needless_pass_by_ref_mut,
    clippy::unnecessary_wraps,
    clippy::unused_self,
    clippy::significant_drop_tightening,
    clippy::type_complexity,
    reason = "driver bookkeeping shared with the sibling conformance drivers"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axum::Json;
use axum::extract::{Path, Query, State as AxumState};
use axum::http::HeaderMap;
use bytes::Bytes;
use itf::Value;
use overdrive_core::aggregate::{DriverInput, LifecyclePhase, ResourcesInput, VmInput};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::observation::{
    ProbeIdx, ProbeResultRow, ProbeRole, ProbeRunSeq, ProbeStatus, SameStatusRuns,
};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverType,
    EndObservation, ExitKind, LaunchSupersession, Resources,
};
use overdrive_core::traits::entropy::Entropy;
use overdrive_core::traits::intent_store::{
    IntentStore, IntentStoreError, IntentSubscriptionEvent, PutOutcome, StateSnapshot, TxnOp,
    TxnOutcome,
};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, ObservationStore, ObservationStoreError,
};
use overdrive_core::traits::stop_intent::{
    FailureDecider, IntendedEnd, IntentState, StopDecider, StopIntentFact, StopIntentView,
};
use overdrive_core::traits::vm_host_state::VmHostState as _;
use overdrive_core::transition_reason::TransitionReason;
use overdrive_sim::SimVmHostState;
use overdrive_sim::adapters::ca::SimCa;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::driver::{SimDriver, StartPark};
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_testing::placement;
use quint_connect::{Config, Driver as QuintDriver, State, Step, quint_run, quint_test, switch};
use tempfile::TempDir;
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::AppState;
use crate::api::{DeleteWorkloadQuery, SubmitWorkloadRequest};
use crate::guest_network::SharedGuestNetworkOwner as _;
use crate::guest_network::quint_itf::{self, ItfError, Qualified};
use crate::handlers::{
    AllocStatusQuery, alloc_status, delete_workload, read_head, stop_workload, submit_workload,
};
use crate::reconciler_runtime::{
    ConvergenceError, ReconcilerRuntime,
    run_convergence_tick_with_guest_network_provisioner_for_test,
};
use crate::shared_network_test_ports::{
    TestSharedOwner, guest_pool, mtls_worker, shared_guest_network_owner, test_owner_flow_ports,
};
use crate::view_store::ViewStore;
use crate::view_store::redb::RedbViewStore;
use crate::vm_reclamation_boot::converge;

placement!(host_pure);

const MAIN: &str = "th_conf_main";
const MODULE: &str = "termination_history";
const WORKLOAD: &str = "th-w";
const NODE: &str = "local";
/// Past every backoff of the mint path (the restart delay, a launch's own deadline).
const PAST_BACKOFF: Duration = Duration::from_secs(3_600);
const SETTLE_BOUND: Duration = Duration::from_secs(10);
/// `RET` of `th_conf_main`: the newest records of the head's incarnation the reader shows.
const RET: usize = 2;

#[derive(Debug, thiserror::Error)]
enum ThError {
    #[error("termination-history divergence at step {step} {action}: {why}")]
    Step { step: u64, action: &'static str, why: String },
    #[error("termination-history state divergence: {why} (step {step})")]
    Divergence { step: u64, why: String },
    #[error("ITF: {0}")]
    Itf(#[from] ItfError),
}

#[derive(Debug)]
struct Why(String);

impl<T: std::fmt::Display> From<T> for Why {
    fn from(value: T) -> Self {
        Self(value.to_string())
    }
}

fn why(text: impl Into<String>) -> Why {
    Why(text.into())
}

fn workload_id() -> WorkloadId {
    WorkloadId::new(WORKLOAD).expect("a valid workload id")
}

fn target() -> TargetResource {
    TargetResource::new(&format!("workload/{WORKLOAD}")).expect("a valid target")
}

fn node_target() -> TargetResource {
    TargetResource::new(&format!("node/{NODE}")).expect("a valid node target")
}

fn name_of(kebab: &str) -> ReconcilerName {
    ReconcilerName::new(kebab).expect("a valid reconciler name")
}

fn node_id() -> NodeId {
    NodeId::new(NODE).expect("a valid node id")
}

fn io_fault() -> ObservationStoreError {
    ObservationStoreError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
}

// ----- driven-port doubles: the gates and the faults ---------------------------------------------

/// A gate an arm parks at: the arm sets `entered` and waits for `release`; the release carries the
/// fault to inject (`fail`).
struct Gate {
    entered: AtomicBool,
    released: AtomicBool,
    fail: AtomicBool,
    wake: Notify,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            entered: AtomicBool::new(false),
            released: AtomicBool::new(false),
            fail: AtomicBool::new(false),
            wake: Notify::new(),
        })
    }

    /// The arm side: announce the park and wait for the release; returns the fault to inject.
    async fn park(&self) -> bool {
        self.entered.store(true, Ordering::SeqCst);
        while !self.released.load(Ordering::SeqCst) {
            self.wake.notified().await;
        }
        self.fail.load(Ordering::SeqCst)
    }

    fn release(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
        self.released.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
    }
}

/// The node's intent store: every call forwards to the real store; a write of a `stopping/` key
/// parks at the armed gate first and fails when the release says so (the `RecordIntent`,
/// `CommitIntent` and `DispatchReturnsErr(.., recorded = false)` stimuli).
struct FaultIntent {
    inner: Arc<overdrive_store_local::LocalIntentStore>,
    /// One gate per intent write the model distinguishes, armed in order.
    gates: parking_lot::Mutex<std::collections::VecDeque<Arc<Gate>>>,
    /// Fails every `stopping/` write while set (the intent store is down).
    down: AtomicBool,
    /// Fails the completion executor's history reclaim handle while set.
    writes_seen: AtomicUsize,
}

impl FaultIntent {
    fn is_stopping(key: &[u8]) -> bool {
        std::str::from_utf8(key).is_ok_and(|k| k.contains("/stopping/"))
    }

    async fn at_stopping_write(&self, key: &[u8]) -> Result<(), IntentStoreError> {
        if !Self::is_stopping(key) {
            return Ok(());
        }
        self.writes_seen.fetch_add(1, Ordering::SeqCst);
        let gate = self.gates.lock().pop_front();
        let fail = match gate {
            Some(gate) => gate.park().await,
            None => false,
        };
        if fail || self.down.load(Ordering::SeqCst) {
            return Err(IntentStoreError::Io(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied,
            )));
        }
        Ok(())
    }
}

#[async_trait]
impl IntentStore for FaultIntent {
    async fn get(&self, key: &[u8]) -> Result<Option<Bytes>, IntentStoreError> {
        self.inner.get(key).await
    }

    async fn put(&self, key: &[u8], value: &[u8]) -> Result<(), IntentStoreError> {
        self.at_stopping_write(key).await?;
        self.inner.put(key, value).await
    }

    async fn put_if_absent(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<PutOutcome, IntentStoreError> {
        self.at_stopping_write(key).await?;
        self.inner.put_if_absent(key, value).await
    }

    async fn delete(&self, key: &[u8]) -> Result<(), IntentStoreError> {
        self.inner.delete(key).await
    }

    async fn txn(&self, ops: Vec<TxnOp>) -> Result<TxnOutcome, IntentStoreError> {
        for op in &ops {
            if let TxnOp::Put { key, .. } = op {
                self.at_stopping_write(key).await?;
            }
        }
        self.inner.txn(ops).await
    }

    async fn watch(
        &self,
        prefix: &[u8],
    ) -> Result<
        Box<dyn futures::Stream<Item = IntentSubscriptionEvent> + Send + Unpin>,
        IntentStoreError,
    > {
        self.inner.watch(prefix).await
    }

    async fn scan_prefix(&self, prefix: &[u8]) -> Result<Vec<(Bytes, Bytes)>, IntentStoreError> {
        self.inner.scan_prefix(prefix).await
    }

    async fn export_snapshot(&self) -> Result<StateSnapshot, IntentStoreError> {
        self.inner.export_snapshot().await
    }

    async fn bootstrap_from(&self, snapshot: StateSnapshot) -> Result<(), IntentStoreError> {
        self.inner.bootstrap_from(snapshot).await
    }
}

/// What outlives a `serve` process: stores, Views, clock, entropy, the node's OS.
struct Node {
    tmp: TempDir,
    clock: Arc<SimClock>,
    obs: Arc<SimObservationStore>,
    view_store: Arc<RedbViewStore>,
    entropy: Arc<SimEntropy>,
    host: SimVmHostState,
    intent: Arc<FaultIntent>,
    /// Armed by `DestroyRunning` and friends: the next `Driver::stop` parks here.
    stop_gate: Arc<parking_lot::Mutex<Option<Arc<Gate>>>>,
    /// Fails the destroying effects after `Driver::stop` ran while set.
    effects_fail: Arc<AtomicBool>,
    /// Leaves the host surfaces standing after a destroying step while set (`clean = false`).
    leave_surface: Arc<AtomicBool>,
}

impl Node {
    fn new() -> Self {
        let tmp = TempDir::new().expect("tmpdir");
        let view_store = Arc::new(RedbViewStore::open(tmp.path()).expect("open the view store"));
        let store = Arc::new(
            overdrive_store_local::LocalIntentStore::open(&tmp.path().join("intent.redb"))
                .expect("intent store"),
        );
        let obs = Arc::new(SimObservationStore::single_peer(node_id()));
        Self {
            tmp,
            clock: Arc::new(SimClock::new()),
            obs,
            view_store,
            entropy: Arc::new(SimEntropy::new(0x7a1d)),
            host: SimVmHostState::new(),
            intent: Arc::new(FaultIntent {
                inner: store,
                gates: parking_lot::Mutex::new(std::collections::VecDeque::new()),
                down: AtomicBool::new(false),
                writes_seen: AtomicUsize::new(0),
            }),
            stop_gate: Arc::new(parking_lot::Mutex::new(None)),
            effects_fail: Arc::new(AtomicBool::new(false)),
            leave_surface: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// `Driver` over `SimDriver` that gives a started VMM its host surfaces (a cgroup scope, a run
/// directory, a rootfs clone), parks `stop` at the armed gate, and leaves the surfaces standing when
/// the VMM ends: only reclamation (the environment) removes them.
struct ScopedDriver {
    inner: Arc<SimDriver>,
    host: SimVmHostState,
    stop_gate: Arc<parking_lot::Mutex<Option<Arc<Gate>>>>,
    effects_fail: Arc<AtomicBool>,
}

#[async_trait]
impl Driver for ScopedDriver {
    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        self.inner.await_end_observed(handle).await
    }

    fn r#type(&self) -> DriverType {
        self.inner.r#type()
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        let handle = self.inner.start(spec, supersession).await?;
        self.host.set_scope(spec.alloc.clone(), BTreeSet::from([4242]));
        self.host.set_run_dir(spec.alloc.clone());
        self.host.set_clone(
            spec.alloc.clone(),
            std::path::PathBuf::from(format!("/clone/{}.img", spec.alloc)),
        );
        Ok(handle)
    }

    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        self.inner.release_for_exit_emission(handle).await;
    }

    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
        let gate = self.stop_gate.lock().take();
        if let Some(gate) = gate {
            gate.park().await;
        }
        self.inner.stop(handle).await?;
        if self.effects_fail.load(Ordering::SeqCst) {
            return Err(DriverError::Io(std::io::Error::from(std::io::ErrorKind::Other)));
        }
        Ok(())
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        self.inner.status(handle).await
    }

    async fn resize(
        &self,
        handle: &AllocationHandle,
        resources: Resources,
    ) -> Result<(), DriverError> {
        self.inner.resize(handle, resources).await
    }

    fn take_exit_receiver(
        &self,
    ) -> Option<tokio::sync::mpsc::Receiver<overdrive_core::traits::driver::ExitEvent>> {
        self.inner.take_exit_receiver()
    }

    fn on_alloc_running(&self, spec: &AllocationSpec) {
        self.inner.on_alloc_running(spec);
    }

    fn on_alloc_terminal(&self, alloc_id: &AllocationId) {
        self.inner.on_alloc_terminal(alloc_id);
    }

    fn on_alloc_stable(&self, alloc_id: &AllocationId) {
        self.inner.on_alloc_stable(alloc_id);
    }

    fn live_allocations(&self) -> Option<Vec<AllocationId>> {
        self.inner.live_allocations()
    }

    fn try_begin_reclamation(&self, alloc: &AllocationId) -> bool {
        self.inner.try_begin_reclamation(alloc)
    }

    fn release_supervision(&self, alloc: &AllocationId) {
        self.inner.release_supervision(alloc);
    }
}

/// One `serve` process: its runtime (its tasks die with it) and its composition.
struct Serve {
    rt: Option<Runtime>,
    state: AppState,
    owner: Arc<TestSharedOwner>,
    sim: Arc<SimDriver>,
    tick_n: u64,
    _wiring: GuestNetworkExecWiring,
    _exit_observer: JoinHandle<()>,
}

/// The composition of `quint_terminal_alloc_retirement::boot_serve`, over the intent store that
/// gates and faults the `stopping/` writes and the driver that gates `Driver::stop`, with the three
/// reconcilers the model's evaluations run (`workload-lifecycle`, `service-lifecycle`,
/// `vm-reclamation`) and the production exit observer.
fn boot_serve(node: &Node) -> Serve {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let root = node.tmp.path().to_path_buf();
    let clock = Arc::clone(&node.clock);
    let (state, owner, sim, wiring) = rt.block_on(async {
        let wiring = GuestNetworkExecWiring::new(Arc::clone(&clock) as Arc<dyn Clock>);
        let owner = shared_guest_network_owner();
        owner.converge_shared().await.expect("the test owner converges");
        assert!(wiring.supervisor().open_after_boot(), "the composition's EXEC gate opens");
        let worker = mtls_worker();
        worker.start_shared_owner().await.expect("the test mTLS owner starts");
        let mut runtime = ReconcilerRuntime::new(
            &root,
            Arc::clone(&node.view_store) as Arc<dyn ViewStore>,
            Arc::clone(&node.entropy) as Arc<dyn Entropy>,
        )
        .expect("the reconciler runtime over the node's view store");
        runtime.register(crate::workload_lifecycle()).await.expect("register workload-lifecycle");
        runtime.register(crate::service_lifecycle()).await.expect("register service-lifecycle");
        runtime.register(crate::vm_reclamation()).await.expect("register vm-reclamation");
        let store_path = root.join("intent.redb");
        let intent_store = Arc::clone(&node.intent) as Arc<dyn IntentStore>;
        let allocator = Arc::new(tokio::sync::Mutex::new(
            overdrive_dataplane::allocators::PersistentServiceVipAllocator::bulk_load(
                overdrive_dataplane::allocators::VipRange::default(),
                Arc::clone(&intent_store),
            )
            .await
            .expect("the allocator's bulk_load"),
        ));
        let listener_facts = Arc::new(tokio::sync::Mutex::new(
            crate::listener_facts::ListenerFactStore::rebuild_from_intent(
                &intent_store,
                &store_path,
                &allocator,
            )
            .await
            .expect("the listener-fact rebuild"),
        ));
        let sim =
            Arc::new(SimDriver::with_clock(DriverType::Vm, Arc::clone(&clock) as Arc<dyn Clock>));
        let driver = Arc::new(ScopedDriver {
            inner: Arc::clone(&sim),
            host: node.host.clone(),
            stop_gate: Arc::clone(&node.stop_gate),
            effects_fail: Arc::clone(&node.effects_fail),
        });
        let mut state = AppState::new(
            intent_store,
            store_path,
            Arc::clone(&node.obs) as Arc<dyn ObservationStore>,
            Arc::new(runtime),
            driver as Arc<dyn Driver>,
            Arc::clone(&clock) as Arc<dyn Clock>,
            Arc::new(SimDataplane::new()),
            Arc::new(SimCa::new(Arc::new(SimEntropy::new(0x2d1)))),
            Arc::new(crate::identity_mgr::IdentityMgr::new(None)),
            node_id(),
            allocator,
            listener_facts,
            std::net::Ipv4Addr::LOCALHOST,
            worker,
            Arc::clone(&owner) as Arc<dyn crate::guest_network::SharedGuestNetworkOwner>,
            wiring.gate(),
            guest_pool(),
            false,
        );
        // The scope the production lease release and the reclamation executor read must be the very
        // instance `ScopedDriver` stands scopes on.
        state.vm_host_state = Arc::new(node.host.clone());
        crate::dns_responder::boot_rebuild::rebuild_frontend_addrs_from_intent(
            &state.store,
            &state.intent_redb_path,
            &state.frontend_addr_allocator,
        )
        .await
        .expect("the frontend-address rebuild");
        (state, owner, sim, wiring)
    });
    let exit_observer = {
        let _entered = rt.enter();
        crate::worker::exit_observer::spawn(
            Arc::clone(&node.obs) as Arc<dyn ObservationStore>,
            Arc::clone(&state.drivers.get(DriverType::Vm).cloned().expect("a VM driver entry")),
            Arc::clone(&state.lifecycle_events),
            Arc::clone(&clock) as Arc<dyn Clock>,
        )
    };
    Serve {
        rt: Some(rt),
        state,
        owner,
        sim,
        tick_n: 0,
        _wiring: wiring,
        _exit_observer: exit_observer,
    }
}

// ----- the compared state -------------------------------------------------------------------------

/// The model's per-ordinal class of an intent, as the spec's `stopIntent` value: the class and, for
/// a probe kill, its state (`probe` Recorded, `probec` Committed).
fn intent_class(fact: &StopIntentFact) -> &'static str {
    // The class is the destroyer's decider (R37), never the claim or the reason.
    match &fact.end {
        IntendedEnd::Stopped {
            decider: StopDecider::LivenessProbe | StopDecider::StartupProbe,
        } => match fact.state {
            IntentState::Recorded => "probe",
            IntentState::Committed => "probec",
        },
        IntendedEnd::Stopped { decider: StopDecider::PlatformReclaimed } => "platform",
        IntendedEnd::Stopped { decider: StopDecider::LaunchEnded }
        | IntendedEnd::Failed { decider: FailureDecider::LaunchEnded, .. } => "launch",
        IntendedEnd::Stopped { .. } => "stop",
        IntendedEnd::Failed { decider: FailureDecider::FailClosed, .. } => "failclosed",
    }
}

/// Compared state: the projected model variables, in the spec's own terms.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ThState {
    phase: String,
    inc: i64,
    floor: i64,
    rows: BTreeMap<i64, String>,
    /// The ordinals of the visible records (the head's incarnation, newest `RET`).
    recs: BTreeSet<i64>,
    /// `termCnt`, read while the history is live (the head is not `Deleted`).
    term_cnt: Option<i64>,
    /// `restartCnt`, read only while the head is `Declared`.
    restart_cnt: Option<i64>,
    ref_cnt: Option<i64>,
    /// The sequence id of the newest refusal the reader shows (0 for none).
    last_ref: Option<i64>,
    stop_intent: BTreeMap<i64, String>,
    end_cause: BTreeMap<i64, String>,
    along: BTreeMap<i64, String>,
}

impl ThState {
    /// The spec's state, with the spec's derived values (`wvis`, `termCnt`, `restartCnt`, `refCnt`,
    /// `lastRefShown`) computed from the spec's own variables exactly as the spec's `val`s do.
    fn from_value(state: &Value) -> Result<Self, ItfError> {
        let vars = Qualified::of(state, MAIN, MODULE)?;
        let phase = quint_itf::string(vars.var("phase")?)?;
        let inc = quint_itf::int(vars.var("inc")?)?;
        let floor = quint_itf::int(vars.var("floor")?)?;
        let rows = quint_itf::int_map(vars.var("rows")?, quint_itf::string)?;
        let mut recs: Vec<(i64, i64)> = Vec::new();
        for rec in quint_itf::set_elems(vars.var("recs")?)? {
            recs.push((
                quint_itf::int(quint_itf::field(rec, "inc")?)?,
                quint_itf::int(quint_itf::field(rec, "ord")?)?,
            ));
        }
        // D10, D11: the visible records are the newest RET records whose `inc` is the head's.
        let mut of_inc: Vec<i64> =
            recs.iter().filter(|(i, _)| *i == inc).map(|(_, o)| *o).collect();
        of_inc.sort_unstable();
        let keep = of_inc.len().saturating_sub(RET);
        let visible: BTreeSet<i64> = of_inc.into_iter().skip(keep).collect();
        let first = floor.max(1);
        let in_scope: Vec<i64> = rows.keys().copied().filter(|k| *k >= floor).collect();
        let live = phase != "Deleted";
        let term_cnt =
            live.then(|| visible.iter().next_back().map_or(0, |newest| newest - first + 1));
        let restart_cnt =
            (phase == "Declared").then(|| in_scope.iter().max().map_or(0, |top| top - first));
        let cells = quint_itf::int_map(vars.var("cells")?, |cell| {
            Ok((
                quint_itf::int(quint_itf::field(cell, "count")?)?,
                quint_itf::int(quint_itf::field(cell, "lastSeq")?)?,
            ))
        })?;
        let (ref_cnt, last_ref) = cells.get(&inc).copied().map_or((0, 0), |c| c);
        Ok(Self {
            phase,
            inc,
            floor,
            rows,
            recs: visible,
            term_cnt,
            restart_cnt,
            ref_cnt: live.then_some(ref_cnt),
            last_ref: live.then_some(last_ref),
            stop_intent: quint_itf::int_map(vars.var("stopIntent")?, quint_itf::string)?,
            end_cause: quint_itf::int_map(vars.var("endCause")?, quint_itf::string)?,
            along: quint_itf::int_map(vars.var("alongside")?, quint_itf::string)?,
        })
    }

    /// The first variable on which spec and production differ.
    fn divergence(&self, production: &Self) -> Option<String> {
        macro_rules! cmp {
            ($($field:ident),+) => {
                $(if self.$field != production.$field {
                    return Some(format!(
                        "{}: spec {:?}, production {:?}", stringify!($field), self.$field, production.$field
                    ));
                })+
            };
        }
        cmp!(
            phase,
            inc,
            floor,
            rows,
            recs,
            term_cnt,
            restart_cnt,
            ref_cnt,
            last_ref,
            stop_intent,
            end_cause,
            along
        );
        None
    }
}

thread_local! {
    static SPEC_OF_STEP: std::cell::RefCell<Option<ThState>> = const { std::cell::RefCell::new(None) };
}

/// A pending evaluation: the tick runs as a task on the serve runtime and parks at a gate.
struct InFlight {
    task: JoinHandle<Result<(), String>>,
}

/// The driver's core: owns the node, the serve process and every handler body.
struct ThCore {
    node: Node,
    serve: Serve,
    reader: Runtime,
    /// The launch an issuing mint left parked on its lane, by the ordinal it issued.
    parks: BTreeMap<i64, StartPark>,
    /// The gates the armed evaluation will park at, in order, and the task that runs it.
    intent_gates: Vec<Arc<Gate>>,
    stop_gate: Option<Arc<Gate>>,
    inflight: Option<InFlight>,
    /// The refusal sequence: the n-th refusal's `refused_at`, as read back through the handler.
    /// Reported as a design gap (review round 1, F-4): no pinned accessor yields the sequence number
    /// of the refusal `placement_refusals.last` shows, and the injected clock also advances for
    /// actions that are not refusals, so `lastRefShown` is mapped through the instants this driver
    /// read back after each `Refuse` until the design pins an accessor or marks the variable
    /// model-only.
    refusals: Vec<i64>,
    fillers: Vec<AllocationId>,
    down: bool,
    step_no: u64,
}

impl ThCore {
    fn new() -> Self {
        let node = Node::new();
        let serve = boot_serve(&node);
        Self {
            node,
            serve,
            reader: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime"),
            parks: BTreeMap::new(),
            intent_gates: Vec::new(),
            stop_gate: None,
            inflight: None,
            refusals: Vec::new(),
            fillers: Vec::new(),
            down: false,
            step_no: 0,
        }
    }

    fn at<T>(
        &mut self,
        action: &'static str,
        body: impl FnOnce(&mut Self) -> Result<T, Why>,
    ) -> Result<T, ThError> {
        self.step_no += 1;
        let step = self.step_no;
        body(self).map_err(|Why(why)| ThError::Step { step, action, why })
    }

    fn serve(&self) -> Result<&Serve, Why> {
        Ok(&self.serve)
    }

    fn enabled(&self, action: &str) -> Result<(), Why> {
        if self.down {
            return Err(why(format!("`{action}` is not enabled: the process is down")));
        }
        Ok(())
    }

    // ----- pinned accessors -----------------------------------------------------------------
    fn rows(&self) -> Result<Vec<AllocStatusRow>, Why> {
        let rows = self.reader.block_on(self.serve.state.obs.alloc_status_rows())?;
        let workload = workload_id();
        Ok(rows.into_iter().filter(|row| row.workload_id == workload).collect())
    }

    /// The id of the allocation holding ordinal `ord`.
    fn alloc_of(&self, ord: i64) -> Result<AllocationId, Why> {
        self.rows()?
            .into_iter()
            .find(|row| row.ordinal.to_string().parse::<i64>().ok() == Some(ord))
            .map(|row| row.alloc_id)
            .ok_or_else(|| why(format!("the spec names ordinal {ord}, which no row holds")))
    }

    fn row_state(state: AllocState) -> &'static str {
        match state {
            AllocState::Pending => "Pending",
            AllocState::Running => "Running",
            AllocState::Terminated => "Terminated",
            AllocState::Failed => "Failed",
            other => unreachable!("the model has no row state {other:?}"),
        }
    }

    /// `StopIntentView::standing`: the read-only port of the owner's own intent store, reached through
    /// `AppState.stop_intents` (feature-delta section 3.7.1) as the `StopIntentView` port.
    fn standing(&self, alloc: &AllocationId) -> Result<Option<StopIntentFact>, Why> {
        let serve = self.serve()?;
        let view: &dyn StopIntentView = serve.state.stop_intents.as_ref();
        Ok(self.reader.block_on(view.standing(&workload_id(), alloc))?)
    }

    /// The projection. A process that is down has no observable surface (the stores are read through
    /// the composition); its projection is the spec's own state at that step, so a crash step
    /// compares nothing and the first step after `Boot` compares everything.
    fn observe(&self, spec_when_down: Option<&ThState>) -> Result<ThState, Why> {
        if self.down {
            return spec_when_down.cloned().ok_or_else(|| why("no spec state while down"));
        }
        let serve = self.serve()?;
        let head = self
            .reader
            .block_on(read_head(&serve.state, &workload_id()))?
            .ok_or_else(|| why("the workload has no head"))?
            .head;
        let (phase, live) = match head.phase {
            LifecyclePhase::Declared => ("Declared", true),
            LifecyclePhase::Deleting => ("Deleting", true),
            LifecyclePhase::Deleted { .. } => ("Deleted", false),
        };
        let inc = head.incarnation;
        let rows = self.rows()?;
        let mut by_ord = BTreeMap::new();
        let mut stop_intent = BTreeMap::new();
        for row in &rows {
            let ord = row.ordinal.to_string().parse::<i64>()?;
            by_ord.insert(ord, Self::row_state(row.state).to_owned());
            if let Some(fact) = self.standing(&row.alloc_id)? {
                stop_intent.insert(ord, intent_class(&fact).to_owned());
            }
        }
        let records = self
            .reader
            .block_on(self.serve.state.obs.workload_terminations(&workload_id(), inc))?;
        let mut recs = BTreeSet::new();
        let mut end_cause = BTreeMap::new();
        let mut along = BTreeMap::new();
        for record in &records {
            let ord = record.ordinal.to_string().parse::<i64>()?;
            recs.insert(ord);
            let intent = record.stop_intent.as_ref();
            if let Some(fact) = intent {
                along.insert(ord, intent_class(fact).to_owned());
            }
            end_cause.insert(ord, end_class(record).to_owned());
        }
        let body = self.reader.block_on(alloc_status(
            AxumState(serve.state.clone()),
            Query(AllocStatusQuery { job: Some(WORKLOAD.to_owned()) }),
        ))?;
        let body = body.0;
        let term_cnt = live.then(|| i64::from(body.terminations.count));
        let restart_cnt =
            if phase == "Declared" { body.terminations.restarts.map(i64::from) } else { None };
        let ref_cnt =
            live.then(|| i64::try_from(body.placement_refusals.count).unwrap_or(i64::MAX));
        let last_ref = live.then(|| {
            body.placement_refusals.last.as_ref().map_or(0, |last| {
                // the n-th refusal the driver caused is the n-th `refused_at` it recorded
                let at = last.refused_at.as_unix_millis();
                self.refusals
                    .iter()
                    .position(|seen| *seen == at)
                    .and_then(|index| i64::try_from(index + 1).ok())
                    .unwrap_or(-1)
            })
        });
        Ok(ThState {
            phase: phase.to_owned(),
            inc: inc.to_string().parse()?,
            floor: head.alloc_floor.to_string().parse()?,
            rows: by_ord,
            recs,
            term_cnt,
            restart_cnt,
            ref_cnt,
            last_ref,
            stop_intent,
            end_cause,
            along,
        })
    }

    // ----- the evaluation and its gates -------------------------------------------------------
    /// Runs one tick of `reconciler` on `tgt` as a task on the serve runtime and waits until it has
    /// finished or parked at an armed gate.
    fn tick_parking(&mut self, reconciler: &str, tgt: TargetResource) -> Result<(), Why> {
        let serve = &mut self.serve;
        serve.tick_n += 1;
        let (state, tick_n) = (serve.state.clone(), serve.tick_n);
        let clock = Arc::clone(&self.node.clock);
        let name = name_of(reconciler);
        let rt = serve.rt.as_ref().ok_or_else(|| why("the process crashed"))?;
        let task = rt.spawn(async move {
            let now = clock.now();
            Box::pin(run_convergence_tick_with_guest_network_provisioner_for_test(
                &state,
                &name,
                &tgt,
                now,
                tick_n,
                now + Duration::from_secs(1),
                shared_guest_network_owner().as_ref(),
            ))
            .await
            .map_err(|error: ConvergenceError| error.to_string())
        });
        self.inflight = Some(InFlight { task });
        self.wait_parked_or_done()
    }

    fn any_gate_entered(&self) -> bool {
        self.intent_gates
            .iter()
            .any(|g| g.entered.load(Ordering::SeqCst) && !g.released.load(Ordering::SeqCst))
            || self.stop_gate.as_ref().is_some_and(|g| {
                g.entered.load(Ordering::SeqCst) && !g.released.load(Ordering::SeqCst)
            })
    }

    fn wait_parked_or_done(&mut self) -> Result<(), Why> {
        let deadline = std::time::Instant::now() + SETTLE_BOUND;
        loop {
            let finished = self.inflight.as_ref().is_none_or(|f| f.task.is_finished());
            if finished || self.any_gate_entered() {
                break;
            }
            if std::time::Instant::now() > deadline {
                return Err(why("the evaluation neither finished nor parked within the bound"));
            }
            let serve = self.serve()?;
            serve
                .rt
                .as_ref()
                .ok_or_else(|| why("the process crashed"))?
                .block_on(async { tokio::time::sleep(Duration::from_millis(1)).await });
        }
        if self.inflight.as_ref().is_some_and(|f| f.task.is_finished()) {
            let InFlight { task } = self.inflight.take().ok_or_else(|| why("no evaluation"))?;
            let serve = self.serve()?;
            let result =
                serve.rt.as_ref().ok_or_else(|| why("the process crashed"))?.block_on(task)?;
            self.intent_gates.clear();
            self.stop_gate = None;
            result.map_err(|error| why(format!("the tick returned `{error}`")))?;
        }
        Ok(())
    }

    /// Arms the gates an evaluation of the named modes parks at: `intents` gates at the
    /// `stopping/` writes, and the `Driver::stop` gate.
    fn arm(&mut self, intents: usize, stop: bool) {
        self.intent_gates = (0..intents).map(|_| Gate::new()).collect();
        *self.node.intent.gates.lock() = self.intent_gates.iter().cloned().collect();
        self.stop_gate = stop.then(Gate::new);
        *self.node.stop_gate.lock() = self.stop_gate.clone();
    }

    /// Releases the next parked gate of the armed evaluation and waits for the next park or the end.
    fn release_intent(&mut self, ok: bool) -> Result<(), Why> {
        let gate = self
            .intent_gates
            .iter()
            .find(|g| g.entered.load(Ordering::SeqCst) && !g.released.load(Ordering::SeqCst))
            .cloned()
            .ok_or_else(|| why("the arm is not parked at an intent write"))?;
        gate.release(!ok);
        self.wait_parked_or_done()
    }

    fn release_stop(&mut self, ok: bool, clean: bool) -> Result<(), Why> {
        let gate = self
            .stop_gate
            .clone()
            .filter(|g| g.entered.load(Ordering::SeqCst) && !g.released.load(Ordering::SeqCst))
            .ok_or_else(|| why("the arm is not parked at Driver::stop"))?;
        self.node.effects_fail.store(!ok, Ordering::SeqCst);
        self.node.leave_surface.store(!clean, Ordering::SeqCst);
        gate.release(false);
        self.wait_parked_or_done()?;
        self.node.effects_fail.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn quiesce(&self) -> Result<(), Why> {
        let serve = self.serve()?;
        serve
            .rt
            .as_ref()
            .ok_or_else(|| why("the process crashed"))?
            .block_on(async { tokio::time::sleep(Duration::from_millis(50)).await });
        Ok(())
    }

    fn settle(&self, what: &str, mut cond: impl FnMut(&Self) -> bool) -> Result<(), Why> {
        let deadline = std::time::Instant::now() + SETTLE_BOUND;
        while !cond(self) {
            if std::time::Instant::now() > deadline {
                return Err(why(format!("did not settle within the bound: {what}")));
            }
            self.quiesce()?;
        }
        Ok(())
    }

    // ----- actions: each reaches a driving port of the production owner ------------------------
    fn init(&mut self) -> Result<(), Why> {
        self.node = Node::new();
        self.parks.clear();
        self.inflight = None;
        self.refusals.clear();
        self.fillers.clear();
        self.serve = boot_serve(&self.node);
        self.down = false;
        let serve = self.serve()?;
        self.reader
            .block_on(converge(&serve.state))
            .map_err(|e| why(format!("boot reclamation: {e}")))?;
        self.declare()
    }

    fn declare(&mut self) -> Result<(), Why> {
        let spec = SubmitSpecInput::Service(ServiceSpecInput {
            id: WORKLOAD.to_owned(),
            replicas: 1,
            resources: ResourcesInput {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(134_217_728),
            },
            driver: DriverInput::Vm(VmInput {
                volume: None,
                command: "/sbin/init".to_owned(),
                args: vec![],
                kernel: "/kernel".to_owned(),
                rootfs: "/rootfs".to_owned(),
                nested_virtualization: false,
            }),
            listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_owned() }],
            startup_probes: vec![],
            readiness_probes: vec![],
            liveness_probes: vec![],
        });
        let serve = self.serve()?;
        let response = self.reader.block_on(submit_workload(
            AxumState(serve.state.clone()),
            HeaderMap::new(),
            Json(SubmitWorkloadRequest { spec }),
        ))?;
        if !response.status().is_success() {
            return Err(why(format!("submit_workload answered {}", response.status())));
        }
        Ok(())
    }

    fn current_ordinal(&self) -> Result<i64, Why> {
        self.rows()?
            .iter()
            .filter_map(|row| row.ordinal.to_string().parse::<i64>().ok())
            .max()
            .ok_or_else(|| why("no row"))
    }

    fn evaluate(&mut self, mode: &str) -> Result<(), Why> {
        self.enabled("Evaluate")?;
        match mode {
            "none" => {
                self.node.clock.tick(PAST_BACKOFF);
                let park = self.serve()?.sim.park_next_start(false);
                self.tick_parking("workload-lifecycle", target())?;
                if let Some(row) = self.rows()?.into_iter().find(|r| r.state == AllocState::Pending)
                {
                    self.parks.insert(row.ordinal.to_string().parse()?, park);
                }
                Ok(())
            }
            "direct" => {
                self.node.clock.tick(PAST_BACKOFF);
                self.serve()?.sim.script_next_start_rejection(Some("the spec's rejected launch"));
                self.tick_parking("workload-lifecycle", target())
            }
            "c2" => {
                // the View is written, the first row write does not land, and the process dies
                self.node.clock.tick(PAST_BACKOFF);
                self.node.obs.inject_alloc_lifecycle_write_failure(io_fault());
                let _ = self.tick_parking("workload-lifecycle", target());
                self.crash()
            }
            "pending" => {
                self.arm(1, true);
                self.tick_parking("workload-lifecycle", target())
            }
            "stop" => {
                self.arm(1, true);
                self.tick_parking("workload-lifecycle", target())
            }
            "kill" => {
                let alloc = self.alloc_of(self.current_ordinal()?)?;
                self.write_liveness_failure(&alloc)?;
                self.arm(2, true);
                self.tick_parking("service-lifecycle", target())
            }
            other => Err(why(format!("the spec names Evaluate mode {other}"))),
        }
    }

    fn write_liveness_failure(&self, alloc: &AllocationId) -> Result<(), Why> {
        let serve = self.serve()?;
        let prior = self
            .reader
            .block_on(serve.state.obs.list_probe_results_for_alloc(alloc))?
            .into_iter()
            .map(|row| row.run_seq)
            .max();
        let seq = prior.map_or(1, |s| s.get() + 1);
        let row = ProbeResultRow {
            alloc_id: alloc.clone(),
            probe_idx: ProbeIdx::new(0),
            role: ProbeRole::Liveness,
            status: ProbeStatus::Fail {
                last_fail_reason: "the spec's liveness failure".to_owned(),
            },
            last_observed_at_unix_ms: seq * 1_000,
            run_seq: ProbeRunSeq::new(seq).unwrap_or(ProbeRunSeq::FIRST),
            same_status_runs: SameStatusRuns::ONE,
        };
        self.reader.block_on(serve.state.obs.write_probe_result(row))?;
        Ok(())
    }

    fn set_intent(&mut self, intent: &str) -> Result<(), Why> {
        self.enabled("SetIntent")?;
        let serve = self.serve()?;
        match intent {
            "Stopped" => {
                self.reader.block_on(stop_workload(
                    AxumState(serve.state.clone()),
                    Path(WORKLOAD.to_owned()),
                ))?;
                Ok(())
            }
            "Withdrawn" => {
                // No production path withdraws a `Declared` workload's intent (R39): the model action
                // is pre-existing and this feature adds no mechanism for it. The driver deletes the
                // body key through the intent store the handlers write; the step is test-only.
                self.reader.block_on(serve.state.store.delete(
                    overdrive_core::aggregate::IntentKey::for_workload(&workload_id()).as_bytes(),
                ))?;
                Ok(())
            }
            "Run" => Ok(()),
            other => Err(why(format!("the spec names workload intent {other}"))),
        }
    }

    fn fill_pool(&mut self) -> Result<(), Why> {
        let pool = Arc::clone(&self.serve()?.state.guest_pool);
        let mut fillers = Vec::new();
        while !pool.observe(&[]).occupancy.at_cap() {
            let filler = AllocationId::new(&format!("cap-{:05}", fillers.len()))?;
            pool.assign(filler.clone(), &[], test_owner_flow_ports()).map_err(|error| {
                why(format!("the pool refused a filler below its cap: {error}"))
            })?;
            fillers.push(filler);
        }
        self.fillers = fillers;
        Ok(())
    }

    fn drain_pool(&mut self) -> Result<(), Why> {
        let pool = Arc::clone(&self.serve()?.state.guest_pool);
        for filler in std::mem::take(&mut self.fillers) {
            pool.release(&filler);
        }
        Ok(())
    }

    fn refuse(&mut self) -> Result<(), Why> {
        self.enabled("Refuse")?;
        self.node.clock.tick(PAST_BACKOFF);
        self.fill_pool()?;
        let result = self.tick_parking("workload-lifecycle", target());
        self.drain_pool()?;
        result?;
        // the refused_at the reader will show for this refusal, in the order caused
        let serve = self.serve()?;
        let body = self.reader.block_on(alloc_status(
            AxumState(serve.state.clone()),
            Query(AllocStatusQuery { job: Some(WORKLOAD.to_owned()) }),
        ))?;
        let last =
            body.0.placement_refusals.last.ok_or_else(|| why("the refusal was not recorded"))?;
        self.refusals.push(last.refused_at.as_unix_millis());
        Ok(())
    }

    fn launch(&mut self, ord: i64, ok: bool) -> Result<(), Why> {
        self.enabled("Launch")?;
        let alloc = self.alloc_of(ord)?;
        let park = self
            .parks
            .remove(&ord)
            .ok_or_else(|| why(format!("ordinal {ord} has no launch in flight")))?;
        self.reader.block_on(park.entered());
        if ok {
            park.release();
        } else {
            park.release_rejected("start rejected by the spec's Launch");
        }
        self.settle("the launch outcome lands", |core| {
            core.rows().is_ok_and(|rows| {
                rows.iter().any(|row| row.alloc_id == alloc && row.state != AllocState::Pending)
            })
        })
    }

    fn dispatch_returns_err(&mut self, ord: i64, recorded: bool) -> Result<(), Why> {
        self.enabled("DispatchReturnsErr")?;
        let park = self
            .parks
            .remove(&ord)
            .ok_or_else(|| why(format!("ordinal {ord} has no launch in flight")))?;
        self.reader.block_on(park.entered());
        // the failing launch site's end write fails; `recorded = false` also fails its intent commit
        self.node.obs.inject_alloc_lifecycle_write_failure(io_fault());
        self.node.intent.down.store(!recorded, Ordering::SeqCst);
        park.release_rejected("start rejected at a failing site");
        self.quiesce()?;
        self.node.intent.down.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn end_launch(&mut self, ord: i64, ok: bool) -> Result<(), Why> {
        self.enabled("EndLaunch")?;
        let _ = self.alloc_of(ord)?;
        self.release_intent(true)?;
        if self.stop_gate.is_some() {
            self.release_stop(ok, true)?;
        }
        Ok(())
    }

    fn record_intent(&mut self, _ord: i64, _cause: &str, ok: bool) -> Result<(), Why> {
        self.enabled("RecordIntent")?;
        self.release_intent(ok)
    }

    fn commit_intent(&mut self, _ord: i64, ok: bool) -> Result<(), Why> {
        self.enabled("CommitIntent")?;
        self.release_intent(ok)
    }

    fn withdraw_intent(&mut self, ord: i64) -> Result<(), Why> {
        self.enabled("WithdrawIntent")?;
        let _ = self.alloc_of(ord)?;
        self.tick_parking("service-lifecycle", target())
    }

    fn destroy_running(&mut self, _ord: i64, ok: bool, clean: bool) -> Result<(), Why> {
        self.enabled("DestroyRunning")?;
        self.release_stop(ok, clean)
    }

    fn observer_write(&mut self, ord: i64, kind: &str, ok: bool, clean: bool) -> Result<(), Why> {
        self.enabled("ObserverWrite")?;
        let alloc = self.alloc_of(ord)?;
        if !ok {
            self.node.obs.inject_write_failure(io_fault());
        }
        let exit = match kind {
            "explained" => ExitKind::CleanExit,
            "crash" => ExitKind::Crashed { exit_code: Some(1), signal: None },
            other => return Err(why(format!("the spec names exit kind {other}"))),
        };
        {
            let serve = self.serve()?;
            let _entered = serve.rt.as_ref().ok_or_else(|| why("the process crashed"))?.enter();
            serve.sim.inject_exit_after(&alloc, Duration::ZERO, exit);
        }
        if !clean {
            self.node.host.set_scope(alloc.clone(), BTreeSet::from([4242]));
        }
        self.node.clock.tick(PAST_BACKOFF);
        self.quiesce()
    }

    fn backoff_elapses(&mut self) -> Result<(), Why> {
        self.enabled("BackoffElapses")?;
        self.node.clock.tick(PAST_BACKOFF);
        Ok(())
    }

    fn reclaim_tick(&mut self, ord: i64, surface: bool, confirmed: bool) -> Result<(), Why> {
        self.enabled("reclamation")?;
        let alloc = self.alloc_of(ord)?;
        if !surface {
            let host = self.node.host.clone();
            let id = alloc.clone();
            self.reader.block_on(async move { host.discard_artifacts(&id).await })?;
        }
        if surface && !confirmed {
            self.node.host.inject_probe_fault(std::io::ErrorKind::Other);
        }
        self.tick_parking("vm-reclamation", node_target())
    }

    fn fail_closed_stop(&mut self, _ord: i64, recorded: bool, clean: bool) -> Result<(), Why> {
        self.enabled("FailClosedStop")?;
        // the activation fails over a Running row: the Start arm's fail-closed helper destroys it
        self.serve()?
            .owner
            .script_activations([crate::shared_network_test_ports::TestActivateOutcome::Refused]);
        self.node.intent.down.store(!recorded, Ordering::SeqCst);
        self.node.leave_surface.store(!clean, Ordering::SeqCst);
        self.arm(1, true);
        let result = self.tick_parking("workload-lifecycle", target());
        self.node.intent.down.store(false, Ordering::SeqCst);
        result
    }

    fn restamp(&mut self, ord: i64) -> Result<(), Why> {
        self.enabled("Restamp")?;
        let alloc = self.alloc_of(ord)?;
        let serve = self.serve()?;
        let _entered = serve.rt.as_ref().ok_or_else(|| why("the process crashed"))?.enter();
        serve.sim.inject_exit_after(
            &alloc,
            Duration::ZERO,
            ExitKind::Crashed { exit_code: Some(1), signal: None },
        );
        drop(_entered);
        self.quiesce()
    }

    fn crash(&mut self) -> Result<(), Why> {
        self.parks.clear();
        self.inflight = None;
        self.intent_gates.clear();
        self.stop_gate = None;
        *self.node.intent.gates.lock() = std::collections::VecDeque::new();
        *self.node.stop_gate.lock() = None;
        drop(self.serve.rt.take());
        self.down = true;
        Ok(())
    }

    fn boot(&mut self) -> Result<(), Why> {
        if !self.down {
            return Err(why("`Boot` is enabled only after a crash"));
        }
        self.serve = boot_serve(&self.node);
        self.down = false;
        let serve = self.serve()?;
        self.reader
            .block_on(converge(&serve.state))
            .map_err(|e| why(format!("boot reclamation: {e}")))
    }

    fn delete_begin(&mut self) -> Result<(), Why> {
        self.enabled("DeleteBegin")?;
        let serve = self.serve()?;
        self.reader.block_on(delete_workload(
            AxumState(serve.state.clone()),
            HeaderMap::new(),
            Path(WORKLOAD.to_owned()),
            Query(DeleteWorkloadQuery { volumes: false }),
        ))?;
        Ok(())
    }

    /// The completion executor: the head transaction, with the history reclaim stopped at the
    /// executor's own reclaim handle (the completion's second mutation is `ReclaimHistory`).
    fn delete_complete(&mut self) -> Result<(), Why> {
        self.enabled("DeleteComplete")?;
        // The reclaim fails at the observation store's own driven port: the scaffold seam
        // `SimObservationStore::inject_retire_history_failure` (test support, section 3.7.1).
        self.node.obs.inject_retire_history_failure(true);
        let result = self.tick_parking("workload-lifecycle", target());
        result
    }

    fn reclaim_history(&mut self) -> Result<(), Why> {
        self.enabled("ReclaimHistory")?;
        let serve = self.serve()?;
        self.reader.block_on(converge(&serve.state)).map_err(|e| why(format!("the reclaim: {e}")))
    }

    fn hazard_only(&self, action: &'static str) -> Result<(), Why> {
        Err(why(format!(
            "`{action}` is a hazard-only action: `th_conf_main` runs with no hazard named, so the spec never enables it"
        )))
    }
}

/// The class of the end a termination record carries (the pinned join, section 3.4c): the stop
/// intent's class when one stands beside an explained end, `lost` for a vanished execution, `exit`
/// for an exit with no intent, `crash` for a crash beside an intent.
fn end_class(record: &overdrive_core::termination_history::TerminationRecord) -> &'static str {
    let lost = matches!(record.reason, Some(TransitionReason::ExecutionLost { .. }));
    match (&record.stop_intent, record.state) {
        (_, _) if lost => "lost",
        (None, _) => "exit",
        (Some(fact), AllocState::Terminated) => intent_class(fact),
        (Some(_), _) => "crash",
    }
}

struct ThDriver {
    core: ThCore,
}

impl ThDriver {
    fn new() -> Self {
        Self { core: ThCore::new() }
    }
}

impl QuintDriver for ThDriver {
    type State = ThState;

    fn config() -> Config {
        Config {
            state: &[],
            nondet: &[concat!("th_conf_main::", "termination_history::conf_step")],
        }
    }

    fn step(&mut self, step: &Step) -> quint_connect::Result {
        let core = &mut self.core;
        switch!(step {
            init => core.at("init", ThCore::init)?,
            Evaluate(mode: String) => core.at("Evaluate", |c| c.evaluate(&mode))?,
            SetIntent(intent: String) => core.at("SetIntent", |c| c.set_intent(&intent))?,
            Refuse => core.at("Refuse", ThCore::refuse)?,
            Launch(ord: i64, ok: bool) => core.at("Launch", |c| c.launch(ord, ok))?,
            DispatchReturnsErr(ord: i64, recorded: bool) => {
                core.at("DispatchReturnsErr", |c| c.dispatch_returns_err(ord, recorded))?;
            }
            EndLaunch(ord: i64, ok: bool) => core.at("EndLaunch", |c| c.end_launch(ord, ok))?,
            RecordIntent(ord: i64, cause: String, ok: bool) => {
                core.at("RecordIntent", |c| c.record_intent(ord, &cause, ok))?;
            }
            CommitIntent(ord: i64, ok: bool) => core.at("CommitIntent", |c| c.commit_intent(ord, ok))?,
            WithdrawIntent(ord: i64) => core.at("WithdrawIntent", |c| c.withdraw_intent(ord))?,
            DestroyRunning(ord: i64, ok: bool, clean: bool) => {
                core.at("DestroyRunning", |c| c.destroy_running(ord, ok, clean))?;
            }
            ObserverWrite(ord: i64, kind: String, ok: bool, clean: bool) => {
                core.at("ObserverWrite", |c| c.observer_write(ord, &kind, ok, clean))?;
            }
            BackoffElapses => core.at("BackoffElapses", ThCore::backoff_elapses)?,
            EndBy(ord: i64, src: String, confirmed: bool) => {
                core.at("EndBy", |c| c.reclaim_tick(ord, src == "reclaim", confirmed))?;
            }
            FailClosedStop(ord: i64, recorded: bool, clean: bool) => {
                core.at("FailClosedStop", |c| c.fail_closed_stop(ord, recorded, clean))?;
            }
            ReclaimLost(ord: i64) => core.at("ReclaimLost", |c| c.reclaim_tick(ord, false, true))?,
            Restamp(ord: i64) => core.at("Restamp", |c| c.restamp(ord))?,
            AppendRec(_ord: i64) => core.at("AppendRec", |c| c.hazard_only("AppendRec"))?,
            RetireFirst => core.at("RetireFirst", |c| c.hazard_only("RetireFirst"))?,
            Crash => core.at("Crash", ThCore::crash)?,
            Boot => core.at("Boot", ThCore::boot)?,
            DeleteBegin => core.at("DeleteBegin", ThCore::delete_begin)?,
            DeleteComplete => core.at("DeleteComplete", ThCore::delete_complete)?,
            ReclaimHistory => core.at("ReclaimHistory", ThCore::reclaim_history)?,
            Redeclare => core.at("Redeclare", ThCore::declare)?,
            Idle => core.at("Idle", |_| Ok(()))?,
        })
    }
}

impl State<ThDriver> for ThState {
    fn from_spec(value: Value) -> quint_connect::Result<Self> {
        let spec = Self::from_value(&value)?;
        SPEC_OF_STEP.with(|cell| *cell.borrow_mut() = Some(spec.clone()));
        Ok(spec)
    }

    fn from_driver(driver: &ThDriver) -> quint_connect::Result<Self> {
        let step = driver.core.step_no;
        let spec = SPEC_OF_STEP.with(|cell| cell.borrow().clone());
        let projected = driver.core.observe(spec.as_ref()).map_err(|Why(why)| ThError::Step {
            step,
            action: "projection",
            why,
        })?;
        if let Some(why) = spec.and_then(|spec| spec.divergence(&projected)) {
            return Err(ThError::Divergence { step, why }.into());
        }
        Ok(projected)
    }
}

impl<'de> serde::Deserialize<'de> for ThState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

// ----- the pinned runs: one `#[quint_test]` per conformance named run, then the randomized run -----

/// Named run `CrashLoopBeyondWindowKeepsCount`: `ExactCount`, `Bounded`, `WindowIsNewest` (D1, D2, D3).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "CrashLoopBeyondWindowKeepsCount",
    max_samples = 1
)]
fn quint_th_crash_loop_beyond_window_keeps_count() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `FailedLaunchThenRetryCounted`: `ExactCount`, `RecordIffEnded` (D1, D2).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "FailedLaunchThenRetryCounted",
    max_samples = 1
)]
fn quint_th_failed_launch_then_retry_counted() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `BootAbandonedLaunchRecorded`: `NoHiddenTermination`, `RecordIffEnded` (D1).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "BootAbandonedLaunchRecorded",
    max_samples = 1
)]
fn quint_th_boot_abandoned_launch_recorded() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `NonExitSourcesRecorded`: `OneRecordPerAllocation`, `EndCarriesStandingIntent` (D1, D13 to D15).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "NonExitSourcesRecorded",
    max_samples = 1
)]
fn quint_th_non_exit_sources_recorded() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `RestampAddsNoRecord`: `OneRecordPerAllocation` (D1).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "RestampAddsNoRecord",
    max_samples = 1
)]
fn quint_th_restamp_adds_no_record() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `RaceExitVsStopOneRecord`: `OneRecordPerAllocation`, `CrashStaysVisible` (D1, D15).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "RaceExitVsStopOneRecord",
    max_samples = 1
)]
fn quint_th_race_exit_vs_stop_one_record() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `CrashBeforeFirstRowNoPhantom`: `RecordIffEnded`, `DenseOrdinals` (D1, D2).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "CrashBeforeFirstRowNoPhantom",
    max_samples = 1
)]
fn quint_th_crash_before_first_row_no_phantom() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `DeleteRedeployResetsHistory`: `ExactCount` across the incarnation identity (D4, D10, D11).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "DeleteRedeployResetsHistory",
    max_samples = 1
)]
fn quint_th_delete_redeploy_resets_history() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `CrashBetweenCompletionTransactionAndReclaim`: `ExactCount` after a boot reclaim (D4).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "CrashBetweenCompletionTransactionAndReclaim",
    max_samples = 1
)]
fn quint_th_crash_between_completion_transaction_and_reclaim() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `DispatchErrAfterPendingEndedBeforeSuccessor`: `LowerAllocationsEnded`, `DenseOrdinals` (D8).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "DispatchErrAfterPendingEndedBeforeSuccessor",
    max_samples = 1
)]
fn quint_th_dispatch_err_after_pending_ended_before_successor() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `StuckPendingEndedWhileStoppedAndDeleting`: `L_PENDING_ENDED` (D8).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "StuckPendingEndedWhileStoppedAndDeleting",
    max_samples = 1
)]
fn quint_th_stuck_pending_ended_while_stopped_and_deleting() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `ExitVsEndLaunchOneRecord`: `OneRecordPerAllocation` (D8).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "ExitVsEndLaunchOneRecord",
    max_samples = 1
)]
fn quint_th_exit_vs_end_launch_one_record() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `RefusalRecordedNotCounted`: `ExactRefusals`, `LastRefusalIsNewest` (D6).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "RefusalRecordedNotCounted",
    max_samples = 1
)]
fn quint_th_refusal_recorded_not_counted() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `PersistentCleanupFailurePaced`: the pacing clause of D8 (G-3).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "PersistentCleanupFailurePaced",
    max_samples = 1
)]
fn quint_th_persistent_cleanup_failure_paced() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `LostExecutionEndedOnce`: `L_LOST_ENDED`, `OneRecordPerAllocation` (D16).
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "LostExecutionEndedOnce",
    max_samples = 1
)]
fn quint_th_lost_execution_ended_once() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `StoppedAllocationEndsWithStoppersCauseAfterRestart`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "StoppedAllocationEndsWithStoppersCauseAfterRestart",
    max_samples = 1
)]
fn quint_th_stopped_allocation_ends_with_stoppers_cause_after_restart() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `IntentWriteFailsBeforeArmDestroys`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "IntentWriteFailsBeforeArmDestroys",
    max_samples = 1
)]
fn quint_th_intent_write_fails_before_arm_destroys() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `CrashDuringStopStaysVisible`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "CrashDuringStopStaysVisible",
    max_samples = 1
)]
fn quint_th_crash_during_stop_stays_visible() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `LaunchEndedAfterCrashCarriesIntent`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "LaunchEndedAfterCrashCarriesIntent",
    max_samples = 1
)]
fn quint_th_launch_ended_after_crash_carries_intent() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `LaunchSiteRecordFailsNothingDestroyedEndedByEndLaunch`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "LaunchSiteRecordFailsNothingDestroyedEndedByEndLaunch",
    max_samples = 1
)]
fn quint_th_launch_site_record_fails_nothing_destroyed_ended_by_end_launch() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `NaturalExitObserverDiesLeftoverSurfaceEndsLost`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "NaturalExitObserverDiesLeftoverSurfaceEndsLost",
    max_samples = 1
)]
fn quint_th_natural_exit_observer_dies_leftover_surface_ends_lost() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `StopThenCrashLeftoverSurfaceEndsLostWithIntent`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "StopThenCrashLeftoverSurfaceEndsLostWithIntent",
    max_samples = 1
)]
fn quint_th_stop_then_crash_leftover_surface_ends_lost_with_intent() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `RetriedStopOverGoneExecutionEndsOnceLost`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "RetriedStopOverGoneExecutionEndsOnceLost",
    max_samples = 1
)]
fn quint_th_retried_stop_over_gone_execution_ends_once_lost() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `PlatformKillBusyThenEmptyEndsPlatform`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "PlatformKillBusyThenEmptyEndsPlatform",
    max_samples = 1
)]
fn quint_th_platform_kill_busy_then_empty_ends_platform() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `PlatformReclaimRecordsIntentFirst`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "PlatformReclaimRecordsIntentFirst",
    max_samples = 1
)]
fn quint_th_platform_reclaim_records_intent_first() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `ObserverWriteFailsThenRetriedKeepsFacts`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "ObserverWriteFailsThenRetriedKeepsFacts",
    max_samples = 1
)]
fn quint_th_observer_write_fails_then_retried_keeps_facts() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `StopIntentOrphanSweptAtBoot`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "StopIntentOrphanSweptAtBoot",
    max_samples = 1
)]
fn quint_th_stop_intent_orphan_swept_at_boot() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `ProbeKillWithdrawnWhenVerdictLapses`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "ProbeKillWithdrawnWhenVerdictLapses",
    max_samples = 1
)]
fn quint_th_probe_kill_withdrawn_when_verdict_lapses() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `CommittedProbeKillIsNotWithdrawn`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "CommittedProbeKillIsNotWithdrawn",
    max_samples = 1
)]
fn quint_th_committed_probe_kill_is_not_withdrawn() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `RecordedProbeIntentSurvivesCrashAndIsRedecided`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "RecordedProbeIntentSurvivesCrashAndIsRedecided",
    max_samples = 1
)]
fn quint_th_recorded_probe_intent_survives_crash_and_is_redecided() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `OperatorStopSupersedesRecordedProbeIntent`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "OperatorStopSupersedesRecordedProbeIntent",
    max_samples = 1
)]
fn quint_th_operator_stop_supersedes_recorded_probe_intent() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `DeletingWorkloadCompletesOverRecordedProbeIntent`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "DeletingWorkloadCompletesOverRecordedProbeIntent",
    max_samples = 1
)]
fn quint_th_deleting_workload_completes_over_recorded_probe_intent() -> impl QuintDriver {
    ThDriver::new()
}

/// Named run `HostGateContradictsForgedDeliveryClaim`: the invariants the run asserts in the spec.
/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    test = "HostGateContradictsForgedDeliveryClaim",
    max_samples = 1
)]
fn quint_th_host_gate_contradicts_forged_delivery_claim() -> impl QuintDriver {
    ThDriver::new()
}

#[quint_run(
    spec = "../../specs/quint/termination-history/termination_history.qnt",
    main = "th_conf_main",
    max_samples = 20,
    max_steps = 16
)]
fn quint_th_randomized() -> impl QuintDriver {
    ThDriver::new()
}
