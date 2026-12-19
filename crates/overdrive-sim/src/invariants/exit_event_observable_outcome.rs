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

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::action_shim::LifecycleEvent;
use overdrive_control_plane::api::AllocStateWire;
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
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};
use rand::{Rng as _, RngCore as _};
use tokio::sync::broadcast;

use serde::{Deserialize, Serialize};

use crate::RootSeed;
use crate::adapters::clock::SimClock;
use crate::harness::{
    Execution, TickPacer, TimelineScenario, TimelineWorld, Trace, Violation, run_world, settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{HOST, OwnerStack};
use crate::schedule::{Row, RunDraws, TimelineFile};
use crate::seed::StreamKind;

/// The owner tick period: one reconcile pass per workload per tick.
const OWNER_TICK: Duration = Duration::from_millis(100);
/// Heal ticks the liveness check may consume: the observer writes the row and broadcasts the
/// event within a few owner ticks of the exit being released.
const LIVENESS_BOUND_TICKS: u64 = 10;
/// Offsets, in whole milliseconds, workloads are submitted within.
const SUBMIT_WINDOW_MS: u64 = 400;
/// The drawn exit delay, in whole milliseconds, after submission.
const EXIT_DELAY_MS: std::ops::RangeInclusive<u64> = 1..=500;
/// Logical time a submitted workload is allowed to reach Running before `heal`.
const RUNNING_ALLOWANCE_MS: u64 = 1_000;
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

    fn render(self) -> String {
        match self {
            Self::Clean => "clean".to_owned(),
            Self::Crashed { code } => format!("crashed code={code}"),
            Self::Signalled { signal } => format!("signalled signal={signal}"),
        }
    }
}

/// One row of the scenario's timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum ExitRow {
    /// Submit a workload whose allocation exits `delay_ms` after submission.
    WorkloadExit {
        at_ms: u64,
        workload: WorkloadId,
        alloc: AllocationId,
        exit: Exit,
        delay_ms: u64,
    },
    /// The fault phase ends.
    Heal { at_ms: u64 },
}

impl Row for ExitRow {
    fn at_ms(&self) -> u64 {
        match self {
            Self::WorkloadExit { at_ms, .. } | Self::Heal { at_ms } => *at_ms,
        }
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
            ExitRow::Heal { at_ms } => *at_ms,
        })
        .max()
        .unwrap_or(0);
    rows.push(ExitRow::Heal { at_ms: last_exit_ms + RUNNING_ALLOWANCE_MS });
    TimelineFile::planned(invariant, seed, draws, rows)
}

fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

/// One submitted workload and what its consumed exit produced so far.
struct Tracked {
    alloc_id: AllocationId,
    submitted_at: Duration,
    delay: Duration,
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
        "state={:?} terminal={terminal} restart_count={} last-terminated={last}",
        row.state, row.restart_count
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
        })
    }

    async fn refresh(&mut self) -> Result<(), Violation> {
        let rows = self
            .stack
            .state
            .obs
            .alloc_status_rows()
            .await
            .map_err(|error| violation(format!("read alloc rows: {error:?}")))?;
        self.rows = rows
            .into_iter()
            .filter(|row| self.workloads.contains_key(&row.workload_id))
            .map(|row| (row.alloc_id.clone(), row))
            .collect();
        Ok(())
    }

    /// One owner tick: one reconcile pass per workload, in id order; then the trace records the
    /// rows the observer wrote and the events it broadcast.
    async fn owner_tick(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        settle().await;
        let targets: Vec<WorkloadId> = self.workloads.keys().cloned().collect();
        for workload in targets {
            let target = TargetResource::new(&format!("workload/{workload}"))
                .map_err(|error| violation(format!("target for {workload}: {error:?}")))?;
            self.stack.tick(&self.reconciler, &target, self.tick).await.map_err(violation)?;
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

    fn op(row: &ExitRow) -> &'static str {
        match row {
            ExitRow::WorkloadExit { .. } => "workload-exit",
            ExitRow::Heal { .. } => "heal",
        }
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

    async fn apply(&mut self, row: &ExitRow, trace: &mut Trace) -> Result<(), Violation> {
        let ExitRow::WorkloadExit { workload, alloc, exit, delay_ms, .. } = row else {
            return Ok(());
        };
        declare_workload(&*self.stack.state.store, &job_intent(workload)?).await;
        let delay = Duration::from_millis(*delay_ms);
        self.stack.sim_driver.inject_exit_after(alloc, delay, exit.kind());
        self.workloads.insert(
            workload.clone(),
            Tracked {
                alloc_id: alloc.clone(),
                submitted_at: self.elapsed,
                delay,
                obs_terminal: false,
                lifecycle_terminal_or_degraded: false,
            },
        );
        trace.scenario(
            "workload-exit",
            format!("workload={workload} alloc={alloc} exit={} delay_ms={delay_ms}", exit.render()),
        );
        Ok(())
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        self.refresh().await?;
        for tracked in self.workloads.values() {
            let terminal = self.rows.get(&tracked.alloc_id).is_some_and(|row| {
                matches!(row.state, AllocState::Failed | AllocState::Terminated)
            });
            if terminal && self.elapsed < tracked.submitted_at + tracked.delay {
                return Err(violation(format!(
                    "alloc {} is terminal after {:?}, before its drawn exit delay of {:?} since \
                     its submission elapsed",
                    tracked.alloc_id,
                    self.elapsed.saturating_sub(tracked.submitted_at),
                    tracked.delay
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
                     naming the alloc_id; (a) and (b) are checked here.",
                    tracked.alloc_id, tracked.obs_terminal, tracked.lifecycle_terminal_or_degraded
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
