//! DST harness — plans each scenario from a root seed, executes it on the seeded timeline driver
//! over a paused-clock `current_thread` runtime (ADR-0390), and returns a structured
//! [`RunReport`].
//!
//! # Shape
//!
//! * [`Harness::plan`] turns `(RootSeed, Invariant)` into a [`ScheduleFile`]: pure, no I/O.
//! * [`Harness::replay`] executes one stored schedule; [`Harness::run`] plans and executes every
//!   selected scenario. A scenario with a timeline gets one paused runtime seeded from its
//!   schedule's `runtime_rng_seed` (ADR-0391).
//! * The timeline driver ([`drive`]) advances the paused tokio clock and the world's own clock
//!   to each row's offset, settles, applies the row, settles, and checks the scenario's safety
//!   property; after the last row it ticks the heal phase until liveness holds or the bound is
//!   spent.
//! * Scenarios not yet converted to a timeline keep the legacy path: one evaluator call per
//!   scenario under the root seed's number, on a seeded runtime whose clock is not paused.
//!
//! `Harness::run` is synchronous so the `dst` binary's call site stays synchronous.

#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc, clippy::large_futures)]

use std::time::{Duration, Instant};

use crate::invariants::{Invariant, evaluators};
use crate::schedule::Body;
use crate::trace::{EventOrigin, TraceEvent, full_digest, semantic_digest};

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
    /// Raw effects for Quint trace validation; `Some` only for validated scenarios (ADR-0401).
    pub spec_trace: Option<crate::SpecTrace>,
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
            invariants.push(match invariant {
                Invariant::SimObservationLwwConverges => {
                    Self::execute(&Self::plan(seed, invariant))?
                }
                legacy => Self::run_legacy(legacy, seed)?,
            });
        }
        Ok(RunReport::collect(seed, invariants, started))
    }

    /// The schedule the seed plans for one scenario. Pure: no I/O, no clock (ADR-0390, ADR-0392).
    ///
    /// A scenario not yet on the timeline driver has no plan: it panics with a `RED scaffold`
    /// message until its conversion lands.
    #[must_use]
    pub fn plan(seed: crate::RootSeed, invariant: Invariant) -> crate::ScheduleFile {
        match invariant {
            Invariant::SimObservationLwwConverges => evaluators::plan_sim_observation_lww(seed),
            unconverted => panic!(
                "RED scaffold: Harness::plan is not implemented for {unconverted}: the scenario \
                 has no timeline yet (ADR-0390)"
            ),
        }
    }

    /// Execute one stored schedule (no planning). Never spawns Quint.
    pub fn replay(file: &crate::ScheduleFile) -> Result<RunReport, HarnessError> {
        let started = Instant::now();
        let result = Self::execute(file)?;
        Ok(RunReport::collect(file.seed(), vec![result], started))
    }

    fn catalogue(&self) -> Vec<Invariant> {
        self.only.map_or_else(|| Invariant::ALL.to_vec(), |only| vec![only])
    }

    /// Execute `file` on a paused runtime seeded from its `runtime_rng_seed`.
    fn execute(file: &crate::ScheduleFile) -> Result<InvariantResult, HarnessError> {
        match file.body() {
            Body::Cluster(cluster) => {
                let runtime = paused_runtime(cluster.draws.runtime_rng_seed)?;
                Ok(runtime.block_on(evaluators::run_sim_observation_lww(cluster)))
            }
        }
    }

    /// Evaluate a scenario that has no timeline yet, on a runtime seeded from the root seed.
    fn run_legacy(
        invariant: Invariant,
        seed: crate::RootSeed,
    ) -> Result<InvariantResult, HarnessError> {
        let runtime = legacy_runtime(seed.get())?;
        Ok(runtime.block_on(Self::evaluate(invariant, seed.get())))
    }

    /// Dispatch to the matching per-invariant evaluator in
    /// [`crate::invariants::evaluators`]. Every invariant in the
    /// catalogue maps to exactly one evaluator; unknown variants cannot
    /// compile because the enum is exhaustive.
    ///
    /// `#[allow(clippy::too_many_lines)]`: the body is a pure
    /// `match` over `Invariant::ALL` — one arm per variant, with each
    /// arm's body being a single delegating call. Extracting the arms
    /// to a per-invariant helper would split the exhaustive match
    /// across two files without removing any logic. Documentation
    /// comments per arm push the line count over the 100-line lint
    /// threshold; the dispatch shape is the right one.
    #[allow(clippy::too_many_lines)]
    async fn evaluate(invariant: Invariant, seed: u64) -> InvariantResult {
        match invariant {
            Invariant::SimObservationLwwConverges => {
                unreachable!("the cluster scenario runs on the timeline driver")
            }
            Invariant::ReplayEquivalenceProvisionRecord => {
                // workflow-primitive step 01-07 — graduates the slice-1
                // two-SimEntropy-transcripts placeholder into a real
                // journal replay driving the `WorkflowEngine` +
                // `SimJournalStore` through the three-run crash-resume
                // shape (ADR-0064 §3/§6). K4, on the `cargo dst` critical
                // path.
                evaluators::evaluate_replay_equivalence_provision_record(seed).await
            }
            Invariant::WorkflowJournalWriteOrdering => {
                evaluators::evaluate_workflow_journal_write_ordering(seed).await
            }
            Invariant::WorkflowExactlyOnceEffectOnResume => {
                evaluators::evaluate_workflow_exactly_once_effect_on_resume(seed).await
            }
            Invariant::WriteThroughOrdering => evaluators::evaluate_write_through_ordering().await,
            // phase-2-xdp-service-map Slice 08 (US-08; ASR-2.2-04). Drives the
            // typed `ServiceMapHydrator::reconcile` function directly via
            // `AnyReconciler::ServiceMapHydrator` dispatch; no I/O, no async.
            Invariant::HydratorEventuallyConverges => {
                crate::invariants::service_map_hydrator::evaluate_hydrator_eventually_converges()
            }
            // fix-exit-observer-running-gate step 01-05 (Solution 4).
            // Drives the live action_shim + exit_observer + SimDriver
            // + SimObservationStore wiring end-to-end across two
            // scenarios (happy path + May-2 degraded escalation) and
            // asserts the three-outcome disjunction for every
            // consumed `ExitEvent`. With Solution 1' (oneshot-gated
            // watcher emission) landed in steps 01-02 / 01-03, this
            // evaluator does NOT fire under the canonical flow — it
            // is the load-bearing structural defence against future
            // regressions.
            Invariant::ExitEventObservableOutcome => {
                crate::invariants::exit_event_observable_outcome::evaluate_exit_event_observable_outcome()
                    .await
            }
            // guest-stack-transparent-mtls-intercept BTR-1 — drive the real
            // StopAllocation + exit-observer contention schedule and require
            // one actual equal-timestamp LWW loss followed by one successful
            // fresh-read rebase, with terminal occurrence/event and cleanup
            // semantics pinned at the driven ports.
            Invariant::TerminalContentionConverges => {
                crate::invariants::terminal_contention::evaluate(seed).await
            }
            // workload-gc-absent-stale-allocs step 01-03. Two scenarios
            // drive end-to-end through SimIntentStore +
            // SimObservationStore + WorkloadLifecycle runtime stack;
            // assertions land at the
            // `ObservationStore::alloc_status_rows()` driven port
            // boundary. Closes #148 AC §1.3.
            Invariant::WorkloadGcOrphanConverges => {
                crate::invariants::workload_gc_absent_intent::evaluate_orphan_workload_converges_to_terminal_gc()
                    .await
            }
            Invariant::WorkloadGcResubmitCreatesFresh => {
                crate::invariants::workload_gc_absent_intent::evaluate_resubmit_after_gc_creates_fresh_alloc()
                    .await
            }
            // workflow-result-error-model step 04-02 (ADR-0065 §D4) — the DST
            // counterpart to NEW-5 (`workflow_budget_exhaustion_mints_terminal`).
            // Drives an always-transient workflow (a `ctx.run` step
            // returns `Err(StepError::Retryable)`) through the real
            // `WorkflowEngine` + `SimJournalStore`, advancing `SimClock` past
            // each backoff window via a concurrent ticker so the parked
            // re-drives fire, and asserts the engine re-drove up to
            // `WORKFLOW_RETRY_BUDGET` then MINTED `WorkflowStatus::Failed {
            // terminal: BudgetExhausted }` — the body authored no failure
            // (D4). Authored GREEN directly (the retry loop landed in 04-01).
            Invariant::WorkflowBudgetExhaustionMintsTerminal => {
                evaluators::evaluate_workflow_budget_exhaustion_mints_terminal(seed).await
            }
            // workflow-result-error-model ADR-0065 Amendment (2026-06-07)
            // Gap 2 — the DST counterpart to the per-step-policy acceptance.
            // Drives a workflow whose `ctx.run` step carries a non-default
            // `RunRetryPolicy` (max_attempts = N ≠ WORKFLOW_RETRY_BUDGET)
            // through the real `WorkflowEngine` + `SimJournalStore` and asserts
            // the engine re-drives exactly N times before minting
            // `BudgetExhausted` (the per-step policy governs), plus a companion
            // `max_duration` elapsed-window gate. Authored GREEN directly.
            Invariant::WorkflowPerStepRetryPolicyGovernsRedrive => {
                evaluators::evaluate_workflow_per_step_retry_policy_governs_redrive(seed).await
            }
            // workload-identity-manager step 01-07 (Slice 01 CAPSTONE;
            // ADR-0067 D9, O1 / K1) — the North-Star held-SVID convergence
            // invariant. Drives the REAL svid-lifecycle convergence loop (the
            // pure `SvidLifecycle` reconciler + the `issue_svid` / `drop_svid`
            // action-shim executors over `SimCa` + `SimObservationStore` +
            // `IdentityMgr`) through allocations churning Running↔Stopped and
            // asserts the held `BTreeMap` converges against the running set.
            // The evaluator body lives in
            // `crate::invariants::svid_running_set`; its teeth (a broken
            // executor fails the relation) + twin-run determinism are
            // exercised by the acceptance test at
            // `crates/overdrive-sim/tests/acceptance/identity_read_equivalence.rs`.
            Invariant::SvidRunningSetHoldsValidSvid => {
                crate::invariants::svid_running_set::evaluate_running_set_holds_valid_svid().await
            }
            Invariant::VmReclamationConverges => {
                crate::invariants::vm_reclamation::evaluate_vm_reclamation_converges().await
            }
            // public-ingress-gateway (ADR-0222).
            Invariant::GatewayApplicationGenerationLifecycleIsSafe => {
                crate::invariants::gateway_application::evaluate_generation_lifecycle_is_safe(seed)
                    .await
            }
            Invariant::GatewayApplicationShutdownConverges => {
                crate::invariants::gateway_application::evaluate_shutdown_converges(seed).await
            }
            // node-local-persistent-volume (GH #348).
            Invariant::VolumeSingleWriter => {
                crate::invariants::volume_launch::evaluate_single_writer(seed).await
            }
            Invariant::VolumeDataSurvivesRestart => {
                crate::invariants::volume_launch::evaluate_data_survives_restart(seed).await
            }
            Invariant::VolumeNoDrainFailureChargesBudget => {
                crate::invariants::volume_launch::evaluate_no_drain_failure_charges_budget(seed)
                    .await
            }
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
fn paused_runtime(rng_seed: u64) -> Result<tokio::runtime::Runtime, HarnessError> {
    let mut builder = tokio::runtime::Builder::new_current_thread();
    builder.enable_time().start_paused(true);
    seeded(builder, rng_seed)
}

/// The runtime a scenario with no timeline yet runs on: it still reads real I/O, so its clock is
/// not paused.
fn legacy_runtime(rng_seed: u64) -> Result<tokio::runtime::Runtime, HarnessError> {
    let mut builder = tokio::runtime::Builder::new_current_thread();
    builder.enable_all();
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
async fn settle() {
    tokio::time::sleep(Duration::from_nanos(1)).await;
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

    fn driver(&mut self, label: &str, detail: impl Into<String>) {
        self.push(EventOrigin::Driver, label, detail);
    }
}

/// What a scenario provides to the timeline driver (feature-delta § "Timeline driver").
pub(crate) trait TimelineWorld: Send {
    /// The scenario's closed row type.
    type Row: Sync;

    /// The host name a verdict that names no peer reports.
    const HOST: &'static str;
    /// One heal-phase tick.
    const HEAL_TICK: Duration;
    /// Heal ticks the liveness check may consume.
    const LIVENESS_BOUND_TICKS: u64;

    /// The row's logical offset, whole milliseconds.
    fn at_ms(row: &Self::Row) -> u64;
    /// The row's op name.
    fn op(row: &Self::Row) -> &'static str;
    /// Tick the world's own clock by `delta`.
    fn advance(&mut self, delta: Duration) -> impl Future<Output = ()> + Send;
    /// Apply one row.
    fn apply(
        &mut self,
        row: &Self::Row,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send;
    /// The safety property; checked after every row and heal tick.
    fn safety(&self) -> Result<(), Violation>;
    /// The liveness property; checked after every heal tick.
    fn liveness(&self) -> Result<(), Violation>;
    /// The world's final state, rendered with ordered collections.
    fn final_state(&self) -> String;
}

/// A scenario stopped by a violation, and the tick it was observed at.
struct Stopped {
    tick: u64,
    violation: Violation,
}

/// Execute `rows` against `world` and build the scenario's result.
pub(crate) async fn drive<W: TimelineWorld>(
    name: &str,
    world: &mut W,
    rows: &[W::Row],
) -> InvariantResult {
    let mut trace = Trace::new();
    let outcome = run_timeline(world, rows, &mut trace).await;
    let state = world.final_state();
    trace.scenario("final-state", state);

    let (status, tick, host, cause) = match outcome {
        Ok(ticks) => (InvariantStatus::Pass, ticks, W::HOST.to_owned(), None),
        Err(Stopped { tick, violation }) => {
            (InvariantStatus::Fail, tick, violation.host, Some(violation.cause))
        }
    };
    InvariantResult {
        name: name.to_owned(),
        status,
        tick,
        host,
        cause,
        trace_digest: full_digest(&trace.events),
        semantic_digest: semantic_digest(&trace.events),
        spec_trace: None,
    }
}

/// The rows in `(at, file order)` order, then the heal phase. Returns the heal ticks consumed.
async fn run_timeline<W: TimelineWorld>(
    world: &mut W,
    rows: &[W::Row],
    trace: &mut Trace,
) -> Result<u64, Stopped> {
    let mut ordered: Vec<&W::Row> = rows.iter().collect();
    ordered.sort_by_key(|row| W::at_ms(row));

    let mut now_ms = 0;
    for (ordinal, row) in (0_u64..).zip(ordered) {
        let at_ms = W::at_ms(row);
        advance_clocks(world, Duration::from_millis(at_ms - now_ms)).await;
        now_ms = at_ms;
        trace.now_ns = at_ms.saturating_mul(1_000_000);
        trace.driver("row", format!("{ordinal} {}", W::op(row)));
        world.apply(row, trace).await.map_err(|violation| Stopped { tick: ordinal, violation })?;
        settle().await;
        world.safety().map_err(|violation| Stopped { tick: ordinal, violation })?;
    }

    let tick_ns = u64::try_from(W::HEAL_TICK.as_nanos()).unwrap_or(u64::MAX);
    let mut last = Violation { host: W::HOST.to_owned(), cause: "no heal tick ran".to_owned() };
    for tick in 1..=W::LIVENESS_BOUND_TICKS {
        advance_clocks(world, W::HEAL_TICK).await;
        trace.now_ns = trace.now_ns.saturating_add(tick_ns);
        trace.driver("heal-tick", tick.to_string());
        world.safety().map_err(|violation| Stopped { tick, violation })?;
        match world.liveness() {
            Ok(()) => return Ok(tick),
            Err(violation) => last = violation,
        }
    }
    Err(Stopped { tick: W::LIVENESS_BOUND_TICKS, violation: last })
}

/// Advance the paused tokio clock and the world's own clock by `delta`, then settle.
async fn advance_clocks<W: TimelineWorld>(world: &mut W, delta: Duration) {
    tokio::time::advance(delta).await;
    world.advance(delta).await;
    settle().await;
}

/// A failed result for a world that could not be built.
pub(crate) fn failed_result(name: &str, violation: &Violation) -> InvariantResult {
    InvariantResult {
        name: name.to_owned(),
        status: InvariantStatus::Fail,
        tick: 0,
        host: violation.host.clone(),
        cause: Some(violation.cause.clone()),
        trace_digest: crate::TraceDigest::default(),
        semantic_digest: crate::TraceDigest::default(),
        spec_trace: None,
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

    // Phase 01-05 (closes #174) GREEN: the three
    // backend-discovery-bridge evaluators landed; the prior
    // `#[should_panic(expected = "RED scaffold")]` downstream-fallout
    // guard (documented in `.claude/rules/testing.md` § "Downstream
    // fallout on pre-existing tests") is removed per the same
    // section's "removing the underlying todo!() / panic!() will fire
    // a different panic message, trip #[should_panic], and flag the
    // test for review at the moment the scaffold goes GREEN" handoff.
    #[test]
    fn run_boots_the_default_number_of_hosts_and_reports_every_invariant() {
        let report = Harness::new().run(crate::RootSeed::new(42)).expect("harness must compose");
        // One result per invariant in the default catalogue.
        assert_eq!(report.invariants.len(), Invariant::ALL.len());
        // Phase 1 stubs all pass — failures array empty.
        assert!(report.is_green());
        assert!(report.failures.is_empty());
        // Every invariant result carries a canonical name and a host.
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
        // Synthesise a hand-crafted failure via a custom evaluation path.
        // The real evaluator always returns Pass in Phase 1, so we test
        // the `if result.status == Fail` branch by constructing a
        // RunReport directly.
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
                trace_digest: crate::TraceDigest::default(),
                semantic_digest: crate::TraceDigest::default(),
                spec_trace: None,
            }],
            wall_clock: Duration::ZERO,
            failures: vec![fail.clone()],
        };
        assert!(!report.is_green());
        assert_eq!(report.failures, vec![fail]);
    }
}
