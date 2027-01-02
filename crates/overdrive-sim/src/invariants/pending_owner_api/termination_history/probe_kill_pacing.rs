//! The seeded scenario of the probe-kill pacing, Gate G-4.
//!
//! `probe-kill-re-emission-paced` (Gate G-4; D12, D20; feature-delta section 3.4b "Probe-kill
//! re-emission"): a liveness probe's kill of an allocation whose stop cannot land is re-emitted on the
//! production backoff schedule whatever the probe rows do meanwhile, mints no successor, and the
//! allocation ends with the probe's claim once the stop can land.
//!
//! * Contract: the first emission is immediate; later ones follow the production schedule; newer
//!   probe rows (one per second while the guest keeps refusing) do not reset the backoff; the hand-off
//!   from `ServiceLifecycle`'s pacing to `WorkloadLifecycle`'s once a stop intent is committed does not
//!   double or skip an emission; the restart authority mints nothing while the stop is owed; the end
//!   carries the probe's claim.
//! * Production owner path: the real `ProbeRunner` (started and stopped by the driver's supervision
//!   hooks, dialling through `SimGuestStreamDial`), the real `ServiceLifecycle` and `WorkloadLifecycle`
//!   evaluations (`run_convergence_tick`), the shim's `StopAllocation` arm, the exit observer, over
//!   `SimDriver`, `SimObservationStore` and `PersistentStopIntents`. No probe row is written by the
//!   world: the runner authors them from the scripted dial.
//! * Fault stimulus: `fault-driver-stop-failure` (`Driver::stop` fails until the heal), and the guest
//!   application refusing the probe's connections (a workload row `probes-refuse`, a scripted
//!   answer of the probe runner's driven port, not a fault class: the closed fault vocabulary has no
//!   class for a guest application's behaviour).
//! * Outcome oracle: the instants at which `Driver::stop` reached the driver for the killed
//!   allocation against the production schedule read back; the workload's allocation set; the
//!   ended row's claim.
//! * Evidence tier: Tier 1, seeded `overdrive-sim`.
//!
//! Not drivable here: the window before an intent is committed, in which `ServiceLifecycle` alone
//! re-emits because the intent's record or commit fails. The closed fault vocabulary (ADR-0394,
//! ADR-0395) has no class for an intent-store write failure, so that window is pinned by the layer-1
//! pure cases of `probe_kill_pacing.rs` in `overdrive-reconcilers` and by the node-composed
//! `AllocatorFaultStore::fail_probe_commits` cases.

use std::collections::BTreeSet;

use overdrive_core::guest_transport::dial::GuestDialError;
use overdrive_core::guest_transport::wire::KernelErrno;
use overdrive_core::id::WorkloadId;
use overdrive_core::traits::stop_intent::TEARDOWN_BACKOFF_SCHEDULE;
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use rand::Rng as _;

use crate::adapters::guest_stream_dial::SimDialScript;
use crate::harness::{Execution, TimelineScenario, Trace, Violation, run_world};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{OWNER_TICK_MS, violation};
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

use super::stack::{
    LIVENESS_FAILURE_THRESHOLD, StopScenario, StopWorld, draw_workload_id,
    probed_service_spec_input,
};

/// How long `Driver::stop` is held failing after the first kill: five emissions of the schedule fit.
const HOLD_WINDOW_MS: u64 = 25_000;
/// Logical time the probe window needs to cross the liveness threshold: one failed run a second.
const KILL_AFTER_MS: u64 = (LIVENESS_FAILURE_THRESHOLD as u64 + 1) * 1_000;
/// Index of the schedule entry the fifth emission waits on.
const LONGEST_PENDING_WAIT: usize = 4;
/// Heal ticks the liveness check may consume: the longest wait a heal inside the window can find
/// pending, and two ticks for the stop to land and the observer to write its row.
#[allow(clippy::cast_possible_truncation, reason = "a schedule entry is seconds")]
const LIVENESS_TICKS: u64 =
    TEARDOWN_BACKOFF_SCHEDULE[LONGEST_PENDING_WAIT].as_millis() as u64 / OWNER_TICK_MS + 2;
/// Logical time a declared Service is given to reach Running and `Stable`.
const RUNNING_BOUND_MS: u64 = 1_500;

row_enum! {
    /// One row of `probe-kill-re-emission-paced`.
    pub(crate) enum ProbeKillRow {
        /// Declare the probed Service.
        Submit { workload: WorkloadId } = "submit",
        /// The guest answers every probe.
        ProbesAccept {} = "probes-accept",
        /// The guest application refuses every probe connection.
        ProbesRefuse {} = "probes-refuse",
        /// `Driver::stop` fails until cleared.
        FaultDriverStopFailure {} = "fault-driver-stop-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run.
pub(crate) type ProbeKillPlan = TimelineFile<RunDraws, ProbeKillRow>;

fn plan(seed: RootSeed) -> ProbeKillPlan {
    let invariant = Invariant::ProbeKillReEmissionPaced;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);

    let id = draw_workload_id("pk", &mut ids, &mut BTreeSet::new());
    let submit_at = schedule.gen_range(0..100);
    let hold_at = submit_at + RUNNING_BOUND_MS;
    let refuse_at = hold_at + schedule.gen_range(1..400);
    let heal_at = refuse_at + KILL_AFTER_MS + HOLD_WINDOW_MS;
    let rows = vec![
        ProbeKillRow::ProbesAccept { at_ms: 0 },
        ProbeKillRow::Submit { at_ms: submit_at, workload: id },
        ProbeKillRow::FaultDriverStopFailure { at_ms: hold_at },
        ProbeKillRow::ProbesRefuse { at_ms: refuse_at },
        ProbeKillRow::Heal { at_ms: heal_at },
    ];
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// What the scenario keeps beside the world.
#[derive(Default)]
pub(crate) struct ProbeKillState {
    workload: Option<WorkloadId>,
}

/// The scenario.
pub(crate) struct ProbeKillPacing;

impl StopScenario for ProbeKillPacing {
    type Row = ProbeKillRow;
    type State = ProbeKillState;

    const NAME: &'static str = "probe-kill-re-emission-paced";
    const LIVENESS_TICKS: u64 = LIVENESS_TICKS;
    const PROBES: bool = true;

    fn op(row: &ProbeKillRow) -> &'static str {
        row.op()
    }

    fn class(row: &ProbeKillRow) -> Option<FaultClass> {
        match row {
            ProbeKillRow::FaultDriverStopFailure { .. } => Some(FaultClass::DriverStopFailure),
            ProbeKillRow::Submit { .. }
            | ProbeKillRow::ProbesAccept { .. }
            | ProbeKillRow::ProbesRefuse { .. }
            | ProbeKillRow::Heal { .. } => None,
        }
    }

    async fn apply(
        world: &mut StopWorld<Self>,
        row: &ProbeKillRow,
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        match row {
            ProbeKillRow::Submit { workload, .. } => {
                let intent = overdrive_core::aggregate::Service::from_submit(
                    probed_service_spec_input(workload),
                )
                .map(overdrive_core::aggregate::WorkloadIntent::Service)
                .map_err(|error| {
                    violation(format!("probed service spec of {workload}: {error:?}"))
                })?;
                world.declare(&intent, workload).await;
                world.scenario.workload = Some(workload.clone());
            }
            ProbeKillRow::ProbesAccept { .. } => {
                world.bed.guest_dial.script_default(SimDialScript::Accept {
                    reply: b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n".to_vec(),
                });
            }
            ProbeKillRow::ProbesRefuse { .. } => {
                world.bed.guest_dial.script_default(SimDialScript::Refuse(
                    GuestDialError::Refused { errno: KernelErrno::ECONNREFUSED },
                ));
            }
            ProbeKillRow::FaultDriverStopFailure { .. } => world.hold_stops(),
            ProbeKillRow::Heal { .. } => {}
        }
        Ok(())
    }

    fn heal(_world: &mut StopWorld<Self>, _class: FaultClass) {}

    fn safety(world: &StopWorld<Self>) -> Result<(), Violation> {
        let Some(workload) = &world.scenario.workload else { return Ok(()) };
        let rows = world.rows_of(workload);
        let Some(first) = rows.iter().min_by_key(|row| row.ordinal).map(|row| row.alloc_id.clone())
        else {
            return Ok(());
        };
        if world.stop_failing
            && let Some(minted) = rows.iter().find(|row| row.alloc_id != first)
        {
            return Err(violation(format!(
                "probe_kill.mints_nothing violated: workload `{workload}` acquired `{}` while the \
                 kill of `{first}` could not land",
                minted.alloc_id
            )));
        }
        world.check_stop_pacing(&first, 0, "liveness probe kill")
    }

    fn liveness(world: &StopWorld<Self>) -> Result<(), Violation> {
        let Some(workload) = &world.scenario.workload else { return Ok(()) };
        let rows = world.rows_of(workload);
        let Some(killed) = rows.iter().min_by_key(|row| row.ordinal) else {
            return Err(violation(format!("workload `{workload}` never started an allocation")));
        };
        let claim = Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe });
        if killed.state.is_terminal() && killed.terminal == claim {
            Ok(())
        } else {
            Err(violation(format!(
                "the probe-killed allocation `{}` did not end with the probe's claim after the \
                 heal: state {:?}, claim {}",
                killed.alloc_id,
                killed.state,
                StopWorld::<Self>::claim_text(killed.terminal.as_ref())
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

/// `probe-kill-re-emission-paced` on the timeline driver.
pub(crate) struct ProbeKillPacingScenario;

impl TimelineScenario for ProbeKillPacingScenario {
    type Plan = ProbeKillPlan;
    type World = StopWorld<ProbeKillPacing>;

    fn plan(seed: RootSeed) -> ProbeKillPlan {
        plan(seed)
    }

    async fn execute(plan: &ProbeKillPlan) -> Execution {
        run_world(
            ProbeKillPacing::NAME,
            StopWorld::<ProbeKillPacing>::build(plan.draws.entropy_seed),
            &plan.row,
        )
        .await
    }
}
