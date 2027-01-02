//! The seeded scenario of the outstanding launch, Gate G-2.
//!
//! `outstanding-launch-ends` (Gate G-2; D8; feature-delta section 3.4a "Outstanding launch"): a
//! `Pending` row whose launch dispatch returned is ended in every branch of the planner, mints no
//! successor while it stands, and never blocks a stop or a deletion.
//!
//! * Contract: an outstanding launch is ended whatever the workload's intent or phase; no successor
//!   ordinal is minted while an allocation has not ended; the ended launch's row is `Failed` with
//!   `LaunchDispositionLost` (charged to the restart budget like any failed launch).
//! * Production owner path: the `stop_workload` and `delete_workload` handlers, the real
//!   `WorkloadLifecycle` evaluation, the shim's `StartAllocation` arm and the `EndLaunch` executor,
//!   over `SimDriver` and `SimObservationStore`.
//! * Fault stimulus: `fault-observation-lose-running-write`: the store refuses the launch's `Running`
//!   write (the first of the five write-failure sites), so the dispatch returns with the row left
//!   `Pending`; the store refuses it again for a successor when the plan arms a second refusal.
//!   Read failures from the swarm. The fault enters at the observation port; the row, the launch and
//!   the end are production's.
//! * Outcome oracle: the workload's rows (no row beyond a standing `Pending` one; no `Pending` row
//!   after the heal; the ended launch's cause), the head phase (`Deleted` in the delete branch), and
//!   in the run branch a `Running` allocation.
//! * Evidence tier: Tier 1, seeded `overdrive-sim`.

use std::collections::BTreeSet;

use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::TransitionReason;
use overdrive_reconcilers::workload_lifecycle::RESTART_BACKOFF_DURATION;
use rand::Rng as _;

use crate::harness::{Execution, TimelineScenario, Trace, Violation, draw_swarm, run_world};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{
    MAX_QUEUED_FAILURES, OWNER_TICK_MS, ObservationFault, violation,
};
use crate::invariants::teardown_trajectory::Phase;
use crate::invariants::workload_gc_absent_intent::service_intent;
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

use super::stack::{StopScenario, StopWorld, draw_workload_id};

/// Logical time the launch is given to leave its row `Pending` before the branch's row runs.
const STUCK_BOUND_MS: u64 = 1_500;
/// Logical time after the branch's row before the heal.
const SETTLE_MS: u64 = 3_000;
/// Heal ticks the liveness check may consume: a successor waits the restart backoff once, and the
/// evaluations that end the launch, mint the successor and write its `Running` row take a few more.
#[allow(clippy::cast_possible_truncation, reason = "the backoff is seconds")]
const LIVENESS_TICKS: u64 = RESTART_BACKOFF_DURATION.as_millis() as u64 / OWNER_TICK_MS + 8;
/// Most `Running` writes a plan refuses.
const LOST_WRITES_MAX: u32 = 2;
/// Most read-failure rows a plan holds.
const FAULT_ROWS_MAX: usize = 2;

/// What the workload's intent is when the launch is found stuck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Branch {
    /// The workload keeps running intent: the planner's run branch.
    Run,
    /// The operator stopped it.
    Stop,
    /// The operator deleted it.
    Delete,
}

row_enum! {
    /// One row of `outstanding-launch-ends`.
    pub(crate) enum LaunchRow {
        /// Declare the workload.
        Submit { workload: WorkloadId, branch: Branch } = "submit",
        /// The operator stops the workload.
        Stop { workload: WorkloadId } = "stop",
        /// The operator deletes the workload.
        Delete { workload: WorkloadId } = "delete",
        /// The store refuses the next `count` `Running` writes of the workload.
        FaultObservationLoseRunningWrite { workload: WorkloadId, count: u32 } = "fault-observation-lose-running-write",
        /// Queue `count` failures for the next `alloc_status_rows` reads.
        FaultObservationAllocStatusRowsFailure { count: u32 } = "fault-observation-alloc-status-rows-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run.
pub(crate) type LaunchPlan = TimelineFile<RunDraws, LaunchRow>;

fn plan(seed: RootSeed) -> LaunchPlan {
    let invariant = Invariant::OutstandingLaunchEnds;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);

    let id = draw_workload_id("ol", &mut ids, &mut BTreeSet::new());
    let branch = match workload.gen_range(0..3_u8) {
        0 => Branch::Run,
        1 => Branch::Stop,
        _ => Branch::Delete,
    };
    let submit_at = schedule.gen_range(0..100);
    let branch_at = submit_at + STUCK_BOUND_MS + schedule.gen_range(0..300);
    let heal_at = branch_at + SETTLE_MS;
    let mut rows = vec![
        // Armed before the launch: the launch's own `Running` write is the first one refused.
        LaunchRow::FaultObservationLoseRunningWrite {
            at_ms: 0,
            workload: id.clone(),
            count: workload.gen_range(1..=LOST_WRITES_MAX),
        },
        LaunchRow::Submit { at_ms: submit_at, workload: id.clone(), branch },
    ];
    match branch {
        Branch::Run => {}
        Branch::Stop => rows.push(LaunchRow::Stop { at_ms: branch_at, workload: id }),
        Branch::Delete => rows.push(LaunchRow::Delete { at_ms: branch_at, workload: id }),
    }
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    for chosen in draw_swarm(&mut faults, &[FaultClass::ObservationReadFailure], FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            rows.push(LaunchRow::FaultObservationAllocStatusRowsFailure {
                at_ms: faults.gen_range(0..heal_at),
                count: faults.gen_range(1..=MAX_QUEUED_FAILURES),
            });
        }
    }
    rows.push(LaunchRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// What the scenario keeps beside the world.
#[derive(Default)]
pub(crate) struct LaunchState {
    branch: Option<Branch>,
    workload: Option<WorkloadId>,
    /// The allocations the workload held when its stop or delete row ran.
    held_at_branch: Option<BTreeSet<AllocationId>>,
    /// Every allocation a frame showed `Pending`.
    seen_pending: BTreeSet<AllocationId>,
}

/// The scenario.
pub(crate) struct OutstandingLaunch;

impl StopScenario for OutstandingLaunch {
    type Row = LaunchRow;
    type State = LaunchState;

    const NAME: &'static str = "outstanding-launch-ends";
    const LIVENESS_TICKS: u64 = LIVENESS_TICKS;

    fn op(row: &LaunchRow) -> &'static str {
        row.op()
    }

    fn class(row: &LaunchRow) -> Option<FaultClass> {
        match row {
            LaunchRow::FaultObservationLoseRunningWrite { .. } => {
                Some(FaultClass::ObservationWriteFailure)
            }
            LaunchRow::FaultObservationAllocStatusRowsFailure { .. } => {
                Some(FaultClass::ObservationReadFailure)
            }
            LaunchRow::Submit { .. }
            | LaunchRow::Stop { .. }
            | LaunchRow::Delete { .. }
            | LaunchRow::Heal { .. } => None,
        }
    }

    async fn apply(
        world: &mut StopWorld<Self>,
        row: &LaunchRow,
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        match row {
            LaunchRow::Submit { workload, branch, .. } => {
                world.declare(&service_intent(workload)?, workload).await;
                world.scenario.branch = Some(*branch);
                world.scenario.workload = Some(workload.clone());
            }
            LaunchRow::Stop { workload, .. } => {
                world.stop(workload).await?;
                world.scenario.held_at_branch =
                    Some(world.rows_of(workload).into_iter().map(|row| row.alloc_id).collect());
            }
            LaunchRow::Delete { workload, .. } => {
                world.delete(workload).await?;
                world.scenario.held_at_branch =
                    Some(world.rows_of(workload).into_iter().map(|row| row.alloc_id).collect());
            }
            LaunchRow::FaultObservationLoseRunningWrite { workload, count, .. } => {
                world.lose_running_writes(workload, *count);
            }
            LaunchRow::FaultObservationAllocStatusRowsFailure { count, .. } => {
                world.observations.arm(
                    &world.bed.stack.sim_obs,
                    ObservationFault::AllocStatusRows { count: *count },
                    "sim-launch",
                );
            }
            LaunchRow::Heal { .. } => {}
        }
        // Remember which rows were ever `Pending`: the ones whose end the oracle judges.
        if let Some(workload) = world.scenario.workload.clone() {
            let pending: Vec<AllocationId> = world
                .rows_of(&workload)
                .into_iter()
                .filter(|row| row.state == AllocState::Pending)
                .map(|row| row.alloc_id)
                .collect();
            world.scenario.seen_pending.extend(pending);
        }
        Ok(())
    }

    fn heal(world: &mut StopWorld<Self>, class: FaultClass) {
        if class == FaultClass::ObservationWriteFailure {
            world.restore_running_writes();
        }
    }

    fn safety(world: &StopWorld<Self>) -> Result<(), Violation> {
        let (Some(workload), Some(branch)) = (&world.scenario.workload, world.scenario.branch)
        else {
            return Ok(());
        };
        let rows = world.rows_of(workload);
        // No successor ordinal is minted while an earlier allocation has not ended.
        if let Some(pending) = rows.iter().find(|row| row.state == AllocState::Pending)
            && let Some(later) = rows.iter().find(|row| row.ordinal > pending.ordinal)
        {
            return Err(violation(format!(
                "launch.mints_nothing violated: allocation `{}` (ordinal {:?}) was minted while \
                 `{}` was still Pending",
                later.alloc_id, later.ordinal, pending.alloc_id
            )));
        }
        // A stopped or deleted workload acquires nothing after the operator's row.
        if let Some(held) = &world.scenario.held_at_branch
            && let Some(minted) = rows.iter().find(|row| !held.contains(&row.alloc_id))
        {
            return Err(violation(format!(
                "launch.mints_nothing violated: the {branch:?} workload `{workload}` acquired \
                 `{}` after the operator's row",
                minted.alloc_id
            )));
        }
        // A deletion never completes over a live row.
        let phase = world.frames.last().and_then(|frame| frame.phases.get(workload)).copied();
        if phase == Some(Phase::Deleted)
            && let Some(live) = rows.iter().find(|row| !row.state.is_terminal())
        {
            return Err(violation(format!(
                "launch.completes_over_terminal_rows violated: the head of `{workload}` reads \
                 deleted over `{}` in state {:?}",
                live.alloc_id, live.state
            )));
        }
        Ok(())
    }

    fn liveness(world: &StopWorld<Self>) -> Result<(), Violation> {
        let (Some(workload), Some(branch)) = (&world.scenario.workload, world.scenario.branch)
        else {
            return Ok(());
        };
        let rows = world.rows_of(workload);
        if let Some(pending) = rows.iter().find(|row| row.state == AllocState::Pending) {
            return Err(violation(format!(
                "launch.ends: allocation `{}` of the {branch:?} workload `{workload}` is still \
                 Pending after the heal",
                pending.alloc_id
            )));
        }
        // The launch that was outstanding ends `Failed` with the launch-disposition cause.
        for alloc in &world.scenario.seen_pending {
            let Some(row) = rows.iter().find(|row| &row.alloc_id == alloc) else { continue };
            if row.state == AllocState::Pending {
                continue;
            }
            let expected = row.state == AllocState::Failed
                && row.reason == Some(TransitionReason::LaunchDispositionLost);
            if !expected && row.state != AllocState::Running {
                return Err(violation(format!(
                    "launch.ends_with_its_cause: the launch `{alloc}` ended {:?} with reason {:?}, \
                     not Failed / LaunchDispositionLost",
                    row.state, row.reason
                )));
            }
        }
        let phase = world.frames.last().and_then(|frame| frame.phases.get(workload)).copied();
        let done = match branch {
            Branch::Run => rows.iter().any(|row| row.state == AllocState::Running),
            Branch::Stop => rows.iter().all(|row| row.state.is_terminal()),
            Branch::Delete => phase == Some(Phase::Deleted),
        };
        if done {
            Ok(())
        } else {
            Err(violation(format!(
                "the {branch:?} workload `{workload}` did not converge after the heal; rows: {:?}, \
                 head: {phase:?}",
                rows.iter().map(|row| (&row.alloc_id, row.state)).collect::<Vec<_>>()
            )))
        }
    }

    fn final_state(world: &StopWorld<Self>) -> String {
        world
            .workloads
            .iter()
            .map(|workload| {
                let rows: Vec<String> = world
                    .rows_of(workload)
                    .iter()
                    .map(|row| format!("{}={:?}/{:?}", row.alloc_id, row.state, row.reason))
                    .collect();
                format!("{workload}=[{}]", rows.join(";"))
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// `outstanding-launch-ends` on the timeline driver.
pub(crate) struct OutstandingLaunchScenario;

impl TimelineScenario for OutstandingLaunchScenario {
    type Plan = LaunchPlan;
    type World = StopWorld<OutstandingLaunch>;

    fn plan(seed: RootSeed) -> LaunchPlan {
        plan(seed)
    }

    async fn execute(plan: &LaunchPlan) -> Execution {
        run_world(
            OutstandingLaunch::NAME,
            StopWorld::<OutstandingLaunch>::build(plan.draws.entropy_seed),
            &plan.row,
        )
        .await
    }
}
