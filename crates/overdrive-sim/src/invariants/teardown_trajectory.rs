//! Seeded timeline scenario for the order of a workload deletion (restart-history-across-replacement,
//! Gate G-1 "Required boundary scenarios", trajectory clauses; ADR-0383, ADR-0384).
//!
//! The scenario drives the production `WorkloadLifecycle` reconciler through the action shim over
//! the `SimDriver` and `SimObservationStore` ports, with the production exit observer consuming the
//! driver's exits. The plan is 1..=2 workloads, each declared at a seed-drawn offset and, once it has
//! had `RUNNING_BOUND_MS` to reach Running, deleted through the production `delete_workload`
//! handler (the head moves `Declared` to `Deleting` in one guarded commit; the teardown then runs on
//! the owner ticks). Workload ids come from the `ids` stream; every owner tick is the world's
//! response to a driver advance.
//!
//! The oracle reads only what production authored: the workload's head through the intent store's
//! production codec, its allocation rows through the observation store's snapshot accessor and the
//! workload's body key. Nothing is seeded.
//!
//! # What the invariant says
//!
//! Safety, after every row and every heal tick:
//!
//! * `teardown.phase_is_monotone`: the head's phase goes `Declared`, `Deleting`, `Deleted` and never
//!   back (checked at every observation);
//! * `teardown.mints_nothing`: once the head reads `Deleting`, the workload acquires no allocation
//!   beyond the ones it held when the delete committed, whatever its allocations do meanwhile (a
//!   crash is not replaced in a deleting workload);
//! * `teardown.completes_over_terminal_rows`: a head that reads `Deleted` sits over allocations none
//!   of which is `Pending`, `Running` or `Draining`, and over an absent body key.
//!
//! Liveness, from the `heal` row: every deleted workload's head reads `Deleted`.
//!
//! # Fault classes (ADR-0394, ADR-0395)
//!
//! The scenario declares `observation-read-failure`, `driver-stop-failure` and `driver-exit`.
//!
//! * A read failure makes the reconciler's `hydrate_actual` read of `alloc_status` fail; the
//!   runtime ends that evaluation with no dispatch (ADR-0086), so the teardown is delayed, never
//!   lost. The world reads the rows through the store's snapshot accessor, never through the faulted
//!   read;
//! * a stop failure fails `Driver::stop`; the teardown cannot pass `EndingAllocations` while a row
//!   is `Running`, so the deletion is held until the `heal` row clears the failure
//!   (`script_stop_failure(None)`);
//! * a driver exit crashes the workload's `Running` allocation (the `fault-driver-exit` row names
//!   the workload and is planned between the workload's Running bound and a little after its
//!   delete), so a crash lands before, at or after the delete. Before it, the reconciler restarts
//!   the Service after its backoff and the delete finds a successor or none; after it, nothing may
//!   replace the allocation.
//!
//! An owner tick error is an observed outcome when the fault of its kind is armed and the error is
//! the typed variant that fault produces (`Hydrate(ObservationRead)` under a read failure,
//! `Shim(Driver(Io))` carrying the scripted reason under a stop failure); with none armed it is a
//! violation.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use overdrive_control_plane::api::DeleteWorkloadQuery;
use overdrive_control_plane::handlers::delete_workload;
use overdrive_control_plane::reconciler_runtime::ConvergenceError;
use overdrive_control_plane::worker::exit_observer;
use overdrive_core::aggregate::IntentKey;
use overdrive_core::aggregate::lineage::{LifecyclePhase, WorkloadHead, WorkloadHeadEnvelope};
use overdrive_core::codec::VersionedEnvelope as _;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::{Driver, ExitKind};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};
use rand::Rng as _;

use crate::adapters::clock::SimClock;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm, run_world,
    settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{
    HOST, MAX_QUEUED_FAILURES, OWNER_TICK, OWNER_TICK_MS, ObservationFault, ObservationFaults,
    OwnerStack, OwnerTicked, STOP_FAILURE_REASON, advance_owner_ticks, is_stop_failure, violation,
};
use crate::invariants::workload_gc_absent_intent::service_intent;
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

/// Heal ticks the liveness check may consume: the tick that stops the `Running` rows, the tick that
/// reads every row terminal and emits the completion, and the tick that reads the committed head,
/// with one tick of headroom for an exit the observer writes after the stop.
const LIVENESS_TICKS: u64 = 4;
/// Offsets, in whole milliseconds, workloads are declared within.
const SUBMIT_WINDOW_MS: u64 = 400;
/// Logical time a declared workload is given to reach Running before it is deleted.
const RUNNING_BOUND_MS: u64 = 1_000;
/// Extra logical time, drawn per workload, between the Running bound and the delete.
const DELETE_JITTER_MS: u64 = 600;
/// How far past its delete a workload's crash may land.
const CRASH_AFTER_DELETE_MS: u64 = 300;
/// Logical time after its row a scheduled crash waits before the driver emits it.
const CRASH_DELAY: Duration = Duration::from_millis(50);
/// Workloads a plan holds.
const WORKLOADS: std::ops::RangeInclusive<usize> = 1..=2;
/// Most fault rows a plan holds per class.
const FAULT_ROWS_MAX: usize = 2;
/// The fault classes the scenario declares.
const DECLARED: [FaultClass; 3] =
    [FaultClass::ObservationReadFailure, FaultClass::DriverStopFailure, FaultClass::DriverExit];

row_enum! {
    /// One row of `teardown-trajectory-ordered`.
    pub(crate) enum TeardownRow {
        /// Declare the workload.
        Submit { workload: WorkloadId } = "submit",
        /// Delete the workload through the production handler.
        Delete { workload: WorkloadId } = "delete",
        /// Queue `count` failures for the next `alloc_status_rows` reads.
        FaultObservationAllocStatusRowsFailure { count: u32 } = "fault-observation-alloc-status-rows-failure",
        /// Every `alloc_status_rows` read fails until cleared.
        FaultObservationAllocStatusRowsReadFailure {} = "fault-observation-alloc-status-rows-read-failure",
        /// `Driver::stop` fails until cleared.
        FaultDriverStopFailure {} = "fault-driver-stop-failure",
        /// The workload's `Running` allocation crashes.
        FaultDriverExit { workload: WorkloadId } = "fault-driver-exit",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

impl TeardownRow {
    /// The class of a fault row.
    const fn class(&self) -> Option<FaultClass> {
        match self {
            Self::FaultObservationAllocStatusRowsFailure { .. }
            | Self::FaultObservationAllocStatusRowsReadFailure { .. } => {
                Some(FaultClass::ObservationReadFailure)
            }
            Self::FaultDriverStopFailure { .. } => Some(FaultClass::DriverStopFailure),
            Self::FaultDriverExit { .. } => Some(FaultClass::DriverExit),
            Self::Submit { .. } | Self::Delete { .. } | Self::Heal { .. } => None,
        }
    }
}

/// A planned run: the schedule file.
pub(crate) type TeardownPlan = TimelineFile<RunDraws, TeardownRow>;

/// A fresh workload id from the `ids` stream, distinct from `taken`.
fn draw_workload_id(ids: &mut impl rand::RngCore, taken: &mut BTreeSet<String>) -> WorkloadId {
    loop {
        let text = format!("td-{:08x}", ids.next_u32());
        if taken.insert(text.clone()) {
            return WorkloadId::new(&text)
                .unwrap_or_else(|_| unreachable!("{text} is a valid workload id"));
        }
    }
}

/// What the draws decided for one workload: the offsets of its rows.
struct Outline {
    id: WorkloadId,
    submit_at: u64,
    delete_at: u64,
}

/// Plan the scenario: a pure function of the seed (ADR-0392). Offsets and the runtime seed come
/// from `schedule`, the workload count, the delete choices and the entropy seed from `workload`, the
/// ids from `ids`, the fault rows from `faults`.
fn plan_teardown(seed: RootSeed) -> TeardownPlan {
    let invariant = Invariant::TeardownTrajectoryOrdered;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);

    let count = workload.gen_range(WORKLOADS);
    let mut taken = BTreeSet::new();
    let mut outlines = Vec::new();
    let mut rows = Vec::new();
    let mut last_ms = 0;
    for _ in 0..count {
        let id = draw_workload_id(&mut ids, &mut taken);
        let submit_at = schedule.gen_range(0..SUBMIT_WINDOW_MS);
        let delete_at = submit_at + RUNNING_BOUND_MS + schedule.gen_range(0..DELETE_JITTER_MS);
        last_ms = last_ms.max(delete_at + CRASH_AFTER_DELETE_MS);
        rows.push(TeardownRow::Submit { at_ms: submit_at, workload: id.clone() });
        rows.push(TeardownRow::Delete { at_ms: delete_at, workload: id.clone() });
        outlines.push(Outline { id, submit_at, delete_at });
    }
    let heal_at = last_ms + OWNER_TICK_MS;

    let mut faults = seed.stream(invariant, StreamKind::Faults);
    for chosen in draw_swarm(&mut faults, &DECLARED, FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            rows.push(match chosen.class {
                FaultClass::ObservationReadFailure => {
                    let at_ms = faults.gen_range(0..heal_at);
                    if faults.gen_bool(0.5) {
                        TeardownRow::FaultObservationAllocStatusRowsFailure {
                            at_ms,
                            count: faults.gen_range(1..=MAX_QUEUED_FAILURES),
                        }
                    } else {
                        TeardownRow::FaultObservationAllocStatusRowsReadFailure { at_ms }
                    }
                }
                FaultClass::DriverStopFailure => {
                    TeardownRow::FaultDriverStopFailure { at_ms: faults.gen_range(0..heal_at) }
                }
                FaultClass::DriverExit => {
                    let outline = &outlines[faults.gen_range(0..outlines.len())];
                    let from = outline.submit_at + RUNNING_BOUND_MS;
                    let to = outline.delete_at + CRASH_AFTER_DELETE_MS;
                    TeardownRow::FaultDriverExit {
                        at_ms: faults.gen_range(from..=to),
                        workload: outline.id.clone(),
                    }
                }
                undeclared => unreachable!("the scenario does not declare {}", undeclared.as_str()),
            });
        }
    }
    rows.push(TeardownRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// The head phase of a workload, as the observer reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Phase {
    Declared,
    Deleting,
    Deleted,
}

impl Phase {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Deleting => "deleting",
            Self::Deleted => "deleted",
        }
    }

    pub(crate) const fn of(phase: LifecyclePhase) -> Self {
        match phase {
            LifecyclePhase::Declared => Self::Declared,
            LifecyclePhase::Deleting => Self::Deleting,
            LifecyclePhase::Deleted { .. } => Self::Deleted,
        }
    }
}

/// The head of `workload`, read through the intent store's production codec.
pub(crate) async fn read_head(
    store: &dyn IntentStore,
    workload: &WorkloadId,
) -> Result<WorkloadHead, Violation> {
    let key = IntentKey::for_workload_head(workload);
    let bytes = store
        .get(key.as_bytes())
        .await
        .map_err(|error| violation(format!("read head of {workload}: {error:?}")))?
        .ok_or_else(|| violation(format!("a declared workload {workload} has no head")))?;
    rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
        .map_err(|error| violation(format!("decode head of {workload}: {error:?}")))?
        .into_latest()
        .map_err(|error| violation(format!("head envelope of {workload}: {error:?}")))
}

/// The head phase of `workload`, read through the intent store's production codec.
pub(crate) async fn read_phase(
    store: &dyn IntentStore,
    workload: &WorkloadId,
) -> Result<Phase, Violation> {
    Ok(Phase::of(read_head(store, workload).await?.phase))
}

/// What the world knows about one workload.
struct Track {
    /// Whether the plan's delete row ran: the delete committed.
    delete_committed: bool,
    /// The allocations the workload held when the delete committed.
    held_at_delete: BTreeSet<AllocationId>,
    /// The head phase the last observation read.
    phase: Phase,
    /// Whether the body key was present at the last observation.
    body_present: bool,
}

const fn live(state: AllocState) -> bool {
    matches!(state, AllocState::Pending | AllocState::Running | AllocState::Draining)
}

fn id_list(ids: &BTreeSet<AllocationId>) -> String {
    ids.iter().map(ToString::to_string).collect::<Vec<_>>().join(",")
}

pub(crate) struct TeardownWorld {
    stack: OwnerStack,
    reconciler: ReconcilerName,
    pacer: TickPacer,
    tick: u64,
    workloads: BTreeMap<WorkloadId, Track>,
    /// The workloads' allocation rows as of the last observation.
    rows: BTreeMap<AllocationId, AllocStatusRow>,
    /// The last description of each allocation the trace recorded.
    reported: BTreeMap<AllocationId, String>,
    /// The last description of each head the trace recorded.
    reported_heads: BTreeMap<WorkloadId, String>,
    observations: ObservationFaults,
    stop_failing: bool,
}

impl TeardownWorld {
    async fn build(plan: &TeardownPlan) -> Result<Self, Violation> {
        let clock = Arc::new(SimClock::new());
        let stack = OwnerStack::build(
            Arc::clone(&clock),
            plan.draws.entropy_seed,
            vec![overdrive_control_plane::workload_lifecycle()],
        )
        .await
        .map_err(violation)?;
        exit_observer::spawn(
            stack.state.obs.clone(),
            stack.sim_driver.clone() as Arc<dyn Driver>,
            stack.state.lifecycle_events.clone(),
            clock,
        );
        let reconciler = ReconcilerName::new("workload-lifecycle")
            .map_err(|error| violation(format!("reconciler name: {error:?}")))?;
        Ok(Self {
            stack,
            reconciler,
            pacer: TickPacer::new(OWNER_TICK),
            tick: 0,
            workloads: BTreeMap::new(),
            rows: BTreeMap::new(),
            reported: BTreeMap::new(),
            reported_heads: BTreeMap::new(),
            observations: ObservationFaults::default(),
            stop_failing: false,
        })
    }

    /// Read the head of `workload` through the intent store's production codec.
    async fn read_phase(&self, workload: &WorkloadId) -> Result<Phase, Violation> {
        read_phase(&*self.stack.state.store, workload).await
    }

    /// Reload the rows from the store's snapshot accessor (the world's own reads never pass through
    /// the faulted `alloc_status_rows` read the owners use) and every tracked head and body key.
    async fn observe(&mut self) -> Result<(), Violation> {
        self.rows = self
            .stack
            .sim_obs
            .alloc_status_snapshot()
            .into_values()
            .filter(|row| self.workloads.contains_key(&row.workload_id))
            .map(|row| (row.alloc_id.clone(), row))
            .collect();
        let ids: Vec<WorkloadId> = self.workloads.keys().cloned().collect();
        for id in ids {
            let phase = self.read_phase(&id).await?;
            let body_present = self
                .stack
                .state
                .store
                .get(IntentKey::for_workload(&id).as_bytes())
                .await
                .map_err(|error| violation(format!("read body of {id}: {error:?}")))?
                .is_some();
            if let Some(track) = self.workloads.get_mut(&id) {
                // The head phase never goes back: a later observation is never below an earlier one.
                if phase < track.phase {
                    return Err(violation(format!(
                        "teardown.phase_is_monotone violated: workload `{id}` read `{}` after \
                         it had read `{}`",
                        phase.as_str(),
                        track.phase.as_str()
                    )));
                }
                track.phase = phase;
                track.body_present = body_present;
            }
        }
        Ok(())
    }

    fn rows_of<'a>(
        &'a self,
        workload: &'a WorkloadId,
    ) -> impl Iterator<Item = &'a AllocStatusRow> + 'a {
        self.rows.values().filter(move |row| &row.workload_id == workload)
    }

    /// One owner tick: one reconcile pass per tracked workload, in id order, then the trace
    /// records what the owners wrote.
    async fn owner_tick(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        settle().await;
        let targets: Vec<WorkloadId> = self.workloads.keys().cloned().collect();
        for workload in targets {
            let target = TargetResource::new(&format!("workload/{workload}"))
                .map_err(|error| violation(format!("target for {workload}: {error:?}")))?;
            match self.stack.tick(&self.reconciler, &target, self.tick).await {
                Ok(()) => self.observations.read_succeeded(),
                Err(error) => {
                    let kind = self
                        .explain(&error)
                        .ok_or_else(|| violation(format!("tick of {workload}: {error:?}")))?;
                    trace.scenario("tick-error", format!("workload={workload} kind={kind}"));
                }
            }
        }
        self.tick += 1;
        settle().await;
        self.observe().await?;
        self.record(trace);
        Ok(())
    }

    /// Whether an owner tick error is the outcome of the armed fault of its kind: the failed
    /// observation read of the hydration or the scripted stop failure at the shim.
    fn explain(&mut self, error: &ConvergenceError) -> Option<&'static str> {
        self.observations.explain_read(error).or_else(|| {
            (self.stop_failing && is_stop_failure(error, STOP_FAILURE_REASON)).then_some("shim")
        })
    }

    /// Record the allocation transitions and the phase changes since the last owner tick.
    fn record(&mut self, trace: &mut Trace) {
        for (alloc, row) in &self.rows {
            let line = format!("state={:?} terminal={:?}", row.state, row.terminal);
            if self.reported.get(alloc) != Some(&line) {
                trace.scenario(
                    "alloc",
                    format!("workload={} alloc={alloc} {line}", row.workload_id),
                );
                self.reported.insert(alloc.clone(), line);
            }
        }
        for (workload, track) in &self.workloads {
            let line = format!("phase={} body={}", track.phase.as_str(), track.body_present);
            if self.reported_heads.get(workload) != Some(&line) {
                trace.scenario("head", format!("workload={workload} {line}"));
                self.reported_heads.insert(workload.clone(), line);
            }
        }
    }

    async fn submit(&mut self, workload: &WorkloadId) -> Result<(), Violation> {
        declare_workload(&*self.stack.state.store, &service_intent(workload)?).await;
        self.workloads.insert(
            workload.clone(),
            Track {
                delete_committed: false,
                held_at_delete: BTreeSet::new(),
                phase: Phase::Declared,
                body_present: true,
            },
        );
        Ok(())
    }

    /// Delete through the production handler, then note the allocations the workload held at the
    /// moment the head committed `Deleting`.
    async fn delete(&mut self, workload: &WorkloadId, trace: &mut Trace) -> Result<(), Violation> {
        self.observe().await?;
        let response = delete_workload(
            State(self.stack.state.clone()),
            HeaderMap::new(),
            Path(workload.to_string()),
            Query(DeleteWorkloadQuery::default()),
        )
        .await
        .map_err(|error| violation(format!("delete of {workload}: {error:?}")))?;
        if !response.status().is_success() {
            return Err(violation(format!("delete of {workload} answered {}", response.status())));
        }
        let held: BTreeSet<AllocationId> =
            self.rows_of(workload).map(|row| row.alloc_id.clone()).collect();
        trace.scenario("delete", format!("workload={workload} held={}", id_list(&held)));
        if let Some(track) = self.workloads.get_mut(workload) {
            track.delete_committed = true;
            track.held_at_delete = held;
        }
        Ok(())
    }

    /// Crash the workload's `Running` allocation, if it has one.
    fn crash(&self, workload: &WorkloadId, trace: &mut Trace) {
        let running = self.rows_of(workload).find(|row| row.state == AllocState::Running);
        match running {
            Some(row) => {
                self.stack.sim_driver.inject_exit_after(
                    &row.alloc_id,
                    CRASH_DELAY,
                    ExitKind::Crashed { exit_code: Some(1), signal: None },
                );
                trace.scenario("crash", format!("workload={workload} alloc={}", row.alloc_id));
            }
            None => trace.scenario("crash-skipped", format!("workload={workload}")),
        }
    }
}

impl OwnerTicked for TeardownWorld {
    fn pacer(&mut self) -> &mut TickPacer {
        &mut self.pacer
    }

    fn clock(&self) -> &SimClock {
        &self.stack.clock
    }

    fn tick_owners(
        &mut self,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send {
        self.owner_tick(trace)
    }
}

impl TimelineWorld for TeardownWorld {
    type Row = TeardownRow;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_TICKS;

    fn op(row: &TeardownRow) -> &'static str {
        row.op()
    }

    fn fault_class(row: &TeardownRow) -> Option<FaultClass> {
        row.class()
    }

    /// Each remaining class clears through its form: `script_alloc_status_rows_read_failure(false)`
    /// with `clear_alloc_status_rows_failures`, and `script_stop_failure(None)`; a driver exit is a
    /// one-off with no clearing form.
    async fn heal(
        &mut self,
        remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        for class in remaining {
            match class {
                FaultClass::ObservationReadFailure => {
                    self.observations.clear_reads(&self.stack.sim_obs);
                }
                FaultClass::DriverStopFailure => {
                    self.stack.sim_driver.script_stop_failure(None);
                    self.stop_failing = false;
                }
                FaultClass::DriverExit => {}
                undeclared => unreachable!("the scenario does not declare {}", undeclared.as_str()),
            }
        }
        Ok(())
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        advance_owner_ticks(self, delta, trace).await
    }

    async fn apply(&mut self, row: &TeardownRow, trace: &mut Trace) -> Result<(), Violation> {
        match row {
            TeardownRow::Submit { workload, .. } => self.submit(workload).await?,
            TeardownRow::Delete { workload, .. } => self.delete(workload, trace).await?,
            TeardownRow::FaultObservationAllocStatusRowsFailure { count, .. } => {
                self.observations.arm(
                    &self.stack.sim_obs,
                    ObservationFault::AllocStatusRows { count: *count },
                    "sim-teardown",
                );
            }
            TeardownRow::FaultObservationAllocStatusRowsReadFailure { .. } => {
                self.observations.arm(
                    &self.stack.sim_obs,
                    ObservationFault::AllocStatusRowsRead,
                    "sim-teardown",
                );
            }
            TeardownRow::FaultDriverStopFailure { .. } => {
                self.stack.sim_driver.script_stop_failure(Some(STOP_FAILURE_REASON));
                self.stop_failing = true;
            }
            TeardownRow::FaultDriverExit { workload, .. } => self.crash(workload, trace),
            TeardownRow::Heal { .. } => {}
        }
        self.observe().await
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        self.observe().await?;
        for (workload, track) in &self.workloads {
            if track.phase >= Phase::Deleting && track.delete_committed {
                let minted: BTreeSet<AllocationId> = self
                    .rows_of(workload)
                    .filter(|row| !track.held_at_delete.contains(&row.alloc_id))
                    .map(|row| row.alloc_id.clone())
                    .collect();
                if !minted.is_empty() {
                    return Err(violation(format!(
                        "teardown.mints_nothing violated: workload `{workload}` acquired \
                         [{}] after its delete committed; it held [{}]",
                        id_list(&minted),
                        id_list(&track.held_at_delete)
                    )));
                }
            }
            if track.phase == Phase::Deleted {
                if let Some(row) = self.rows_of(workload).find(|row| live(row.state)) {
                    return Err(violation(format!(
                        "teardown.completes_over_terminal_rows violated: the head of `{workload}` \
                         reads deleted over allocation `{}` in state {:?}",
                        row.alloc_id, row.state
                    )));
                }
                if track.body_present {
                    return Err(violation(format!(
                        "teardown.completes_over_terminal_rows violated: the head of `{workload}` \
                         reads deleted and its body key is still present"
                    )));
                }
            }
        }
        Ok(())
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        self.observe().await?;
        for (workload, track) in &self.workloads {
            if track.delete_committed && track.phase != Phase::Deleted {
                return Err(violation(format!(
                    "the deletion of `{workload}` did not complete: the head reads `{}`; rows: {:?}",
                    track.phase.as_str(),
                    self.rows_of(workload)
                        .map(|row| (&row.alloc_id, row.state))
                        .collect::<Vec<_>>()
                )));
            }
        }
        Ok(())
    }

    async fn final_state(&mut self) -> String {
        if let Err(violation) = self.observe().await {
            return format!("unreadable: {}", violation.cause);
        }
        self.workloads
            .iter()
            .map(|(workload, track)| {
                let rows: Vec<String> = self
                    .rows_of(workload)
                    .map(|row| format!("{}={:?}", row.alloc_id, row.state))
                    .collect();
                format!("{workload}={} [{}]", track.phase.as_str(), rows.join(";"))
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// `teardown-trajectory-ordered` on the timeline driver.
pub(crate) struct TeardownTrajectoryScenario;

impl TimelineScenario for TeardownTrajectoryScenario {
    type Plan = TeardownPlan;
    type World = TeardownWorld;

    fn plan(seed: RootSeed) -> TeardownPlan {
        plan_teardown(seed)
    }

    async fn execute(plan: &TeardownPlan) -> Execution {
        let name = Invariant::TeardownTrajectoryOrdered.as_canonical();
        run_world(name, TeardownWorld::build(plan), &plan.row).await
    }
}
