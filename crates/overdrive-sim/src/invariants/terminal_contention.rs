//! Seeded terminal-contention invariant for the real stop/exit composition, on the timeline.
//!
//! The race is the production-reachable one described by
//! `guest-stack-transparent-mtls-intercept` BTR-1. The plan is one `stop-race` row: a workload
//! and allocation from the `ids` stream, the LWW counter the Running occurrence starts from
//! (`base_counter`, 16..=1039) and the delay of the driver's exit inside the race
//! (`emit_delay_ns`, 1..=31) from the `workload` stream. Executing it:
//!
//! 1. a VM allocation is Running and supervised by [`SimDriver`], its exit scheduled
//!    `emit_delay_ns` ahead on the world's clock;
//! 2. [`Action::StopAllocation`] reaches its first terminal compound write after `Driver::stop`
//!    has made the real exit event intentional, and the ordering decorator at the
//!    [`ObservationStore`] port parks that proposal;
//! 3. the driver's next clock advance fires the exit and the real `exit_observer` accepts the
//!    equal-timestamp driver occurrence first;
//! 4. the parked stop proposal is released and loses the real LWW comparison;
//! 5. production dispatch fresh-reads, rebases once, and accepts the authoritative operator
//!    terminal claim.
//!
//! The decorator controls only the ordering at an existing driven port. It neither authors the
//! competing row nor changes the store verdict: both accepted writes are produced by production
//! code, and the rejected write is rejected by [`SimObservationStore`]'s real LWW comparator.
//! The world never ticks the clock itself: the exit fires on the driver's advance, and the world
//! then releases the parked proposal and awaits the dispatch to completion.
//!
//! # Fault classes (ADR-0394, ADR-0395)
//!
//! The scenario declares `clock-wall-step-back`, `driver-stop-failure` and `driver-exit`
//! (a start rejection constrains the property only through delay, so it is not declared).
//!
//! * A stop failure fails `Driver::stop`; the action shim's `StopAllocation` arm returns the
//!   driver error before any terminal proposal (ADR-0023 section 2), so the dispatch ends with a
//!   shim error and nothing reaches the store. The world observes that result, keeps the race
//!   refused, and re-dispatches the stop when the `heal` row clears the failure
//!   (`script_stop_failure(None)`): the race then runs as before, so the evidence below is the
//!   same.
//! * A `fault-driver-exit` row sets the delay of the driver's exit, `delay_ms` instead of
//!   `emit_delay_ns`, for the dispatch that follows it, so it is planned only before the race (a
//!   row after it has no dispatch left to read it). The race is independent of when the exit
//!   fires (the proposal is parked until it is accepted); the trace records the logical time at
//!   which the race resolved, not the delay the row set.
//! * The wall-clock step back is one-off, by at most `MAX_BACK_S` seconds (the declared
//!   `max_back`: a step back is a whole number of seconds, so one second is the smallest it can
//!   be, and no wall-clock duration the evidence depends on exists). No owner in the race reads
//!   the wall clock after it starts: the Running row the race begins from carries the wall-clock
//!   instant it was stamped (`started`), the owners preserve it into the terminal row, and the
//!   trace records that preserved instant, never the step.
//!
//! Safety, after every row and heal tick: at most two stop proposals reach the store, a rejected
//! proposal appends no occurrence, and only accepted writes broadcast. Liveness, from the
//! `heal` row: the evidence checker pins current-row convergence, occurrence and event
//! semantics, the two-proposal bound, route removal and supervision release; its negative control
//! removes the observed LWW loss from a healthy trace, and if the checker still passes the
//! invariant has lost its teeth. The race resolves on the first advance after the row, so the
//! bound is `LIVENESS_BOUND_TICKS` heal tick of headroom.

#![allow(clippy::doc_markdown, clippy::too_many_lines)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use overdrive_control_plane::AppState;
use overdrive_control_plane::action_shim::{
    LifecycleEvent, ShimError, dispatch_with_guest_network_provisioner_for_test,
};
use overdrive_control_plane::worker::exit_observer;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::ca::issue_failure::SvidIssueFailure;
use overdrive_core::ca::issued_certificate_row::IssuedCertificateRow;
use overdrive_core::id::{
    AllocationId, CorrelationKey, IssuanceOrdinal, NodeId, ServiceId, SpiffeId, WorkloadId,
};
use overdrive_core::observation::ProbeResultRow;
use overdrive_core::public_ingress::{
    GatewayApplicationStatusRowV1, PublicCertifiedKeyId, PublicCertifiedKeyStatusRowV1,
};
use overdrive_core::reconcilers::{Action, TickContext};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{
    AllocationSpec, Driver, DriverPayload, DriverType, ExitKind, Resources, VmPayload,
};
use overdrive_core::traits::observation_store::WorkloadSvidIssueStatusRowV1;
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRow, AllocState, AllocStatusRow, LagAwareSubscription,
    LogicalTimestamp, NodeHealthRow, ObservationStore, ObservationStoreError, ObservationWrite,
    ServiceBackendRow, TransitionSource,
};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
use overdrive_core::workflow::{SignalKey, SignalValue, WorkflowStatus};
use parking_lot::Mutex;
use rand::{Rng as _, RngCore as _};
use tokio::sync::{Semaphore, broadcast, oneshot};
use tokio::task::JoinHandle;

use serde::{Deserialize, Serialize};

use crate::adapters::SimLaunchSupersession;
use crate::adapters::clock::SimClock;
use crate::adapters::observation_store::SimObservationStore;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm, run_world,
    settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{
    HOST, OWNER_TICK, OWNER_TICK_MS, OwnerStack, STOP_FAILURE_REASON, host_node,
    is_stop_failure_at_shim, started_at_text, violation,
};
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

/// Heal ticks the liveness check may consume (see the module docs): two owner ticks past the
/// exit's delay, which a plan with no `fault-driver-exit` row takes as one tick
/// (see [`TerminalWorld::liveness_bound_ticks`]).
const LIVENESS_BOUND_TICKS: u64 = 3;
/// The delay, in whole milliseconds, a `fault-driver-exit` row gives the driver's exit.
const EXIT_DELAY_MS: std::ops::RangeInclusive<u64> = 1..=200;
/// The scenario's `max_back`, in whole seconds: the largest wall-clock step back a plan draws.
const MAX_BACK_S: u64 = 1;
/// The fault classes the scenario declares.
const DECLARED: [FaultClass; 3] =
    [FaultClass::ClockWallStepBack, FaultClass::DriverStopFailure, FaultClass::DriverExit];
/// Most fault rows a plan holds per class.
const FAULT_ROWS_MAX: usize = 2;
/// Offsets, in whole milliseconds, the race starts within.
const RACE_WINDOW_MS: u64 = 200;
/// The LWW counter the Running occurrence starts from.
const BASE_COUNTER: std::ops::RangeInclusive<u64> = 16..=1_039;
/// Nanoseconds the driver's exit trails the stop proposal by.
const EMIT_DELAY_NS: std::ops::RangeInclusive<u64> = 1..=31;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteVerdict {
    Accepted,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WriteAttempt {
    source: TransitionSource,
    at: LogicalTimestamp,
    terminal: Option<TerminalCondition>,
    verdict: WriteVerdict,
}

#[derive(Debug, Clone)]
struct Evidence {
    alloc: AllocationId,
    base_counter: u64,
    current: AllocStatusRow,
    occurrences: Vec<AllocLifecycleOccurrenceRow>,
    events: Vec<LifecycleEvent>,
    attempts: Vec<WriteAttempt>,
    route_removed: bool,
    supervision_released: bool,
}

/// Observation-store scheduling adapter for the one load-bearing partition.
///
/// It parks only the first reconciler terminal proposal. Driver writes and
/// every store decision still go directly through `SimObservationStore`.
struct ContentionStore {
    inner: Arc<SimObservationStore>,
    target: AllocationId,
    stop_proposals: AtomicUsize,
    attempts: Mutex<Vec<WriteAttempt>>,
    first_stop_entered: Mutex<Option<oneshot::Sender<()>>>,
    driver_accepted: Mutex<Option<oneshot::Sender<()>>>,
    resume_first_stop: Semaphore,
}

impl ContentionStore {
    fn new(
        inner: Arc<SimObservationStore>,
        target: AllocationId,
    ) -> (Self, oneshot::Receiver<()>, oneshot::Receiver<()>) {
        let (first_stop_entered, first_stop_entered_rx) = oneshot::channel();
        let (driver_accepted, driver_accepted_rx) = oneshot::channel();
        (
            Self {
                inner,
                target,
                stop_proposals: AtomicUsize::new(0),
                attempts: Mutex::new(Vec::new()),
                first_stop_entered: Mutex::new(Some(first_stop_entered)),
                driver_accepted: Mutex::new(Some(driver_accepted)),
                resume_first_stop: Semaphore::new(0),
            },
            first_stop_entered_rx,
            driver_accepted_rx,
        )
    }

    fn release_first_stop(&self) {
        self.resume_first_stop.add_permits(1);
    }

    fn attempts(&self) -> Vec<WriteAttempt> {
        self.attempts.lock().clone()
    }

    fn stop_proposals(&self) -> usize {
        self.stop_proposals.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ObservationStore for ContentionStore {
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
        let is_stop_proposal = current.alloc_id == self.target
            && source == TransitionSource::Reconciler
            && current.terminal.is_some();
        if is_stop_proposal {
            let proposal = self.stop_proposals.fetch_add(1, Ordering::SeqCst);
            if proposal == 0 {
                let entered = self.first_stop_entered.lock().take();
                if let Some(entered) = entered {
                    let _ = entered.send(());
                }
                self.resume_first_stop
                    .acquire()
                    .await
                    .map_err(|_| {
                        ObservationStoreError::Io(std::io::Error::other(
                            "terminal-contention semaphore closed",
                        ))
                    })?
                    .forget();
            }
        }

        let occurrence = self.inner.write_alloc_lifecycle(current.clone(), source).await?;
        let verdict =
            if occurrence.is_some() { WriteVerdict::Accepted } else { WriteVerdict::Rejected };
        self.attempts.lock().push(WriteAttempt {
            source,
            at: current.updated_at,
            terminal: current.terminal,
            verdict,
        });

        if source == TransitionSource::Driver(DriverType::Vm)
            && verdict == WriteVerdict::Accepted
            && let Some(accepted) = self.driver_accepted.lock().take()
        {
            let _ = accepted.send(());
        }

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
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<
        Vec<overdrive_core::termination_history::TerminationRecord>,
        overdrive_core::traits::observation_store::ObservationStoreError,
    > {
        self.inner.workload_terminations(workload_id, incarnation).await
    }

    async fn workload_placement_refusals(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<
        overdrive_core::termination_history::PlacementRefusalHistory,
        overdrive_core::traits::observation_store::ObservationStoreError,
    > {
        self.inner.workload_placement_refusals(workload_id, incarnation).await
    }

    async fn record_placement_refusal(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
        node_id: &overdrive_core::id::NodeId,
        cause: overdrive_core::termination_history::PlacementRefusalCause,
        refused_at: overdrive_core::UnixInstant,
    ) -> ::core::result::Result<(), overdrive_core::traits::observation_store::ObservationStoreError>
    {
        self.inner
            .record_placement_refusal(workload_id, incarnation, node_id, cause, refused_at)
            .await
    }

    async fn retire_workload_history(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        below: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<(), overdrive_core::traits::observation_store::ObservationStoreError>
    {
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

fn vm_spec(alloc: &AllocationId, workload: &WorkloadId) -> AllocationSpec {
    AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: alloc.clone(),
        identity: SpiffeId::for_workload(workload),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/bin/true".to_owned(),
            args: Vec::new(),
            kernel: PathBuf::from("/sim/kernel"),
            rootfs: PathBuf::from("/sim/rootfs"),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        transport: None,
    }
}

fn running_row(
    alloc: AllocationId,
    workload: WorkloadId,
    node: NodeId,
    counter: u64,
    started_at: UnixInstant,
) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc,
        workload_id: workload,
        node_id: node.clone(),
        state: AllocState::Running,
        updated_at: LogicalTimestamp { counter, writer: node },
        reason: Some(TransitionReason::Started),
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Job,
        listeners: Vec::new(),
        started_at: Some(started_at),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    }
}

/// CONTRACT_SHAPE: pure-function.
fn check_evidence(evidence: &Evidence) -> Result<(), String> {
    let expected_terminal = Some(TerminalCondition::Stopped { by: StoppedBy::Operator });
    if evidence.current.state != AllocState::Terminated
        || evidence.current.terminal != expected_terminal
        || evidence.current.updated_at.counter != evidence.base_counter + 2
    {
        return Err(format!(
            "alloc {}: authoritative terminal did not converge after rebase: current={:?}, expected counter={} and operator terminal",
            evidence.alloc,
            evidence.current,
            evidence.base_counter + 2
        ));
    }

    let expected_attempts = [
        WriteAttempt {
            source: TransitionSource::Driver(DriverType::Vm),
            at: LogicalTimestamp {
                counter: evidence.base_counter + 1,
                writer: evidence.current.node_id.clone(),
            },
            terminal: None,
            verdict: WriteVerdict::Accepted,
        },
        WriteAttempt {
            source: TransitionSource::Reconciler,
            at: LogicalTimestamp {
                counter: evidence.base_counter + 1,
                writer: evidence.current.node_id.clone(),
            },
            terminal: expected_terminal.clone(),
            verdict: WriteVerdict::Rejected,
        },
        WriteAttempt {
            source: TransitionSource::Reconciler,
            at: LogicalTimestamp {
                counter: evidence.base_counter + 2,
                writer: evidence.current.node_id.clone(),
            },
            terminal: expected_terminal.clone(),
            verdict: WriteVerdict::Accepted,
        },
    ];
    if evidence.attempts != expected_attempts {
        return Err(format!(
            "alloc {}: expected real exit accept -> equal-timestamp Stop LWW loss -> one rebased Stop accept; attempts={:?}",
            evidence.alloc, evidence.attempts
        ));
    }

    if evidence.occurrences.len() != 3 {
        return Err(format!(
            "alloc {}: rejected proposal must append no occurrence; expected Running + driver terminal + rebased operator terminal, got {:?}",
            evidence.alloc, evidence.occurrences
        ));
    }
    let driver_occurrence = &evidence.occurrences[1];
    let operator_occurrence = &evidence.occurrences[2];
    if driver_occurrence.source != TransitionSource::Driver(DriverType::Vm)
        || driver_occurrence.at.counter != evidence.base_counter + 1
        || driver_occurrence.terminal.is_some()
        || operator_occurrence.source != TransitionSource::Reconciler
        || operator_occurrence.at.counter != evidence.base_counter + 2
        || operator_occurrence.terminal != expected_terminal
    {
        return Err(format!(
            "alloc {}: occurrence semantics diverged: {:?}",
            evidence.alloc, evidence.occurrences
        ));
    }

    let driver_events = evidence
        .events
        .iter()
        .filter(|event| {
            event.source == TransitionSource::Driver(DriverType::Vm)
                && event.terminal.is_none()
                && matches!(event.reason, TransitionReason::Stopped { by: StoppedBy::Operator })
        })
        .count();
    let operator_events = evidence
        .events
        .iter()
        .filter(|event| {
            event.source == TransitionSource::Reconciler
                && event.terminal == expected_terminal
                && matches!(event.reason, TransitionReason::Stopped { by: StoppedBy::Reconciler })
        })
        .count();
    if evidence.events.len() != 2 || driver_events != 1 || operator_events != 1 {
        return Err(format!(
            "alloc {}: exactly the two accepted terminal occurrences must broadcast (rejected LWW loser emits none); events={:?}",
            evidence.alloc, evidence.events
        ));
    }

    if !evidence.route_removed || !evidence.supervision_released {
        return Err(format!(
            "alloc {}: terminal convergence left cleanup ownership behind: route_removed={}, supervision_released={}",
            evidence.alloc, evidence.route_removed, evidence.supervision_released
        ));
    }

    Ok(())
}

/// Negative control: erase the actual equal-timestamp LWW loss from the
/// captured driven-port trace. A checker without rebase teeth would pass it.
fn hide_lww_loss(evidence: &Evidence) -> Evidence {
    let mut defective = evidence.clone();
    defective.attempts.retain(|attempt| {
        !(attempt.source == TransitionSource::Reconciler
            && attempt.verdict == WriteVerdict::Rejected)
    });
    defective
}

/// What one `stop-race` row carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StopRace {
    workload: WorkloadId,
    alloc: AllocationId,
    base_counter: u64,
    emit_delay_ns: u64,
}

row_enum! {
    /// One row of the scenario's timeline.
    pub(crate) enum TerminalRow {
        /// Start the stop/exit race.
        StopRace { race: StopRace } = "stop-race",
        /// The wall clock steps back by `by_s` whole seconds.
        FaultWallClockStepBack { by_s: u64 } = "fault-wall-clock-step-back",
        /// `Driver::stop` fails until cleared.
        FaultDriverStopFailure {} = "fault-driver-stop-failure",
        /// The driver's exit of the next dispatch fires `delay_ms` after it.
        FaultDriverExit { delay_ms: u64 } = "fault-driver-exit",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run: the schedule file.
pub(crate) type TerminalPlan = TimelineFile<RunDraws, TerminalRow>;

impl TerminalRow {
    /// The race a plan's `stop-race` row carries.
    const fn race(&self) -> Option<&StopRace> {
        match self {
            Self::StopRace { race, .. } => Some(race),
            Self::FaultWallClockStepBack { .. }
            | Self::FaultDriverStopFailure { .. }
            | Self::FaultDriverExit { .. }
            | Self::Heal { .. } => None,
        }
    }
}

/// Plan the scenario: a pure function of the seed (ADR-0392). The offset and the runtime seed
/// come from `schedule`; the counter, the delay and the entropy seed from `workload`; the ids
/// from `ids`.
fn plan_terminal(seed: RootSeed) -> TerminalPlan {
    let invariant = Invariant::TerminalContentionConverges;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);

    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);
    let suffix = ids.next_u32();
    let race = StopRace {
        workload: WorkloadId::new(&format!("tc-{suffix:08x}"))
            .unwrap_or_else(|_| unreachable!("a hex suffix is a valid workload id")),
        alloc: AllocationId::new(&format!("alloc-tc-{suffix:08x}"))
            .unwrap_or_else(|_| unreachable!("a hex suffix is a valid allocation id")),
        base_counter: workload.gen_range(BASE_COUNTER),
        emit_delay_ns: workload.gen_range(EMIT_DELAY_NS),
    };
    let at_ms = schedule.gen_range(0..RACE_WINDOW_MS);
    let heal_at = at_ms + u64::try_from(OWNER_TICK.as_millis()).unwrap_or(u64::MAX);
    // A `fault-driver-exit` row sets the exit delay of the dispatch that follows it, so it is
    // planned only before the race: after it, no dispatch is left to read it. It precedes the
    // race row in the file, so a row at the race's own offset still runs first.
    let mut exits = Vec::new();
    let mut others = Vec::new();
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    for chosen in draw_swarm(&mut faults, &DECLARED, FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            match chosen.class {
                FaultClass::ClockWallStepBack => {
                    others.push(TerminalRow::FaultWallClockStepBack {
                        at_ms: faults.gen_range(0..heal_at),
                        by_s: faults.gen_range(1..=MAX_BACK_S),
                    });
                }
                FaultClass::DriverStopFailure => {
                    others.push(TerminalRow::FaultDriverStopFailure {
                        at_ms: faults.gen_range(0..heal_at),
                    });
                }
                FaultClass::DriverExit => exits.push(TerminalRow::FaultDriverExit {
                    at_ms: faults.gen_range(0..=at_ms),
                    delay_ms: faults.gen_range(EXIT_DELAY_MS),
                }),
                undeclared @ (FaultClass::GossipPartition
                | FaultClass::GossipLoss
                | FaultClass::GossipReorder
                | FaultClass::GossipStall
                | FaultClass::ObservationWriteFailure
                | FaultClass::ObservationReadFailure
                | FaultClass::DriverStartRejection
                | FaultClass::VmmFault
                | FaultClass::JournalFsyncFailure
                | FaultClass::ViewStoreFsyncFailure
                | FaultClass::DataplaneUpdateFailure
                | FaultClass::VolumeBackingFault
                | FaultClass::VmHostFault
                | FaultClass::GatewayFault) => {
                    unreachable!("the scenario does not declare {}", undeclared.as_str())
                }
            }
        }
    }
    let mut rows = exits;
    rows.push(TerminalRow::StopRace { at_ms, race });
    rows.extend(others);
    rows.push(TerminalRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// The stop/exit race's lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No race has started.
    Idle,
    /// The stop proposal is parked at the store; the driver's exit has not been accepted yet.
    Parked,
    /// `Driver::stop` failed before any proposal; the stop is re-dispatched once the failure is
    /// cleared.
    Refused,
    /// The race ran to completion.
    Resolved,
}

pub(crate) struct TerminalWorld {
    stack: OwnerStack,
    contention: Arc<ContentionStore>,
    race: StopRace,
    pacer: TickPacer,
    phase: Phase,
    first_stop_entered: oneshot::Receiver<()>,
    driver_accepted: oneshot::Receiver<()>,
    dispatch: Option<JoinHandle<Result<(), ShimError>>>,
    events_rx: broadcast::Receiver<LifecycleEvent>,
    events: Vec<LifecycleEvent>,
    /// Logical time elapsed since the world was built.
    elapsed: Duration,
    /// The exit delay a `fault-driver-exit` row set for the next dispatch.
    exit_delay: Option<Duration>,
    /// `Driver::stop` is scripted to fail.
    stop_failing: bool,
}

impl TerminalWorld {
    async fn build(plan: &TerminalPlan) -> Result<Self, Violation> {
        let race = plan
            .row
            .iter()
            .find_map(TerminalRow::race)
            .cloned()
            .ok_or_else(|| violation("the plan holds no stop-race row".to_owned()))?;
        let clock = Arc::new(SimClock::new());
        let mut parts = None;
        let stack =
            OwnerStack::build_over(clock.clone(), plan.draws.entropy_seed, Vec::new(), |inner| {
                let (contention, entered, accepted) =
                    ContentionStore::new(inner, race.alloc.clone());
                let contention = Arc::new(contention);
                parts = Some((Arc::clone(&contention), entered, accepted));
                contention as Arc<dyn ObservationStore>
            })
            .await
            .map_err(violation)?;
        let (contention, first_stop_entered, driver_accepted) =
            parts.unwrap_or_else(|| unreachable!("build_over calls the observation closure once"));
        let events_rx = stack.state.lifecycle_events.subscribe();
        exit_observer::spawn(
            stack.state.obs.clone(),
            stack.sim_driver.clone() as Arc<dyn Driver>,
            stack.state.lifecycle_events.clone(),
            clock,
        );
        Ok(Self {
            stack,
            contention,
            race,
            pacer: TickPacer::new(OWNER_TICK),
            phase: Phase::Idle,
            first_stop_entered,
            driver_accepted,
            dispatch: None,
            events_rx,
            events: Vec::new(),
            elapsed: Duration::ZERO,
            exit_delay: None,
            stop_failing: false,
        })
    }

    fn drain_events(&mut self) {
        loop {
            match self.events_rx.try_recv() {
                Ok(event) => self.events.push(event),
                Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                Err(_) => return,
            }
        }
    }

    /// Start the race: seed the Running occurrence, start the supervised allocation, schedule its
    /// exit, and dispatch the operator stop until the ordering decorator parks its first terminal
    /// proposal.
    async fn start_race(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let race = self.race.clone();
        let node = host_node().map_err(violation)?;
        let clock = &self.stack.clock;
        self.stack
            .sim_obs
            .write_alloc_lifecycle(
                running_row(
                    race.alloc.clone(),
                    race.workload.clone(),
                    node,
                    race.base_counter,
                    UnixInstant::from_unix_duration(clock.unix_now()),
                ),
                TransitionSource::Reconciler,
            )
            .await
            .map_err(|error| violation(format!("seed Running occurrence: {error}")))?;

        let spec = vm_spec(&race.alloc, &race.workload);
        self.stack
            .sim_driver
            .start(&spec, &SimLaunchSupersession::new())
            .await
            .map_err(|error| violation(format!("seed supervised SimDriver allocation: {error}")))?;
        self.stack.state.alloc_drivers.lock().insert(race.alloc.clone(), DriverType::Vm);
        self.dispatch_stop(trace).await
    }

    /// Dispatch the operator stop until the ordering decorator parks its first terminal proposal,
    /// then schedule the driver's exit; a stop the driver refuses leaves the race refused.
    async fn dispatch_stop(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let race = self.race.clone();
        let clock = &self.stack.clock;
        let now = clock.now();
        let tick = TickContext {
            now,
            now_unix: UnixInstant::from_unix_duration(clock.unix_now()),
            tick: race.base_counter - 1,
            deadline: now + Duration::from_secs(1),
            nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
        };
        let state: AppState = self.stack.state.clone();
        let owner = Arc::clone(&self.stack.vm.owner);
        let stop = Action::StopAllocation {
            alloc_id: race.alloc.clone(),
            terminal: Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        };
        self.dispatch = Some(tokio::spawn(async move {
            dispatch_with_guest_network_provisioner_for_test(
                vec![stop],
                &state,
                &tick,
                owner.as_ref(),
            )
            .await
        }));
        settle().await;
        if self.first_stop_entered.try_recv().is_ok() {
            let delay =
                self.exit_delay.take().unwrap_or_else(|| Duration::from_nanos(race.emit_delay_ns));
            self.stack.sim_driver.inject_exit_after(
                &race.alloc,
                delay,
                ExitKind::Crashed { exit_code: Some(137), signal: None },
            );
            self.phase = Phase::Parked;
            return Ok(());
        }
        let finished = self.dispatch.as_ref().is_some_and(JoinHandle::is_finished);
        let Some(dispatch) = self.dispatch.take().filter(|_| finished) else {
            return Err(violation(
                "StopAllocation neither reached its first terminal proposal nor ended".to_owned(),
            ));
        };
        match dispatch.await {
            Ok(Err(error))
                if self.stop_failing && is_stop_failure_at_shim(&error, STOP_FAILURE_REASON) =>
            {
                self.phase = Phase::Refused;
                trace.scenario("stop-refused", format!("alloc={} by=driver", race.alloc));
                Ok(())
            }
            Ok(outcome) => Err(violation(format!(
                "StopAllocation ended before its first terminal proposal with no stop failure \
                 armed: {outcome:?}"
            ))),
            Err(error) => Err(violation(format!("StopAllocation dispatch task failed: {error}"))),
        }
    }

    /// After a clock advance: once the real exit observer accepted the driver's occurrence,
    /// release the parked stop proposal and await the dispatch to completion.
    async fn resolve_race(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        if self.phase != Phase::Parked {
            return Ok(());
        }
        settle().await;
        if self.driver_accepted.try_recv().is_err() {
            return Ok(());
        }
        self.contention.release_first_stop();
        settle().await;
        let Some(dispatch) = self.dispatch.take() else {
            return Err(violation("a parked race has no dispatch".to_owned()));
        };
        dispatch
            .await
            .map_err(|error| violation(format!("StopAllocation dispatch task failed: {error}")))?
            .map_err(|error| violation(format!("StopAllocation dispatch failed: {error}")))?;
        settle().await;
        self.drain_events();
        self.phase = Phase::Resolved;
        self.record(trace).await
    }

    /// Record the proposals the store judged, the accepted terminal claim and the released
    /// cleanup ownership.
    async fn record(&self, trace: &mut Trace) -> Result<(), Violation> {
        trace.scenario(
            "resolved",
            format!("workload={} elapsed_ms={}", self.race.workload, self.elapsed.as_millis()),
        );
        for (ordinal, attempt) in self.contention.attempts().iter().enumerate() {
            let verdict = match attempt.verdict {
                WriteVerdict::Accepted => "accepted",
                WriteVerdict::Rejected => "rejected",
            };
            trace.scenario(
                "proposal",
                format!(
                    "n={ordinal} {verdict} counter={} source={:?}",
                    attempt.at.counter, attempt.source
                ),
            );
        }
        let current = self.current().await?;
        let claim = current
            .terminal
            .as_ref()
            .map_or_else(|| "none".to_owned(), |terminal| format!("{terminal:?}"));
        trace.scenario(
            "terminal-claim",
            format!(
                "alloc={} claim={claim} occurrence={} started={}",
                current.alloc_id,
                current.updated_at.counter,
                started_at_text(&current)
            ),
        );
        trace.scenario(
            "cleanup",
            format!(
                "route-removed={} supervision-released={}",
                self.route_removed(),
                self.supervision_released()
            ),
        );
        Ok(())
    }

    fn route_removed(&self) -> bool {
        !self.stack.state.alloc_drivers.lock().contains_key(&self.race.alloc)
    }

    fn supervision_released(&self) -> bool {
        self.stack.sim_driver.live_allocations() == Some(Vec::new())
    }

    async fn current(&self) -> Result<AllocStatusRow, Violation> {
        self.stack
            .sim_obs
            .alloc_status_row(&self.race.alloc)
            .await
            .map_err(|error| violation(format!("read current row: {error}")))?
            .ok_or_else(|| violation("current allocation row disappeared".to_owned()))
    }

    async fn evidence(&self) -> Result<Evidence, Violation> {
        let occurrences = self
            .stack
            .sim_obs
            .alloc_lifecycle_occurrences(&self.race.alloc)
            .await
            .map_err(|error| violation(format!("read occurrences: {error}")))?;
        Ok(Evidence {
            alloc: self.race.alloc.clone(),
            base_counter: self.race.base_counter,
            current: self.current().await?,
            occurrences,
            events: self.events.clone(),
            attempts: self.contention.attempts(),
            route_removed: self.route_removed(),
            supervision_released: self.supervision_released(),
        })
    }
}

impl TimelineWorld for TerminalWorld {
    type Row = TerminalRow;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;

    /// A `fault-driver-exit` row moves the exit to its own `delay_ms` after the dispatch, which
    /// a heal-time re-dispatch makes a heal-phase wait of that many ticks.
    fn liveness_bound_ticks(rows: &[TerminalRow]) -> u64 {
        let longest_exit_ms = rows
            .iter()
            .filter_map(|row| match row {
                TerminalRow::FaultDriverExit { delay_ms, .. } => Some(*delay_ms),
                _ => None,
            })
            .max();
        longest_exit_ms.map_or(LIVENESS_BOUND_TICKS, |delay_ms| {
            LIVENESS_BOUND_TICKS.max(2 + delay_ms.div_ceil(OWNER_TICK_MS))
        })
    }

    fn op(row: &TerminalRow) -> &'static str {
        row.op()
    }

    fn fault_class(row: &TerminalRow) -> Option<FaultClass> {
        match row {
            TerminalRow::FaultWallClockStepBack { .. } => Some(FaultClass::ClockWallStepBack),
            TerminalRow::FaultDriverStopFailure { .. } => Some(FaultClass::DriverStopFailure),
            TerminalRow::FaultDriverExit { .. } => Some(FaultClass::DriverExit),
            TerminalRow::StopRace { .. } | TerminalRow::Heal { .. } => None,
        }
    }

    /// A stop failure clears through `script_stop_failure(None)`, and a stop it refused is
    /// dispatched again; the wall-clock step back and the driver exit have no clearing form.
    async fn heal(&mut self, remaining: &[FaultClass], trace: &mut Trace) -> Result<(), Violation> {
        if remaining.contains(&FaultClass::DriverStopFailure) {
            self.stack.sim_driver.script_stop_failure(None);
            self.stop_failing = false;
            if self.phase == Phase::Refused {
                self.dispatch_stop(trace).await?;
            }
        }
        Ok(())
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        for (step, _) in self.pacer.steps(delta) {
            self.stack.clock.tick(step);
            trace.advance(step);
            self.elapsed += step;
            self.resolve_race(trace).await?;
        }
        Ok(())
    }

    async fn apply(&mut self, row: &TerminalRow, trace: &mut Trace) -> Result<(), Violation> {
        match row {
            TerminalRow::StopRace { .. } => self.start_race(trace).await,
            TerminalRow::FaultWallClockStepBack { by_s, .. } => {
                self.stack.clock.step_wall_clock_back(Duration::from_secs(*by_s));
                Ok(())
            }
            TerminalRow::FaultDriverStopFailure { .. } => {
                self.stack.sim_driver.script_stop_failure(Some(STOP_FAILURE_REASON));
                self.stop_failing = true;
                Ok(())
            }
            TerminalRow::FaultDriverExit { delay_ms, .. } => {
                self.exit_delay = Some(Duration::from_millis(*delay_ms));
                Ok(())
            }
            TerminalRow::Heal { .. } => Ok(()),
        }
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        if self.phase == Phase::Idle {
            return Ok(());
        }
        self.drain_events();
        let proposals = self.contention.stop_proposals();
        if proposals > 2 {
            return Err(violation(format!(
                "{proposals} stop proposals reached the store; the one-rebase contract allows two"
            )));
        }
        let accepted = self
            .contention
            .attempts()
            .iter()
            .filter(|attempt| attempt.verdict == WriteVerdict::Accepted)
            .count();
        let occurrences = self
            .stack
            .sim_obs
            .alloc_lifecycle_occurrences(&self.race.alloc)
            .await
            .map_err(|error| violation(format!("read occurrences: {error}")))?;
        // The seeded Running occurrence is written beside the contention store, not through it.
        if occurrences.len() != accepted + 1 {
            return Err(violation(format!(
                "a rejected proposal must append no occurrence: {} occurrences for {accepted} \
                 accepted writes: {occurrences:?}",
                occurrences.len()
            )));
        }
        if self.events.len() > accepted {
            return Err(violation(format!(
                "only accepted writes broadcast; {} events for {accepted} accepted writes: {:?}",
                self.events.len(),
                self.events
            )));
        }
        Ok(())
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        if self.phase != Phase::Resolved {
            return Err(violation(
                "the stop proposal stayed parked: the driver's exit was never accepted".to_owned(),
            ));
        }
        self.drain_events();
        let evidence = self.evidence().await?;
        check_evidence(&evidence).map_err(violation)?;
        if check_evidence(&hide_lww_loss(&evidence)).is_ok() {
            return Err(violation(format!(
                "alloc {}: negative control hid the observed LWW loss but the invariant still \
                 passed",
                self.race.alloc
            )));
        }
        Ok(())
    }

    async fn final_state(&mut self) -> String {
        match self.current().await {
            Ok(row) => format!(
                "alloc={} state={:?} terminal={:?} counter={}",
                row.alloc_id, row.state, row.terminal, row.updated_at.counter
            ),
            Err(violation) => format!("unreadable: {}", violation.cause),
        }
    }
}

/// `terminal-contention-converges` on the timeline driver: one production stop/exit contention
/// run.
pub(crate) struct TerminalContentionScenario;

impl TimelineScenario for TerminalContentionScenario {
    type Plan = TerminalPlan;
    type World = TerminalWorld;

    fn plan(seed: RootSeed) -> TerminalPlan {
        plan_terminal(seed)
    }

    async fn execute(plan: &TerminalPlan) -> Execution {
        let name = Invariant::TerminalContentionConverges.as_canonical();
        run_world(name, TerminalWorld::build(plan), &plan.row).await
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::harness::{InvariantStatus, drive};

    /// CONTRACT_SHAPE: bounded-change.
    #[test]
    fn fixed_seed_drives_real_lww_loss_and_one_rebase() {
        let report = crate::Harness::new()
            .only(Invariant::TerminalContentionConverges)
            .run(RootSeed::new(424_242))
            .expect("the harness composes a runtime");
        let result = &report.invariants[0];
        assert_eq!(result.status, InvariantStatus::Pass, "{:?}", result.cause);
    }

    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn invariant_has_teeth_when_lww_loss_is_hidden() {
        let plan = TerminalContentionScenario::plan(RootSeed::new(424_242));
        let mut world = match TerminalWorld::build(&plan).await {
            Ok(world) => world,
            Err(violation) => panic!("fixed seed did not build the world: {}", violation.cause),
        };
        let name = Invariant::TerminalContentionConverges.as_canonical();
        let execution = drive(name, &mut world, &plan.row).await;
        assert_eq!(
            execution.result.status,
            InvariantStatus::Pass,
            "fixed seed did not drive contention: {:?}",
            execution.result.cause
        );
        let evidence = match world.evidence().await {
            Ok(evidence) => evidence,
            Err(violation) => panic!("evidence unreadable: {}", violation.cause),
        };
        if let Err(cause) = check_evidence(&evidence) {
            panic!("healthy production trace violated the invariant: {cause}");
        }
        let Err(cause) = check_evidence(&hide_lww_loss(&evidence)) else {
            panic!("removing the actual LWW loser must turn the invariant red");
        };
        assert!(cause.contains("LWW loss"), "unexpected teeth failure: {cause}");
    }
}
