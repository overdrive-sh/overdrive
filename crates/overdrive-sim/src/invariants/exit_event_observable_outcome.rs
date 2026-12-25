//! The `exit-event-observable-outcome` scenario (fix-exit-observer-running-gate, Solution 4) on
//! the seeded timeline.
//!
//! The invariant: every `ExitEvent` the worker `exit_observer` consumes produces at least one
//! visible outcome — (a) an `AllocStatusRow` with state in `{Failed, Terminated}` for the
//! allocation, or (b) a `LifecycleEvent` carrying a terminal `to` state or
//! `TransitionReason::DriverInternalError`, or (c) a structured `tracing::error!` naming the
//! allocation (the permissive third arm; (a) and (b) are checked directly). It closes the gap the
//! predecessor RCA `fix-exit-observer-write-retry/deliver/rca.md:107-109` named.
//!
//! The plan is 1..=3 workloads, each submitted at a seed-drawn offset with a seed-drawn exit
//! (clean, crashed with a code in 1..=255, or killed by a signal in 1..=31) that the `SimDriver`
//! emits `delay_ms` (1..=500) after submission; the observer gate holds the event until the
//! allocation is Running. The world is the production `WorkloadLifecycle` and the production
//! `exit_observer` over `SimDriver` and `SimObservationStore`, all on the world's one `SimClock`;
//! every owner tick is the world's response to a driver advance. The trace records the
//! `alloc_status` rows the observer writes and the lifecycle events it broadcasts.
//!
//! Safety, after every row and heal tick: no allocation is terminal before its drawn exit delay
//! has elapsed since its submission. Liveness, from the `heal` row: every workload's consumed
//! exit produced outcome (a) or (b). The bound is `LIVENESS_BOUND_TICKS` owner ticks: the plan
//! places `heal` at the last submission plus the longest exit delay plus a Running allowance
//! (`RUNNING_ALLOWANCE_MS`), so the heal ticks cover only the observer's write and broadcast.
//!
//! The observation-write-failure escalation (outcome (b) alone) is reached by the scenario's
//! fault rows, not by a second fixed phase.
//!
//! # Fault classes (ADR-0394, ADR-0395)
//!
//! The scenario declares `observation-write-failure`, `observation-read-failure`,
//! `clock-wall-step-back` and `driver-exit` (ruling 2026-12-09 dropped `driver-start-rejection`).
//! The owner contract is the invariant above (RCA Solution 4): every `ExitEvent` the observer
//! consumes produces outcome (a) or (b), whatever the observation store did to its reads and
//! writes (the observer retries a write a bounded number of times and then escalates with a
//! `DriverInternalError` lifecycle event). A read failure fails the reconciler's hydration
//! (ADR-0086 D1: that evaluation ends with no dispatch, the next tick re-evaluates) and the
//! observer's prior-row reads. A `fault-driver-exit` row schedules one more exit of the first
//! live workload's allocation, `delay_ms` after the row; the safety floor of that allocation is
//! the earlier of its two exits. The wall-clock step back is one-off, by at most `MAX_BACK_S`
//! seconds, the scenario's declared `max_back`: the restart deadline the owners compute reads
//! the wall clock, so the bound adds the restart backoff and `MAX_BACK_S`. The world reads rows
//! through the store's snapshot accessor, outside the faulted read. A tick error is an observed
//! outcome only while a fault of its kind is armed; the `heal` row clears the remaining faults.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::action_shim::LifecycleEvent;
use overdrive_control_plane::api::AllocStateWire;
use overdrive_control_plane::reconciler_runtime::ConvergenceError;
use overdrive_control_plane::worker::exit_observer;
use overdrive_core::aggregate::{
    DriverInput, Job, JobSpecInput, ResourcesInput, VmInput, WorkloadIntent,
};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::{Driver, ExitKind};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, ObservationStoreError,
};
use overdrive_reconcilers::workload_lifecycle::RESTART_BACKOFF_DURATION;
use rand::{Rng as _, RngCore as _};
use tokio::sync::broadcast;

use serde::{Deserialize, Serialize};

use crate::adapters::clock::SimClock;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm, run_world,
    settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{
    HOST, OwnerStack, is_observation_read_failure, is_observation_write_failure, started_at_text,
};
use crate::schedule::{RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;
use crate::{FaultClass, RootSeed};

/// The owner tick period: one reconcile pass per workload per tick.
const OWNER_TICK: Duration = Duration::from_millis(100);
/// Heal ticks the liveness check may consume with no fault row in the plan: the observer writes
/// the row and broadcasts the event within a few owner ticks of the exit being released. A
/// `fault-driver-exit` row adds the restart backoff and a step-back row its `by_s` (see
/// [`ExitWorld::liveness_bound_ticks`]).
const LIVENESS_BOUND_TICKS: u64 = 10;
/// [`OWNER_TICK`] in milliseconds.
const OWNER_TICK_MS: u64 = 100;
/// The scenario's `max_back`, in whole seconds: the largest wall-clock step back a plan draws.
const MAX_BACK_S: u64 = 1;
/// The fault classes the scenario declares.
const DECLARED: [FaultClass; 4] = [
    FaultClass::ObservationWriteFailure,
    FaultClass::ObservationReadFailure,
    FaultClass::ClockWallStepBack,
    FaultClass::DriverExit,
];
/// Most fault rows a plan holds per class.
const FAULT_ROWS_MAX: usize = 2;
/// Most failures one queueing fault row arms.
const MAX_QUEUED_FAILURES: u32 = 2;
/// Offsets, in whole milliseconds, workloads are submitted within.
const SUBMIT_WINDOW_MS: u64 = 400;
/// The drawn exit delay, in whole milliseconds, after submission.
const EXIT_DELAY_MS: std::ops::RangeInclusive<u64> = 1..=500;
/// Logical time a submitted workload is allowed to reach Running before `heal`.
const RUNNING_ALLOWANCE_MS: u64 = 1_000;
/// The exit code a `fault-driver-exit` row's process dies with.
const FAULT_EXIT_CODE: i32 = 137;
/// Workloads a plan holds.
const WORKLOADS: std::ops::RangeInclusive<usize> = 1..=3;

/// How a workload's process exits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub(crate) enum Exit {
    /// Status 0.
    Clean,
    /// Non-zero status.
    Crashed { code: i32 },
    /// Killed by a signal.
    Signalled { signal: i32 },
}

impl Exit {
    const fn kind(self) -> ExitKind {
        match self {
            Self::Clean => ExitKind::CleanExit,
            Self::Crashed { code } => ExitKind::Crashed { exit_code: Some(code), signal: None },
            Self::Signalled { signal } => {
                ExitKind::Crashed { exit_code: None, signal: Some(signal) }
            }
        }
    }
}

row_enum! {
    /// One row of the scenario's timeline.
    pub(crate) enum ExitRow {
        /// Submit a workload whose allocation exits `delay_ms` after submission.
        WorkloadExit {
            workload: WorkloadId,
            alloc: AllocationId,
            exit: Exit,
            delay_ms: u64,
        } = "workload-exit",
        /// Queue `count` failures for the next `write` calls.
        FaultObservationWriteFailure { count: u32 } = "fault-observation-write-failure",
        /// Queue `count` failures for the next allocation lifecycle writes.
        FaultObservationAllocLifecycleWriteFailure { count: u32 } = "fault-observation-alloc-lifecycle-write-failure",
        /// Queue `count` failures for the next `alloc_status_rows` reads.
        FaultObservationAllocStatusRowsFailure { count: u32 } = "fault-observation-alloc-status-rows-failure",
        /// Every `alloc_status_rows` read fails until cleared.
        FaultObservationAllocStatusRowsReadFailure {} = "fault-observation-alloc-status-rows-read-failure",
        /// The wall clock steps back by `by_s` whole seconds.
        FaultWallClockStepBack { by_s: u64 } = "fault-wall-clock-step-back",
        /// One more exit of the first live allocation, `delay_ms` after the row.
        FaultDriverExit { delay_ms: u64 } = "fault-driver-exit",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run: the schedule file.
pub(crate) type ExitPlan = TimelineFile<RunDraws, ExitRow>;

/// Plan the scenario: a pure function of the seed (ADR-0392). Offsets and the runtime seed come
/// from `schedule`; counts, exits and delays and the entropy seed from `workload`; workload ids
/// from `ids` (the first allocation of a workload is `alloc-<workload>-0`).
fn plan_exit(seed: RootSeed) -> ExitPlan {
    let invariant = Invariant::ExitEventObservableOutcome;
    let mut schedule = seed.stream(invariant, StreamKind::Schedule);
    let mut workload = seed.stream(invariant, StreamKind::Workload);
    let mut ids = seed.stream(invariant, StreamKind::Ids);

    let draws = RunDraws::draw(&mut schedule, &mut workload, &mut ids);
    let count = workload.gen_range(WORKLOADS);

    let mut taken = std::collections::BTreeSet::new();
    let mut rows = Vec::new();
    for _ in 0..count {
        let text = loop {
            let candidate = format!("ex-{:08x}", ids.next_u32());
            if taken.insert(candidate.clone()) {
                break candidate;
            }
        };
        let id = WorkloadId::new(&text)
            .unwrap_or_else(|_| unreachable!("{text} is a valid workload id"));
        let alloc = AllocationId::new(&format!("alloc-{id}-0"))
            .unwrap_or_else(|_| unreachable!("alloc-{id}-0 is a valid allocation id"));
        let exit = match workload.gen_range(0..3) {
            0 => Exit::Clean,
            1 => Exit::Crashed { code: workload.gen_range(1..=255) },
            _ => Exit::Signalled { signal: workload.gen_range(1..=31) },
        };
        rows.push(ExitRow::WorkloadExit {
            at_ms: schedule.gen_range(0..SUBMIT_WINDOW_MS),
            workload: id,
            alloc,
            exit,
            delay_ms: workload.gen_range(EXIT_DELAY_MS),
        });
    }
    let last_exit_ms = rows
        .iter()
        .map(|row| match row {
            ExitRow::WorkloadExit { at_ms, delay_ms, .. } => at_ms + delay_ms,
            _ => 0,
        })
        .max()
        .unwrap_or(0);
    let heal_at = last_exit_ms + RUNNING_ALLOWANCE_MS;
    let mut faults = seed.stream(invariant, StreamKind::Faults);
    for chosen in draw_swarm(&mut faults, &DECLARED, FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            let at_ms = faults.gen_range(0..heal_at);
            let count = faults.gen_range(1..=MAX_QUEUED_FAILURES);
            rows.push(match chosen.class {
                FaultClass::ObservationWriteFailure if faults.gen_bool(0.5) => {
                    ExitRow::FaultObservationWriteFailure { at_ms, count }
                }
                FaultClass::ObservationWriteFailure => {
                    ExitRow::FaultObservationAllocLifecycleWriteFailure { at_ms, count }
                }
                FaultClass::ObservationReadFailure if faults.gen_bool(0.5) => {
                    ExitRow::FaultObservationAllocStatusRowsFailure { at_ms, count }
                }
                FaultClass::ObservationReadFailure => {
                    ExitRow::FaultObservationAllocStatusRowsReadFailure { at_ms }
                }
                FaultClass::ClockWallStepBack => ExitRow::FaultWallClockStepBack {
                    at_ms,
                    by_s: faults.gen_range(1..=MAX_BACK_S),
                },
                FaultClass::DriverExit => {
                    ExitRow::FaultDriverExit { at_ms, delay_ms: faults.gen_range(EXIT_DELAY_MS) }
                }
                other => unreachable!("the scenario does not declare {}", other.as_str()),
            });
        }
    }
    rows.push(ExitRow::Heal { at_ms: heal_at });
    TimelineFile::planned(invariant, seed, draws, rows)
}

fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

/// One submitted workload and what its consumed exit produced so far.
struct Tracked {
    /// The allocation the workload's exit is scheduled on: the planned id until the owner places
    /// the workload under another one (see [`ExitWorld::refresh`]).
    alloc_id: AllocationId,
    /// The drawn exit and its delay after `Running`, kept to schedule it on a replacement id.
    exit: ExitKind,
    delay: Duration,
    /// The earliest elapsed time at which the allocation may be terminal: its drawn exit, or an
    /// earlier exit a `fault-driver-exit` row scheduled.
    floor: Duration,
    /// Outcome (a): an observation row with state in `{Failed, Terminated}`.
    obs_terminal: bool,
    /// Outcome (b): a lifecycle event with a terminal `to` or a degraded reason.
    lifecycle_terminal_or_degraded: bool,
}

/// The variant name of a `Debug`-rendered value.
fn variant_name(debug: &str) -> &str {
    debug.split(|c: char| !c.is_alphanumeric()).next().unwrap_or(debug)
}

fn describe(row: &AllocStatusRow) -> String {
    let terminal =
        row.terminal.as_ref().map_or_else(|| "none".to_owned(), |terminal| format!("{terminal:?}"));
    let last = row.last_terminated.as_ref().map_or_else(
        || "none".to_owned(),
        |last| {
            format!(
                "{:?}/{}",
                last.state,
                last.reason
                    .as_ref()
                    .map_or_else(|| "none".to_owned(), |reason| format!("{reason:?}"))
            )
        },
    );
    format!(
        "state={:?} terminal={terminal} restart_count={} last-terminated={last} started={}",
        row.state,
        row.restart_count,
        started_at_text(row)
    )
}

struct ExitWorld {
    stack: OwnerStack,
    reconciler: ReconcilerName,
    pacer: TickPacer,
    tick: u64,
    elapsed: Duration,
    workloads: BTreeMap<WorkloadId, Tracked>,
    rows: BTreeMap<AllocationId, AllocStatusRow>,
    reported: BTreeMap<AllocationId, String>,
    events: broadcast::Receiver<LifecycleEvent>,
    queued_read_failures: u32,
    read_failing: bool,
    write_fault_armed: bool,
}

pub(crate) fn job_intent(workload: &WorkloadId) -> Result<WorkloadIntent, Violation> {
    Job::from_submit(JobSpecInput {
        id: workload.to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/sbin/init".to_owned(),
            args: vec!["--quiet".to_owned()],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    })
    .map(WorkloadIntent::Job)
    .map_err(|error| violation(format!("valid job spec for {workload}: {error:?}")))
}

impl ExitWorld {
    async fn build(plan: &ExitPlan) -> Result<Self, Violation> {
        let clock = Arc::new(SimClock::new());
        let stack = OwnerStack::build(
            clock.clone(),
            plan.draws.entropy_seed,
            vec![overdrive_control_plane::workload_lifecycle()],
        )
        .await
        .map_err(violation)?;
        let events = stack.state.lifecycle_events.subscribe();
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
            elapsed: Duration::ZERO,
            workloads: BTreeMap::new(),
            rows: BTreeMap::new(),
            reported: BTreeMap::new(),
            events,
            queued_read_failures: 0,
            read_failing: false,
            write_fault_armed: false,
        })
    }

    /// Reload the workloads' allocation rows from the store's snapshot accessor: the world's own
    /// reads never pass through the faulted `alloc_status_rows` read the owners use.
    #[allow(clippy::unused_async)]
    async fn refresh(&mut self) -> Result<(), Violation> {
        self.rows = self
            .stack
            .sim_obs
            .alloc_status_snapshot()
            .into_values()
            .filter(|row| self.workloads.contains_key(&row.workload_id))
            .map(|row| (row.alloc_id.clone(), row))
            .collect();
        // A tick whose dispatch failed on an armed fault has already drawn its allocation id (the
        // reconciler records it when it emits the start), so the owner places the workload under
        // the next id and the planned one never exists. The drawn exit follows the workload to the
        // allocation the owner actually placed; a workload with no row at all stays unplaced, and
        // the liveness check fails it.
        for (workload, tracked) in &mut self.workloads {
            if self.rows.contains_key(&tracked.alloc_id) {
                continue;
            }
            let Some(placed) = self.rows.values().find(|row| &row.workload_id == workload) else {
                continue;
            };
            tracked.alloc_id = placed.alloc_id.clone();
            tracked.floor = self.elapsed + tracked.delay;
            self.stack.sim_driver.inject_exit_after(
                &tracked.alloc_id,
                tracked.delay,
                tracked.exit.clone(),
            );
        }
        Ok(())
    }

    /// Whether an owner tick error is the outcome of the armed fault of its kind: the failed
    /// observation read of the hydration (a queued failure first, as the store consumes them,
    /// then the sticky one) or the refused write at the shim. A consumed queued read failure is
    /// counted off.
    const fn explain(&mut self, error: &ConvergenceError) -> Option<&'static str> {
        if is_observation_read_failure(error) {
            if self.queued_read_failures > 0 {
                self.queued_read_failures -= 1;
                return Some("hydrate");
            }
            if self.read_failing {
                return Some("hydrate");
            }
        }
        if is_observation_write_failure(error) && self.write_fault_armed {
            return Some("shim");
        }
        None
    }

    /// One owner tick: one reconcile pass per workload, in id order; then the trace records the
    /// rows the observer wrote and the events it broadcast.
    async fn owner_tick(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        settle().await;
        let targets: Vec<WorkloadId> = self.workloads.keys().cloned().collect();
        for workload in targets {
            let target = TargetResource::new(&format!("workload/{workload}"))
                .map_err(|error| violation(format!("target for {workload}: {error:?}")))?;
            match self.stack.tick(&self.reconciler, &target, self.tick).await {
                // The hydration read `alloc_status_rows` and it succeeded: no queued read failure
                // is left, whoever else (the observer's prior-row reads) consumed them.
                Ok(()) => self.queued_read_failures = 0,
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
        self.refresh().await?;
        self.record(trace);
        Ok(())
    }

    fn record(&mut self, trace: &mut Trace) {
        loop {
            let event = match self.events.try_recv() {
                Ok(event) => event,
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            };
            let Some(tracked) = self.workloads.get_mut(&event.workload_id) else { continue };
            let terminal_to =
                matches!(event.to, AllocStateWire::Failed | AllocStateWire::Terminated);
            let reason = format!("{:?}", event.reason);
            let degraded = variant_name(&reason) == "DriverInternalError";
            if event.alloc_id == tracked.alloc_id && (terminal_to || degraded) {
                tracked.lifecycle_terminal_or_degraded = true;
            }
            trace.scenario(
                "lifecycle",
                format!(
                    "alloc={} to={:?} reason={}",
                    event.alloc_id,
                    event.to,
                    variant_name(&reason)
                ),
            );
        }
        for (alloc, row) in &self.rows {
            if let Some(tracked) = self.workloads.get_mut(&row.workload_id)
                && &tracked.alloc_id == alloc
                && matches!(row.state, AllocState::Failed | AllocState::Terminated)
            {
                tracked.obs_terminal = true;
            }
            let line = describe(row);
            if self.reported.get(alloc) != Some(&line) {
                trace.scenario(
                    "alloc",
                    format!("workload={} alloc={alloc} {line}", row.workload_id),
                );
                self.reported.insert(alloc.clone(), line);
            }
        }
    }
}

impl TimelineWorld for ExitWorld {
    type Row = ExitRow;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = OWNER_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;

    /// A `fault-driver-exit` row makes the owner restart the workload, which waits out the
    /// restart backoff; a step-back row delays the owners by its `by_s`. A plan holding neither
    /// keeps the fault-free bound.
    fn liveness_bound_ticks(rows: &[ExitRow]) -> u64 {
        let restarts = rows.iter().any(|row| matches!(row, ExitRow::FaultDriverExit { .. }));
        let backoff_ms = if restarts { RESTART_BACKOFF_DURATION.as_secs() * 1_000 } else { 0 };
        let stepped_back_ms: u64 = rows
            .iter()
            .map(|row| match row {
                ExitRow::FaultWallClockStepBack { by_s, .. } => by_s * 1_000,
                _ => 0,
            })
            .sum();
        LIVENESS_BOUND_TICKS + (backoff_ms + stepped_back_ms) / OWNER_TICK_MS
    }

    fn op(row: &ExitRow) -> &'static str {
        row.op()
    }

    fn fault_class(row: &ExitRow) -> Option<FaultClass> {
        match row {
            ExitRow::FaultObservationWriteFailure { .. }
            | ExitRow::FaultObservationAllocLifecycleWriteFailure { .. } => {
                Some(FaultClass::ObservationWriteFailure)
            }
            ExitRow::FaultObservationAllocStatusRowsFailure { .. }
            | ExitRow::FaultObservationAllocStatusRowsReadFailure { .. } => {
                Some(FaultClass::ObservationReadFailure)
            }
            ExitRow::FaultWallClockStepBack { .. } => Some(FaultClass::ClockWallStepBack),
            ExitRow::FaultDriverExit { .. } => Some(FaultClass::DriverExit),
            ExitRow::WorkloadExit { .. } | ExitRow::Heal { .. } => None,
        }
    }

    /// Write failures clear through `clear_write_failures`, read failures through
    /// `clear_alloc_status_rows_failures` and `script_alloc_status_rows_read_failure(false)`; the
    /// wall-clock step back and the driver exit have none (a one-off jump, a self-clearing exit).
    async fn heal(
        &mut self,
        remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        if remaining.contains(&FaultClass::ObservationWriteFailure) {
            self.stack.sim_obs.clear_write_failures();
            self.write_fault_armed = false;
        }
        if remaining.contains(&FaultClass::ObservationReadFailure) {
            self.stack.sim_obs.clear_alloc_status_rows_failures();
            self.stack.sim_obs.script_alloc_status_rows_read_failure(false);
            self.queued_read_failures = 0;
            self.read_failing = false;
        }
        Ok(())
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        for (step, owner_tick) in self.pacer.steps(delta) {
            self.stack.clock.tick(step);
            trace.advance(step);
            self.elapsed += step;
            if owner_tick {
                self.owner_tick(trace).await?;
            }
        }
        Ok(())
    }

    async fn apply(&mut self, row: &ExitRow, _trace: &mut Trace) -> Result<(), Violation> {
        let unavailable = || ObservationStoreError::Unreachable { peer: "sim-exit".to_owned() };
        match row {
            ExitRow::WorkloadExit { workload, alloc, exit, delay_ms, .. } => {
                declare_workload(&*self.stack.state.store, &job_intent(workload)?).await;
                let delay = Duration::from_millis(*delay_ms);
                self.stack.sim_driver.inject_exit_after(alloc, delay, exit.kind());
                self.workloads.insert(
                    workload.clone(),
                    Tracked {
                        alloc_id: alloc.clone(),
                        exit: exit.kind(),
                        delay,
                        floor: self.elapsed + delay,
                        obs_terminal: false,
                        lifecycle_terminal_or_degraded: false,
                    },
                );
            }
            ExitRow::FaultObservationWriteFailure { count, .. } => {
                for _ in 0..*count {
                    self.stack.sim_obs.inject_write_failure(unavailable());
                }
                self.write_fault_armed = true;
            }
            ExitRow::FaultObservationAllocLifecycleWriteFailure { count, .. } => {
                for _ in 0..*count {
                    self.stack.sim_obs.inject_alloc_lifecycle_write_failure(unavailable());
                }
                self.write_fault_armed = true;
            }
            ExitRow::FaultObservationAllocStatusRowsFailure { count, .. } => {
                for _ in 0..*count {
                    self.stack.sim_obs.inject_alloc_status_rows_failure(unavailable());
                }
                self.queued_read_failures += count;
            }
            ExitRow::FaultObservationAllocStatusRowsReadFailure { .. } => {
                self.stack.sim_obs.script_alloc_status_rows_read_failure(true);
                self.read_failing = true;
            }
            ExitRow::FaultWallClockStepBack { by_s, .. } => {
                self.stack.clock.step_wall_clock_back(Duration::from_secs(*by_s));
            }
            ExitRow::FaultDriverExit { delay_ms, .. } => {
                let delay = Duration::from_millis(*delay_ms);
                let live = self.workloads.values_mut().find(|tracked| !tracked.obs_terminal);
                if let Some(tracked) = live {
                    let kind = ExitKind::Crashed { exit_code: Some(FAULT_EXIT_CODE), signal: None };
                    self.stack.sim_driver.inject_exit_after(&tracked.alloc_id, delay, kind);
                    tracked.floor = tracked.floor.min(self.elapsed + delay);
                }
            }
            ExitRow::Heal { .. } => {}
        }
        Ok(())
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        self.refresh().await?;
        for tracked in self.workloads.values() {
            let terminal = self.rows.get(&tracked.alloc_id).is_some_and(|row| {
                matches!(row.state, AllocState::Failed | AllocState::Terminated)
            });
            if terminal && self.elapsed < tracked.floor {
                return Err(violation(format!(
                    "alloc {} is terminal at {:?}, before its earliest scheduled exit at {:?}",
                    tracked.alloc_id, self.elapsed, tracked.floor
                )));
            }
        }
        Ok(())
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        for (workload, tracked) in &self.workloads {
            if !(tracked.obs_terminal || tracked.lifecycle_terminal_or_degraded) {
                return Err(violation(format!(
                    "alloc {} of workload {workload} consumed an ExitEvent but produced no \
                     visible outcome: obs_terminal={}, lifecycle_terminal_or_degraded={}. Per RCA \
                     Solution 4, every ExitEvent the exit_observer consumes MUST produce at least \
                     one of (a) AllocStatusRow with state in {{Failed, Terminated}}, (b) \
                     LifecycleEvent with a terminal `to` state or \
                     TransitionReason::DriverInternalError, or (c) structured tracing::error! \
                     naming the alloc_id; (a) and (b) are checked here. Rows: [{}]",
                    tracked.alloc_id,
                    tracked.obs_terminal,
                    tracked.lifecycle_terminal_or_degraded,
                    self.rows
                        .iter()
                        .map(|(alloc, row)| format!("{alloc}: {}", describe(row)))
                        .collect::<Vec<_>>()
                        .join("; ")
                )));
            }
        }
        Ok(())
    }

    async fn final_state(&mut self) -> String {
        if let Err(violation) = self.refresh().await {
            return format!("unreadable: {}", violation.cause);
        }
        self.rows
            .iter()
            .map(|(alloc, row)| format!("{alloc}=[{}]", describe(row)))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// `exit-event-observable-outcome` on the timeline driver.
pub(crate) struct ExitEventScenario;

impl TimelineScenario for ExitEventScenario {
    type Plan = ExitPlan;

    fn plan(seed: RootSeed) -> ExitPlan {
        plan_exit(seed)
    }

    async fn execute(plan: &ExitPlan) -> Execution {
        let name = Invariant::ExitEventObservableOutcome.as_canonical();
        run_world(name, ExitWorld::build(plan), &plan.row).await
    }
}
