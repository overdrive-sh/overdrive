//! The seeded scenario of the history clauses of the deletion's completion, Gate G-1.
//!
//! `completion-switches-history-visibility` (Gate G-1, the history clauses; D4, D11; ADR-0431;
//! feature-delta section 3.4): the deletion's completion transaction advances the head's incarnation
//! and only then is the finished incarnation's history reclaimed, so the history is exact up to the
//! transaction, invisible from it, and reclaimed after it, including when the reclamation is refused
//! after the transaction committed (counterexample `CrashBetweenCompletionTransactionAndReclaim`).
//!
//! * Contract: while a workload is `Declared` or `Deleting` its visible history is exactly its ended
//!   allocations, never losing a record; the incarnation advances exactly at the `Deleting` to
//!   `Deleted` transition and at no other; from that transition the finished incarnation's records
//!   are invisible at the head's incarnation (a redeclared workload shows zero); the reclamation
//!   removes them physically after the commit, and a refused reclamation leaves them in place until
//!   the next completion of the same id removes them.
//! * Production owner path: the `submit_workload`, `delete_workload` handlers, the real
//!   `WorkloadLifecycle` evaluation, the shim's `CompleteWorkloadDeletion` executor, the exit
//!   observer, over `SimDriver` and `SimObservationStore`. The oracle reads the head through the
//!   intent store's production codec and the history through `ObservationStore::workload_terminations`
//!   (the public reader), at the head's incarnation (the visible history) and at every earlier
//!   incarnation (what is physically left).
//! * Fault stimulus: `fault-driver-exit` crashes the workload's running allocation (each crash ends
//!   an allocation and adds one record; the reconciler restarts the Service); `fault-observation-
//!   retire-failure` refuses the next `retire_workload_history`, once: the completion transaction
//!   commits and the reclamation after it fails. Both enter at driven ports.
//! * Evidence tier: Tier 1, seeded `overdrive-sim`. The boot step that reclaims what a refused
//!   reclamation left (`run_server` runs it before the node serves) is crate-private to
//!   `overdrive-control-plane` and is not reachable from a seeded world: the node-composed case
//!   is `restart_history/completion.rs`. The next completion of the same id, the other owner of that
//!   reclamation, is in this scenario: the workload is redeclared and deleted again.

use std::collections::{BTreeMap, BTreeSet};

use overdrive_core::aggregate::lineage::in_scope_alloc_rows;
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::id::{AllocationId, IncarnationId, WorkloadId};
use overdrive_core::traits::observation_store::AllocStatusRow;
use rand::Rng as _;

use crate::harness::{Execution, TimelineScenario, Trace, Violation, draw_swarm, run_world};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::violation;
use crate::invariants::teardown_trajectory::{Phase, read_head};
use crate::invariants::workload_gc_absent_intent::service_spec_input;
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

use super::stack::{StopScenario, StopWorld, draw_workload_id, incarnation_of};

/// Logical time a declared workload is given to reach Running before its first crash.
const RUNNING_BOUND_MS: u64 = 1_200;
/// Logical time between two crashes: the restart backoff and the successor's launch fit inside it.
const CRASH_SPACING_MS: u64 = 2_500;
/// Logical time between the last crash and the delete.
const DELETE_AFTER_MS: u64 = 2_000;
/// Logical time after a delete in which the teardown, the completion and the reclamation finish.
const COMPLETION_MS: u64 = 1_000;
/// Logical time the redeclared workload is given to run before its second delete.
const SECOND_RUN_MS: u64 = 1_500;
/// Logical time after the second delete before the heal.
const SETTLE_MS: u64 = 1_500;
/// Most crashes per incarnation.
const CRASHES_MAX: u32 = 2;
/// Heal ticks the liveness check may consume: the evaluation that completes the second deletion.
const LIVENESS_TICKS: u64 = 4;
/// Most read-failure rows a plan holds.
const FAULT_ROWS_MAX: usize = 2;

row_enum! {
    /// One row of `completion-switches-history-visibility`.
    pub(crate) enum HistoryRow {
        /// `POST /v1/workloads` of the workload (the first declaration, and the redeclaration).
        Submit { workload: WorkloadId } = "submit",
        /// `DELETE /v1/workloads/{id}`.
        Delete { workload: WorkloadId } = "delete",
        /// The workload's running allocation crashes.
        FaultDriverExit { workload: WorkloadId } = "fault-driver-exit",
        /// The next history reclamation is refused, once.
        FaultObservationRetireFailure {} = "fault-observation-retire-failure",
        /// Queue `count` failures for the next `alloc_status_rows` reads.
        FaultObservationAllocStatusRowsFailure { count: u32 } = "fault-observation-alloc-status-rows-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run.
pub(crate) type HistoryPlan = TimelineFile<RunDraws, HistoryRow>;

fn plan(seed: RootSeed) -> HistoryPlan {
    let invariant = Invariant::CompletionSwitchesHistoryVisibility;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);

    let id = draw_workload_id("ch", &mut ids, &mut BTreeSet::new());
    let mut rows = Vec::new();
    let submit_at = schedule.gen_range(0..100);
    rows.push(HistoryRow::Submit { at_ms: submit_at, workload: id.clone() });
    let crashes = workload.gen_range(0..=CRASHES_MAX);
    let mut crash_at = submit_at + RUNNING_BOUND_MS;
    let mut last = crash_at;
    for _ in 0..crashes {
        rows.push(HistoryRow::FaultDriverExit { at_ms: crash_at, workload: id.clone() });
        last = crash_at;
        crash_at += CRASH_SPACING_MS;
    }
    let first_delete_at = last + DELETE_AFTER_MS;
    rows.push(HistoryRow::Delete { at_ms: first_delete_at, workload: id.clone() });
    let second_submit_at = first_delete_at + COMPLETION_MS;
    rows.push(HistoryRow::Submit { at_ms: second_submit_at, workload: id.clone() });
    let second_delete_at = second_submit_at + SECOND_RUN_MS;
    rows.push(HistoryRow::Delete { at_ms: second_delete_at, workload: id });
    let heal_at = second_delete_at + SETTLE_MS;

    let mut faults = seed.stream(invariant, StreamKind::Faults);
    let classes = [FaultClass::ObservationWriteFailure, FaultClass::ObservationReadFailure];
    for chosen in draw_swarm(&mut faults, &classes, FAULT_ROWS_MAX) {
        match chosen.class {
            // The refusal is armed before the first delete, so the first completion's reclamation
            // is the one refused; the second completion's is healthy.
            FaultClass::ObservationWriteFailure => {
                rows.push(HistoryRow::FaultObservationRetireFailure {
                    at_ms: faults.gen_range(0..first_delete_at),
                });
            }
            FaultClass::ObservationReadFailure => {
                for _ in 0..chosen.rows {
                    rows.push(HistoryRow::FaultObservationAllocStatusRowsFailure {
                        at_ms: faults.gen_range(0..heal_at),
                        count: faults
                            .gen_range(1..=crate::invariants::owner_stack::MAX_QUEUED_FAILURES),
                    });
                }
            }
            other => unreachable!("the scenario does not draw {}", other.as_str()),
        }
    }
    rows.push(HistoryRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// One observation of the workload's head and history.
#[derive(Debug, Clone)]
struct Sample {
    phase: Phase,
    incarnation: IncarnationId,
    /// The allocations the visible history names (records at the head's incarnation).
    visible: BTreeSet<AllocationId>,
    /// The terminal rows of the head's incarnation.
    ended: BTreeSet<AllocationId>,
    /// Records physically present at each incarnation below the head's.
    below: BTreeMap<IncarnationId, usize>,
    /// How many reclamations the one-shot refusal had refused by now.
    retire_failures: usize,
}

/// What the scenario keeps beside the world.
#[derive(Default)]
pub(crate) struct HistoryState {
    workload: Option<WorkloadId>,
    samples: Vec<Sample>,
}

/// The scenario.
pub(crate) struct CompletionHistory;

impl StopScenario for CompletionHistory {
    type Row = HistoryRow;
    type State = HistoryState;

    const NAME: &'static str = "completion-switches-history-visibility";
    const LIVENESS_TICKS: u64 = LIVENESS_TICKS;

    fn op(row: &HistoryRow) -> &'static str {
        row.op()
    }

    fn class(row: &HistoryRow) -> Option<FaultClass> {
        match row {
            HistoryRow::FaultDriverExit { .. } => Some(FaultClass::DriverExit),
            HistoryRow::FaultObservationRetireFailure { .. } => {
                Some(FaultClass::ObservationWriteFailure)
            }
            HistoryRow::FaultObservationAllocStatusRowsFailure { .. } => {
                Some(FaultClass::ObservationReadFailure)
            }
            HistoryRow::Submit { .. } | HistoryRow::Delete { .. } | HistoryRow::Heal { .. } => None,
        }
    }

    async fn apply(
        world: &mut StopWorld<Self>,
        row: &HistoryRow,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        match row {
            HistoryRow::Submit { workload, .. } => {
                world
                    .submit(workload, SubmitSpecInput::Service(service_spec_input(workload)))
                    .await?;
                world.scenario.workload = Some(workload.clone());
            }
            HistoryRow::Delete { workload, .. } => world.delete(workload).await?,
            HistoryRow::FaultDriverExit { workload, .. } => {
                match world.running_alloc_of(workload) {
                    Some(alloc) => {
                        world.crash(&alloc, std::time::Duration::from_millis(50));
                        trace.scenario("crash", format!("workload={workload} alloc={alloc}"));
                    }
                    None => trace.scenario("crash-skipped", format!("workload={workload}")),
                }
            }
            HistoryRow::FaultObservationRetireFailure { .. } => {
                world.bed.observation.fail_next_retire();
            }
            HistoryRow::FaultObservationAllocStatusRowsFailure { count, .. } => {
                world.observations.arm(
                    &world.bed.stack.sim_obs,
                    crate::invariants::owner_stack::ObservationFault::AllocStatusRows {
                        count: *count,
                    },
                    "sim-history",
                );
            }
            HistoryRow::Heal { .. } => {}
        }
        Ok(())
    }

    fn heal(world: &mut StopWorld<Self>, class: FaultClass) {
        if class == FaultClass::ObservationWriteFailure {
            world.bed.observation.clear_retire_failure();
        }
    }

    async fn sample(world: &mut StopWorld<Self>) -> Result<(), Violation> {
        let Some(workload) = world.scenario.workload.clone() else { return Ok(()) };
        let head = read_head(&*world.bed.stack.state.store, &workload).await?;
        let obs = &world.bed.stack.state.obs;
        let read = |incarnation| {
            let obs = obs.clone();
            let workload = workload.clone();
            async move {
                obs.workload_terminations(&workload, incarnation).await.map_err(|error| {
                    violation(format!("read the history of {workload}: {error:?}"))
                })
            }
        };
        let visible: BTreeSet<AllocationId> =
            read(incarnation_of(&head)).await?.into_iter().map(|record| record.alloc_id).collect();
        let all_rows: Vec<AllocStatusRow> = world.rows().into_values().collect();
        let ended: BTreeSet<AllocationId> = in_scope_alloc_rows(&head, &workload, &all_rows)
            .into_iter()
            .filter(|row| row.state.is_terminal())
            .map(|row| row.alloc_id.clone())
            .collect();
        let mut below = BTreeMap::new();
        let mut incarnation = IncarnationId::first();
        while incarnation < incarnation_of(&head) {
            below.insert(incarnation, read(incarnation).await?.len());
            incarnation = incarnation
                .next()
                .unwrap_or_else(|| unreachable!("an incarnation below the head's has a successor"));
        }
        world.scenario.samples.push(Sample {
            phase: Phase::of(head.phase),
            incarnation: incarnation_of(&head),
            visible,
            ended,
            below,
            retire_failures: world.bed.observation.retire_failures(),
        });
        Ok(())
    }

    fn safety(world: &StopWorld<Self>) -> Result<(), Violation> {
        let samples = &world.scenario.samples;
        for (index, pair) in samples.windows(2).enumerate() {
            let (before, after) = (&pair[0], &pair[1]);
            let at = index + 1;
            let advanced = after.incarnation != before.incarnation;
            let completed = before.phase == Phase::Deleting && after.phase == Phase::Deleted;
            if advanced != completed {
                return Err(violation(format!(
                    "history.incarnation_advances_at_completion violated at sample {at}: the \
                     head went {:?}/{} to {:?}/{}",
                    before.phase, before.incarnation, after.phase, after.incarnation
                )));
            }
            if completed && Some(after.incarnation) != before.incarnation.next() {
                return Err(violation(format!(
                    "history.incarnation_advances_at_completion violated at sample {at}: the \
                     incarnation went {} to {}, not to its successor",
                    before.incarnation, after.incarnation
                )));
            }
            if !advanced && !before.visible.is_subset(&after.visible) {
                return Err(violation(format!(
                    "history.is_exact violated at sample {at}: a record left the visible history \
                     without a completion: {:?} then {:?}",
                    before.visible, after.visible
                )));
            }
        }
        for (index, sample) in samples.iter().enumerate() {
            // A record exists exactly for an ended allocation of the incarnation: the row and the
            // record are one write.
            if sample.visible != sample.ended {
                return Err(violation(format!(
                    "history.records_exactly_the_ended_allocations violated at sample {index}: \
                     visible {:?}, ended rows {:?}",
                    sample.visible, sample.ended
                )));
            }
            // From the completion on, the finished incarnation is invisible: a `Deleted` head and a
            // redeclared one (before any allocation of its own ends) show no history.
            if sample.phase == Phase::Deleted && !sample.visible.is_empty() {
                return Err(violation(format!(
                    "history.invisible_from_completion violated at sample {index}: a deleted \
                     workload shows {:?}",
                    sample.visible
                )));
            }
        }
        Ok(())
    }

    fn liveness(world: &StopWorld<Self>) -> Result<(), Violation> {
        let samples = &world.scenario.samples;
        let Some(last) = samples.last() else { return Ok(()) };
        if last.phase != Phase::Deleted {
            return Err(violation(format!(
                "the second deletion did not complete: the head reads {:?}",
                last.phase
            )));
        }
        // The first completion: its reclamation either ran (nothing left below) or was refused (the
        // records stood until the second completion reclaimed them).
        let first_completed = samples
            .windows(2)
            .position(|pair| pair[0].phase == Phase::Deleting && pair[1].phase == Phase::Deleted)
            .map(|index| &samples[index + 1]);
        if let Some(first) = first_completed {
            let left: usize = first.below.values().sum();
            let expected_left = first.retire_failures > 0;
            if !expected_left && left != 0 {
                return Err(violation(format!(
                    "history.reclaimed_after_the_commit violated: the reclamation ran and \
                     {left} records of the finished incarnation are still present"
                )));
            }
        }
        // After the last completion every earlier incarnation is physically empty: the next
        // completion of the id reclaims what a refused reclamation left.
        let left: usize = last.below.values().sum();
        if left != 0 {
            return Err(violation(format!(
                "history.stale_is_reclaimed_by_the_next_completion violated: {left} records of \
                 earlier incarnations remain after the second completion: {:?}",
                last.below
            )));
        }
        Ok(())
    }

    fn final_state(world: &StopWorld<Self>) -> String {
        world.scenario.samples.last().map_or_else(
            || "no sample".to_owned(),
            |last| {
                format!(
                    "phase={:?} incarnation={} visible={} below={:?}",
                    last.phase,
                    last.incarnation,
                    last.visible.len(),
                    last.below
                )
            },
        )
    }
}

/// `completion-switches-history-visibility` on the timeline driver.
pub(crate) struct CompletionHistoryScenario;

impl TimelineScenario for CompletionHistoryScenario {
    type Plan = HistoryPlan;
    type World = StopWorld<CompletionHistory>;

    fn plan(seed: RootSeed) -> HistoryPlan {
        plan(seed)
    }

    async fn execute(plan: &HistoryPlan) -> Execution {
        run_world(
            CompletionHistory::NAME,
            StopWorld::<CompletionHistory>::build(plan.draws.entropy_seed),
            &plan.row,
        )
        .await
    }
}
