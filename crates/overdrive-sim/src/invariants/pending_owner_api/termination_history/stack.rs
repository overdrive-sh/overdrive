//! The shared composition of the termination-history scenarios.
//!
//! The shared composition of the termination-history scenarios: the production owner stack with
//! decorators at three driven ports (observation, driver, intent), the production `ProbeRunner`
//! beside the driver, and one generic world over a scenario's rows and checks.
//!
//! Every decorator only orders, counts or refuses: none authors a row, a record, an intent or a
//! probe result. The rows are written by the action shim, the exit observer, the reclamation
//! executor and the launch-end executor; the probe results by the production `ProbeRunner`; the
//! intents by `PersistentStopIntents`. The decorators expose what crossed their port, so an oracle
//! reads the order of effects without reading a component's private state.
//!
//! * [`LedgerObservation`] appends `row:<alloc>:<state>` for every accepted terminal write to the
//!   ledger, keeps every lifecycle write it saw (`terminal_writes`), and can refuse the next
//!   `Running` writes of a workload (the one store failure that leaves a launch `Pending`).
//! * [`LedgerDriver`] appends `hook:<alloc>` and `release:<alloc>`, records every `Driver::stop`
//!   with the instant it arrived, and plays the VM driver's three probe-supervision hooks over the
//!   production `ProbeRunner` (`VmDriver::on_alloc_running`, `on_alloc_terminal` and
//!   `on_alloc_stable` call exactly `start_alloc`, `stop_alloc` and `stop_role` plus
//!   `start_liveness`), because `SimDriver` supervises no probe.
//! * [`LedgerIntentStore`] appends `intent:<alloc>` for every write under a stop-intent key and
//!   `clear:<alloc>` for every delete of one.

#![allow(clippy::too_many_lines, clippy::doc_markdown)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::Stream;
use overdrive_control_plane::action_shim::ShimError;
use overdrive_control_plane::reconciler_runtime::ConvergenceError;
use overdrive_control_plane::worker::exit_observer;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{IntentKey, WorkloadIntent};
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::ca::issue_failure::SvidIssueFailure;
use overdrive_core::ca::issued_certificate_row::IssuedCertificateRow;
use overdrive_core::id::{
    AllocationId, CorrelationKey, IncarnationId, IssuanceOrdinal, NodeId, ServiceId, WorkloadId,
};
use overdrive_core::observation::ProbeResultRow;
use overdrive_core::public_ingress::{
    GatewayApplicationStatusRowV1, PublicCertifiedKeyId, PublicCertifiedKeyStatusRowV1,
};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::termination_history::{
    PlacementRefusalCause, PlacementRefusalHistory, TerminationRecord,
};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverType,
    EndObservation, ExitEvent, LaunchSupersession, Resources,
};
use overdrive_core::traits::intent_store::{
    IntentStore, IntentStoreError, IntentSubscriptionEvent, PutOutcome, StateSnapshot, TxnOp,
    TxnOutcome,
};
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRow, AllocState, AllocStatusRow, LagAwareSubscription, NodeHealthRow,
    ObservationStore, ObservationStoreError, ObservationWrite, ServiceBackendRow, TransitionSource,
    WorkloadSvidIssueStatusRowV1,
};
use overdrive_core::traits::stop_intent::StopIntentView as _;
use overdrive_core::transition_reason::TerminalCondition;
use overdrive_core::workflow::{SignalKey, SignalValue, WorkflowStatus};
use overdrive_store_local::LocalIntentStore;
use overdrive_worker::GuestListenerBoard;
use overdrive_worker::probe_runner::ProbeRunner;
use parking_lot::Mutex;

use crate::FaultClass;
use crate::adapters::clock::SimClock;
use crate::adapters::driver::SimDriver;
use crate::adapters::guest_stream_dial::SimGuestStreamDial;
use crate::adapters::observation_store::SimObservationStore;
use crate::adapters::probers::{SimHttpProber, SimTcpProber};
use crate::adapters::vm_host_state::SimVmHostState;
use crate::harness::{TickPacer, TimelineWorld, Trace, Violation, settle};
use crate::invariants::owner_stack::{
    HOST, OWNER_TICK, ObservationFaults, OwnerStack, OwnerTicked, STOP_FAILURE_REASON,
    advance_owner_ticks, is_observation_write_failure, is_stop_failure, violation,
};
use crate::invariants::teardown_trajectory::{Phase, read_phase};
use crate::schedule::Row;

/// The shared, ordered effect ledger of one run.
pub(crate) type Ledger = Arc<Mutex<Vec<String>>>;

/// The peer a refused `Running` write names.
pub(crate) const LOST_RUNNING_PEER: &str = "sim-lost-running-write";

/// One lifecycle write the observation port saw.
#[derive(Debug, Clone)]
pub(crate) struct LifecycleWrite {
    /// The row proposed.
    pub row: AllocStatusRow,
    /// The writer.
    pub source: TransitionSource,
    /// Whether the store accepted it (an occurrence was appended).
    pub accepted: bool,
}

impl LifecycleWrite {
    /// Whether the write ends the allocation.
    pub(crate) const fn is_terminal(&self) -> bool {
        self.row.state.is_terminal()
    }
}

/// A decorator over the node's observation store.
pub(crate) struct LedgerObservation {
    inner: Arc<SimObservationStore>,
    ledger: Ledger,
    writes: Mutex<Vec<LifecycleWrite>>,
    lost_running: Mutex<BTreeMap<WorkloadId, u32>>,
    /// The next `retire_workload_history` fails once.
    retire_fails_once: AtomicBool,
    /// How many `retire_workload_history` calls the one-shot failure refused.
    retire_failures: AtomicUsize,
}

impl LedgerObservation {
    const fn over(inner: Arc<SimObservationStore>, ledger: Ledger) -> Self {
        Self {
            inner,
            ledger,
            writes: Mutex::new(Vec::new()),
            lost_running: Mutex::new(BTreeMap::new()),
            retire_fails_once: AtomicBool::new(false),
            retire_failures: AtomicUsize::new(0),
        }
    }

    /// Fail the next `retire_workload_history` call, once: the history reclamation that follows a
    /// deletion's head transaction is refused after the transaction committed.
    pub(crate) fn fail_next_retire(&self) {
        self.retire_fails_once.store(true, Ordering::SeqCst);
    }

    /// Stop arming the one-shot retire failure (a heal before it was consumed).
    pub(crate) fn clear_retire_failure(&self) {
        self.retire_fails_once.store(false, Ordering::SeqCst);
    }

    /// How many reclamations the one-shot failure refused.
    pub(crate) fn retire_failures(&self) -> usize {
        self.retire_failures.load(Ordering::SeqCst)
    }

    /// Refuse the next `count` `Running` writes of `workload`: the launch's dispatch then returns
    /// with the row left `Pending`.
    pub(crate) fn lose_running_writes(&self, workload: &WorkloadId, count: u32) {
        self.lost_running.lock().insert(workload.clone(), count);
    }

    /// Stop refusing `Running` writes.
    pub(crate) fn clear_lost_running_writes(&self) {
        self.lost_running.lock().clear();
    }

    /// Every lifecycle write that reached the port, oldest first.
    pub(crate) fn lifecycle_writes(&self) -> Vec<LifecycleWrite> {
        self.writes.lock().clone()
    }

    fn take_lost_running(&self, workload: &WorkloadId) -> bool {
        let mut armed = self.lost_running.lock();
        match armed.get_mut(workload) {
            Some(left) if *left > 0 => {
                *left -= 1;
                true
            }
            _ => false,
        }
    }
}

#[async_trait]
impl ObservationStore for LedgerObservation {
    async fn public_certified_key_status_row(
        &self,
        id: &PublicCertifiedKeyId,
    ) -> Result<Option<PublicCertifiedKeyStatusRowV1>, ObservationStoreError> {
        self.inner.public_certified_key_status_row(id).await
    }

    async fn gateway_application_status_row(
        &self,
        node_id: &NodeId,
    ) -> Result<Option<GatewayApplicationStatusRowV1>, ObservationStoreError> {
        self.inner.gateway_application_status_row(node_id).await
    }

    async fn record_workload_svid_issue_failure(
        &self,
        alloc_id: &AllocationId,
        node_id: &NodeId,
        failure: SvidIssueFailure,
    ) -> Result<(), ObservationStoreError> {
        self.inner.record_workload_svid_issue_failure(alloc_id, node_id, failure).await
    }

    async fn workload_svid_issue_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<WorkloadSvidIssueStatusRowV1>, ObservationStoreError> {
        self.inner.workload_svid_issue_status_row(alloc_id).await
    }

    async fn write(&self, row: ObservationWrite) -> Result<(), ObservationStoreError> {
        self.inner.write(row).await
    }

    async fn write_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        if current.state == AllocState::Running && self.take_lost_running(&current.workload_id) {
            return Err(ObservationStoreError::Unreachable { peer: LOST_RUNNING_PEER.to_owned() });
        }
        let occurrence = self.inner.write_alloc_lifecycle(current.clone(), source).await?;
        let accepted = occurrence.is_some();
        if accepted && current.state.is_terminal() {
            self.ledger.lock().push(format!("row:{}:{:?}", current.alloc_id, current.state));
        }
        self.writes.lock().push(LifecycleWrite { row: current, source, accepted });
        Ok(occurrence)
    }

    async fn alloc_lifecycle_occurrences(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        self.inner.alloc_lifecycle_occurrences(alloc_id).await
    }

    async fn workload_terminations(
        &self,
        workload_id: &WorkloadId,
        incarnation: IncarnationId,
    ) -> Result<Vec<TerminationRecord>, ObservationStoreError> {
        self.inner.workload_terminations(workload_id, incarnation).await
    }

    async fn workload_placement_refusals(
        &self,
        workload_id: &WorkloadId,
        incarnation: IncarnationId,
    ) -> Result<PlacementRefusalHistory, ObservationStoreError> {
        self.inner.workload_placement_refusals(workload_id, incarnation).await
    }

    async fn record_placement_refusal(
        &self,
        workload_id: &WorkloadId,
        incarnation: IncarnationId,
        node_id: &NodeId,
        cause: PlacementRefusalCause,
        refused_at: UnixInstant,
    ) -> Result<(), ObservationStoreError> {
        self.inner
            .record_placement_refusal(workload_id, incarnation, node_id, cause, refused_at)
            .await
    }

    async fn retire_workload_history(
        &self,
        workload_id: &WorkloadId,
        below: IncarnationId,
    ) -> Result<(), ObservationStoreError> {
        if self.retire_fails_once.swap(false, Ordering::SeqCst) {
            self.retire_failures.fetch_add(1, Ordering::SeqCst);
            return Err(ObservationStoreError::Io(std::io::Error::other(
                "the history reclamation was refused once",
            )));
        }
        self.inner.retire_workload_history(workload_id, below).await
    }

    async fn subscribe_all_events(&self) -> Result<LagAwareSubscription, ObservationStoreError> {
        self.inner.subscribe_all_events().await
    }

    async fn alloc_status_rows(&self) -> Result<Vec<AllocStatusRow>, ObservationStoreError> {
        self.inner.alloc_status_rows().await
    }

    async fn alloc_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<AllocStatusRow>, ObservationStoreError> {
        self.inner.alloc_status_row(alloc_id).await
    }

    async fn node_health_rows(&self) -> Result<Vec<NodeHealthRow>, ObservationStoreError> {
        self.inner.node_health_rows().await
    }

    async fn issued_certificate_rows(
        &self,
    ) -> Result<Vec<IssuedCertificateRow>, ObservationStoreError> {
        self.inner.issued_certificate_rows().await
    }

    async fn next_issuance_ordinal(&self) -> Result<IssuanceOrdinal, ObservationStoreError> {
        self.inner.next_issuance_ordinal().await
    }

    async fn service_backends_rows(
        &self,
        service_id: &ServiceId,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.service_backends_rows(service_id).await
    }

    async fn all_service_backends_rows(
        &self,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.all_service_backends_rows().await
    }

    async fn write_probe_result(&self, row: ProbeResultRow) -> Result<(), ObservationStoreError> {
        self.inner.write_probe_result(row).await
    }

    async fn list_probe_results_for_alloc(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<ProbeResultRow>, ObservationStoreError> {
        self.inner.list_probe_results_for_alloc(alloc_id).await
    }

    async fn workflow_terminal_rows(
        &self,
    ) -> Result<Vec<(CorrelationKey, WorkflowStatus)>, ObservationStoreError> {
        self.inner.workflow_terminal_rows().await
    }

    async fn workflow_signal(
        &self,
        key: &SignalKey,
    ) -> Result<Option<SignalValue>, ObservationStoreError> {
        self.inner.workflow_signal(key).await
    }
}

/// A decorator over the node's driver: the effect ledger, the stop log and the VM driver's probe
/// supervision hooks.
pub(crate) struct LedgerDriver {
    inner: Arc<SimDriver>,
    ledger: Ledger,
    clock: Arc<SimClock>,
    probe_runner: Option<Arc<ProbeRunner>>,
    stops: Mutex<Vec<(Duration, AllocationId)>>,
}

impl LedgerDriver {
    /// Every `Driver::stop` that reached the port (failed ones included) with the logical instant it
    /// arrived at, oldest first.
    pub(crate) fn stops(&self) -> Vec<(Duration, AllocationId)> {
        self.stops.lock().clone()
    }

    /// The instants at which a stop of `alloc` reached the port.
    pub(crate) fn stop_instants_of(&self, alloc: &AllocationId) -> Vec<Duration> {
        self.stops.lock().iter().filter(|(_, a)| a == alloc).map(|(at, _)| *at).collect()
    }
}

#[async_trait]
impl Driver for LedgerDriver {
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
        self.inner.start(spec, supersession).await
    }

    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        self.inner.release_for_exit_emission(handle).await;
    }

    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
        self.stops.lock().push((self.clock.unix_now(), handle.alloc.clone()));
        self.inner.stop(handle).await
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

    fn take_exit_receiver(&self) -> Option<tokio::sync::mpsc::Receiver<ExitEvent>> {
        self.inner.take_exit_receiver()
    }

    fn on_alloc_running(&self, spec: &AllocationSpec) {
        self.inner.on_alloc_running(spec);
        if let Some(runner) = &self.probe_runner {
            let _token = runner.start_alloc(spec);
        }
    }

    fn on_alloc_terminal(&self, alloc_id: &AllocationId) {
        self.ledger.lock().push(format!("hook:{alloc_id}"));
        self.inner.on_alloc_terminal(alloc_id);
        if let Some(runner) = &self.probe_runner {
            runner.stop_alloc(alloc_id);
        }
    }

    fn on_alloc_stable(&self, alloc_id: &AllocationId) {
        self.inner.on_alloc_stable(alloc_id);
        if let Some(runner) = &self.probe_runner {
            runner.stop_role(alloc_id, overdrive_core::observation::ProbeRole::Startup);
            runner.start_liveness(alloc_id);
        }
    }

    fn live_allocations(&self) -> Option<Vec<AllocationId>> {
        self.inner.live_allocations()
    }

    fn try_begin_reclamation(&self, alloc: &AllocationId) -> bool {
        self.inner.try_begin_reclamation(alloc)
    }

    fn release_supervision(&self, alloc: &AllocationId) {
        self.ledger.lock().push(format!("release:{alloc}"));
        self.inner.release_supervision(alloc);
    }
}

/// A decorator over the node's intent store: the order of the stop-intent writes and clears.
pub(crate) struct LedgerIntentStore {
    inner: Arc<LocalIntentStore>,
    ledger: Ledger,
}

impl LedgerIntentStore {
    /// The allocation a stop-intent key names, if `key` is one.
    fn alloc_of(key: &[u8]) -> Option<AllocationId> {
        IntentKey::stopping_ids_of(key).map(|(_, alloc)| alloc)
    }

    fn note_write(&self, key: &[u8]) {
        if let Some(alloc) = Self::alloc_of(key) {
            self.ledger.lock().push(format!("intent:{alloc}"));
        }
    }

    fn note_clear(&self, key: &[u8]) {
        if let Some(alloc) = Self::alloc_of(key) {
            self.ledger.lock().push(format!("clear:{alloc}"));
        }
    }
}

#[async_trait]
impl IntentStore for LedgerIntentStore {
    async fn get(&self, key: &[u8]) -> Result<Option<Bytes>, IntentStoreError> {
        self.inner.get(key).await
    }

    async fn put(&self, key: &[u8], value: &[u8]) -> Result<(), IntentStoreError> {
        self.inner.put(key, value).await?;
        self.note_write(key);
        Ok(())
    }

    async fn put_if_absent(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<PutOutcome, IntentStoreError> {
        let outcome = self.inner.put_if_absent(key, value).await?;
        if matches!(outcome, PutOutcome::Inserted) {
            self.note_write(key);
        }
        Ok(outcome)
    }

    async fn delete(&self, key: &[u8]) -> Result<(), IntentStoreError> {
        self.inner.delete(key).await?;
        self.note_clear(key);
        Ok(())
    }

    async fn txn(&self, ops: Vec<TxnOp>) -> Result<TxnOutcome, IntentStoreError> {
        let touched: Vec<(bool, Bytes)> = ops
            .iter()
            .filter_map(|op| match op {
                TxnOp::Put { key, .. } => Some((true, key.clone())),
                TxnOp::Delete { key } => Some((false, key.clone())),
                _ => None,
            })
            .collect();
        let outcome = self.inner.txn(ops).await?;
        if matches!(outcome, TxnOutcome::Committed) {
            for (is_write, key) in touched {
                if is_write {
                    self.note_write(&key);
                } else {
                    self.note_clear(&key);
                }
            }
        }
        Ok(outcome)
    }

    async fn watch(
        &self,
        prefix: &[u8],
    ) -> Result<Box<dyn Stream<Item = IntentSubscriptionEvent> + Send + Unpin>, IntentStoreError>
    {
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

/// The owner stack with its three decorators.
pub(crate) struct StopBed {
    pub stack: OwnerStack,
    pub observation: Arc<LedgerObservation>,
    pub driver: Arc<LedgerDriver>,
    pub guest_dial: Arc<SimGuestStreamDial>,
    /// The node's simulated OS (the node's `vm_host_state`): `set_scope` leaves a VM's cgroup scope
    /// standing.
    pub host: SimVmHostState,
    pub ledger: Ledger,
}

impl StopBed {
    /// Build the stack over `reconcilers`, with the exit observer consuming the driver's exits and,
    /// when `probes` is set, the production `ProbeRunner` supervising the workloads' probes.
    pub(crate) async fn build(
        entropy_seed: u64,
        reconcilers: Vec<overdrive_reconcilers::AnyReconciler>,
        probes: bool,
    ) -> Result<Self, Violation> {
        let clock = Arc::new(SimClock::new());
        let ledger: Ledger = Arc::default();
        let guest_dial = Arc::new(SimGuestStreamDial::new());
        let observation_slot: Arc<Mutex<Option<Arc<LedgerObservation>>>> = Arc::default();
        let driver_slot: Arc<Mutex<Option<Arc<LedgerDriver>>>> = Arc::default();

        let for_observation = (Arc::clone(&observation_slot), Arc::clone(&ledger));
        let for_driver = (
            Arc::clone(&observation_slot),
            Arc::clone(&driver_slot),
            Arc::clone(&ledger),
            Arc::clone(&clock),
            Arc::clone(&guest_dial),
        );
        let for_intent = Arc::clone(&ledger);
        let mut stack = OwnerStack::build_with(
            Arc::clone(&clock),
            entropy_seed,
            reconcilers,
            move |inner| {
                let observation = Arc::new(LedgerObservation::over(inner, for_observation.1));
                *for_observation.0.lock() = Some(Arc::clone(&observation));
                observation as Arc<dyn ObservationStore>
            },
            move |inner| {
                let (observation_slot, driver_slot, ledger, clock, dial) = for_driver;
                let probe_runner = probes.then(|| {
                    let observation = observation_slot
                        .lock()
                        .clone()
                        .unwrap_or_else(|| unreachable!("the observation port is built first"));
                    Arc::new(ProbeRunner::new(
                        Arc::new(SimTcpProber::new()),
                        Arc::new(SimHttpProber::new()),
                        Arc::clone(&clock) as Arc<dyn Clock>,
                        observation as Arc<dyn ObservationStore>,
                        dial,
                        Arc::new(GuestListenerBoard::new()),
                    ))
                });
                let driver = Arc::new(LedgerDriver {
                    inner,
                    ledger,
                    clock,
                    probe_runner,
                    stops: Mutex::new(Vec::new()),
                });
                *driver_slot.lock() = Some(Arc::clone(&driver));
                driver as Arc<dyn Driver>
            },
            move |inner| {
                Arc::new(LedgerIntentStore { inner, ledger: for_intent }) as Arc<dyn IntentStore>
            },
        )
        .await
        .map_err(violation)?;
        let observation = observation_slot
            .lock()
            .clone()
            .unwrap_or_else(|| unreachable!("build_with calls the observation closure once"));
        let driver = driver_slot
            .lock()
            .clone()
            .unwrap_or_else(|| unreachable!("build_with calls the driver closure once"));
        let host = SimVmHostState::new();
        stack.state.vm_host_state = Arc::new(host.clone());
        // At activation the observer takes the stop-intent read and clear ports (feature-delta
        // section 3.7.1: after `clock`, before the runtime).
        exit_observer::spawn_with_runtime(
            stack.state.obs.clone(),
            Arc::clone(&driver) as Arc<dyn Driver>,
            stack.state.lifecycle_events.clone(),
            Arc::clone(&clock) as Arc<dyn Clock>,
            stack.state.stop_intents.clone(),
            stack.state.stop_intents.clone(),
            None,
            tokio_util::sync::CancellationToken::new(),
        );
        Ok(Self { stack, observation, driver, guest_dial, host, ledger })
    }
}

/// What one owner tick left, for the oracles that judge a trajectory.
#[derive(Debug, Clone)]
pub(crate) struct Frame {
    /// The head phase of each workload.
    pub phases: BTreeMap<WorkloadId, Phase>,
    /// The standing stop intents, by allocation.
    pub standing: BTreeMap<AllocationId, overdrive_core::traits::stop_intent::StopIntentFact>,
}

/// A scenario's rows, checks and state, over the shared world.
pub(crate) trait StopScenario: Sized + Send + 'static {
    /// The scenario's closed row type.
    type Row: Row + Send + Sync + 'static;
    /// What the scenario keeps beside the shared world.
    type State: Default + Send + Sync;
    /// The scenario's catalogue name.
    const NAME: &'static str;
    /// Heal ticks the liveness check may consume.
    const LIVENESS_TICKS: u64;
    /// Whether the probe supervision is composed and `service-lifecycle` ticks beside
    /// `workload-lifecycle`.
    const PROBES: bool = false;
    /// Whether `vm-reclamation` ticks beside `workload-lifecycle`, over the bed's simulated host.
    const RECLAMATION: bool = false;

    /// The row's op name.
    fn op(row: &Self::Row) -> &'static str;
    /// The fault class of a fault row.
    fn class(row: &Self::Row) -> Option<FaultClass>;
    /// Apply one row.
    fn apply(
        world: &mut StopWorld<Self>,
        row: &Self::Row,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send;
    /// Clear the faults of `class` the scenario armed (the `heal` row).
    fn heal(world: &mut StopWorld<Self>, class: FaultClass);
    /// The safety property, checked after every row and heal tick.
    fn safety(world: &StopWorld<Self>) -> Result<(), Violation>;
    /// The liveness property, checked after every heal tick.
    fn liveness(world: &StopWorld<Self>) -> Result<(), Violation>;
    /// The scenario's part of the final state.
    fn final_state(world: &StopWorld<Self>) -> String;
    /// Read what the scenario needs through an async port after the world recorded a frame (the
    /// history readers, the head). The default reads nothing.
    fn sample(_world: &mut StopWorld<Self>) -> impl Future<Output = Result<(), Violation>> + Send {
        async { Ok(()) }
    }
}

/// The world every termination-history scenario drives.
pub(crate) struct StopWorld<S: StopScenario> {
    pub bed: StopBed,
    workload_reconciler: ReconcilerName,
    service_reconciler: ReconcilerName,
    reclamation_reconciler: ReconcilerName,
    pacer: TickPacer,
    tick: u64,
    /// The workloads the world ticks, in id order.
    pub workloads: BTreeSet<WorkloadId>,
    /// The frames the owner ticks recorded.
    pub frames: Vec<Frame>,
    /// The last description of each allocation the trace recorded.
    reported: BTreeMap<AllocationId, String>,
    pub observations: ObservationFaults,
    /// `Driver::stop` is scripted to fail.
    pub stop_failing: bool,
    /// `Running` writes are being refused.
    pub running_write_lost: bool,
    /// The scenario's own state.
    pub scenario: S::State,
}

impl<S: StopScenario> StopWorld<S> {
    /// Build the world for a plan with this entropy seed.
    pub(crate) async fn build(entropy_seed: u64) -> Result<Self, Violation> {
        let mut reconcilers = vec![overdrive_control_plane::workload_lifecycle()];
        if S::PROBES {
            reconcilers.push(overdrive_control_plane::service_lifecycle());
        }
        if S::RECLAMATION {
            reconcilers.push(overdrive_control_plane::vm_reclamation());
        }
        let bed = StopBed::build(entropy_seed, reconcilers, S::PROBES).await?;
        let name = |text: &str| {
            ReconcilerName::new(text)
                .map_err(|error| violation(format!("reconciler name {text}: {error:?}")))
        };
        Ok(Self {
            bed,
            workload_reconciler: name("workload-lifecycle")?,
            service_reconciler: name("service-lifecycle")?,
            reclamation_reconciler: name("vm-reclamation")?,
            pacer: TickPacer::new(OWNER_TICK),
            tick: 0,
            workloads: BTreeSet::new(),
            frames: Vec::new(),
            reported: BTreeMap::new(),
            observations: ObservationFaults::default(),
            stop_failing: false,
            running_write_lost: false,
            scenario: S::State::default(),
        })
    }

    /// The allocation rows of the tracked workloads, read through the store's snapshot accessor (the
    /// world's own reads never pass through a faulted `alloc_status_rows` read).
    pub(crate) fn rows(&self) -> BTreeMap<AllocationId, AllocStatusRow> {
        self.bed
            .stack
            .sim_obs
            .alloc_status_snapshot()
            .into_values()
            .filter(|row| self.workloads.contains(&row.workload_id))
            .map(|row| (row.alloc_id.clone(), row))
            .collect()
    }

    /// The rows of one workload, in allocation-id order.
    pub(crate) fn rows_of(&self, workload: &WorkloadId) -> Vec<AllocStatusRow> {
        self.rows().into_values().filter(|row| &row.workload_id == workload).collect()
    }

    /// The workload's `Running` allocation, if it has one.
    pub(crate) fn running_alloc_of(&self, workload: &WorkloadId) -> Option<AllocationId> {
        self.rows_of(workload)
            .into_iter()
            .find(|row| row.state == AllocState::Running)
            .map(|row| row.alloc_id)
    }

    /// Declare a Service workload below the submit handler (no address is assigned).
    pub(crate) async fn declare(&mut self, intent: &WorkloadIntent, workload: &WorkloadId) {
        declare_workload(&*self.bed.stack.state.store, intent).await;
        self.workloads.insert(workload.clone());
    }

    /// `POST /v1/workloads` through the production handler.
    pub(crate) async fn submit(
        &mut self,
        workload: &WorkloadId,
        spec: SubmitSpecInput,
    ) -> Result<(), Violation> {
        use axum::extract::State;
        use axum::http::HeaderMap;
        use overdrive_control_plane::api::SubmitWorkloadRequest;
        use overdrive_control_plane::handlers::submit_workload;
        let response = submit_workload(
            State(self.bed.stack.state.clone()),
            HeaderMap::new(),
            axum::Json(SubmitWorkloadRequest { spec }),
        )
        .await
        .map_err(|error| violation(format!("submit of {workload}: {error:?}")))?;
        if !response.status().is_success() {
            return Err(violation(format!("submit of {workload} answered {}", response.status())));
        }
        self.workloads.insert(workload.clone());
        Ok(())
    }

    /// `POST /v1/workloads/{id}/stop` through the production handler.
    pub(crate) async fn stop(&self, workload: &WorkloadId) -> Result<(), Violation> {
        use axum::extract::{Path, State};
        overdrive_control_plane::handlers::stop_workload(
            State(self.bed.stack.state.clone()),
            Path(workload.to_string()),
        )
        .await
        .map(|_| ())
        .map_err(|error| violation(format!("stop of {workload}: {error:?}")))
    }

    /// `POST /v1/workloads/{id}/restart` through the production handler.
    pub(crate) async fn restart(&self, workload: &WorkloadId) -> Result<(), Violation> {
        use axum::extract::{Path, State};
        overdrive_control_plane::handlers::restart_workload(
            State(self.bed.stack.state.clone()),
            Path(workload.to_string()),
        )
        .await
        .map(|_| ())
        .map_err(|error| violation(format!("restart of {workload}: {error:?}")))
    }

    /// `DELETE /v1/workloads/{id}` through the production handler.
    pub(crate) async fn delete(&self, workload: &WorkloadId) -> Result<(), Violation> {
        use axum::extract::{Path, Query, State};
        use axum::http::HeaderMap;
        let response = overdrive_control_plane::handlers::delete_workload(
            State(self.bed.stack.state.clone()),
            HeaderMap::new(),
            Path(workload.to_string()),
            Query(overdrive_control_plane::api::DeleteWorkloadQuery::default()),
        )
        .await
        .map_err(|error| violation(format!("delete of {workload}: {error:?}")))?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(violation(format!("delete of {workload} answered {}", response.status())))
        }
    }

    /// Crash `alloc`: its exit fires `after` from now.
    pub(crate) fn crash(&self, alloc: &AllocationId, after: Duration) {
        self.bed.stack.sim_driver.inject_exit_after(
            alloc,
            after,
            overdrive_core::traits::driver::ExitKind::Crashed { exit_code: Some(1), signal: None },
        );
    }

    /// The supervisor of `alloc` is gone: the driver's supervision claim on it is retired without
    /// an exit event, so the row stays `Running` with no claim held (a process death after the
    /// execution ended, or a watcher that is gone).
    pub(crate) fn lose_supervision(&self, alloc: &AllocationId) {
        self.bed.stack.sim_driver.release_supervision(alloc);
    }

    /// Script `Driver::stop` to fail until [`Self::release_stops`].
    pub(crate) fn hold_stops(&mut self) {
        self.bed.stack.sim_driver.script_stop_failure(Some(STOP_FAILURE_REASON));
        self.stop_failing = true;
    }

    /// Let `Driver::stop` succeed again.
    pub(crate) fn release_stops(&mut self) {
        self.bed.stack.sim_driver.script_stop_failure(None);
        self.stop_failing = false;
    }

    /// Refuse the next `count` `Running` writes of `workload`.
    pub(crate) fn lose_running_writes(&mut self, workload: &WorkloadId, count: u32) {
        self.bed.observation.lose_running_writes(workload, count);
        self.running_write_lost = true;
    }

    /// Stop refusing `Running` writes.
    pub(crate) fn restore_running_writes(&mut self) {
        self.bed.observation.clear_lost_running_writes();
        self.running_write_lost = false;
    }

    /// Whether an owner tick error is the outcome of an armed fault: the failed observation read of
    /// the hydration, the scripted stop failure at the shim, or a refused `Running` write.
    fn explain(&mut self, error: &ConvergenceError) -> Option<&'static str> {
        self.observations.explain_read(error).or_else(|| {
            if self.stop_failing && is_stop_failure(error, STOP_FAILURE_REASON) {
                Some("stop")
            } else if self.running_write_lost
                && (is_observation_write_failure(error) || is_lost_running_write(error))
            {
                Some("running-write")
            } else {
                None
            }
        })
    }

    /// One owner tick: a reconcile pass of `workload-lifecycle` (and `service-lifecycle` when the
    /// probes are composed) per tracked workload, in id order; then the frame and the trace.
    async fn owner_tick(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        settle().await;
        let reconcilers: Vec<ReconcilerName> = if S::PROBES {
            vec![self.workload_reconciler.clone(), self.service_reconciler.clone()]
        } else {
            vec![self.workload_reconciler.clone()]
        };
        let workloads: Vec<WorkloadId> = self.workloads.iter().cloned().collect();
        for workload in workloads {
            let target = TargetResource::new(&format!("workload/{workload}"))
                .map_err(|error| violation(format!("target for {workload}: {error:?}")))?;
            for reconciler in &reconcilers {
                match self.bed.stack.tick(reconciler, &target, self.tick).await {
                    Ok(()) => self.observations.read_succeeded(),
                    Err(error) => {
                        let kind = self.explain(&error).ok_or_else(|| {
                            violation(format!("tick of {reconciler} for {workload}: {error:?}"))
                        })?;
                        trace.scenario("tick-error", format!("workload={workload} kind={kind}"));
                    }
                }
            }
        }
        if S::RECLAMATION {
            let node = TargetResource::new(&format!("node/{HOST}"))
                .map_err(|error| violation(format!("target for the node: {error:?}")))?;
            match self.bed.stack.tick(&self.reclamation_reconciler, &node, self.tick).await {
                Ok(()) => self.observations.read_succeeded(),
                Err(error) => {
                    let kind = self
                        .explain(&error)
                        .ok_or_else(|| violation(format!("tick of vm-reclamation: {error:?}")))?;
                    trace.scenario("tick-error", format!("node kind={kind}"));
                }
            }
        }
        self.tick += 1;
        settle().await;
        self.record(trace).await
    }

    async fn record(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let rows = self.rows();
        let mut phases = BTreeMap::new();
        for workload in &self.workloads {
            phases.insert(
                workload.clone(),
                read_phase(&*self.bed.stack.state.store, workload).await?,
            );
        }
        let mut standing = BTreeMap::new();
        for row in rows.values() {
            let fact = self
                .bed
                .stack
                .state
                .stop_intents
                .standing(&row.workload_id, &row.alloc_id)
                .await
                .map_err(|error| {
                    violation(format!("read the intent of {}: {error:?}", row.alloc_id))
                })?;
            if let Some(fact) = fact {
                standing.insert(row.alloc_id.clone(), fact);
            }
        }
        let stops = self.bed.driver.stops();
        for (alloc, row) in &rows {
            let stopped = stops.iter().filter(|(_, stopped)| stopped == alloc).count();
            let line = format!("state={:?} terminal={:?} stops={stopped}", row.state, row.terminal);
            if self.reported.get(alloc) != Some(&line) {
                trace.scenario(
                    "alloc",
                    format!("workload={} alloc={alloc} {line}", row.workload_id),
                );
                self.reported.insert(alloc.clone(), line);
            }
        }
        self.frames.push(Frame { phases, standing });
        S::sample(self).await
    }

    /// The instants, relative to the first, at which a stop of `alloc` reached the driver.
    pub(crate) fn stop_offsets_of(&self, alloc: &AllocationId) -> Vec<Duration> {
        let instants = self.bed.driver.stop_instants_of(alloc);
        instants.first().map_or_else(Vec::new, |first| {
            instants.iter().map(|at| at.saturating_sub(*first)).collect()
        })
    }

    /// The instants at which a stop of `alloc` reached the driver, after the first `lead` calls (the
    /// dispatch that failed makes calls of its own before any re-emission is planned), follow the
    /// production schedule (`oracles::emissions_follow_the_schedule`, slack one owner tick).
    pub(crate) fn check_stop_pacing(
        &self,
        alloc: &AllocationId,
        lead: usize,
        label: &str,
    ) -> Result<(), Violation> {
        let offsets = self.stop_offsets_of(alloc);
        let traced: Vec<Duration> = offsets.get(lead).map_or_else(Vec::new, |start| {
            offsets[lead..].iter().map(|at| at.saturating_sub(*start)).collect()
        });
        super::oracles::emissions_follow_the_schedule(&traced, OWNER_TICK).map_err(|cause| {
            violation(format!(
                "re_emission_is_paced violated for `{alloc}` ({label}): {cause}; stop offsets \
                 {offsets:?}"
            ))
        })
    }

    /// The claim a terminal row carries, as text.
    pub(crate) fn claim_text(terminal: Option<&TerminalCondition>) -> String {
        terminal.map_or_else(|| "none".to_owned(), |terminal| format!("{terminal:?}"))
    }
}

/// Whether `error` is the typed outcome of a refused `Running` write: the shim returns the
/// observation store's `Unreachable` error naming [`LOST_RUNNING_PEER`].
fn is_lost_running_write(error: &ConvergenceError) -> bool {
    matches!(
        error,
        ConvergenceError::Shim(ShimError::Observation(ObservationStoreError::Unreachable { peer }))
            if peer == LOST_RUNNING_PEER
    )
}

impl<S: StopScenario> OwnerTicked for StopWorld<S> {
    fn pacer(&mut self) -> &mut TickPacer {
        &mut self.pacer
    }

    fn clock(&self) -> &SimClock {
        &self.bed.stack.clock
    }

    fn tick_owners(
        &mut self,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send {
        self.owner_tick(trace)
    }
}

impl<S: StopScenario> TimelineWorld for StopWorld<S> {
    type Row = S::Row;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = S::LIVENESS_TICKS;

    fn op(row: &S::Row) -> &'static str {
        S::op(row)
    }

    fn fault_class(row: &S::Row) -> Option<FaultClass> {
        S::class(row)
    }

    async fn heal(
        &mut self,
        remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        for class in remaining {
            match class {
                FaultClass::ObservationReadFailure => {
                    self.observations.clear_reads(&self.bed.stack.sim_obs);
                }
                FaultClass::DriverStopFailure => self.release_stops(),
                other => S::heal(self, *other),
            }
        }
        Ok(())
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        advance_owner_ticks(self, delta, trace).await
    }

    async fn apply(&mut self, row: &S::Row, trace: &mut Trace) -> Result<(), Violation> {
        S::apply(self, row, trace).await?;
        self.record(trace).await
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        S::safety(self)
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        S::liveness(self)
    }

    async fn final_state(&mut self) -> String {
        S::final_state(self)
    }
}

/// A fresh workload id from the `ids` stream, distinct from `taken`.
pub(crate) fn draw_workload_id(
    prefix: &str,
    ids: &mut impl rand::RngCore,
    taken: &mut BTreeSet<String>,
) -> WorkloadId {
    loop {
        let text = format!("{prefix}-{:08x}", ids.next_u32());
        if taken.insert(text.clone()) {
            return WorkloadId::new(&text)
                .unwrap_or_else(|_| unreachable!("{text} is a valid workload id"));
        }
    }
}

/// The spec of a Service with one TCP liveness probe on its listener that runs every second and
/// kills after [`LIVENESS_FAILURE_THRESHOLD`] consecutive failures: no startup probe (the opt-out,
/// so the allocation is `Stable` at its first look) and no other probe.
pub(crate) fn probed_service_spec_input(
    workload: &WorkloadId,
) -> overdrive_core::api::submit::ServiceSpecInput {
    use overdrive_core::aggregate::{ProbeDescriptor, ProbeMechanic};
    use overdrive_core::observation::{ProbeIdx, ProbeRole};
    let mut spec = crate::invariants::workload_gc_absent_intent::service_spec_input(workload);
    let port = spec.listeners.first().map_or(8080, |listener| listener.port);
    spec.liveness_probes = vec![ProbeDescriptor {
        idx: ProbeIdx::new(0),
        role: ProbeRole::Liveness,
        mechanic: ProbeMechanic::Tcp { host: "0.0.0.0".to_owned(), port },
        timeout_seconds: 1,
        interval_seconds: 1,
        max_attempts: 30,
        failure_threshold: Some(LIVENESS_FAILURE_THRESHOLD),
        success_threshold: None,
    }];
    spec
}

/// Consecutive failed liveness runs that kill a probed Service.
pub(crate) const LIVENESS_FAILURE_THRESHOLD: u32 = 3;

// ---------------------------------------------------------------------------------------------
// The names the design adds and HEAD lacks. Each is named in exactly one place below (and the exit
// observer's new arguments once, in `StopBed::build`); the rest of the tree reads them through these
// functions, so an activating step reads the whole gap in one screen.
// ---------------------------------------------------------------------------------------------

/// The incarnation a workload's head carries (`WorkloadHead.incarnation`, feature-delta section 3.1).
pub(crate) const fn incarnation_of(
    head: &overdrive_core::aggregate::lineage::WorkloadHead,
) -> IncarnationId {
    head.incarnation
}

/// The stop intent that stood beside the row's end (`AllocStatusRow.stop_intent`, section 3.1).
pub(crate) const fn stop_intent_of(
    row: &AllocStatusRow,
) -> Option<&overdrive_core::traits::stop_intent::StopIntentFact> {
    row.stop_intent.as_ref()
}

/// The reason of a launch ended by `EndLaunch` with no intent standing
/// (`TransitionReason::LaunchDispositionLost`, section 3.4a).
pub(crate) const fn launch_disposition_lost() -> overdrive_core::transition_reason::TransitionReason
{
    overdrive_core::transition_reason::TransitionReason::LaunchDispositionLost
}

/// The reason of a row the reclamation executor ends for a vanished execution
/// (`TransitionReason::ExecutionLost`, section 3.4f).
pub(crate) const fn execution_lost() -> overdrive_core::transition_reason::TransitionReason {
    overdrive_core::transition_reason::TransitionReason::ExecutionLost
}
