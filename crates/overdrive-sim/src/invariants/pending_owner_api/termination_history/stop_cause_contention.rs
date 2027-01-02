//! The seeded replacement of the terminal-contention invariant.
//!
//! `terminal-contention-converges`, replaced (D13, D15, D16, D17, D19; Gates G-5, G-6, G-7; feature-delta
//! section 3.4c "Validation", "DST invariant `terminal_contention.rs` is replaced, not adjusted").
//!
//! The invariant it replaces raced two terminal writers over one row by parking the stop arm's first
//! terminal write. Once the arm writes no row (D17) and the exit observer is the one faithful writer of
//! every exit (D13), there is no proposal to park: the subject is now that, for every cause that ends an
//! allocation, exactly one writer ends it, with the cause's own end, exactly one termination record
//! exists, and the effects of the ending follow the pinned order.
//!
//! * Contract, for the first allocation of each workload, whichever cause ended it: exactly one
//!   accepted terminal write; written by the writer the cause names (the exit observer for an exit the
//!   platform observed: an operator stop, a `Deleting` teardown's stop, a replacement stop, a probe
//!   kill, a natural crash; the launch-end executor for a stuck launch; the reclamation executor for a
//!   lost supervisor); the row carries the cause's state, claim and reason and the stop intent of the
//!   stopper alongside; one termination record; and the ledger of the allocation's effects reads
//!   hook, row, clear, release, each once in that order for an observer-written end, and row before
//!   clear for every end that had an intent.
//! * Production owner path: the handlers, `WorkloadLifecycle`, `ServiceLifecycle` and `VmReclamation`
//!   evaluations, the shim's `StopAllocation`, `EndLaunch` and `ReclaimAllocation` arms, the exit
//!   observer and the real `ProbeRunner`, over `SimDriver`, `SimObservationStore`,
//!   `PersistentStopIntents` and `SimVmHostState`.
//! * Fault stimulus, one cause per workload drawn by the plan: the operator's `stop`, `delete`,
//!   `restart`; the guest application refusing the liveness probe; `fault-driver-exit` (a natural
//!   crash); `fault-observation-lose-running-write` (a stuck launch); `supervision-lost` (the
//!   supervisor of a running VM is gone, with its scope occupied or absent). The refusal of the
//!   shared guest-network owner (a fail-closed end) is not drawn: the closed fault vocabulary has no
//!   class for it.
//! * Outcome oracle: the lifecycle writes the observation decorator saw, the ledger, the row's own
//!   fields, the intent port's `standing` read, the history port's records.
//! * Evidence tier: Tier 1, seeded `overdrive-sim`.

use std::collections::BTreeSet;
use std::time::Duration;

use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::guest_transport::dial::GuestDialError;
use overdrive_core::guest_transport::wire::KernelErrno;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, TransitionSource};
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState, StopDecider};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
use rand::Rng as _;

use crate::adapters::guest_stream_dial::SimDialScript;
use crate::harness::{Execution, TimelineScenario, Trace, Violation, run_world};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::violation;
use crate::invariants::teardown_trajectory::read_head;
use crate::invariants::workload_gc_absent_intent::service_spec_input;
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

use super::stack::{
    StopScenario, StopWorld, draw_workload_id, execution_lost, incarnation_of,
    launch_disposition_lost, probed_service_spec_input, stop_intent_of,
};

/// Logical time a declared workload is given to reach Running before its cause lands.
const RUNNING_BOUND_MS: u64 = 1_500;
/// Logical time after the cause for the end to land: the probe window crosses its threshold, a stop
/// and the observer's write follow.
const SETTLE_MS: u64 = 8_000;
/// Heal ticks the liveness check may consume: the evaluation that emits the cleanup, the exit the
/// driver emits, and the observer's write.
const LIVENESS_TICKS: u64 = 10;
/// Workloads a plan holds, each with its own cause.
const WORKLOADS: std::ops::RangeInclusive<usize> = 1..=2;
/// Logical time after its row a scheduled crash waits before the driver emits it.
const CRASH_DELAY: Duration = Duration::from_millis(50);

/// What ends the workload's first allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Cause {
    /// The operator stops the workload.
    OperatorStop,
    /// The operator deletes the workload: the `Deleting` teardown's stop.
    SystemStop,
    /// The operator restarts the workload: the replacement stop of the predecessor.
    ReplacementStop,
    /// The guest refuses the liveness probe until the threshold is crossed.
    ProbeKill,
    /// The workload crashes by itself.
    NaturalCrash,
    /// The launch's `Running` write is refused: a `Pending` row ended by `EndLaunch`.
    LaunchEnded,
    /// The supervisor of a running VM is gone and its scope is occupied: a platform reclaim.
    PlatformReclaimed,
    /// The supervisor of a running VM is gone and its scope is absent: a lost execution.
    ExecutionLost,
}

/// The writer of an allocation's terminal row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writer {
    /// The exit observer: the row's source is the driver's.
    Observer,
    /// A reconciler's action executor: the shim's `EndLaunch` or the reclamation executor.
    Executor,
}

/// What the design says one cause's end is.
struct Expect {
    writer: Writer,
    state: AllocState,
    /// The claim the row carries; `None` when the end carries no stop claim.
    terminal: Option<TerminalCondition>,
    /// The reason the row carries, when the design names one.
    reason: Option<TransitionReason>,
    /// The decider of the stop intent standing beside the end, when one does.
    decider: Option<StopDecider>,
}

impl Cause {
    /// The end the design gives this cause (feature-delta sections 3.4c, 3.4f, 3.4g and the
    /// inclusion-rule table): read from the design, not from a production constant.
    fn expect(self) -> Expect {
        let stopped = |by| Some(TerminalCondition::Stopped { by });
        match self {
            Self::OperatorStop => Expect {
                writer: Writer::Observer,
                state: AllocState::Terminated,
                terminal: stopped(StoppedBy::Operator),
                reason: None,
                decider: Some(StopDecider::Operator),
            },
            Self::SystemStop => Expect {
                writer: Writer::Observer,
                state: AllocState::Terminated,
                terminal: stopped(StoppedBy::SystemGc),
                reason: None,
                decider: Some(StopDecider::System),
            },
            Self::ReplacementStop => Expect {
                writer: Writer::Observer,
                state: AllocState::Terminated,
                terminal: stopped(StoppedBy::Reconciler),
                reason: None,
                decider: Some(StopDecider::Replacement),
            },
            Self::ProbeKill => Expect {
                writer: Writer::Observer,
                state: AllocState::Terminated,
                terminal: stopped(StoppedBy::LivenessProbe),
                reason: None,
                decider: Some(StopDecider::LivenessProbe),
            },
            Self::NaturalCrash => Expect {
                writer: Writer::Observer,
                state: AllocState::Failed,
                terminal: None,
                reason: None,
                decider: None,
            },
            Self::LaunchEnded => Expect {
                writer: Writer::Executor,
                state: AllocState::Failed,
                terminal: None,
                reason: Some(launch_disposition_lost()),
                decider: None,
            },
            // The platform's kill is named by the row's reason, not by a stop claim: the executor
            // writes no terminal condition (`reclamation.rs`, and the table of section 3.4f).
            Self::PlatformReclaimed => Expect {
                writer: Writer::Executor,
                state: AllocState::Terminated,
                terminal: None,
                reason: Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed }),
                decider: Some(StopDecider::PlatformReclaimed),
            },
            Self::ExecutionLost => Expect {
                writer: Writer::Executor,
                state: AllocState::Failed,
                terminal: None,
                reason: Some(execution_lost()),
                decider: None,
            },
        }
    }

    const fn probed(self) -> bool {
        matches!(self, Self::ProbeKill)
    }
}

row_enum! {
    /// One row of `terminal-contention-converges`.
    pub(crate) enum ContentionRow {
        /// Declare the workload.
        Submit { workload: WorkloadId, cause: Cause } = "submit",
        /// The operator stops the workload.
        Stop { workload: WorkloadId } = "stop",
        /// The operator deletes the workload.
        Delete { workload: WorkloadId } = "delete",
        /// The operator restarts the workload.
        Restart { workload: WorkloadId } = "restart",
        /// The guest answers every probe.
        ProbesAccept {} = "probes-accept",
        /// The guest application refuses every probe connection.
        ProbesRefuse {} = "probes-refuse",
        /// The supervisor of the workload's running allocation is gone; its scope stands when
        /// `occupied`.
        SupervisionLost { workload: WorkloadId, occupied: bool } = "supervision-lost",
        /// The workload's running allocation crashes.
        FaultDriverExit { workload: WorkloadId } = "fault-driver-exit",
        /// The store refuses the next `Running` write of the workload.
        FaultObservationLoseRunningWrite { workload: WorkloadId, count: u32 } = "fault-observation-lose-running-write",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run.
pub(crate) type ContentionPlan = TimelineFile<RunDraws, ContentionRow>;

const CAUSES: [Cause; 8] = [
    Cause::OperatorStop,
    Cause::SystemStop,
    Cause::ReplacementStop,
    Cause::ProbeKill,
    Cause::NaturalCrash,
    Cause::LaunchEnded,
    Cause::PlatformReclaimed,
    Cause::ExecutionLost,
];

fn plan(seed: RootSeed) -> ContentionPlan {
    let invariant = Invariant::TerminalContentionConverges;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);
    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);

    let count = workload.gen_range(WORKLOADS);
    let mut taken = BTreeSet::new();
    let mut rows = vec![ContentionRow::ProbesAccept { at_ms: 0 }];
    let mut last_ms = 0;
    for _ in 0..count {
        let id = draw_workload_id("tc", &mut ids, &mut taken);
        let cause = CAUSES[workload.gen_range(0..CAUSES.len())];
        let submit_at = schedule.gen_range(0..100);
        let cause_at = submit_at + RUNNING_BOUND_MS + schedule.gen_range(0..300);
        rows.push(ContentionRow::Submit { at_ms: submit_at, workload: id.clone(), cause });
        match cause {
            Cause::OperatorStop => rows.push(ContentionRow::Stop { at_ms: cause_at, workload: id }),
            Cause::SystemStop => rows.push(ContentionRow::Delete { at_ms: cause_at, workload: id }),
            Cause::ReplacementStop => {
                rows.push(ContentionRow::Restart { at_ms: cause_at, workload: id });
            }
            Cause::ProbeKill => rows.push(ContentionRow::ProbesRefuse { at_ms: cause_at }),
            Cause::NaturalCrash => {
                rows.push(ContentionRow::FaultDriverExit { at_ms: cause_at, workload: id });
            }
            Cause::LaunchEnded => rows.push(ContentionRow::FaultObservationLoseRunningWrite {
                at_ms: 0,
                workload: id,
                count: 1,
            }),
            Cause::PlatformReclaimed => rows.push(ContentionRow::SupervisionLost {
                at_ms: cause_at,
                workload: id,
                occupied: true,
            }),
            Cause::ExecutionLost => rows.push(ContentionRow::SupervisionLost {
                at_ms: cause_at,
                workload: id,
                occupied: false,
            }),
        }
        last_ms = last_ms.max(cause_at);
    }
    rows.push(ContentionRow::Heal { at_ms: last_ms + SETTLE_MS });
    TimelineFile::planned(invariant, seed, draws, rows)
}

/// What the scenario knows about one workload.
struct Tracked {
    cause: Cause,
    /// The records the history port showed at the head's incarnation for the first allocation,
    /// at the last sample.
    records: usize,
}

/// What the scenario keeps beside the world.
#[derive(Default)]
pub(crate) struct ContentionState {
    workloads: std::collections::BTreeMap<WorkloadId, Tracked>,
}

/// The first allocation of `workload`: the lowest ordinal.
fn first_of(rows: Vec<AllocStatusRow>) -> Option<AllocStatusRow> {
    rows.into_iter().min_by_key(|row| row.ordinal)
}

/// The decider of an intent's end.
const fn decider_of(end: &IntendedEnd) -> Option<StopDecider> {
    match end {
        IntendedEnd::Stopped { decider, .. } => Some(*decider),
        IntendedEnd::Failed { .. } => None,
    }
}

/// The scenario.
pub(crate) struct StopCauseContention;

impl StopScenario for StopCauseContention {
    type Row = ContentionRow;
    type State = ContentionState;

    const NAME: &'static str = "terminal-contention-converges";
    const LIVENESS_TICKS: u64 = LIVENESS_TICKS;
    const PROBES: bool = true;
    const RECLAMATION: bool = true;

    fn op(row: &ContentionRow) -> &'static str {
        row.op()
    }

    fn class(row: &ContentionRow) -> Option<FaultClass> {
        match row {
            ContentionRow::FaultDriverExit { .. } => Some(FaultClass::DriverExit),
            ContentionRow::FaultObservationLoseRunningWrite { .. } => {
                Some(FaultClass::ObservationWriteFailure)
            }
            ContentionRow::Submit { .. }
            | ContentionRow::Stop { .. }
            | ContentionRow::Delete { .. }
            | ContentionRow::Restart { .. }
            | ContentionRow::ProbesAccept { .. }
            | ContentionRow::ProbesRefuse { .. }
            | ContentionRow::SupervisionLost { .. }
            | ContentionRow::Heal { .. } => None,
        }
    }

    async fn apply(
        world: &mut StopWorld<Self>,
        row: &ContentionRow,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        match row {
            ContentionRow::Submit { workload, cause, .. } => {
                let spec = if cause.probed() {
                    probed_service_spec_input(workload)
                } else {
                    service_spec_input(workload)
                };
                world.submit(workload, SubmitSpecInput::Service(spec)).await?;
                world
                    .scenario
                    .workloads
                    .insert(workload.clone(), Tracked { cause: *cause, records: 0 });
            }
            ContentionRow::Stop { workload, .. } => world.stop(workload).await?,
            ContentionRow::Delete { workload, .. } => world.delete(workload).await?,
            ContentionRow::Restart { workload, .. } => world.restart(workload).await?,
            ContentionRow::ProbesAccept { .. } => {
                world.bed.guest_dial.script_default(SimDialScript::Accept {
                    reply: b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n".to_vec(),
                });
            }
            ContentionRow::ProbesRefuse { .. } => {
                world.bed.guest_dial.script_default(SimDialScript::Refuse(
                    GuestDialError::Refused { errno: KernelErrno::ECONNREFUSED },
                ));
            }
            ContentionRow::SupervisionLost { workload, occupied, .. } => {
                match world.running_alloc_of(workload) {
                    Some(alloc) => {
                        if *occupied {
                            world
                                .bed
                                .host
                                .set_scope(alloc.clone(), std::iter::once(4_242).collect());
                        }
                        world.lose_supervision(&alloc);
                        trace.scenario(
                            "supervision-lost",
                            format!("workload={workload} alloc={alloc} occupied={occupied}"),
                        );
                    }
                    None => {
                        trace.scenario("supervision-lost-skipped", format!("workload={workload}"));
                    }
                }
            }
            ContentionRow::FaultDriverExit { workload, .. } => {
                match world.running_alloc_of(workload) {
                    Some(alloc) => {
                        world.crash(&alloc, CRASH_DELAY);
                        trace.scenario("crash", format!("workload={workload} alloc={alloc}"));
                    }
                    None => trace.scenario("crash-skipped", format!("workload={workload}")),
                }
            }
            ContentionRow::FaultObservationLoseRunningWrite { workload, count, .. } => {
                world.lose_running_writes(workload, *count);
            }
            ContentionRow::Heal { .. } => {}
        }
        Ok(())
    }

    fn heal(world: &mut StopWorld<Self>, class: FaultClass) {
        if class == FaultClass::ObservationWriteFailure {
            world.restore_running_writes();
        }
    }

    async fn sample(world: &mut StopWorld<Self>) -> Result<(), Violation> {
        let tracked: Vec<WorkloadId> = world.scenario.workloads.keys().cloned().collect();
        for workload in tracked {
            let Some(first) = first_of(world.rows_of(&workload)) else { continue };
            let head = read_head(&*world.bed.stack.state.store, &workload).await?;
            let records = world
                .bed
                .stack
                .state
                .obs
                .workload_terminations(&workload, incarnation_of(&head))
                .await
                .map_err(|error| violation(format!("read the history of {workload}: {error:?}")))?;
            let of_first =
                records.iter().filter(|record| record.alloc_id == first.alloc_id).count();
            if let Some(tracked) = world.scenario.workloads.get_mut(&workload) {
                tracked.records = of_first;
            }
        }
        Ok(())
    }

    fn safety(world: &StopWorld<Self>) -> Result<(), Violation> {
        // No allocation is ended twice: a second accepted terminal write for one allocation is a
        // re-stamp, whichever writer makes it.
        let writes = world.bed.observation.lifecycle_writes();
        let mut ended = BTreeSet::new();
        for write in writes.iter().filter(|write| write.accepted && write.is_terminal()) {
            if !ended.insert(write.row.alloc_id.clone()) {
                return Err(violation(format!(
                    "contention.one_terminal_write violated: `{}` was ended twice; the second \
                     accepted terminal write came from {:?} with state {:?}",
                    write.row.alloc_id, write.source, write.row.state
                )));
            }
        }
        Ok(())
    }

    fn liveness(world: &StopWorld<Self>) -> Result<(), Violation> {
        let writes = world.bed.observation.lifecycle_writes();
        let ledger = world.bed.ledger.lock().clone();
        let frame = world.frames.last();
        for (workload, tracked) in &world.scenario.workloads {
            let Some(first) = first_of(world.rows_of(workload)) else {
                return Err(violation(format!(
                    "workload `{workload}` never started an allocation"
                )));
            };
            let expect = tracked.cause.expect();
            let cause = format!("{:?} of `{workload}` (`{}`)", tracked.cause, first.alloc_id);
            if !first.state.is_terminal() {
                return Err(violation(format!(
                    "{cause}: the allocation never ended: {:?}",
                    first.state
                )));
            }
            // One writer, one terminal write.
            let terminal: Vec<_> = writes
                .iter()
                .filter(|write| {
                    write.accepted && write.is_terminal() && write.row.alloc_id == first.alloc_id
                })
                .collect();
            let [write] = terminal.as_slice() else {
                return Err(violation(format!(
                    "{cause}: expected exactly one accepted terminal write, saw {}",
                    terminal.len()
                )));
            };
            // The observer writes with the driver as its source; every action executor writes as the
            // reconciler.
            let ended_by = if matches!(write.source, TransitionSource::Driver(_)) {
                Writer::Observer
            } else {
                Writer::Executor
            };
            if ended_by != expect.writer {
                return Err(violation(format!(
                    "{cause}: the terminal write came from {:?} ({ended_by:?}), the design gives it \
                     to {:?}",
                    write.source, expect.writer
                )));
            }
            // The end is the cause's own.
            if first.state != expect.state || first.terminal != expect.terminal {
                return Err(violation(format!(
                    "{cause}: the row is {:?} with claim {}, the design gives {:?} with claim {}",
                    first.state,
                    StopWorld::<Self>::claim_text(first.terminal.as_ref()),
                    expect.state,
                    StopWorld::<Self>::claim_text(expect.terminal.as_ref())
                )));
            }
            if let Some(reason) = &expect.reason
                && first.reason.as_ref() != Some(reason)
            {
                return Err(violation(format!(
                    "{cause}: the row's reason is {:?}, the design gives {reason:?}",
                    first.reason
                )));
            }
            // The stopper's intent stands beside the end; a cause with none shows none.
            let alongside = stop_intent_of(&first);
            let decider = alongside.and_then(|intent| decider_of(&intent.end));
            if decider != expect.decider
                || alongside.is_some_and(|intent| intent.state != IntentState::Committed)
                    && expect.decider.is_some()
            {
                return Err(violation(format!(
                    "{cause}: the intent beside the end is {alongside:?}, the design gives a \
                     committed one of {:?}",
                    expect.decider
                )));
            }
            // One termination record, and no intent left standing.
            if tracked.records != 1 {
                return Err(violation(format!(
                    "{cause}: {} termination records exist for the allocation, expected one",
                    tracked.records
                )));
            }
            if frame.is_some_and(|frame| frame.standing.contains_key(&first.alloc_id)) {
                return Err(violation(format!("{cause}: the stop intent was not cleared")));
            }
            check_effect_order(&ledger, &first.alloc_id, expect.writer)
                .map_err(|failure| violation(format!("{cause}: {failure}")))?;
        }
        Ok(())
    }

    fn final_state(world: &StopWorld<Self>) -> String {
        world
            .scenario
            .workloads
            .iter()
            .map(|(workload, tracked)| {
                let row = first_of(world.rows_of(workload));
                format!(
                    "{workload}={:?}:{:?}/{}",
                    tracked.cause,
                    row.as_ref().map(|row| row.state),
                    row.as_ref().map_or_else(
                        || "none".to_owned(),
                        |row| StopWorld::<Self>::claim_text(row.terminal.as_ref())
                    )
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The allocation's effects in the ledger, oldest first, with the allocation's id stripped so a
/// failure names the effect.
fn effects_of(ledger: &[String], alloc: &AllocationId) -> Vec<String> {
    let text = alloc.to_string();
    ledger
        .iter()
        .filter(|entry| entry.contains(&text))
        .map(|entry| {
            let kind = entry.split(':').next().unwrap_or_default();
            match kind {
                "row" => format!("row:{}", entry.rsplit(':').next().unwrap_or_default()),
                other => other.to_owned(),
            }
        })
        .collect()
}

/// Gate G-5 "Ordering": an observer-written end runs the driver's terminal hook, the row, the intent's
/// clear, then the release of the supervision claim, each once; an end written by an executor writes
/// its row before it clears the intent. The ledger also holds the intent's own writes and the driver's
/// stops; they are the stopper's effects, not the ending's, and are left out.
fn check_effect_order(
    ledger: &[String],
    alloc: &AllocationId,
    writer: Writer,
) -> Result<(), String> {
    let effects: Vec<String> = effects_of(ledger, alloc)
        .into_iter()
        .filter(|effect| !matches!(effect.as_str(), "intent" | "stop"))
        .collect();
    let row = effects.iter().position(|effect| effect.starts_with("row:"));
    let clear = effects.iter().position(|effect| effect == "clear");
    match writer {
        Writer::Observer => {
            let standing = effects.iter().any(|effect| effect == "clear");
            let expected: Vec<&str> = if standing {
                vec!["hook", "row:", "clear", "release"]
            } else {
                vec!["hook", "row:", "release"]
            };
            let kinds: Vec<&str> = effects
                .iter()
                .map(|effect| if effect.starts_with("row:") { "row:" } else { effect.as_str() })
                .collect();
            if kinds == expected {
                Ok(())
            } else {
                Err(format!(
                    "the effects of the ending read {effects:?}, expected {expected:?} each once"
                ))
            }
        }
        Writer::Executor => match (row, clear) {
            (Some(row), Some(clear)) if row > clear => {
                Err(format!("the intent was cleared before the row was written: {effects:?}"))
            }
            (None, _) => Err(format!("no terminal row in the ledger: {effects:?}")),
            _ => Ok(()),
        },
    }
}

/// `terminal-contention-converges` on the timeline driver.
pub(crate) struct StopCauseContentionScenario;

impl TimelineScenario for StopCauseContentionScenario {
    type Plan = ContentionPlan;
    type World = StopWorld<StopCauseContention>;

    fn plan(seed: RootSeed) -> ContentionPlan {
        plan(seed)
    }

    async fn execute(plan: &ContentionPlan) -> Execution {
        run_world(
            StopCauseContention::NAME,
            StopWorld::<StopCauseContention>::build(plan.draws.entropy_seed),
            &plan.row,
        )
        .await
    }
}
