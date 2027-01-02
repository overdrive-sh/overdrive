//! DST harness — plans each scenario from a root seed, executes it on the seeded timeline driver
//! over a paused-clock `current_thread` runtime (ADR-0390), and returns a structured
//! [`RunReport`].
//!
//! # Shape
//!
//! * [`Harness::plan`] turns `(RootSeed, Invariant)` into a [`ScheduleFile`]: pure, no I/O.
//! * [`Harness::replay`] executes one stored schedule; [`Harness::run`] plans and executes every
//!   selected scenario; [`Harness::run_twinned`] executes each plan twice and compares the two
//!   traces. Each execution gets one paused runtime seeded from its plan's
//!   `runtime_rng_seed` (ADR-0391). Every scenario of [`Invariant::ALL`] is on the timeline.
//! * The timeline driver ([`drive`]) advances the paused tokio clock and then the world, which
//!   ticks its own `SimClock` and runs its owners' ticks, settles, applies the row, settles, and
//!   checks the scenario's safety property; after the last row it ticks the heal phase until
//!   liveness holds or the bound is spent.
//!
//! `Harness::run` is synchronous so the `dst` binary's call site stays synchronous.

#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc, clippy::large_futures)]

use std::fmt;
use std::time::{Duration, Instant};

use crate::FaultClass;
use crate::invariants::exit_event_observable_outcome::ExitEventScenario;
use crate::invariants::gateway_application::{GatewayLifecycleScenario, GatewayShutdownScenario};
use crate::invariants::service_map_hydrator::HydratorScenario;
use crate::invariants::svid_running_set::SvidRunningSetScenario;
use crate::invariants::teardown_trajectory::TeardownTrajectoryScenario;
use crate::invariants::terminal_contention::TerminalContentionScenario;
use crate::invariants::view_write_through::WriteThroughOrdering;
use crate::invariants::vm_reclamation::VmReclamationScenario;
use crate::invariants::volume_launch::{
    VolumeDataSurvivesScenario, VolumeNoDrainScenario, VolumeSingleWriterScenario,
};
use crate::invariants::workflow_timeline::{
    BudgetExhaustion, ExactlyOnceOnResume, JournalWriteOrdering, PerStepPolicy, ReplayEquivalence,
    WorkflowScenario,
};
use crate::invariants::workload_gc_absent_intent::{
    WorkloadGcOrphanScenario, WorkloadGcResubmitScenario,
};
use crate::invariants::{Invariant, evaluators};
use crate::schedule::{Body, Seeded};
use crate::spec::SpecCoverage;
use crate::trace::{EventOrigin, TraceEvent, first_divergence, full_digest, semantic_digest};

/// Outcome of a single invariant evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvariantStatus {
    /// The invariant held for the entire run.
    Pass,
    /// The invariant was violated.
    Fail,
}

impl InvariantStatus {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
        }
    }
}

/// One invariant's result in a [`RunReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvariantResult {
    /// Canonical kebab-case name of the invariant (matches [`Invariant::as_canonical`]).
    pub name: String,
    /// Whether the invariant held.
    pub status: InvariantStatus,
    /// Simulated tick at which the evaluator concluded: for a safety violation the 0-based
    /// ordinal of the row at which it was observed, for a liveness failure the number of heal
    /// ticks consumed, for a pass the number of heal ticks the liveness check needed.
    pub tick: u64,
    /// Host the evaluator ran against.
    pub host: String,
    /// Optional cause description on failure.
    pub cause: Option<String>,
    /// Full trace digest (ADR-0396). A scenario not yet on the timeline driver carries the zero
    /// digest.
    pub trace_digest: crate::TraceDigest,
    /// Semantic digest — scenario events plus the final-state event only (ADR-0396).
    pub semantic_digest: crate::TraceDigest,
    /// The Quint trace of a passing run of a spec-covered scenario (ADR-0401); `None` for an
    /// uncovered scenario and for a run that failed.
    pub spec_trace: Option<Result<crate::spec::SpecRun, crate::spec::NotValidated>>,
}

/// A single reported failure, suitable for the JSON summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Invariant name that failed.
    pub invariant: String,
    /// Tick at which the failure was observed.
    pub tick: u64,
    /// Host the failure occurred on.
    pub host: String,
    /// Human-readable cause.
    pub cause: String,
}

/// Structured result of a harness run — the single value the `dst` binary renders to both the
/// console and `summary.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    /// The seed this run was parameterised by.
    pub seed: crate::RootSeed,
    /// Per-invariant results, in the order they were evaluated.
    pub invariants: Vec<InvariantResult>,
    /// Total wall-clock time the harness consumed.
    pub wall_clock: Duration,
    /// Failures, in the order they were observed (also represented in
    /// `invariants` via `status == Fail`).
    pub failures: Vec<Failure>,
}

impl RunReport {
    /// `true` iff every invariant passed.
    #[must_use]
    pub const fn is_green(&self) -> bool {
        self.failures.is_empty()
    }

    fn collect(seed: crate::RootSeed, invariants: Vec<InvariantResult>, started: Instant) -> Self {
        let failures = invariants
            .iter()
            .filter(|result| result.status == InvariantStatus::Fail)
            .map(|result| Failure {
                invariant: result.name.clone(),
                tick: result.tick,
                host: result.host.clone(),
                cause: result
                    .cause
                    .clone()
                    .unwrap_or_else(|| "invariant evaluator reported failure".to_owned()),
            })
            .collect();
        Self { seed, invariants, wall_clock: started.elapsed(), failures }
    }
}

/// Harness composition errors.
///
/// Invariant *evaluation* failures land in [`RunReport::failures`].
/// [`HarnessError`] is exclusively for "we could not even stand the harness up" failures.
#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    /// Building the paused tokio runtime that drives the evaluators failed.
    #[error("tokio runtime build failed: {source}")]
    RuntimeBuild {
        /// Underlying IO error from `tokio::runtime::Builder::build`.
        #[source]
        source: std::io::Error,
    },
}

/// A scenario's planned execution: runs the same plan each time it is called.
type Planned = Box<dyn Fn() -> Result<Execution, HarnessError>>;

/// One executed scenario: its verdict and the ordered events both digests were taken over.
pub(crate) struct Execution {
    pub(crate) result: InvariantResult,
    pub(crate) events: Vec<TraceEvent>,
}

/// The result of [`Harness::run_twinned`]: the first execution's report, and every scenario
/// whose two executions of one plan differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwinnedReport {
    /// The first execution's report; exactly what [`Harness::run`] reports for the seed.
    pub report: RunReport,
    /// One entry per scenario whose two full digests differ, in catalogue order.
    pub mismatches: Vec<TwinMismatch>,
}

/// The first place two executions of one plan differ. Both sides are the events rendered as
/// `t=<at_ns>ns <scenario|driver> <label>: <detail>`; a side is `None` when that trace ended
/// first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwinMismatch {
    /// Canonical name of the scenario.
    pub invariant: String,
    /// 0-based position in the full event list (driver events included) of the first
    /// difference.
    pub index: usize,
    /// The first execution's event at `index`.
    pub first: Option<String>,
    /// The second execution's event at `index`.
    pub second: Option<String>,
}

impl fmt::Display for TwinMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let side = |event: &Option<String>| event.clone().unwrap_or_else(|| "none".to_owned());
        write!(
            f,
            "{}: event {}: first={} second={}",
            self.invariant,
            self.index,
            side(&self.first),
            side(&self.second)
        )
    }
}

impl TwinMismatch {
    /// The mismatch between two executions of `invariant`'s plan, if their full digests differ.
    fn between(invariant: Invariant, first: &Execution, second: &Execution) -> Option<Self> {
        if first.result.trace_digest == second.result.trace_digest {
            return None;
        }
        let divergence = first_divergence(&first.events, &second.events)?;
        Some(Self {
            invariant: invariant.as_canonical().to_owned(),
            index: divergence.index,
            first: divergence.left.as_ref().map(render_event),
            second: divergence.right.as_ref().map(render_event),
        })
    }
}

/// `t=<at_ns>ns <scenario|driver> <label>: <detail>`.
fn render_event(event: &TraceEvent) -> String {
    format!("t={}ns {} {}: {}", event.at_ns, event.origin.as_str(), event.label, event.detail)
}

/// DST harness entry point. Construct via [`Harness::new`], run via
/// [`Harness::run`].
pub struct Harness {
    /// Invariants this run will evaluate. `None` means "the default
    /// catalogue" — constructed lazily in `run` to avoid pinning the
    /// order at construction time.
    only: Option<Invariant>,
}

impl Harness {
    /// Construct a default harness — runs the full invariant catalogue.
    #[must_use]
    pub const fn new() -> Self {
        Self { only: None }
    }

    /// Narrow this run to a single invariant. The `dst` binary's `--only <NAME>`
    /// flag calls this after resolving the name via [`Invariant::from_str`].
    #[must_use]
    pub const fn only(mut self, invariant: Invariant) -> Self {
        self.only = Some(invariant);
        self
    }

    /// Plan and execute every selected scenario under `seed`. Returns the full [`RunReport`];
    /// callers decide whether to fail based on `report.is_green()`.
    ///
    /// Errors only on harness-composition failure (the runtime cannot be built). Invariant
    /// failures are reported through [`RunReport`] so that the `dst` binary can still write a
    /// summary JSON that names the failure.
    pub fn run(self, seed: crate::RootSeed) -> Result<RunReport, HarnessError> {
        let started = Instant::now();
        let mut invariants = Vec::new();
        for invariant in self.catalogue() {
            invariants.push(Self::planned(invariant, seed)()?.result);
        }
        Ok(RunReport::collect(seed, invariants, started))
    }

    /// [`Self::run`], plus the twin check: each selected scenario is planned once (planning is
    /// pure) and executed twice, one after the other, each on its own paused runtime built from
    /// the plan's `runtime_rng_seed`. `report` is the first execution's. A scenario whose two full
    /// digests differ yields one [`TwinMismatch`], in catalogue order.
    pub fn run_twinned(self, seed: crate::RootSeed) -> Result<TwinnedReport, HarnessError> {
        let started = Instant::now();
        let mut invariants = Vec::new();
        let mut mismatches = Vec::new();
        for invariant in self.catalogue() {
            let execute = Self::planned(invariant, seed);
            let first = execute()?;
            let second = execute()?;
            mismatches.extend(TwinMismatch::between(invariant, &first, &second));
            invariants.push(first.result);
        }
        Ok(TwinnedReport { report: RunReport::collect(seed, invariants, started), mismatches })
    }

    /// The schedule the seed plans for one scenario. Pure: no I/O, no clock (ADR-0390, ADR-0392).
    #[must_use]
    pub fn plan(seed: crate::RootSeed, invariant: Invariant) -> crate::ScheduleFile {
        match invariant {
            Invariant::SimObservationLwwConverges => evaluators::plan_sim_observation_lww(seed),
            Invariant::HydratorEventuallyConverges => scenario_file::<HydratorScenario>(seed),
            Invariant::ExitEventObservableOutcome => scenario_file::<ExitEventScenario>(seed),
            Invariant::TerminalContentionConverges => {
                scenario_file::<TerminalContentionScenario>(seed)
            }
            Invariant::WorkloadGcOrphanConverges => scenario_file::<WorkloadGcOrphanScenario>(seed),
            Invariant::WorkloadGcResubmitCreatesFresh => {
                scenario_file::<WorkloadGcResubmitScenario>(seed)
            }
            Invariant::SvidRunningSetHoldsValidSvid => {
                scenario_file::<SvidRunningSetScenario>(seed)
            }
            Invariant::VmReclamationConverges => scenario_file::<VmReclamationScenario>(seed),
            Invariant::ReplayEquivalenceProvisionRecord => {
                scenario_file::<WorkflowScenario<ReplayEquivalence>>(seed)
            }
            Invariant::WriteThroughOrdering => scenario_file::<WriteThroughOrdering>(seed),
            Invariant::WorkflowJournalWriteOrdering => {
                scenario_file::<WorkflowScenario<JournalWriteOrdering>>(seed)
            }
            Invariant::WorkflowExactlyOnceEffectOnResume => {
                scenario_file::<WorkflowScenario<ExactlyOnceOnResume>>(seed)
            }
            Invariant::WorkflowBudgetExhaustionMintsTerminal => {
                scenario_file::<WorkflowScenario<BudgetExhaustion>>(seed)
            }
            Invariant::WorkflowPerStepRetryPolicyGovernsRedrive => {
                scenario_file::<WorkflowScenario<PerStepPolicy>>(seed)
            }
            Invariant::GatewayApplicationGenerationLifecycleIsSafe => {
                scenario_file::<GatewayLifecycleScenario>(seed)
            }
            Invariant::GatewayApplicationShutdownConverges => {
                scenario_file::<GatewayShutdownScenario>(seed)
            }
            Invariant::VolumeSingleWriter => scenario_file::<VolumeSingleWriterScenario>(seed),
            Invariant::VolumeDataSurvivesRestart => {
                scenario_file::<VolumeDataSurvivesScenario>(seed)
            }
            Invariant::VolumeNoDrainFailureChargesBudget => {
                scenario_file::<VolumeNoDrainScenario>(seed)
            }
            Invariant::TeardownTrajectoryOrdered => {
                scenario_file::<TeardownTrajectoryScenario>(seed)
            }
        }
    }

    /// Execute one stored schedule (no planning). Never spawns Quint.
    pub fn replay(file: &crate::ScheduleFile) -> Result<RunReport, HarnessError> {
        let started = Instant::now();
        let result = Self::execute(file)?.result;
        Ok(RunReport::collect(file.seed(), vec![result], started))
    }

    fn catalogue(&self) -> Vec<Invariant> {
        self.only.map_or_else(|| Invariant::ALL.to_vec(), |only| vec![only])
    }

    /// Plan `invariant` under `seed` once; the returned closure executes that plan each time it
    /// is called, so a twin check runs one plan twice.
    fn planned(invariant: Invariant, seed: crate::RootSeed) -> Planned {
        let file = Self::plan(seed, invariant);
        Box::new(move || Self::execute(&file))
    }

    /// Execute `file` on a paused runtime seeded from its `runtime_rng_seed`.
    fn execute(file: &crate::ScheduleFile) -> Result<Execution, HarnessError> {
        match file.body() {
            Body::Cluster(cluster) => {
                let runtime = paused_runtime(cluster.draws.runtime_rng_seed)?;
                Ok(runtime.block_on(evaluators::run_sim_observation_lww(cluster)))
            }
            Body::Hydrator(plan) => run_plan::<HydratorScenario>(plan),
            Body::Exit(plan) => run_plan::<ExitEventScenario>(plan),
            Body::Terminal(plan) => run_plan::<TerminalContentionScenario>(plan),
            Body::GcOrphan(plan) => run_plan::<WorkloadGcOrphanScenario>(plan),
            Body::GcResubmit(plan) => run_plan::<WorkloadGcResubmitScenario>(plan),
            Body::Svid(plan) => run_plan::<SvidRunningSetScenario>(plan),
            Body::Vm(plan) => run_plan::<VmReclamationScenario>(plan),
            Body::View(plan) => run_plan::<WriteThroughOrdering>(plan),
            Body::GatewayLifecycle(plan) => run_plan::<GatewayLifecycleScenario>(plan),
            Body::GatewayShutdown(plan) => run_plan::<GatewayShutdownScenario>(plan),
            Body::VolumeSingleWriter(plan) => run_plan::<VolumeSingleWriterScenario>(plan),
            Body::VolumeDataSurvives(plan) => run_plan::<VolumeDataSurvivesScenario>(plan),
            Body::VolumeNoDrain(plan) => run_plan::<VolumeNoDrainScenario>(plan),
            Body::TeardownTrajectory(plan) => run_plan::<TeardownTrajectoryScenario>(plan),
            Body::WorkflowReplay(plan) => run_plan::<WorkflowScenario<ReplayEquivalence>>(plan),
            Body::WorkflowJournal(plan) => run_plan::<WorkflowScenario<JournalWriteOrdering>>(plan),
            Body::WorkflowExactlyOnce(plan) => {
                run_plan::<WorkflowScenario<ExactlyOnceOnResume>>(plan)
            }
            Body::WorkflowBudget(plan) => run_plan::<WorkflowScenario<BudgetExhaustion>>(plan),
            Body::WorkflowPerStep(plan) => run_plan::<WorkflowScenario<PerStepPolicy>>(plan),
        }
    }
}

impl Default for Harness {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// The timeline driver (ADR-0390)
// ---------------------------------------------------------------------------

/// A paused-clock `current_thread` runtime for a scenario on the timeline driver.
pub(crate) fn paused_runtime(rng_seed: u64) -> Result<tokio::runtime::Runtime, HarnessError> {
    let mut builder = tokio::runtime::Builder::new_current_thread();
    builder.enable_all().start_paused(true).max_blocking_threads(1);
    seeded(builder, rng_seed)
}

/// Seed the runtime's task-poll RNG from `rng_seed` (ADR-0391); the seed exists only under
/// `--cfg tokio_unstable`, which the workspace sets for every unix build.
fn seeded(
    mut builder: tokio::runtime::Builder,
    #[cfg_attr(not(tokio_unstable), allow(unused_variables))] rng_seed: u64,
) -> Result<tokio::runtime::Runtime, HarnessError> {
    #[cfg(tokio_unstable)]
    builder.rng_seed(tokio::runtime::RngSeed::from_bytes(&rng_seed.to_le_bytes()));
    builder.build().map_err(|source| HarnessError::RuntimeBuild { source })
}

/// Run the runtime until no task can make progress. On the paused clock the sleep resolves only
/// once the scheduler parks with nothing runnable, so everything a clock advance or a row apply
/// woke has run first. tokio rounds the deadline up to its 1 ms timer granularity.
pub(crate) async fn settle() {
    tokio::time::sleep(Duration::from_nanos(1)).await;
}

/// Splits the time a driver advance covers into the world's clock steps and the owner ticks that
/// fall on them: one owner tick per elapsed owner tick period, however the advances divide the
/// time.
pub(crate) struct TickPacer {
    period: Duration,
    carry: Duration,
}

impl TickPacer {
    pub(crate) const fn new(period: Duration) -> Self {
        Self { period, carry: Duration::ZERO }
    }

    /// The clock steps one advance of `delta` takes, each with whether an owner tick follows it.
    pub(crate) fn steps(&mut self, delta: Duration) -> Vec<(Duration, bool)> {
        let mut steps = Vec::new();
        let mut left = delta;
        loop {
            let to_next_tick = self.period.saturating_sub(self.carry);
            if left < to_next_tick {
                self.carry += left;
                if !left.is_zero() {
                    steps.push((left, false));
                }
                return steps;
            }
            steps.push((to_next_tick, true));
            left = left.saturating_sub(to_next_tick);
            self.carry = Duration::ZERO;
        }
    }
}

/// A scenario property that did not hold: where, and why.
pub(crate) struct Violation {
    pub(crate) host: String,
    pub(crate) cause: String,
}

/// The scenario's ordered event sink. Events carry a logical time and a deterministic detail;
/// they never carry anything the scheduler or the OS produced.
pub(crate) struct Trace {
    events: Vec<TraceEvent>,
    now_ns: u64,
}

impl Trace {
    const fn new() -> Self {
        Self { events: Vec::new(), now_ns: 0 }
    }

    fn push(&mut self, origin: EventOrigin, label: &str, detail: impl Into<String>) {
        self.events.push(TraceEvent {
            at_ns: self.now_ns,
            origin,
            label: label.to_owned(),
            detail: detail.into(),
        });
    }

    /// An event the scenario emits: owner status, owner and driven-port effects.
    pub(crate) fn scenario(&mut self, label: &str, detail: impl Into<String>) {
        self.push(EventOrigin::Scenario, label, detail);
    }

    /// Move logical time forward by `by`; a world calls it for each clock step it takes.
    pub(crate) fn advance(&mut self, by: Duration) {
        let nanos = u64::try_from(by.as_nanos()).unwrap_or(u64::MAX);
        self.now_ns = self.now_ns.saturating_add(nanos);
    }

    fn driver(&mut self, label: &str, detail: impl Into<String>) {
        self.push(EventOrigin::Driver, label, detail);
    }
}

/// One class a scenario's swarm chose, and how many fault rows it plans for it.
pub(crate) struct SwarmClass {
    pub(crate) class: FaultClass,
    pub(crate) rows: usize,
}

/// Draw a scenario's fault swarm from the `faults` stream (feature-delta § "Planner behaviour",
/// rules 1 to 3). With no declared class the swarm is empty. Otherwise `k` is uniform in
/// `1..=n`, the chosen classes are a uniform `k`-subset of `declared` drawn without replacement,
/// and each chosen class draws a weight uniform in `1..=100` that sets its row count: at least
/// one, at most `row_cap`, never decreasing as the weight grows. The weight is not stored.
/// Classes come back in [`FaultClass::ALL`] order.
pub(crate) fn draw_swarm(
    faults: &mut impl rand::Rng,
    declared: &[FaultClass],
    row_cap: usize,
) -> Vec<SwarmClass> {
    if declared.is_empty() {
        return Vec::new();
    }
    let take = faults.gen_range(1..=declared.len());
    let mut pool = declared.to_vec();
    let mut chosen = Vec::with_capacity(take);
    for _ in 0..take {
        let index = faults.gen_range(0..pool.len());
        chosen.push(pool.swap_remove(index));
    }
    FaultClass::ALL
        .into_iter()
        .filter(|class| chosen.contains(class))
        .map(|class| {
            let weight = faults.gen_range(1..=100_usize);
            SwarmClass { class, rows: 1 + (weight - 1) * row_cap / 100 }
        })
        .collect()
}

/// The op name of the row that ends the fault phase.
const HEAL_OP: &str = "heal";

/// What a scenario provides to the timeline driver (feature-delta § "Timeline driver").
///
/// The driver owns ticking (feature-delta § "Timeline semantics" rule 6): the world's `SimClock`
/// moves only inside [`Self::advance`], which the driver calls once per row offset and heal tick.
pub(crate) trait TimelineWorld: Send {
    /// The scenario's closed row type.
    type Row: crate::schedule::Row + Sync;

    /// The host name a verdict that names no peer reports: the world's node name.
    const HOST: &'static str;
    /// One heal-phase tick: the scenario's owner tick period.
    const HEAL_TICK: Duration;
    /// Heal ticks the liveness check may consume with no fault row in the plan.
    const LIVENESS_BOUND_TICKS: u64;
    /// The world's Quint trace-validation coverage: [`SpecCoverage::Uncovered`] unless the world's
    /// effect vocabulary declares a spec binding (ADR-0422).
    const SPEC: SpecCoverage = SpecCoverage::Uncovered;

    /// Heal ticks the liveness check may consume for a plan holding `rows`. A world whose
    /// recovery waits on a fault's own delay (a restart backoff, a wall-clock step back) adds that
    /// delay only for the fault rows the plan holds, so a plan without them keeps the fault-free
    /// bound.
    fn liveness_bound_ticks(_rows: &[Self::Row]) -> u64 {
        Self::LIVENESS_BOUND_TICKS
    }

    /// The row's op name: `heal` for the row that ends the fault phase, `fault-…` for a fault.
    fn op(row: &Self::Row) -> &'static str;
    /// The fault class a fault row belongs to; `None` for a workload row and the `heal` row, and
    /// for every row of a world that declares no fault class yet.
    fn fault_class(_row: &Self::Row) -> Option<FaultClass> {
        None
    }
    /// Tick the world's own clock by `delta` and run every owner tick that elapses, each awaited
    /// to completion, recording what the owners did in `trace`.
    fn advance(
        &mut self,
        delta: Duration,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send;
    /// Apply one workload or fault row.
    fn apply(
        &mut self,
        row: &Self::Row,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send;
    /// Clear every fault of `remaining` (each class's clearing form, in the order given:
    /// `FaultClass::ALL` order), recording what the owners did in `trace`. The driver calls it
    /// for the `heal` row, before [`Self::apply`] of that row. A world that declares no fault
    /// class has nothing to clear.
    fn heal(
        &mut self,
        _remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send {
        async { Ok(()) }
    }
    /// The safety property; checked after every row and heal tick.
    fn safety(&mut self) -> impl Future<Output = Result<(), Violation>> + Send;
    /// The liveness property; checked after every heal tick.
    fn liveness(&mut self) -> impl Future<Output = Result<(), Violation>> + Send;
    /// The world's final state, rendered with ordered collections from owner-observed values.
    fn final_state(&mut self) -> impl Future<Output = String> + Send;
    /// The Quint trace of a run that passed (ADR-0401), derived from the steps the world recorded:
    /// `Err` names why the run cannot be validated (a row the spec has no action for, a guard that
    /// did not hold at apply, a bound exceeded). The driver calls it only when [`Self::SPEC`] is
    /// `Covered` and the scenario passed, and builds [`InvariantResult::spec_trace`] as
    /// `Some(world.spec_trace(rows))` then and `None` otherwise. A world that declares `Covered`
    /// without overriding this reports `Err`: an unimplemented coverage is visible, never a silent
    /// `None`. The default is never reached by an `Uncovered` world.
    fn spec_trace(
        &self,
        _rows: &[Self::Row],
    ) -> Result<crate::spec::SpecRun, crate::spec::NotValidated> {
        Err(crate::spec::NotValidated(
            "the world declares a spec binding but records no spec steps",
        ))
    }
}

/// A scenario on the timeline driver: it plans from a seed and executes a plan on its own world.
pub(crate) trait TimelineScenario: 'static {
    /// Everything a run needs: the scenario's typed schedule file (the run-time draws and the
    /// rows).
    type Plan: Into<Body> + Seeded;
    /// The world the scenario drives; its [`TimelineWorld::SPEC`] is the scenario's spec coverage.
    type World: TimelineWorld;

    /// Plan the scenario. Pure function of the seed (ADR-0392).
    fn plan(seed: crate::RootSeed) -> Self::Plan;
    /// Build the world and drive the plan's rows.
    fn execute(plan: &Self::Plan) -> impl Future<Output = Execution>;
}

/// The spec coverage of the scenario `S`: its world's [`TimelineWorld::SPEC`].
const fn coverage<S: TimelineScenario>() -> SpecCoverage {
    <<S as TimelineScenario>::World as TimelineWorld>::SPEC
}

/// The spec coverage of `invariant`'s scenario (ADR-0422).
///
/// A scenario on the timeline driver yields its world's `SPEC`; any other invariant is
/// [`SpecCoverage::Uncovered`]. The match is exhaustive, so a new invariant names its coverage.
#[must_use]
pub const fn spec_coverage(invariant: Invariant) -> SpecCoverage {
    match invariant {
        Invariant::SimObservationLwwConverges => SpecCoverage::Uncovered,
        Invariant::HydratorEventuallyConverges => coverage::<HydratorScenario>(),
        Invariant::ExitEventObservableOutcome => coverage::<ExitEventScenario>(),
        Invariant::TerminalContentionConverges => coverage::<TerminalContentionScenario>(),
        Invariant::WorkloadGcOrphanConverges => coverage::<WorkloadGcOrphanScenario>(),
        Invariant::WorkloadGcResubmitCreatesFresh => coverage::<WorkloadGcResubmitScenario>(),
        Invariant::SvidRunningSetHoldsValidSvid => coverage::<SvidRunningSetScenario>(),
        Invariant::VmReclamationConverges => coverage::<VmReclamationScenario>(),
        Invariant::ReplayEquivalenceProvisionRecord => {
            coverage::<WorkflowScenario<ReplayEquivalence>>()
        }
        Invariant::WriteThroughOrdering => coverage::<WriteThroughOrdering>(),
        Invariant::WorkflowJournalWriteOrdering => {
            coverage::<WorkflowScenario<JournalWriteOrdering>>()
        }
        Invariant::WorkflowExactlyOnceEffectOnResume => {
            coverage::<WorkflowScenario<ExactlyOnceOnResume>>()
        }
        Invariant::WorkflowBudgetExhaustionMintsTerminal => {
            coverage::<WorkflowScenario<BudgetExhaustion>>()
        }
        Invariant::WorkflowPerStepRetryPolicyGovernsRedrive => {
            coverage::<WorkflowScenario<PerStepPolicy>>()
        }
        Invariant::GatewayApplicationGenerationLifecycleIsSafe => {
            coverage::<GatewayLifecycleScenario>()
        }
        Invariant::GatewayApplicationShutdownConverges => coverage::<GatewayShutdownScenario>(),
        Invariant::VolumeSingleWriter => coverage::<VolumeSingleWriterScenario>(),
        Invariant::VolumeDataSurvivesRestart => coverage::<VolumeDataSurvivesScenario>(),
        Invariant::VolumeNoDrainFailureChargesBudget => coverage::<VolumeNoDrainScenario>(),
        Invariant::TeardownTrajectoryOrdered => coverage::<TeardownTrajectoryScenario>(),
    }
}

/// The schedule `S` plans for `seed`.
fn scenario_file<S: TimelineScenario>(seed: crate::RootSeed) -> crate::ScheduleFile {
    crate::ScheduleFile::of(S::plan(seed))
}

/// Execute `plan` of `S` on a fresh runtime seeded from the plan.
fn run_plan<S: TimelineScenario>(plan: &S::Plan) -> Result<Execution, HarnessError> {
    let runtime = paused_runtime(plan.runtime_rng_seed())?;
    Ok(runtime.block_on(S::execute(plan)))
}

/// A scenario stopped by a violation, and the tick it was observed at.
struct Stopped {
    tick: u64,
    violation: Violation,
}

/// Build the scenario's world and drive `rows` against it; a world that cannot be built is a
/// failed result.
pub(crate) async fn run_world<W: TimelineWorld>(
    name: &str,
    build: impl Future<Output = Result<W, Violation>>,
    rows: &[W::Row],
) -> Execution {
    match build.await {
        Ok(mut world) => drive(name, &mut world, rows).await,
        Err(violation) => failed_execution(name, &violation),
    }
}

/// Execute `rows` against `world` and build the scenario's result.
pub(crate) async fn drive<W: TimelineWorld>(
    name: &str,
    world: &mut W,
    rows: &[W::Row],
) -> Execution {
    let mut trace = Trace::new();
    let outcome = run_timeline(world, rows, &mut trace).await;
    let state = world.final_state().await;
    trace.scenario("final-state", state);

    let covered = matches!(W::SPEC, SpecCoverage::Covered(_));
    let spec_trace = (outcome.is_ok() && covered).then(|| world.spec_trace(rows));
    let (status, tick, host, cause) = match outcome {
        Ok(ticks) => (InvariantStatus::Pass, ticks, W::HOST.to_owned(), None),
        Err(Stopped { tick, violation }) => {
            (InvariantStatus::Fail, tick, violation.host, Some(violation.cause))
        }
    };
    let result = InvariantResult {
        name: name.to_owned(),
        status,
        tick,
        host,
        cause,
        trace_digest: full_digest(&trace.events),
        semantic_digest: semantic_digest(&trace.events),
        spec_trace,
    };
    Execution { result, events: trace.events }
}

/// The rows in `(at, file order)` order, then the heal phase. Returns the heal ticks consumed.
async fn run_timeline<W: TimelineWorld>(
    world: &mut W,
    rows: &[W::Row],
    trace: &mut Trace,
) -> Result<u64, Stopped> {
    let mut ordered: Vec<&W::Row> = rows.iter().collect();
    ordered.sort_by_key(|row| crate::schedule::Row::at_ms(*row));

    let remaining = remaining_fault_classes::<W>(rows);
    let mut now_ms = 0;
    for (ordinal, row) in (0_u64..).zip(ordered) {
        let stop = |violation| Stopped { tick: ordinal, violation };
        let at_ms = crate::schedule::Row::at_ms(row);
        let op = W::op(row);
        advance_clocks(world, Duration::from_millis(at_ms - now_ms), trace).await.map_err(stop)?;
        now_ms = at_ms;
        trace.now_ns = at_ms.saturating_mul(1_000_000);
        trace.driver("row", format!("{ordinal} {op}"));
        if op == HEAL_OP {
            world.heal(&remaining, trace).await.map_err(stop)?;
        }
        world.apply(row, trace).await.map_err(stop)?;
        settle().await;
        world.safety().await.map_err(stop)?;
    }

    let tick_ns = u64::try_from(W::HEAL_TICK.as_nanos()).unwrap_or(u64::MAX);
    let mut last = Violation { host: W::HOST.to_owned(), cause: "no heal tick ran".to_owned() };
    let bound = W::liveness_bound_ticks(rows);
    for tick in 1..=bound {
        let stop = |violation| Stopped { tick, violation };
        let tick_start_ns = trace.now_ns;
        advance_clocks(world, W::HEAL_TICK, trace).await.map_err(stop)?;
        trace.now_ns = tick_start_ns.saturating_add(tick_ns);
        trace.driver("heal-tick", tick.to_string());
        world.safety().await.map_err(stop)?;
        match world.liveness().await {
            Ok(()) => return Ok(tick),
            Err(violation) => last = violation,
        }
    }
    Err(Stopped { tick: bound, violation: last })
}

/// The classes whose fault rows remain when the `heal` row runs, in `FaultClass::ALL` order: a
/// fault row's effect stays until the heal clears it, so every class the schedule's fault rows
/// name remains.
fn remaining_fault_classes<W: TimelineWorld>(rows: &[W::Row]) -> Vec<FaultClass> {
    FaultClass::ALL
        .into_iter()
        .filter(|class| rows.iter().any(|row| W::fault_class(row) == Some(*class)))
        .collect()
}

/// Advance the paused tokio clock and the world, then settle.
async fn advance_clocks<W: TimelineWorld>(
    world: &mut W,
    delta: Duration,
    trace: &mut Trace,
) -> Result<(), Violation> {
    tokio::time::advance(delta).await;
    world.advance(delta, trace).await?;
    settle().await;
    Ok(())
}

/// A failed execution for a world that could not be built.
pub(crate) fn failed_execution(name: &str, violation: &Violation) -> Execution {
    Execution {
        result: InvariantResult {
            name: name.to_owned(),
            status: InvariantStatus::Fail,
            tick: 0,
            host: violation.host.clone(),
            cause: Some(violation.cause.clone()),
            trace_digest: crate::TraceDigest::unmeasured(),
            semantic_digest: crate::TraceDigest::unmeasured(),
            spec_trace: None,
        },
        events: Vec::new(),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    //! Library-level unit tests — these are what cargo-mutants uses to
    //! kill mutations in this file. Integration-test-style assertions
    //! (the xtask subprocess tests) are explicitly excluded by
    //! `.mutants.toml` so mutation coverage must come from here.

    use super::*;

    #[test]
    fn invariant_status_as_str_is_pass_or_fail() {
        assert_eq!(InvariantStatus::Pass.as_str(), "pass");
        assert_eq!(InvariantStatus::Fail.as_str(), "fail");
    }

    #[test]
    fn run_report_is_green_reflects_failures_vector() {
        let green = RunReport {
            seed: crate::RootSeed::new(0),
            invariants: Vec::new(),
            wall_clock: Duration::ZERO,
            failures: Vec::new(),
        };
        assert!(green.is_green());

        let red = RunReport {
            seed: crate::RootSeed::new(0),
            invariants: Vec::new(),
            wall_clock: Duration::ZERO,
            failures: vec![Failure {
                invariant: "sim-observation-lww-converges".to_owned(),
                tick: 1,
                host: "host-0".to_owned(),
                cause: "boom".to_owned(),
            }],
        };
        assert!(!red.is_green());
    }

    #[test]
    fn default_catalogue_is_the_full_invariant_set() {
        let h = Harness::new();
        let cat = h.catalogue();
        assert_eq!(cat.len(), Invariant::ALL.len());
        assert_eq!(cat, Invariant::ALL.to_vec());
    }

    #[test]
    fn only_catalogue_is_the_single_requested_invariant() {
        let h = Harness::new().only(Invariant::SimObservationLwwConverges);
        let cat = h.catalogue();
        assert_eq!(cat, vec![Invariant::SimObservationLwwConverges]);
    }

    #[test]
    fn run_reports_every_catalogue_scenario_green_under_its_canonical_name() {
        let report = Harness::new().run(crate::RootSeed::new(42)).expect("harness must compose");
        // One result per invariant in the default catalogue.
        assert_eq!(report.invariants.len(), Invariant::ALL.len());
        assert!(report.is_green());
        assert!(report.failures.is_empty());
        // Every invariant result carries its canonical name and the host that judged it.
        for (result, canonical) in report.invariants.iter().zip(Invariant::ALL.iter()) {
            assert_eq!(result.name, canonical.to_string());
            assert_eq!(result.status, InvariantStatus::Pass);
            assert!(!result.host.is_empty());
        }
        // Seed is echoed back verbatim.
        assert_eq!(report.seed, crate::RootSeed::new(42));
    }

    #[test]
    fn run_with_only_produces_one_invariant_result() {
        let report = Harness::new()
            .only(Invariant::SimObservationLwwConverges)
            .run(crate::RootSeed::new(7))
            .expect("harness must compose");
        assert_eq!(report.invariants.len(), 1);
        assert_eq!(report.invariants[0].name, "sim-observation-lww-converges");
        assert_eq!(report.invariants[0].status, InvariantStatus::Pass);
    }

    #[test]
    fn evaluator_failure_produces_a_corresponding_failure_entry() {
        // Synthesise a hand-crafted failure: the catalogue passes on every seed, so the
        // `status == Fail` branch is exercised by constructing a RunReport directly.
        let fail = Failure {
            invariant: "sim-observation-lww-converges".to_owned(),
            tick: 42,
            host: "host-1".to_owned(),
            cause: "synthetic".to_owned(),
        };
        let report = RunReport {
            seed: crate::RootSeed::new(1),
            invariants: vec![InvariantResult {
                name: "sim-observation-lww-converges".to_owned(),
                status: InvariantStatus::Fail,
                tick: 42,
                host: "host-1".to_owned(),
                cause: Some("synthetic".to_owned()),
                trace_digest: crate::TraceDigest::unmeasured(),
                semantic_digest: crate::TraceDigest::unmeasured(),
                spec_trace: None,
            }],
            wall_clock: Duration::ZERO,
            failures: vec![fail.clone()],
        };
        assert!(!report.is_green());
        assert_eq!(report.failures, vec![fail]);
    }
}
