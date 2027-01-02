//! The seeded scenario of the cleanup pacing, Gate G-3.
//!
//! `cleanup-re-emission-paced` (Gate G-3; D8; feature-delta section 3.4a "Cleanup re-emission
//! pacing"): while the driver's stop fails persistently, the cleanup action an allocation is owed
//! (`StopAllocation` for an operator stop or a `Deleting` teardown, `EndLaunch` for a stuck `Pending`
//! launch) reaches the driver on the production backoff schedule, mints no successor, and completes
//! once the failure heals.
//!
//! * Contract: the first emission is immediate and each later one goes out no sooner than the
//!   production schedule's wait after the emissions so far (and not held past it); a held-back tick
//!   mints no successor and completes no deletion; after the heal the cleanup completes.
//! * Production owner path: the `delete_workload` and `stop_workload` handlers, the real
//!   `WorkloadLifecycle` evaluation (`run_convergence_tick`), the action shim's `StopAllocation` and
//!   `EndLaunch` arms, the exit observer, over `SimDriver`, `SimObservationStore` and `SimClock`.
//! * Fault stimulus: `fault-driver-stop-failure` (`Driver::stop` fails until the heal) in every plan;
//!   `fault-observation-lose-running-write` (the store refuses the launch's `Running` write, which
//!   leaves a `Pending` row whose dispatch returned) in the launch branch; read failures from the
//!   swarm. Both enter at driven ports; the rows, the intent and the schedule are production's.
//! * Outcome oracle: the instants at which `Driver::stop` reached the driver for the allocation, read
//!   from the driver decorator, against the production schedule read back
//!   (`oracles::emissions_follow_the_schedule`); the workload's allocation set; the head phase; the
//!   rows after the heal.
//! * Evidence tier: Tier 1, seeded `overdrive-sim`.
//!
//! The persistent-failure window is [`HOLD_WINDOW`]: five emissions of the schedule fit inside it, so
//! the slowest wait the heal can find pending is the wait after the fifth emission, which sizes the
//! liveness bound.

use std::collections::BTreeSet;
use std::time::Duration;

use overdrive_core::id::WorkloadId;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::traits::stop_intent::TEARDOWN_BACKOFF_SCHEDULE;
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

/// How long `Driver::stop` is held failing: five emissions of the schedule fit inside it.
const HOLD_WINDOW: Duration = Duration::from_secs(25);
/// Index of the schedule entry the fifth emission waits on: the longest wait a heal inside
/// [`HOLD_WINDOW`] can find pending.
const LONGEST_PENDING_WAIT: usize = 4;
/// Heal ticks the liveness check may consume: the wait the heal can find pending, and two ticks for
/// the re-emitted stop to land and the observer to write its row.
#[allow(clippy::cast_possible_truncation, reason = "a schedule entry is seconds")]
const LIVENESS_TICKS: u64 =
    TEARDOWN_BACKOFF_SCHEDULE[LONGEST_PENDING_WAIT].as_millis() as u64 / OWNER_TICK_MS + 2;
/// Logical time a declared workload is given to reach Running before the hold begins.
const RUNNING_BOUND_MS: u64 = 1_000;
/// Offsets the action rows are placed within, after the hold begins.
const ACTION_WINDOW_MS: u64 = 300;
/// Most read-failure rows a plan holds.
const FAULT_ROWS_MAX: usize = 2;
/// Most `Running` writes the launch branch refuses.
const LOST_WRITES_MAX: u32 = 2;

/// What is owed the allocation while the stop fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Branch {
    /// The operator stopped a running workload: `StopAllocation`, claim `Operator`.
    Stop,
    /// The operator deleted a running workload: the teardown's `StopAllocation`, claim `SystemGc`.
    Delete,
    /// The launch's `Running` write was refused: a `Pending` row owes `EndLaunch`.
    Launch,
}

impl Branch {
    /// The `Driver::stop` calls the dispatch that failed makes before any re-emission is planned:
    /// the launch site's own cleanup (site 1 ignores the stop's result) is one.
    const fn leading_calls(self) -> usize {
        match self {
            Self::Stop | Self::Delete => 0,
            Self::Launch => 1,
        }
    }
}

row_enum! {
    /// One row of `cleanup-re-emission-paced`.
    pub(crate) enum CleanupRow {
        /// Declare the workload.
        Submit { workload: WorkloadId, branch: Branch } = "submit",
        /// The operator stops the workload.
        Stop { workload: WorkloadId } = "stop",
        /// The operator deletes the workload.
        Delete { workload: WorkloadId } = "delete",
        /// `Driver::stop` fails until cleared.
        FaultDriverStopFailure {} = "fault-driver-stop-failure",
        /// The store refuses the next `count` `Running` writes of the workload.
        FaultObservationLoseRunningWrite { workload: WorkloadId, count: u32 } = "fault-observation-lose-running-write",
        /// Queue `count` failures for the next `alloc_status_rows` reads.
        FaultObservationAllocStatusRowsFailure { count: u32 } = "fault-observation-alloc-status-rows-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run.
pub(crate) type CleanupPlan = TimelineFile<RunDraws, CleanupRow>;

fn plan(seed: RootSeed) -> CleanupPlan {
    let invariant = Invariant::CleanupReEmissionPaced;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);

    let id = draw_workload_id("cp", &mut ids, &mut BTreeSet::new());
    let branch = match workload.gen_range(0..3_u8) {
        0 => Branch::Stop,
        1 => Branch::Delete,
        _ => Branch::Launch,
    };
    let submit_at = schedule.gen_range(0..100);
    let mut rows = vec![CleanupRow::Submit { at_ms: submit_at, workload: id.clone(), branch }];
    let hold_at = match branch {
        Branch::Stop | Branch::Delete => {
            let hold_at = submit_at + RUNNING_BOUND_MS;
            let action_at = hold_at + schedule.gen_range(1..ACTION_WINDOW_MS);
            rows.push(if branch == Branch::Stop {
                CleanupRow::Stop { at_ms: action_at, workload: id }
            } else {
                CleanupRow::Delete { at_ms: action_at, workload: id }
            });
            hold_at
        }
        Branch::Launch => {
            // Armed before the launch: the launch's own `Running` write is the one refused.
            rows.push(CleanupRow::FaultObservationLoseRunningWrite {
                at_ms: 0,
                workload: id,
                count: workload.gen_range(1..=LOST_WRITES_MAX),
            });
            submit_at
        }
    };
    rows.push(CleanupRow::FaultDriverStopFailure {
        at_ms: if branch == Branch::Launch { 0 } else { hold_at },
    });
    let heal_at = hold_at + u64::try_from(HOLD_WINDOW.as_millis()).unwrap_or(u64::MAX);

    let mut faults = seed.stream(invariant, StreamKind::Faults);
    for chosen in draw_swarm(&mut faults, &[FaultClass::ObservationReadFailure], FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            rows.push(CleanupRow::FaultObservationAllocStatusRowsFailure {
                at_ms: faults.gen_range(0..heal_at),
                count: faults.gen_range(1..=MAX_QUEUED_FAILURES),
            });
        }
    }
    rows.push(CleanupRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// What the scenario keeps beside the world.
#[derive(Default)]
pub(crate) struct CleanupState {
    branch: Option<Branch>,
    workload: Option<WorkloadId>,
}

/// The scenario.
pub(crate) struct CleanupPacing;

impl StopScenario for CleanupPacing {
    type Row = CleanupRow;
    type State = CleanupState;

    const NAME: &'static str = "cleanup-re-emission-paced";
    const LIVENESS_TICKS: u64 = LIVENESS_TICKS;

    fn op(row: &CleanupRow) -> &'static str {
        row.op()
    }

    fn class(row: &CleanupRow) -> Option<FaultClass> {
        match row {
            CleanupRow::FaultDriverStopFailure { .. } => Some(FaultClass::DriverStopFailure),
            CleanupRow::FaultObservationLoseRunningWrite { .. } => {
                Some(FaultClass::ObservationWriteFailure)
            }
            CleanupRow::FaultObservationAllocStatusRowsFailure { .. } => {
                Some(FaultClass::ObservationReadFailure)
            }
            CleanupRow::Submit { .. }
            | CleanupRow::Stop { .. }
            | CleanupRow::Delete { .. }
            | CleanupRow::Heal { .. } => None,
        }
    }

    async fn apply(
        world: &mut StopWorld<Self>,
        row: &CleanupRow,
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        match row {
            CleanupRow::Submit { workload, branch, .. } => {
                world.declare(&service_intent(workload)?, workload).await;
                world.scenario.branch = Some(*branch);
                world.scenario.workload = Some(workload.clone());
            }
            CleanupRow::Stop { workload, .. } => {
                world.stop(workload).await?;
            }
            CleanupRow::Delete { workload, .. } => {
                world.delete(workload).await?;
            }
            CleanupRow::FaultDriverStopFailure { .. } => world.hold_stops(),
            CleanupRow::FaultObservationLoseRunningWrite { workload, count, .. } => {
                world.lose_running_writes(workload, *count);
            }
            CleanupRow::FaultObservationAllocStatusRowsFailure { count, .. } => {
                world.observations.arm(
                    &world.bed.stack.sim_obs,
                    ObservationFault::AllocStatusRows { count: *count },
                    "sim-cleanup",
                );
            }
            CleanupRow::Heal { .. } => {}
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
        // The traced allocation is the first the workload had: the lowest ordinal.
        let Some(first) = rows.iter().min_by_key(|row| row.ordinal).map(|row| row.alloc_id.clone())
        else {
            return Ok(());
        };
        if world.stop_failing {
            // A held-back tick is still owed the cleanup: no successor is minted and no deletion
            // completes while the stop cannot land.
            if let Some(minted) = rows.iter().find(|row| row.alloc_id != first) {
                return Err(violation(format!(
                    "cleanup.mints_nothing violated: workload `{workload}` acquired `{}` while \
                     the stop of `{first}` was failing",
                    minted.alloc_id
                )));
            }
            if let Some(phase) = world.frames.last().and_then(|frame| frame.phases.get(workload))
                && *phase == Phase::Deleted
            {
                return Err(violation(format!(
                    "cleanup.completes_nothing violated: the deletion of `{workload}` completed \
                     while the stop of `{first}` was failing"
                )));
            }
        }
        // The instants the stop reached the driver follow the production schedule.
        world.check_stop_pacing(&first, branch.leading_calls(), &format!("{branch:?} branch"))
    }

    fn liveness(world: &StopWorld<Self>) -> Result<(), Violation> {
        let (Some(workload), Some(branch)) = (&world.scenario.workload, world.scenario.branch)
        else {
            return Ok(());
        };
        let rows = world.rows_of(workload);
        let phase = world.frames.last().and_then(|frame| frame.phases.get(workload)).copied();
        let done = match branch {
            Branch::Stop => !rows.is_empty() && rows.iter().all(|row| row.state.is_terminal()),
            Branch::Delete => phase == Some(Phase::Deleted),
            Branch::Launch => {
                !rows.is_empty() && rows.iter().all(|row| row.state != AllocState::Pending)
            }
        };
        if done {
            Ok(())
        } else {
            Err(violation(format!(
                "the cleanup of `{workload}` ({branch:?} branch) did not complete after the heal; \
                 rows: {:?}, head: {phase:?}",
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
                    .map(|row| format!("{}={:?}", row.alloc_id, row.state))
                    .collect();
                format!("{workload}=[{}] stops={}", rows.join(";"), world.bed.driver.stops().len())
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// `cleanup-re-emission-paced` on the timeline driver.
pub(crate) struct CleanupPacingScenario;

impl TimelineScenario for CleanupPacingScenario {
    type Plan = CleanupPlan;
    type World = StopWorld<CleanupPacing>;

    fn plan(seed: RootSeed) -> CleanupPlan {
        plan(seed)
    }

    async fn execute(plan: &CleanupPlan) -> Execution {
        run_world(
            CleanupPacing::NAME,
            StopWorld::<CleanupPacing>::build(plan.draws.entropy_seed),
            &plan.row,
        )
        .await
    }
}
