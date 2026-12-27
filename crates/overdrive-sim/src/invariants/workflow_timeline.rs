//! Seeded timeline scenarios for the workflow durability invariants.
//!
//! Replay equivalence of the provision-record family, journal write ordering under an fsync
//! failure, exactly-once effects across an engine restart, budget exhaustion and the per-step
//! retry policy.
//!
//! All five run the production `WorkflowEngine` over in-memory `Sim*` ports on a `SimClock` only
//! the driver ticks. Instances are started by rows; parked work (a sleep, a signal poll, a retry
//! backoff, an append waiting out a journal fault) wakes only on driver advances, and the world
//! reads the journal, the transport inboxes, the emit channel and the observation store after each
//! settle. Nothing joins an engine task: a wait for a terminal is a heal-phase liveness check.
//!
//! Fault classes (feature-delta § "Scenarios, declared classes and spec coverage"):
//! `journal-fsync-failure` for all five and `observation-write-failure` for #5, #31, #33 and #35.
//! A journal fault is sticky until the `heal` row: every append and load fails, so a start under it
//! is refused (the owner re-issues it after the heal, as the lifecycle reconciler's resync does),
//! and a step's record is retried in place. A row-write failure is a queue of refused writes of
//! the engine's terminal row; the owner republishes after the heal. The world's own stimulus
//! writes never consume the owner's queued failures, and its journal reads go around the armed
//! fault without consuming anything (the sim never suspends, so no engine task runs in between).
//!
//! The provision-record family runs beside a reference: the same rows (starts and signal writes)
//! applied to a second engine over its own fault-free ports on its own clock, never restarted.
//! Safety, after every row and heal tick: each journal agrees with its reference journal wherever
//! both hold an entry, no effect fires twice (a datagram delivered for a step whose record never
//! became durable before an engine died is the one that re-fires, and is discounted once), no
//! instance appends past its terminal, no action is emitted before the signal it waits for
//! arrives, and the terminal-publication contract holds (ADR-0403, ADR-0404, ADR-0407): every
//! `WorkflowTerminal` row ever published for an instance carries one status (DST-1), a row never
//! runs ahead of the journal's first `Terminal` and equals it (DST-2), a second instance keeps its
//! own row through the first's append failure (DST-3), no status is derived from an injected
//! failure and the claim is held until a `Terminal` is durable (DST-5), and the journal never
//! holds two `Terminal` entries (DST-6). While a journal fault is armed with landing off, nothing
//! is appended. Liveness, from the `heal` row: every started instance's journal (kind order,
//! recorded step contents, the sleep deadline), effects, emits and terminal equal the
//! reference's, the journal holds exactly one `Terminal` and the row equals it, republished after
//! the heal where a row write had failed (DST-4, DST-5b). The retrying shapes compare against the
//! re-drive count their drawn policy implies, exactly for the attempt gates (a count the journal
//! holds) and for a duration gate no restart, refused start or armed time disturbed.

use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::{FutureExt as _, StreamExt as _};
use overdrive_control_plane::journal::{
    JournalCommand, JournalNotification, JournalStore, LoadedEntry, WorkflowId,
};
use overdrive_control_plane::workflow_runtime::{
    ActionEmitReceiver, WORKFLOW_RETRY_BUDGET, WorkflowEngine, WorkflowEngineError,
    WorkflowRegistry,
};
use overdrive_core::id::{ContentHash, CorrelationKey, NodeId};
use overdrive_core::reconcilers::Action;
use overdrive_core::testing::workflow::{
    ProvisionRecord, ProvisionRecordWithSignalEmit, ProvisionRecordWithSleep,
};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::entropy::Entropy;
use overdrive_core::traits::observation_store::{
    LagAwareSubscription, ObservationRow, ObservationStore, ObservationStoreError,
    ObservationWrite, SubscriptionEvent,
};
use overdrive_core::traits::transport::Transport;
use overdrive_core::workflow::{
    RunRetryPolicy, SignalValue, StepError, TerminalError, TerminalErrorKind, Workflow,
    WorkflowCtx, WorkflowName, WorkflowStart, WorkflowStatus,
};
use parking_lot::Mutex;
use rand::{Rng as _, RngCore as _};

use serde::{Deserialize, Serialize};

use crate::FaultClass;
use crate::RootSeed;
use crate::adapters::clock::SimClock;
use crate::adapters::entropy::SimEntropy;
use crate::adapters::journal::SimJournalStore;
use crate::adapters::observation_store::SimObservationStore;
use crate::adapters::transport::{SimInbox, SimTransport};
use crate::harness::{
    Execution, TimelineScenario, TimelineWorld, Trace, Violation, draw_swarm, run_world, settle,
};
use crate::invariants::Invariant;
use crate::invariants::owner_stack::{HOST, MAX_QUEUED_FAILURES, violation};
use crate::schedule::{Body, DrawSet, LandingDraws, Row, RunDraws, TimelineFile, row_enum};
use crate::seed::StreamKind;

/// One heal-phase tick.
const HEAL_TICK: Duration = Duration::from_secs(1);
/// Heal ticks the liveness check may consume: the longest drawn sleep plus the longest retry
/// chain, with slack.
const LIVENESS_BOUND_TICKS: u64 = 400;
/// Heal ticks a plan holding a journal fault row adds: an append parked in its retry when the
/// heal clears the fault settles within the pinned cap of 300 s of logical time (ADR-0404).
const JOURNAL_RETRY_TICKS: u64 = 300;
/// The largest clock step one advance takes, so a long gap wakes chained timers in order.
const CLOCK_STEP: Duration = Duration::from_secs(1);
/// The step, in whole milliseconds, while a duration-gated instance retries. The engine's backoff
/// windows are whole multiples of it and the scenario places every row of that plan on a multiple
/// of it, so each re-drive lands on a step boundary and the drawn window decides the re-drive count.
const RETRY_STEP_MS: u64 = 10;
const RETRY_STEP: Duration = Duration::from_millis(RETRY_STEP_MS);
/// The attempt budget of a duration-gated instance is drawn within these bounds.
const DURATION_GATE_ATTEMPTS: std::ops::RangeInclusive<u32> = 50..=100;
/// The drawn window is bounded by the cumulative backoff of this many re-drives, which is below
/// that of the first `max_attempts` re-drives for every drawn budget.
const DURATION_WINDOW_REDRIVES: u32 = 12;
const _: () = assert!(DURATION_WINDOW_REDRIVES <= *DURATION_GATE_ATTEMPTS.start());
/// Offsets, in whole milliseconds, instances are started within.
const START_WINDOW_MS: u64 = 2_000;
/// No row is placed before this offset, so a restart can precede every start.
const FIRST_ROW_MS: u64 = 100;
/// How long a drive of an attempt-gated retrying step takes before it fails: a row at the
/// drive's start offset lands while the drive is in flight, so an armed journal fails the append
/// that follows it. A duration-gated step takes none, so its window math stays exact.
const STEP_LATENCY: Duration = Duration::from_millis(100);
/// Most fault rows one chosen class plans.
const FAULT_ROWS_MAX: usize = 3;
/// The peer a refused row write names.
const ROW_STORE_PEER: &str = "sim-observation";

/// The shape of one workflow instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub(crate) enum Shape {
    /// `ProvisionRecord`: one effect on `port`.
    Provision { port: u16 },
    /// `ProvisionRecordWithSleep`: an effect on `pre`, a sleep, an effect on `post`.
    ProvisionSleep { pre: u16, post: u16, sleep_s: u64 },
    /// `ProvisionRecordWithSignalEmit`: waits for the signal, emits one action.
    ProvisionSignal,
    /// A step that always fails transiently under the engine's default policy.
    AlwaysTransient,
    /// A step that always fails transiently under a per-step attempt budget.
    PerStepAttempts { max_attempts: u32 },
    /// A step that always fails transiently under a tight per-step duration window.
    PerStepDuration { max_attempts: u32, max_duration_ms: u64 },
}

impl Shape {
    fn describe(&self) -> String {
        match self {
            Self::Provision { port } => format!("provision port={port}"),
            Self::ProvisionSleep { pre, post, sleep_s } => {
                format!("provision-sleep pre={pre} post={post} sleep_s={sleep_s}")
            }
            Self::ProvisionSignal => "provision-signal".to_owned(),
            Self::AlwaysTransient => "always-transient".to_owned(),
            Self::PerStepAttempts { max_attempts } => {
                format!("per-step-attempts max_attempts={max_attempts}")
            }
            Self::PerStepDuration { max_attempts, max_duration_ms } => format!(
                "per-step-duration max_attempts={max_attempts} max_duration_ms={max_duration_ms}"
            ),
        }
    }

    fn spec(&self) -> WorkflowStart {
        match self {
            Self::Provision { .. } => ProvisionRecord::spec(),
            Self::ProvisionSleep { .. } => ProvisionRecordWithSleep::spec(),
            Self::ProvisionSignal => ProvisionRecordWithSignalEmit::spec(),
            Self::AlwaysTransient => unit_spec(AlwaysTransientFailure::WORKFLOW_NAME),
            Self::PerStepAttempts { .. } | Self::PerStepDuration { .. } => {
                unit_spec(PerStepPolicyTransient::WORKFLOW_NAME)
            }
        }
    }

    /// The per-step retry policy of the retrying shapes: the one the registry hands the step and
    /// the oracle derives the re-drive count from.
    fn retry_policy(&self) -> Option<RunRetryPolicy> {
        match self {
            Self::AlwaysTransient => Some(RunRetryPolicy::default()),
            Self::PerStepAttempts { max_attempts } => {
                Some(RunRetryPolicy { max_attempts: *max_attempts, ..RunRetryPolicy::default() })
            }
            Self::PerStepDuration { max_attempts, max_duration_ms } => Some(RunRetryPolicy {
                max_attempts: *max_attempts,
                max_duration: Duration::from_millis(*max_duration_ms),
                ..RunRetryPolicy::default()
            }),
            _ => None,
        }
    }

    const fn is_retrying(&self) -> bool {
        matches!(
            self,
            Self::AlwaysTransient | Self::PerStepAttempts { .. } | Self::PerStepDuration { .. }
        )
    }

    /// Actions a completed instance of this shape emitted.
    const fn emits(&self) -> usize {
        match self {
            Self::ProvisionSignal => 1,
            _ => 0,
        }
    }

    /// Re-drives the engine records before it mints `BudgetExhausted`, for a retrying shape.
    fn expected_redrives(&self) -> Option<u32> {
        match self {
            Self::AlwaysTransient => Some(WORKFLOW_RETRY_BUDGET),
            Self::PerStepAttempts { max_attempts } => Some(*max_attempts),
            Self::PerStepDuration { .. } => {
                self.retry_policy().map(|policy| redrives_within_window(&policy))
            }
            _ => None,
        }
    }

    /// The journal kinds of an uninterrupted run of a shape with no signal wait.
    fn expected_kinds(&self) -> Option<Vec<&'static str>> {
        match self {
            Self::Provision { .. } => Some(vec!["Started", "RunResult", "Terminal"]),
            Self::ProvisionSleep { .. } => {
                Some(vec!["Started", "RunResult", "SleepArmed", "RunResult", "Terminal"])
            }
            _ => None,
        }
    }

    /// How long a drive of the shape's step takes before it fails.
    const fn step_latency(&self) -> Duration {
        match self {
            Self::AlwaysTransient | Self::PerStepAttempts { .. } => STEP_LATENCY,
            Self::Provision { .. }
            | Self::ProvisionSleep { .. }
            | Self::ProvisionSignal
            | Self::PerStepDuration { .. } => Duration::ZERO,
        }
    }

    /// Ports a started instance of this shape fires effects on.
    fn ports(&self) -> Vec<u16> {
        match self {
            Self::Provision { port } => vec![*port],
            Self::ProvisionSleep { pre, post, .. } => vec![*pre, *post],
            _ => Vec::new(),
        }
    }
}

/// The backoff the engine parks for the first `redrives` re-drives of `policy`, in total.
fn cumulative_backoff(policy: &RunRetryPolicy, redrives: u32) -> Duration {
    (0..redrives).map(|attempts| policy.backoff_window(attempts)).sum()
}

/// Re-drives the engine records under `policy`: the re-drive after `attempts` recorded ones
/// happens while `attempts < max_attempts` and the window the first re-drive opened, at the
/// cumulative backoff of the `attempts` re-drives before it, is still shorter than `max_duration`.
fn redrives_within_window(policy: &RunRetryPolicy) -> u32 {
    let within = (0..policy.max_attempts)
        .take_while(|attempts| cumulative_backoff(policy, *attempts) < policy.max_duration)
        .count();
    u32::try_from(within).unwrap_or(u32::MAX)
}

/// The longest duration window the planner draws, in whole milliseconds: the cumulative backoff of
/// [`DURATION_WINDOW_REDRIVES`] default-policy re-drives.
fn duration_window_ceiling_ms() -> u64 {
    let window = cumulative_backoff(&RunRetryPolicy::default(), DURATION_WINDOW_REDRIVES);
    u64::try_from(window.as_millis()).unwrap_or(u64::MAX)
}

/// A unit-input `WorkflowStart` under `name`.
fn unit_spec(name: &str) -> WorkflowStart {
    let mut input: Vec<u8> = Vec::new();
    ciborium::into_writer(&(), &mut input)
        .unwrap_or_else(|_| unreachable!("CBOR-encoding the unit type is total"));
    WorkflowStart {
        name: WorkflowName::new(name)
            .unwrap_or_else(|_| unreachable!("{name} is a valid workflow name")),
        input,
    }
}

/// One workflow instance a row starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InstanceSpec {
    id: String,
    shape: Shape,
}

row_enum! {
    /// One row of `replay-equivalence-provision-record`.
    pub(crate) enum ReplayEquivalenceRow {
        /// `WorkflowEngine::start` for the instance.
        StartWorkflow { instance: InstanceSpec } = "start-workflow",
        /// Write the signal row the signal instance waits for.
        WriteSignal { value: String } = "write-signal",
        /// Drop the engine, build a successor over the same stores, and resume every unfinished
        /// instance.
        RestartEngine {} = "restart-engine",
        /// Arm the journal's fsync failure.
        FaultJournalFsyncFailure {} = "fault-journal-fsync-failure",
        /// Queue `count` refusals of the engine's terminal row write.
        FaultObservationWriteFailure { count: u32 } = "fault-observation-write-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

row_enum! {
    /// One row of `workflow-exactly-once-effect-on-resume`.
    pub(crate) enum ExactlyOnceRow {
        /// `WorkflowEngine::start` for the instance.
        StartWorkflow { instance: InstanceSpec } = "start-workflow",
        /// Write the signal row the signal instance waits for.
        WriteSignal { value: String } = "write-signal",
        /// Drop the engine, build a successor over the same stores, and resume every unfinished
        /// instance.
        RestartEngine {} = "restart-engine",
        /// Arm the journal's fsync failure.
        FaultJournalFsyncFailure {} = "fault-journal-fsync-failure",
        /// Queue `count` refusals of the engine's terminal row write.
        FaultObservationWriteFailure { count: u32 } = "fault-observation-write-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

row_enum! {
    /// One row of `workflow-budget-exhaustion-mints-terminal`.
    pub(crate) enum BudgetExhaustionRow {
        /// `WorkflowEngine::start` for the instance.
        StartWorkflow { instance: InstanceSpec } = "start-workflow",
        /// Drop the engine, build a successor over the same stores, and resume every unfinished
        /// instance.
        RestartEngine {} = "restart-engine",
        /// Arm the journal's fsync failure.
        FaultJournalFsyncFailure {} = "fault-journal-fsync-failure",
        /// Queue `count` refusals of the engine's terminal row write.
        FaultObservationWriteFailure { count: u32 } = "fault-observation-write-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

row_enum! {
    /// One row of `workflow-per-step-retry-policy-governs-redrive`.
    pub(crate) enum PerStepPolicyRow {
        /// `WorkflowEngine::start` for the instance.
        StartWorkflow { instance: InstanceSpec } = "start-workflow",
        /// Drop the engine, build a successor over the same stores, and resume every unfinished
        /// instance.
        RestartEngine {} = "restart-engine",
        /// Arm the journal's fsync failure.
        FaultJournalFsyncFailure {} = "fault-journal-fsync-failure",
        /// Queue `count` refusals of the engine's terminal row write.
        FaultObservationWriteFailure { count: u32 } = "fault-observation-write-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

row_enum! {
    /// One row of `workflow-journal-write-ordering`.
    pub(crate) enum JournalWriteOrderingRow {
        /// `WorkflowEngine::start` for the instance.
        StartWorkflow { instance: InstanceSpec } = "start-workflow",
        /// Arm the journal's fsync failure.
        FaultJournalFsyncFailure {} = "fault-journal-fsync-failure",
        /// The fault phase ends.
        Heal {} = "heal",
    }
}

/// A planned run of the family: the schedule file, whose draws type `D` and row type `R` are the
/// scenario's.
pub(crate) type WorkflowPlan<D, R> = TimelineFile<D, R>;

/// What a row asks of the world.
pub(crate) enum Command<'a> {
    Start(&'a InstanceSpec),
    WriteSignal(&'a str),
    RestartEngine,
    ArmJournalFault,
    ArmRowWriteFailures(u32),
    Heal,
}

/// A scenario's row enum: it maps each of its rows to a world command.
pub(crate) trait WorkflowRows: Row + Send + Sync + Sized + 'static {
    fn op(&self) -> &'static str;

    /// What the row asks of the world.
    fn command(&self) -> Command<'_>;

    /// The row that ends the fault phase, at `at_ms`.
    fn heal(at_ms: u64) -> Self;

    /// The fault row of a class the scenario declares, at `at_ms`; `count` is the number of
    /// queued row-write refusals of an `observation-write-failure` row.
    fn fault(class: FaultClass, at_ms: u64, count: u32) -> Self;

    /// An engine restart row at `at_ms`, for a scenario whose row enum has the op.
    fn restart(at_ms: u64) -> Option<Self>;

    /// The class of a fault row.
    fn fault_class(&self) -> Option<FaultClass> {
        match self.command() {
            Command::ArmJournalFault => Some(FaultClass::JournalFsyncFailure),
            Command::ArmRowWriteFailures(_) => Some(FaultClass::ObservationWriteFailure),
            Command::Start(_)
            | Command::WriteSignal(_)
            | Command::RestartEngine
            | Command::Heal => None,
        }
    }

    /// The ports the row's instance sends on.
    fn ports(&self) -> Vec<u16> {
        match self.command() {
            Command::Start(instance) => instance.shape.ports(),
            Command::WriteSignal(_)
            | Command::RestartEngine
            | Command::ArmJournalFault
            | Command::ArmRowWriteFailures(_)
            | Command::Heal => Vec::new(),
        }
    }

    fn apply(
        &self,
        world: &mut WorkflowWorld<Self>,
        trace: &mut Trace,
    ) -> impl Future<Output = Result<(), Violation>> + Send {
        async move {
            match self.command() {
                Command::Start(instance) => world.start_workflow(instance, trace).await,
                Command::WriteSignal(value) => world.write_signal(value, trace).await,
                Command::RestartEngine => world.restart_engine(trace).await,
                Command::ArmJournalFault => {
                    world.arm_fsync_failure();
                    Ok(())
                }
                Command::ArmRowWriteFailures(count) => {
                    world.arm_row_write_failures(count);
                    Ok(())
                }
                Command::Heal => Ok(()),
            }
        }
    }
}

/// The row of the scenario's rows that ends the fault phase, `extra_ms` after the last row.
fn heal_after<R: WorkflowRows>(rows: &[R], extra_ms: u64) -> R {
    let last = rows.iter().map(Row::at_ms).max().unwrap_or(0);
    R::heal(last + extra_ms)
}

impl WorkflowRows for ReplayEquivalenceRow {
    fn op(&self) -> &'static str {
        Self::op(self)
    }

    fn command(&self) -> Command<'_> {
        match self {
            Self::StartWorkflow { instance, .. } => Command::Start(instance),
            Self::WriteSignal { value, .. } => Command::WriteSignal(value),
            Self::RestartEngine { .. } => Command::RestartEngine,
            Self::FaultJournalFsyncFailure { .. } => Command::ArmJournalFault,
            Self::FaultObservationWriteFailure { count, .. } => {
                Command::ArmRowWriteFailures(*count)
            }
            Self::Heal { .. } => Command::Heal,
        }
    }

    fn heal(at_ms: u64) -> Self {
        Self::Heal { at_ms }
    }

    fn fault(class: FaultClass, at_ms: u64, count: u32) -> Self {
        match class {
            FaultClass::JournalFsyncFailure => Self::FaultJournalFsyncFailure { at_ms },
            FaultClass::ObservationWriteFailure => {
                Self::FaultObservationWriteFailure { at_ms, count }
            }
            other => unreachable!("the scenario does not declare {}", other.as_str()),
        }
    }

    fn restart(at_ms: u64) -> Option<Self> {
        Some(Self::RestartEngine { at_ms })
    }
}

impl WorkflowRows for ExactlyOnceRow {
    fn op(&self) -> &'static str {
        Self::op(self)
    }

    fn command(&self) -> Command<'_> {
        match self {
            Self::StartWorkflow { instance, .. } => Command::Start(instance),
            Self::WriteSignal { value, .. } => Command::WriteSignal(value),
            Self::RestartEngine { .. } => Command::RestartEngine,
            Self::FaultJournalFsyncFailure { .. } => Command::ArmJournalFault,
            Self::FaultObservationWriteFailure { count, .. } => {
                Command::ArmRowWriteFailures(*count)
            }
            Self::Heal { .. } => Command::Heal,
        }
    }

    fn heal(at_ms: u64) -> Self {
        Self::Heal { at_ms }
    }

    fn fault(class: FaultClass, at_ms: u64, count: u32) -> Self {
        match class {
            FaultClass::JournalFsyncFailure => Self::FaultJournalFsyncFailure { at_ms },
            FaultClass::ObservationWriteFailure => {
                Self::FaultObservationWriteFailure { at_ms, count }
            }
            other => unreachable!("the scenario does not declare {}", other.as_str()),
        }
    }

    fn restart(at_ms: u64) -> Option<Self> {
        Some(Self::RestartEngine { at_ms })
    }
}

impl WorkflowRows for BudgetExhaustionRow {
    fn op(&self) -> &'static str {
        Self::op(self)
    }

    fn command(&self) -> Command<'_> {
        match self {
            Self::StartWorkflow { instance, .. } => Command::Start(instance),
            Self::RestartEngine { .. } => Command::RestartEngine,
            Self::FaultJournalFsyncFailure { .. } => Command::ArmJournalFault,
            Self::FaultObservationWriteFailure { count, .. } => {
                Command::ArmRowWriteFailures(*count)
            }
            Self::Heal { .. } => Command::Heal,
        }
    }

    fn heal(at_ms: u64) -> Self {
        Self::Heal { at_ms }
    }

    fn fault(class: FaultClass, at_ms: u64, count: u32) -> Self {
        match class {
            FaultClass::JournalFsyncFailure => Self::FaultJournalFsyncFailure { at_ms },
            FaultClass::ObservationWriteFailure => {
                Self::FaultObservationWriteFailure { at_ms, count }
            }
            other => unreachable!("the scenario does not declare {}", other.as_str()),
        }
    }

    fn restart(at_ms: u64) -> Option<Self> {
        Some(Self::RestartEngine { at_ms })
    }
}

impl WorkflowRows for PerStepPolicyRow {
    fn op(&self) -> &'static str {
        Self::op(self)
    }

    fn command(&self) -> Command<'_> {
        match self {
            Self::StartWorkflow { instance, .. } => Command::Start(instance),
            Self::RestartEngine { .. } => Command::RestartEngine,
            Self::FaultJournalFsyncFailure { .. } => Command::ArmJournalFault,
            Self::FaultObservationWriteFailure { count, .. } => {
                Command::ArmRowWriteFailures(*count)
            }
            Self::Heal { .. } => Command::Heal,
        }
    }

    fn heal(at_ms: u64) -> Self {
        Self::Heal { at_ms }
    }

    fn fault(class: FaultClass, at_ms: u64, count: u32) -> Self {
        match class {
            FaultClass::JournalFsyncFailure => Self::FaultJournalFsyncFailure { at_ms },
            FaultClass::ObservationWriteFailure => {
                Self::FaultObservationWriteFailure { at_ms, count }
            }
            other => unreachable!("the scenario does not declare {}", other.as_str()),
        }
    }

    fn restart(at_ms: u64) -> Option<Self> {
        Some(Self::RestartEngine { at_ms })
    }
}

impl WorkflowRows for JournalWriteOrderingRow {
    fn op(&self) -> &'static str {
        Self::op(self)
    }

    fn command(&self) -> Command<'_> {
        match self {
            Self::StartWorkflow { instance, .. } => Command::Start(instance),
            Self::FaultJournalFsyncFailure { .. } => Command::ArmJournalFault,
            Self::Heal { .. } => Command::Heal,
        }
    }

    fn heal(at_ms: u64) -> Self {
        Self::Heal { at_ms }
    }

    fn fault(class: FaultClass, at_ms: u64, _count: u32) -> Self {
        match class {
            FaultClass::JournalFsyncFailure => Self::FaultJournalFsyncFailure { at_ms },
            other => unreachable!("the scenario does not declare {}", other.as_str()),
        }
    }

    fn restart(_at_ms: u64) -> Option<Self> {
        None
    }
}

/// One scenario of the family: its invariant and its planner.
pub(crate) trait WorkflowKind: 'static {
    const INVARIANT: Invariant;
    /// The scenario's closed row enum.
    type Row: WorkflowRows;
    /// The fault classes the scenario declares, in `FaultClass::ALL` order.
    const DECLARED: &'static [FaultClass];
    fn plan_rows(draws: &mut Draws) -> Vec<Self::Row>;
    /// The run-time draws the kind's file carries: the run draws, and for a kind whose store
    /// lands failing appends by a seeded draw, that draw from the `faults` stream.
    type Draws: DrawSet;
    fn draws(run: RunDraws, faults: &mut rand_chacha::ChaCha8Rng) -> Self::Draws;
    /// Whether the instances are checked against a fault-free, restart-free reference execution.
    const REFERENCE: bool = false;
    /// The grid, in whole milliseconds, every row of a plan falls on.
    const GRID_MS: u64 = 1;
}

/// The four seed streams a planner draws from.
pub(crate) struct Draws {
    schedule: rand_chacha::ChaCha8Rng,
    workload: rand_chacha::ChaCha8Rng,
    ids: rand_chacha::ChaCha8Rng,
    faults: rand_chacha::ChaCha8Rng,
    next_port: u16,
    taken: BTreeSet<String>,
    grid_ms: u64,
}

impl Draws {
    fn id(&mut self) -> String {
        loop {
            let text = format!("wf-{:08x}", self.ids.next_u32());
            if self.taken.insert(text.clone()) {
                return text;
            }
        }
    }

    const fn port(&mut self) -> u16 {
        let port = self.next_port;
        self.next_port += 1;
        port
    }

    /// `at_ms` rounded down onto the plan's row grid.
    const fn on_grid(&self, at_ms: u64) -> u64 {
        at_ms / self.grid_ms * self.grid_ms
    }

    fn start_at(&mut self) -> u64 {
        self.schedule.gen_range(FIRST_ROW_MS..START_WINDOW_MS)
    }

    /// A start offset on a multiple of `step_ms`.
    fn start_at_on(&mut self, step_ms: u64) -> u64 {
        self.schedule.gen_range(FIRST_ROW_MS / step_ms..START_WINDOW_MS / step_ms) * step_ms
    }

    fn sleep_shape(&mut self, sleep_s: std::ops::RangeInclusive<u64>) -> Shape {
        Shape::ProvisionSleep {
            pre: self.port(),
            post: self.port(),
            sleep_s: self.workload.gen_range(sleep_s),
        }
    }
}

/// Where a scenario's fault rows may fall, in whole milliseconds.
struct FaultWindows {
    /// A journal fault arms inside this window, which the scenario places over a drive: after the
    /// last start of an instance whose sleep, signal wait or retry the fault reaches, or before
    /// a start the armed journal then refuses.
    journal: std::ops::Range<u64>,
    /// A row-write failure is queued inside this window, ahead of terminal rows to refuse.
    observation: std::ops::Range<u64>,
}

/// `start..end`, or a window `fallback_ms` wide at `start` when the scenario has no span.
const fn window(start: u64, end: u64, fallback_ms: u64) -> std::ops::Range<u64> {
    if end > start { start..end } else { start..start + fallback_ms }
}

/// Plan the fault rows of a scenario that declares `declared` classes: the swarm, then each
/// chosen class's rows inside its window (feature-delta § "Planner behaviour"), appended to
/// `rows`. Every plan holds at least one fault row. A journal fault is followed by an engine
/// restart in about half of its rows, so the failed-append-then-restart path is reachable from a
/// seed (feature-delta § "DST oracle"); a scenario without the op plans none.
fn plan_faults<R: WorkflowRows>(
    draws: &mut Draws,
    declared: &[FaultClass],
    windows: &FaultWindows,
    rows: &mut Vec<R>,
) {
    for chosen in draw_swarm(&mut draws.faults, declared, FAULT_ROWS_MAX) {
        for _ in 0..chosen.rows {
            match chosen.class {
                FaultClass::JournalFsyncFailure => {
                    let at_ms = draws.faults.gen_range(windows.journal.clone());
                    let at_ms = draws.on_grid(at_ms);
                    rows.push(R::fault(chosen.class, at_ms, 0));
                    if draws.faults.gen_bool(0.5) {
                        let restart_at = at_ms + draws.faults.gen_range(50..1_500);
                        rows.extend(R::restart(draws.on_grid(restart_at)));
                    }
                }
                FaultClass::ObservationWriteFailure => {
                    let at_ms = draws.faults.gen_range(windows.observation.clone());
                    let at_ms = draws.on_grid(at_ms);
                    let count = draws.faults.gen_range(1..=MAX_QUEUED_FAILURES);
                    rows.push(R::fault(chosen.class, at_ms, count));
                }
                undeclared @ (FaultClass::GossipPartition
                | FaultClass::GossipLoss
                | FaultClass::GossipReorder
                | FaultClass::GossipStall
                | FaultClass::ObservationReadFailure
                | FaultClass::ClockWallStepBack
                | FaultClass::DriverStopFailure
                | FaultClass::DriverStartRejection
                | FaultClass::DriverExit
                | FaultClass::VmmFault
                | FaultClass::ViewStoreFsyncFailure
                | FaultClass::DataplaneUpdateFailure
                | FaultClass::VolumeBackingFault
                | FaultClass::VmHostFault
                | FaultClass::GatewayFault) => {
                    unreachable!("the scenario does not declare {}", undeclared.as_str())
                }
            }
        }
    }
}

/// The offsets of the rows that start an instance.
fn start_offsets<R: WorkflowRows>(rows: &[R]) -> Vec<u64> {
    rows.iter().filter(|row| matches!(row.command(), Command::Start(_))).map(Row::at_ms).collect()
}

const SIGNAL_TOKENS: [&str; 4] =
    ["provision-signal-ready", "cert-ready", "dns-propagated", "validated"];

// ---------------------------------------------------------------------------
// Planners
// ---------------------------------------------------------------------------

/// Replay equivalence of the provision-record family.
pub(crate) struct ReplayEquivalence;

impl WorkflowKind for ReplayEquivalence {
    const INVARIANT: Invariant = Invariant::ReplayEquivalenceProvisionRecord;
    const REFERENCE: bool = true;
    const DECLARED: &'static [FaultClass] =
        &[FaultClass::ObservationWriteFailure, FaultClass::JournalFsyncFailure];

    type Row = ReplayEquivalenceRow;
    type Draws = RunDraws;

    fn draws(run: RunDraws, _faults: &mut rand_chacha::ChaCha8Rng) -> RunDraws {
        run
    }

    fn plan_rows(draws: &mut Draws) -> Vec<ReplayEquivalenceRow> {
        let mut specs = vec![
            Shape::Provision { port: draws.port() },
            draws.sleep_shape(1..=120),
            Shape::ProvisionSignal,
        ];
        for _ in 0..draws.workload.gen_range(0..=2) {
            let extra = if draws.workload.gen_bool(0.5) {
                Shape::Provision { port: draws.port() }
            } else {
                draws.sleep_shape(1..=120)
            };
            specs.push(extra);
        }
        let mut rows = Vec::new();
        let mut sleep_windows = Vec::new();
        let mut signal_window = None;
        for shape in specs {
            let at_ms = draws.start_at();
            if let Shape::ProvisionSleep { sleep_s, .. } = shape {
                sleep_windows.push((at_ms, sleep_s * 1_000));
            }
            if matches!(shape, Shape::ProvisionSignal) {
                let write_at = at_ms + draws.schedule.gen_range(200..8_000);
                let value =
                    SIGNAL_TOKENS[draws.workload.gen_range(0..SIGNAL_TOKENS.len())].to_owned();
                rows.push(ReplayEquivalenceRow::WriteSignal { at_ms: write_at, value });
                signal_window = Some((at_ms, write_at));
            }
            let id = draws.id();
            rows.push(ReplayEquivalenceRow::StartWorkflow {
                at_ms,
                instance: InstanceSpec { id, shape },
            });
        }
        let settled_by = rows.iter().map(Row::at_ms).max().unwrap_or(0);
        for _ in 0..draws.workload.gen_range(0..=2) {
            let at_ms = match draws.workload.gen_range(0..5) {
                0 => draws.schedule.gen_range(0..FIRST_ROW_MS),
                1 => {
                    let (start, span) =
                        sleep_windows[draws.workload.gen_range(0..sleep_windows.len())];
                    start + draws.schedule.gen_range(1..span)
                }
                2 => signal_window.map_or(settled_by, |(start, write)| {
                    start + draws.schedule.gen_range(1..(write - start))
                }),
                3 => signal_window
                    .map_or(settled_by, |(_, write)| write + draws.schedule.gen_range(1..1_500)),
                _ => settled_by + 200,
            };
            rows.push(ReplayEquivalenceRow::RestartEngine { at_ms });
        }
        // Every start precedes a journal fault, so no sleep deadline moves; the fault falls before
        // the end of the longest wait, whose post-wait appends it fails.
        let latest_start = start_offsets(&rows).into_iter().max().unwrap_or(FIRST_ROW_MS);
        let wait_end = sleep_windows
            .iter()
            .map(|(start, span)| start + span)
            .chain(signal_window.map(|(_, write)| write))
            .max()
            .unwrap_or(latest_start);
        let windows = FaultWindows {
            journal: window(latest_start, wait_end, 1_000),
            observation: window(FIRST_ROW_MS, settled_by, 1_000),
        };
        plan_faults(draws, Self::DECLARED, &windows, &mut rows);
        rows.push(heal_after(&rows, 1_000));
        rows
    }
}

/// Exactly-once effects across restarts.
pub(crate) struct ExactlyOnceOnResume;

impl WorkflowKind for ExactlyOnceOnResume {
    const INVARIANT: Invariant = Invariant::WorkflowExactlyOnceEffectOnResume;
    const REFERENCE: bool = true;
    const DECLARED: &'static [FaultClass] =
        &[FaultClass::ObservationWriteFailure, FaultClass::JournalFsyncFailure];

    type Row = ExactlyOnceRow;
    type Draws = RunDraws;

    fn draws(run: RunDraws, _faults: &mut rand_chacha::ChaCha8Rng) -> RunDraws {
        run
    }

    fn plan_rows(draws: &mut Draws) -> Vec<ExactlyOnceRow> {
        let mut rows = Vec::new();
        let mut windows = Vec::new();
        let sleepers = draws.workload.gen_range(0..=2);
        let with_signal = sleepers == 0 || draws.workload.gen_bool(0.5);
        for _ in 0..sleepers {
            let shape = draws.sleep_shape(4..=60);
            let at_ms = draws.start_at();
            let Shape::ProvisionSleep { sleep_s, .. } = shape else {
                unreachable!("sleep_shape draws a sleep shape")
            };
            windows.push((at_ms, sleep_s * 1_000));
            let id = draws.id();
            rows.push(ExactlyOnceRow::StartWorkflow {
                at_ms,
                instance: InstanceSpec { id, shape },
            });
        }
        if with_signal {
            let at_ms = draws.start_at();
            let early = draws.workload.gen_bool(0.5);
            let span = if early {
                draws.schedule.gen_range(300..1_000)
            } else {
                draws.schedule.gen_range(3_000..15_000)
            };
            let value = SIGNAL_TOKENS[draws.workload.gen_range(0..SIGNAL_TOKENS.len())].to_owned();
            rows.push(ExactlyOnceRow::WriteSignal { at_ms: at_ms + span, value });
            windows.push((at_ms, span));
            let id = draws.id();
            rows.push(ExactlyOnceRow::StartWorkflow {
                at_ms,
                instance: InstanceSpec { id, shape: Shape::ProvisionSignal },
            });
        }
        for _ in 0..draws.workload.gen_range(1..=2) {
            let (start, span) = windows[draws.workload.gen_range(0..windows.len())];
            // Strictly inside the parked window, after the instance's first recorded step.
            let at_ms = start + 1 + draws.schedule.gen_range(0..span.max(2) - 1);
            rows.push(ExactlyOnceRow::RestartEngine { at_ms });
        }
        let settled_by = rows.iter().map(Row::at_ms).max().unwrap_or(0);
        let latest_start = start_offsets(&rows).into_iter().max().unwrap_or(FIRST_ROW_MS);
        let wait_end =
            windows.iter().map(|(start, span)| start + span).max().unwrap_or(latest_start);
        let fault_windows = FaultWindows {
            journal: window(latest_start, wait_end, 1_000),
            observation: window(FIRST_ROW_MS, settled_by, 1_000),
        };
        plan_faults(draws, Self::DECLARED, &fault_windows, &mut rows);
        rows.push(heal_after(&rows, 1_000));
        rows
    }
}

/// Restarts a retrying scenario plans after its instances start.
fn plan_restarts<R: WorkflowRows>(draws: &mut Draws, rows: &mut Vec<R>) {
    let first_start = start_offsets(rows).into_iter().min().unwrap_or(FIRST_ROW_MS);
    for _ in 0..draws.workload.gen_range(0..=2) {
        let after_first = draws.schedule.gen_range(0..1_500);
        let at_ms = draws.on_grid(first_start + after_first) + draws.grid_ms;
        rows.extend(R::restart(at_ms));
    }
}

/// The fault windows of a retrying scenario: a journal fault falls before the last start (the
/// start the armed journal refuses) or, when every instance starts together, just after it, while
/// the retries are parked on their backoff; a row-write failure falls ahead of the first
/// terminals.
fn retry_windows<R: WorkflowRows>(rows: &[R]) -> FaultWindows {
    let starts = start_offsets(rows);
    let first = starts.iter().copied().min().unwrap_or(FIRST_ROW_MS);
    let latest = starts.iter().copied().max().unwrap_or(first);
    FaultWindows {
        journal: window(first, latest + 400, 30),
        observation: window(FIRST_ROW_MS, latest + 500, 500),
    }
}

/// Engine-owned retry up to the global budget.
pub(crate) struct BudgetExhaustion;

impl WorkflowKind for BudgetExhaustion {
    const INVARIANT: Invariant = Invariant::WorkflowBudgetExhaustionMintsTerminal;
    const DECLARED: &'static [FaultClass] =
        &[FaultClass::ObservationWriteFailure, FaultClass::JournalFsyncFailure];
    type Row = BudgetExhaustionRow;
    type Draws = LandingDraws;

    fn draws(run: RunDraws, faults: &mut rand_chacha::ChaCha8Rng) -> LandingDraws {
        LandingDraws {
            entropy_seed: run.entropy_seed,
            ids_seed: run.ids_seed,
            runtime_rng_seed: run.runtime_rng_seed,
            journal_landing_seed: faults.next_u64(),
        }
    }

    fn plan_rows(draws: &mut Draws) -> Vec<BudgetExhaustionRow> {
        let mut rows = Vec::new();
        for _ in 0..draws.workload.gen_range(1..=3) {
            let at_ms = draws.start_at();
            let id = draws.id();
            rows.push(BudgetExhaustionRow::StartWorkflow {
                at_ms,
                instance: InstanceSpec { id, shape: Shape::AlwaysTransient },
            });
        }
        let windows = retry_windows(&rows);
        plan_restarts(draws, &mut rows);
        plan_faults(draws, Self::DECLARED, &windows, &mut rows);
        rows.push(heal_after(&rows, 1_000));
        rows
    }
}

/// The per-step retry policy governing the re-drive count.
pub(crate) struct PerStepPolicy;

impl PerStepPolicy {
    fn gate(draws: &mut Draws, duration: bool) -> Shape {
        if duration {
            Shape::PerStepDuration {
                max_attempts: draws.workload.gen_range(DURATION_GATE_ATTEMPTS),
                max_duration_ms: draws.workload.gen_range(1..=duration_window_ceiling_ms()),
            }
        } else {
            let mut max_attempts = draws.workload.gen_range(1..=5);
            if max_attempts == WORKFLOW_RETRY_BUDGET {
                max_attempts += 1;
            }
            Shape::PerStepAttempts { max_attempts }
        }
    }
}

impl WorkflowKind for PerStepPolicy {
    const INVARIANT: Invariant = Invariant::WorkflowPerStepRetryPolicyGovernsRedrive;
    const DECLARED: &'static [FaultClass] =
        &[FaultClass::ObservationWriteFailure, FaultClass::JournalFsyncFailure];
    const GRID_MS: u64 = RETRY_STEP_MS;
    type Row = PerStepPolicyRow;
    type Draws = LandingDraws;

    fn draws(run: RunDraws, faults: &mut rand_chacha::ChaCha8Rng) -> LandingDraws {
        LandingDraws {
            entropy_seed: run.entropy_seed,
            ids_seed: run.ids_seed,
            runtime_rng_seed: run.runtime_rng_seed,
            journal_landing_seed: faults.next_u64(),
        }
    }

    fn plan_rows(draws: &mut Draws) -> Vec<PerStepPolicyRow> {
        let mut gates = vec![false, true];
        for _ in 0..draws.workload.gen_range(0..=2) {
            gates.push(draws.workload.gen_bool(0.5));
        }
        let mut rows = Vec::new();
        for duration in gates {
            let shape = Self::gate(draws, duration);
            let at_ms = draws.start_at_on(RETRY_STEP_MS);
            let id = draws.id();
            rows.push(PerStepPolicyRow::StartWorkflow {
                at_ms,
                instance: InstanceSpec { id, shape },
            });
        }
        let windows = retry_windows(&rows);
        plan_restarts(draws, &mut rows);
        plan_faults(draws, Self::DECLARED, &windows, &mut rows);
        rows.push(heal_after(&rows, 1_000));
        rows
    }
}

/// Journal write ordering under an fsync failure, on the engine: a start the armed journal
/// refuses, or a wait whose post-wait record it fails.
pub(crate) struct JournalWriteOrdering;

impl WorkflowKind for JournalWriteOrdering {
    const INVARIANT: Invariant = Invariant::WorkflowJournalWriteOrdering;
    const DECLARED: &'static [FaultClass] = &[FaultClass::JournalFsyncFailure];

    type Row = JournalWriteOrderingRow;
    type Draws = RunDraws;

    fn draws(run: RunDraws, _faults: &mut rand_chacha::ChaCha8Rng) -> RunDraws {
        run
    }

    fn plan_rows(draws: &mut Draws) -> Vec<JournalWriteOrderingRow> {
        let fault_at = draws.schedule.gen_range(1_000..1_500);
        let mut rows = Vec::new();
        for index in 0..draws.workload.gen_range(1..=2) {
            let id = draws.id();
            // The first instance is always reached by the fault, the scenario's defining case:
            // started under it (the armed journal refuses the start), or asleep when it arms (the
            // post-sleep record fails). A second instance finishes before the fault (DST-3: its
            // journal and row are unaffected) or starts under it.
            let (shape, at_ms) = if index == 0 && draws.workload.gen_bool(0.5) {
                (draws.sleep_shape(2..=20), fault_at - draws.schedule.gen_range(FIRST_ROW_MS..900))
            } else if index == 1 && draws.workload.gen_bool(0.5) {
                (
                    Shape::Provision { port: draws.port() },
                    draws.schedule.gen_range(FIRST_ROW_MS..1_000),
                )
            } else {
                let shape = if draws.workload.gen_bool(0.5) {
                    Shape::Provision { port: draws.port() }
                } else {
                    draws.sleep_shape(2..=20)
                };
                (shape, fault_at + draws.schedule.gen_range(100..1_000))
            };
            rows.push(JournalWriteOrderingRow::StartWorkflow {
                at_ms,
                instance: InstanceSpec { id, shape },
            });
        }
        rows.push(JournalWriteOrderingRow::FaultJournalFsyncFailure { at_ms: fault_at });
        rows.push(heal_after(&rows, 1_000));
        rows
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// What a `start-workflow` row hands the registry's factories.
#[derive(Clone)]
struct Pending {
    shape: Shape,
    attempts: Arc<AtomicUsize>,
    correlation: CorrelationKey,
}

type PendingCell = Arc<Mutex<Option<Pending>>>;

fn pending_shape(cell: &PendingCell) -> Pending {
    cell.lock()
        .clone()
        .unwrap_or_else(|| unreachable!("a start row sets the pending instance before it starts"))
}

fn socket(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// A workflow whose `ctx.run` step always fails transiently: each drive bumps `attempts`, then
/// the step takes `latency` of logical time (a provisioning call in flight) before it fails, so a
/// drive spans clock advances and a row can land while it is in flight.
struct AlwaysTransientFailure {
    attempts: Arc<AtomicUsize>,
    clock: Arc<dyn Clock>,
    latency: Duration,
}

impl AlwaysTransientFailure {
    const WORKFLOW_NAME: &'static str = "always-transient-failure";
}

#[async_trait::async_trait]
impl Workflow for AlwaysTransientFailure {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        let step = failing_step(&self.attempts, &self.clock, self.latency);
        let _step: Result<(), _> = ctx.run("provision", step).await;
        Ok(())
    }
}

/// [`AlwaysTransientFailure`] with a per-step [`RunRetryPolicy`].
struct PerStepPolicyTransient {
    attempts: Arc<AtomicUsize>,
    clock: Arc<dyn Clock>,
    latency: Duration,
    policy: RunRetryPolicy,
}

impl PerStepPolicyTransient {
    const WORKFLOW_NAME: &'static str = "per-step-policy-transient";
}

#[async_trait::async_trait]
impl Workflow for PerStepPolicyTransient {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        ctx.run("provision", failing_step(&self.attempts, &self.clock, self.latency))
            .retry_policy(self.policy)
            .await?;
        Ok(())
    }
}

/// One drive of the always-failing step: it counts the drive, takes `latency`, then fails.
fn failing_step(
    attempts: &Arc<AtomicUsize>,
    clock: &Arc<dyn Clock>,
    latency: Duration,
) -> impl Future<Output = Result<(), StepError>> + Send + use<> {
    let attempts = Arc::clone(attempts);
    let clock = Arc::clone(clock);
    async move {
        attempts.fetch_add(1, Ordering::SeqCst);
        if !latency.is_zero() {
            clock.sleep(latency).await;
        }
        Err::<(), StepError>(StepError::retryable("transient: provision call failed"))
    }
}

fn registry(pending: &PendingCell, clock: &Arc<SimClock>) -> WorkflowRegistry {
    let mut registry = WorkflowRegistry::new();
    let step_clock = Arc::clone(clock) as Arc<dyn Clock>;
    let cell = Arc::clone(pending);
    registry.register(ProvisionRecord::spec().name, move || {
        let Shape::Provision { port } = pending_shape(&cell).shape else {
            unreachable!("a provision start sets a provision shape")
        };
        ProvisionRecord::new(socket(port))
    });
    let cell = Arc::clone(pending);
    registry.register(ProvisionRecordWithSleep::spec().name, move || {
        let Shape::ProvisionSleep { pre, post, sleep_s } = pending_shape(&cell).shape else {
            unreachable!("a sleep start sets a sleep shape")
        };
        ProvisionRecordWithSleep::new(socket(pre), socket(post), Duration::from_secs(sleep_s))
    });
    let cell = Arc::clone(pending);
    registry.register(ProvisionRecordWithSignalEmit::spec().name, move || {
        ProvisionRecordWithSignalEmit::new(
            ProvisionRecordWithSignalEmit::signal_key(),
            Action::HttpCall {
                correlation: pending_shape(&cell).correlation,
                target: "signal-emit".to_owned(),
                method: "POST".to_owned(),
                body: bytes::Bytes::new(),
                timeout: Duration::from_secs(1),
                idempotency_key: None,
            },
        )
    });
    let cell = Arc::clone(pending);
    let always_clock = Arc::clone(&step_clock);
    registry.register(unit_spec(AlwaysTransientFailure::WORKFLOW_NAME).name, move || {
        let pending = pending_shape(&cell);
        AlwaysTransientFailure {
            attempts: pending.attempts,
            clock: Arc::clone(&always_clock),
            latency: pending.shape.step_latency(),
        }
    });
    let cell = Arc::clone(pending);
    registry.register(unit_spec(PerStepPolicyTransient::WORKFLOW_NAME).name, move || {
        let pending = pending_shape(&cell);
        let Some(policy) = pending.shape.retry_policy() else {
            unreachable!("a per-step start sets a retrying shape")
        };
        PerStepPolicyTransient {
            attempts: pending.attempts,
            clock: Arc::clone(&step_clock),
            latency: pending.shape.step_latency(),
            policy,
        }
    });
    registry
}

// ---------------------------------------------------------------------------
// Oracles
// ---------------------------------------------------------------------------

const fn entry_kind(entry: &LoadedEntry) -> &'static str {
    match entry {
        LoadedEntry::Command(command) => match command {
            JournalCommand::Started { .. } => "Started",
            JournalCommand::RunResult { .. } => "RunResult",
            JournalCommand::SleepArmed { .. } => "SleepArmed",
            JournalCommand::SignalAwaited { .. } => "SignalAwaited",
            JournalCommand::ActionEmitted { .. } => "ActionEmitted",
            JournalCommand::RetryAttempted { .. } => "RetryAttempted",
            JournalCommand::Terminal { .. } => "Terminal",
        },
        LoadedEntry::Notification(JournalNotification::SignalSeen { .. }) => "SignalSeen",
    }
}

fn count_kind(run: &[LoadedEntry], kind: &str) -> usize {
    run.iter().filter(|entry| entry_kind(entry) == kind).count()
}

fn kinds(run: &[LoadedEntry]) -> Vec<&'static str> {
    run.iter().map(entry_kind).collect()
}

fn kebab(debug: &str) -> String {
    let mut out = String::new();
    for (index, ch) in debug.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if index > 0 {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn status_text(status: &WorkflowStatus) -> String {
    match status {
        WorkflowStatus::Completed { .. } => "completed".to_owned(),
        WorkflowStatus::Failed { terminal } => {
            format!("failed:{}", kebab(&format!("{:?}", terminal.kind())))
        }
        other => kebab(&format!("{other:?}")),
    }
}

/// What one execution left behind for one instance: its journal, the datagrams it delivered on
/// each of its ports (in port order), the actions it emitted and its terminal.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InstanceRecord {
    journal: Vec<LoadedEntry>,
    effects: Vec<usize>,
    emits: usize,
    terminal: Option<WorkflowStatus>,
}

/// Where two journals first differ, in the words of what each entry records.
fn describe_divergence(index: usize, observed: &LoadedEntry, reference: &LoadedEntry) -> String {
    use JournalCommand::{RunResult, SleepArmed};
    match (observed, reference) {
        (LoadedEntry::Command(RunResult { .. }), LoadedEntry::Command(RunResult { .. })) => {
            format!("entry {index}: the recorded step differs: {observed:?} against {reference:?}")
        }
        (
            LoadedEntry::Command(SleepArmed { deadline_unix: seen }),
            LoadedEntry::Command(SleepArmed { deadline_unix: expected }),
        ) => format!(
            "entry {index}: the sleep deadline is {seen:?}, a restart-free execution armed {expected:?}"
        ),
        _ => format!("entry {index}: {observed:?} against {reference:?}"),
    }
}

/// The instance's execution equals that of a fault-free, restart-free execution of the same
/// rows: the same journal kind sequence in the same order, the same recorded step contents and
/// sleep deadline (replayed, not re-armed), the same effects and emits, the same terminal.
fn check_replay_equivalence(
    id: &str,
    observed: &InstanceRecord,
    reference: &InstanceRecord,
) -> Result<(), String> {
    let (seen, expected) = (kinds(&observed.journal), kinds(&reference.journal));
    if seen != expected {
        return Err(format!(
            "{id}: journal kinds {seen:?}, a restart-free execution records {expected:?}"
        ));
    }
    for (index, (entry, other)) in observed.journal.iter().zip(&reference.journal).enumerate() {
        if entry != other {
            return Err(format!("{id}: {}", describe_divergence(index, entry, other)));
        }
    }
    if observed.effects != reference.effects {
        return Err(format!(
            "{id}: effects per port {:?}, a restart-free execution delivers {:?}",
            observed.effects, reference.effects
        ));
    }
    if observed.emits != reference.emits {
        return Err(format!(
            "{id}: {} actions emitted, a restart-free execution emits {}",
            observed.emits, reference.emits
        ));
    }
    if observed.terminal != reference.terminal {
        return Err(format!(
            "{id}: terminal {:?}, a restart-free execution ends {:?}",
            observed.terminal.as_ref().map(status_text),
            reference.terminal.as_ref().map(status_text)
        ));
    }
    Ok(())
}

/// Wherever both executions have recorded an entry, the entries are equal. One execution may be
/// ahead of the other (a resumed wait polls at once, a parked one at its next wake); an entry
/// recorded differently is a divergence from the restart-free execution.
fn check_journal_agrees(
    id: &str,
    observed: &[LoadedEntry],
    reference: &[LoadedEntry],
) -> Result<(), String> {
    observed.iter().zip(reference).position(|(entry, other)| entry != other).map_or(
        Ok(()),
        |index| {
            Err(format!(
                "{id}: {}",
                describe_divergence(index, &observed[index], &reference[index])
            ))
        },
    )
}

/// An instance fires each of its effects once: a port delivers at most one datagram.
fn check_effects_once(id: &str, effects: &[usize]) -> Result<(), String> {
    if effects.iter().any(|count| *count > 1) {
        return Err(format!("{id}: effects per port {effects:?}, at most one datagram each"));
    }
    Ok(())
}

/// A completed instance fired each of its effects exactly once: a port delivered one datagram.
fn check_effects_once_each(id: &str, effects: &[usize]) -> Result<(), String> {
    if effects.iter().any(|count| *count != 1) {
        return Err(format!("{id}: effects per port {effects:?}, exactly one datagram each"));
    }
    Ok(())
}

/// The journal opens with `Started`, holds one `Started` and at most one `Terminal`, and nothing
/// is appended past the terminal.
fn check_journal_structure(id: &str, run: &[LoadedEntry]) -> Result<(), String> {
    if let Some(first) = run.first()
        && entry_kind(first) != "Started"
    {
        return Err(format!("{id}: journal opens with {}", entry_kind(first)));
    }
    for kind in ["Started", "Terminal"] {
        let count = count_kind(run, kind);
        if count > 1 {
            return Err(format!("{id}: {count} {kind} entries, at most 1"));
        }
    }
    if let Some(position) = run.iter().position(|entry| entry_kind(entry) == "Terminal")
        && position + 1 != run.len()
    {
        return Err(format!("{id}: entries appended past the terminal"));
    }
    Ok(())
}

/// A drive after the first follows a recorded re-drive.
fn check_drives_follow_retries(id: &str, drives: usize, retries: usize) -> Result<(), String> {
    if drives > retries + 1 {
        return Err(format!("{id}: {drives} drives after {retries} recorded retries"));
    }
    Ok(())
}

/// The instance emitted at most what its shape emits, and nothing before the signal it waits
/// for arrived.
fn check_emit_safety(
    id: &str,
    emitted: usize,
    allowed: usize,
    signal_arrived: bool,
) -> Result<(), String> {
    if emitted > allowed {
        return Err(format!("{id}: {emitted} actions emitted, at most {allowed}"));
    }
    if emitted > 0 && !signal_arrived {
        return Err(format!("{id}: {emitted} actions emitted before the signal arrived"));
    }
    Ok(())
}

/// The instance emitted exactly what its shape emits, across every engine that ran it.
fn check_emit_liveness(id: &str, emitted: usize, expected: usize) -> Result<(), String> {
    if emitted != expected {
        return Err(format!("{id}: {emitted} actions emitted, expected {expected}"));
    }
    Ok(())
}

/// The engine minted `BudgetExhausted`, after exactly the re-drives the instance's policy
/// implies: one drive per re-drive and a final drive that found the budget spent.
fn check_retry_ledger(
    id: &str,
    status: &WorkflowStatus,
    drives: usize,
    retries: usize,
    expected_redrives: usize,
) -> Result<(), String> {
    require_budget_exhausted(id, status)?;
    if retries != expected_redrives || drives != expected_redrives + 1 {
        return Err(format!(
            "{id}: {drives} drives and {retries} recorded retries, expected {} and {expected_redrives}",
            expected_redrives + 1
        ));
    }
    Ok(())
}

/// The re-drive ledger of a duration-gated instance a restart, a refused start or armed time
/// disturbed: the clock steps the drawn window is exact on did not hold, so the count the window
/// implies is not asserted. The engine still minted `BudgetExhausted`, the window (not the
/// attempt budget) ended the retries, and a drive stands behind every recorded retry.
fn check_window_ledger(
    id: &str,
    status: &WorkflowStatus,
    drives: usize,
    retries: usize,
    max_attempts: u32,
) -> Result<(), String> {
    require_budget_exhausted(id, status)?;
    if retries >= max_attempts as usize {
        return Err(format!(
            "{id}: {retries} recorded retries, a duration window ends the retries before the \
             attempt budget of {max_attempts}"
        ));
    }
    if drives < retries + 1 {
        return Err(format!("{id}: {drives} drives behind {retries} recorded retries"));
    }
    Ok(())
}

/// The engine minted `BudgetExhausted`.
fn require_budget_exhausted(id: &str, status: &WorkflowStatus) -> Result<(), String> {
    match status {
        WorkflowStatus::Failed { terminal }
            if terminal.kind() == TerminalErrorKind::BudgetExhausted =>
        {
            Ok(())
        }
        other => Err(format!(
            "{id}: expected an engine-minted budget exhaustion, got {}",
            status_text(other)
        )),
    }
}

/// Whether the journal holds a `Terminal` entry.
fn has_terminal(run: &[LoadedEntry]) -> bool {
    count_kind(run, "Terminal") > 0
}

/// The status of the journal's first `Terminal` entry.
fn journal_terminal(run: &[LoadedEntry]) -> Option<&WorkflowStatus> {
    run.iter().find_map(|entry| match entry {
        LoadedEntry::Command(JournalCommand::Terminal { status }) => Some(status),
        _ => None,
    })
}

/// A published row never runs ahead of the journal and equals its first `Terminal` (DST-2).
fn check_row_equals_journal(
    id: &str,
    run: &[LoadedEntry],
    row: &WorkflowStatus,
) -> Result<(), String> {
    match journal_terminal(run) {
        None => Err(format!(
            "{id}: row {} published with no durable Terminal in the journal",
            status_text(row)
        )),
        Some(journaled) if journaled != row => Err(format!(
            "{id}: row {} against the journal's Terminal {}",
            status_text(row),
            status_text(journaled)
        )),
        Some(_) => Ok(()),
    }
}

/// The journaled status is the one the instance's body decides, never one an injected failure
/// derives (DST-5): a completed body completes, and a retrying shape ends in the engine's
/// `BudgetExhausted`.
fn check_decided_by_the_body(
    id: &str,
    status: &WorkflowStatus,
    shape: &Shape,
) -> Result<(), String> {
    let decided = if shape.is_retrying() {
        require_budget_exhausted(id, status).is_ok()
    } else {
        matches!(status, WorkflowStatus::Completed { .. })
    };
    if decided {
        return Ok(());
    }
    Err(format!(
        "{id}: terminal {} is not the status the instance's body decides",
        status_text(status)
    ))
}

/// After the heal the journal holds exactly one `Terminal` and the row equals it (DST-4, DST-5b).
fn check_one_terminal_and_row(
    id: &str,
    run: &[LoadedEntry],
    row: &WorkflowStatus,
) -> Result<(), String> {
    let terminals = count_kind(run, "Terminal");
    if terminals != 1 {
        return Err(format!("{id}: {terminals} Terminal entries after the heal, expected 1"));
    }
    check_row_equals_journal(id, run, row)
}

/// The journal kinds of a completed instance of a shape with no signal wait.
fn check_expected_kinds(id: &str, run: &[LoadedEntry], shape: &Shape) -> Result<(), String> {
    let Some(expected) = shape.expected_kinds() else {
        return Err(format!("{id}: no restart-free execution to compare against"));
    };
    let seen = kinds(run);
    if seen != expected {
        return Err(format!(
            "{id}: journal kinds {seen:?}, an uninterrupted run records {expected:?}"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// World
// ---------------------------------------------------------------------------

/// What the world knows about one started instance.
struct Instance {
    spec: InstanceSpec,
    correlation: CorrelationKey,
    workflow_id: WorkflowId,
    attempts: Arc<AtomicUsize>,
    reported_drives: usize,
    /// The armed journal refused the instance's start; the owner re-issues it after the heal.
    deferred: bool,
    /// A restart, a refused start or journal-armed time passed while the instance was unfinished:
    /// the clock steps its exact re-drive count rests on did not hold.
    disturbed: bool,
    /// Drives a restart lost: the dying engine's last drive was in flight, or failed with its
    /// re-drive record not yet durable, so the successor drives that attempt again.
    lost_drives: usize,
    /// Datagrams, per port in port order, an engine delivered for a step whose record never became
    /// durable before it died: the successor re-fires the step.
    lost_effects: Vec<usize>,
    /// Actions an engine emitted that its journal never recorded before it died.
    lost_emits: usize,
    reported: Reported,
}

/// Which outcomes of an instance's `Terminal` the trace has recorded.
#[derive(Default)]
struct Reported {
    /// The `Terminal` was seen durable.
    terminal_durable: bool,
    /// The `Terminal` is durable but its row write failed to publish it.
    unpublished: bool,
    /// The trace recorded a failing `Terminal` append whose entry is absent from the journal.
    landing_absent: bool,
}

impl Instance {
    fn new(spec: InstanceSpec, correlation: CorrelationKey, workflow_id: WorkflowId) -> Self {
        let ports = spec.shape.ports().len();
        Self {
            spec,
            correlation,
            workflow_id,
            attempts: Arc::new(AtomicUsize::new(0)),
            reported_drives: 0,
            deferred: false,
            disturbed: false,
            lost_drives: 0,
            lost_effects: vec![0; ports],
            lost_emits: 0,
            reported: Reported::default(),
        }
    }

    /// The instance's body ended: the journal holds everything an uninterrupted run records
    /// before its `Terminal`, so the engine's next journal write is that `Terminal`.
    fn body_ended(&self, run: &[LoadedEntry]) -> bool {
        let shape = &self.spec.shape;
        if let Some(redrives) = shape.expected_redrives() {
            let redrives = redrives as usize;
            return count_kind(run, "RetryAttempted") == redrives
                && self.attempts.load(Ordering::SeqCst) == redrives + 1;
        }
        shape.expected_kinds().is_some_and(|expected| {
            expected.split_last().is_some_and(|(_terminal, before)| kinds(run) == before)
        })
    }

    /// `delivered` datagrams per port, less the ones a dead engine's unrecorded steps re-fired.
    fn discount_effects(&self, delivered: Vec<usize>) -> Vec<usize> {
        delivered
            .into_iter()
            .zip(&self.lost_effects)
            .map(|(count, lost)| count.saturating_sub(*lost))
            .collect()
    }
}

fn node() -> Result<NodeId, Violation> {
    NodeId::new("local").map_err(|error| violation(format!("node id: {error:?}")))
}

fn workflow_id(id: &str) -> Result<WorkflowId, Violation> {
    WorkflowId::new(id).map_err(|error| violation(format!("workflow id {id}: {error:?}")))
}

fn build_engine(
    journal: &Arc<SimJournalStore>,
    clock: &Arc<SimClock>,
    transport: &SimTransport,
    entropy_seed: u64,
    obs: &Arc<SimObservationStore>,
    pending: &PendingCell,
) -> WorkflowEngine {
    WorkflowEngine::new(
        Arc::clone(journal) as Arc<dyn JournalStore>,
        Arc::clone(clock) as Arc<dyn Clock>,
        Arc::new(transport.clone()) as Arc<dyn Transport>,
        Arc::new(SimEntropy::new(entropy_seed)) as Arc<dyn Entropy>,
        registry(pending, clock),
        Arc::clone(obs) as Arc<dyn ObservationStore>,
    )
}

/// What a stack's ports showed at one read.
struct Reading {
    runs: Vec<(String, Vec<LoadedEntry>)>,
    datagrams: Vec<(u16, usize)>,
    actions: Vec<Action>,
    terminal_rows: Vec<(CorrelationKey, WorkflowStatus)>,
}

/// One engine over its own in-memory ports on its own clock: the execution under test, or the
/// fault-free reference.
struct Stack {
    clock: Arc<SimClock>,
    journal: Arc<SimJournalStore>,
    obs: Arc<SimObservationStore>,
    transport: SimTransport,
    pending: PendingCell,
    engine: WorkflowEngine,
    emits: Option<ActionEmitReceiver>,
    inboxes: BTreeMap<u16, SimInbox>,
}

impl Stack {
    async fn build(
        landing_seed: Option<u64>,
        ports: &BTreeSet<u16>,
        entropy_seed: u64,
    ) -> Result<Self, Violation> {
        let clock = Arc::new(SimClock::new());
        let journal =
            Arc::new(landing_seed.map_or_else(SimJournalStore::new, SimJournalStore::with_landing));
        let obs = Arc::new(SimObservationStore::single_peer(node()?));
        let transport = SimTransport::new();
        let mut inboxes = BTreeMap::new();
        for port in ports {
            let inbox = transport
                .bind_inbox(socket(*port))
                .await
                .map_err(|error| violation(format!("bind inbox {port}: {error:?}")))?;
            inboxes.insert(*port, inbox);
        }
        let pending: PendingCell = Arc::new(Mutex::new(None));
        let engine = build_engine(&journal, &clock, &transport, entropy_seed, &obs, &pending);
        let emits = engine.take_action_emit_receiver().await;
        Ok(Self { clock, journal, obs, transport, pending, engine, emits, inboxes })
    }

    /// Replace the engine over the same stores: the process died and a successor booted.
    async fn replace_engine(&mut self, entropy_seed: u64) {
        self.engine = build_engine(
            &self.journal,
            &self.clock,
            &self.transport,
            entropy_seed,
            &self.obs,
            &self.pending,
        );
        self.emits = self.engine.take_action_emit_receiver().await;
    }

    /// Start (or resume) `instance` on this stack's engine.
    async fn start(
        &self,
        instance: &Instance,
        attempts: Arc<AtomicUsize>,
    ) -> Result<(), WorkflowEngineError> {
        *self.pending.lock() = Some(Pending {
            shape: instance.spec.shape.clone(),
            attempts,
            correlation: instance.correlation.clone(),
        });
        let spec = instance.spec.shape.spec();
        self.engine.start(&spec, &instance.correlation, &instance.workflow_id).await
    }

    /// The instance's journal, read around an armed fault: while the failure is armed a load
    /// fails by contract, so the flag is cleared for the load and re-armed. The sim store never
    /// suspends, so no engine task runs in between.
    async fn peek(
        &self,
        workflow_id: &WorkflowId,
        armed: bool,
    ) -> Result<Vec<LoadedEntry>, Violation> {
        if armed {
            self.journal.clear_fsync_failure();
        }
        let run = self.journal.load_journal(workflow_id).await;
        if armed {
            self.journal.inject_fsync_failure();
        }
        run.map_err(|error| violation(format!("load journal {workflow_id}: {error:?}")))
    }

    /// Read the owners' effects after a settle.
    async fn read(
        &mut self,
        known: &[(String, WorkflowId)],
        armed: bool,
    ) -> Result<Reading, Violation> {
        let mut runs = Vec::with_capacity(known.len());
        for (id, workflow_id) in known {
            runs.push((id.clone(), self.peek(workflow_id, armed).await?));
        }
        let mut datagrams = Vec::new();
        for (port, inbox) in &mut self.inboxes {
            while let Some(Some(datagram)) = inbox.recv().now_or_never() {
                datagrams.push((*port, datagram.payload.len()));
            }
        }
        let mut actions = Vec::new();
        if let Some(emits) = &mut self.emits {
            while let Ok(action) = emits.try_recv() {
                actions.push(action);
            }
        }
        let terminal_rows = self
            .obs
            .workflow_terminal_rows()
            .await
            .map_err(|error| violation(format!("read terminal rows: {error:?}")))?;
        Ok(Reading { runs, datagrams, actions, terminal_rows })
    }
}

/// The instance an emitted action came from, read from the action's own correlation.
fn emitting_instance(
    action: &Action,
    instances: &BTreeMap<String, Instance>,
) -> Result<String, Violation> {
    let Action::HttpCall { correlation, .. } = action else {
        return Err(violation(format!("a workflow emitted an unexpected action: {action:?}")));
    };
    instances
        .iter()
        .find(|(_, instance)| instance.correlation == *correlation)
        .map(|(id, _)| id.clone())
        .ok_or_else(|| {
            violation(format!("an emitted action carries {correlation:?}, no started instance's"))
        })
}

/// Events a read recorded for the first time, by the order the trace lists them.
#[derive(Default)]
struct Fresh {
    journal: Vec<String>,
    effects: Vec<String>,
    emits: Vec<String>,
    terminals: Vec<String>,
}

/// What a stack's reads accumulated over the run.
#[derive(Default)]
struct Observed {
    runs: BTreeMap<String, Vec<LoadedEntry>>,
    reported: BTreeMap<String, usize>,
    effects: BTreeMap<u16, usize>,
    emits: BTreeMap<String, usize>,
    terminals: BTreeMap<String, WorkflowStatus>,
}

impl Observed {
    fn run(&self, id: &str) -> &[LoadedEntry] {
        self.runs.get(id).map_or(&[][..], Vec::as_slice)
    }

    fn emitted(&self, id: &str) -> usize {
        self.emits.get(id).copied().unwrap_or(0)
    }

    fn absorb(
        &mut self,
        reading: Reading,
        instances: &BTreeMap<String, Instance>,
    ) -> Result<Fresh, Violation> {
        let mut fresh = Fresh::default();
        for (id, run) in reading.runs {
            let seen = self.reported.entry(id.clone()).or_default();
            for (index, entry) in run.iter().enumerate().skip(*seen) {
                fresh.journal.push(format!("instance={id} idx={index} kind={}", entry_kind(entry)));
            }
            *seen = run.len();
            self.runs.insert(id, run);
        }
        for (port, bytes) in reading.datagrams {
            *self.effects.entry(port).or_default() += 1;
            fresh.effects.push(format!("port={port} bytes={bytes}"));
        }
        for action in &reading.actions {
            let id = emitting_instance(action, instances)?;
            fresh.emits.push(format!("instance={id}"));
            *self.emits.entry(id).or_default() += 1;
        }
        for (id, instance) in instances {
            let Some((_, status)) =
                reading.terminal_rows.iter().find(|(key, _)| *key == instance.correlation)
            else {
                continue;
            };
            if self.terminals.insert(id.clone(), status.clone()).is_none() {
                fresh.terminals.push(format!("instance={id} status={}", status_text(status)));
            }
        }
        Ok(fresh)
    }

    /// Datagrams delivered on each of the shape's ports, in port order.
    fn effects_of(&self, shape: &Shape) -> Vec<usize> {
        shape.ports().iter().map(|port| self.effects.get(port).copied().unwrap_or(0)).collect()
    }

    /// The instance's execution as observed.
    ///
    /// `discount` removes what an engine that died before its journal recorded the step
    /// delivered and emitted again in its successor.
    fn record(&self, id: &str, instance: &Instance, discount: bool) -> InstanceRecord {
        let effects = self.effects_of(&instance.spec.shape);
        let (effects, emits) = if discount {
            (
                instance.discount_effects(effects),
                self.emitted(id).saturating_sub(instance.lost_emits),
            )
        } else {
            (effects, self.emitted(id))
        };
        InstanceRecord {
            journal: self.run(id).to_vec(),
            effects,
            emits,
            terminal: self.terminals.get(id).cloned(),
        }
    }
}

/// The fault-free, restart-free execution the rows also run on.
struct Reference {
    stack: Stack,
    seen: Observed,
}

/// The terminal rows the world has seen published, from the subscription it opens at build and
/// keeps across every engine restart (DST-1).
struct Published {
    events: LagAwareSubscription,
    statuses: BTreeMap<CorrelationKey, WorkflowStatus>,
}

impl Published {
    /// Fold every event the store has fanned out since the last drain: every `WorkflowTerminal`
    /// row ever published for an instance carries the one status.
    fn drain(&mut self) -> Result<(), String> {
        while let Some(Some(event)) = self.events.next().now_or_never() {
            match event {
                SubscriptionEvent::Row(ObservationRow::WorkflowTerminal {
                    correlation,
                    status,
                }) => {
                    let first =
                        self.statuses.entry(correlation.clone()).or_insert_with(|| status.clone());
                    if *first != status {
                        return Err(format!(
                            "{correlation:?}: rows published with two statuses, {} then {}",
                            status_text(first),
                            status_text(&status)
                        ));
                    }
                }
                SubscriptionEvent::Row(_) => {}
                SubscriptionEvent::Lagged { missed } => {
                    return Err(format!("the terminal-row subscription lagged by {missed} rows"));
                }
            }
        }
        Ok(())
    }
}

/// A refused write of the engine's terminal row.
fn refused_row_write() -> ObservationStoreError {
    ObservationStoreError::Unreachable { peer: ROW_STORE_PEER.to_owned() }
}

/// The faults the world has armed and the heal has not cleared.
#[derive(Default)]
struct Armed {
    /// The journal's fsync failure.
    journal: bool,
    /// Row-write refusals queued for the engine's terminal row.
    row_writes: bool,
}

pub(crate) struct WorkflowWorld<R> {
    scenario: PhantomData<fn(&R)>,
    live: Stack,
    reference: Option<Reference>,
    entropy_seed: u64,
    instances: BTreeMap<String, Instance>,
    /// The faults armed and not yet cleared by the heal.
    armed: Armed,
    /// The `heal` row ran: refused starts and unpublished terminals are re-issued from here, as
    /// the lifecycle reconciler's resync pass does.
    healed: bool,
    /// The durable journal length of each instance when the fault armed.
    armed_lens: BTreeMap<String, usize>,
    /// A failing append may land (the journal store was built with a landing seed).
    landing: bool,
    signal_arrived: bool,
    published: Published,
    // Observed at the last settle.
    seen: Observed,
}

impl<R: WorkflowRows> WorkflowWorld<R> {
    async fn build<D: DrawSet>(
        plan: &WorkflowPlan<D, R>,
        reference: bool,
    ) -> Result<Self, Violation> {
        let ports: BTreeSet<u16> = plan.row.iter().flat_map(R::ports).collect();
        let entropy_seed = plan.draws.entropy_seed();
        let landing_seed = plan.draws.journal_landing_seed();
        let live = Stack::build(landing_seed, &ports, entropy_seed).await?;
        let reference = if reference {
            Some(Reference {
                stack: Stack::build(None, &ports, entropy_seed).await?,
                seen: Observed::default(),
            })
        } else {
            None
        };
        let events = live
            .obs
            .subscribe_all_events()
            .await
            .map_err(|error| violation(format!("subscribe to terminal rows: {error:?}")))?;
        Ok(Self {
            scenario: PhantomData,
            live,
            reference,
            entropy_seed,
            instances: BTreeMap::new(),
            armed: Armed::default(),
            healed: false,
            armed_lens: BTreeMap::new(),
            landing: landing_seed.is_some(),
            signal_arrived: false,
            published: Published { events, statuses: BTreeMap::new() },
            seen: Observed::default(),
        })
    }

    /// Whether the instance reached a durable `Terminal` or a published row.
    fn is_finished(&self, id: &str) -> bool {
        self.seen.terminals.contains_key(id) || has_terminal(self.seen.run(id))
    }

    /// The clock step: fine while a duration-gated instance no fault or restart disturbed is
    /// still retrying.
    fn step(&self) -> Duration {
        let retrying = !self.armed.journal
            && self.instances.iter().any(|(id, instance)| {
                matches!(instance.spec.shape, Shape::PerStepDuration { .. })
                    && !instance.disturbed
                    && !self.is_finished(id)
            });
        if retrying { RETRY_STEP } else { CLOCK_STEP }
    }

    /// Journal-armed time passes for every unfinished instance.
    fn mark_armed_time(&mut self) {
        for (id, instance) in &mut self.instances {
            let finished = self.seen.terminals.contains_key(id) || has_terminal(self.seen.run(id));
            instance.disturbed |= !finished;
        }
    }

    /// Read the owners' effects after a settle and record what is new.
    async fn observe(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let known: Vec<(String, WorkflowId)> = self
            .instances
            .iter()
            .map(|(id, instance)| (id.clone(), instance.workflow_id.clone()))
            .collect();
        let reading = self.live.read(&known, self.armed.journal).await?;
        let fresh = self.seen.absorb(reading, &self.instances)?;
        for detail in fresh.journal {
            trace.scenario("journal", detail);
        }
        for detail in fresh.effects {
            trace.scenario("effect", detail);
        }
        for (id, instance) in &mut self.instances {
            let drives = instance.attempts.load(Ordering::SeqCst);
            if drives != instance.reported_drives {
                instance.reported_drives = drives;
                trace.scenario("drive", format!("instance={id} n={drives}"));
            }
        }
        for detail in fresh.emits {
            trace.scenario("emit", detail);
        }
        for detail in fresh.terminals {
            trace.scenario("terminal-row", detail);
        }
        self.note_terminals(trace);
        self.published.drain().map_err(violation)?;
        if let Some(reference) = &mut self.reference {
            let reading = reference.stack.read(&known, false).await?;
            reference.seen.absorb(reading, &self.instances)?;
        }
        Ok(())
    }

    /// Record the outcomes of a `Terminal` the journal now holds: one that landed although its
    /// append failed, and one whose row write failed, leaving the instance unpublished.
    fn note_terminals(&mut self, trace: &mut Trace) {
        let live = self.live.engine.live_instances();
        for (id, instance) in &mut self.instances {
            let run = self.seen.run(id);
            if !has_terminal(run) {
                // The body ended, so its `Terminal` append is failing under the armed journal,
                // and the journal read around the fault holds no such entry.
                if self.armed.journal
                    && !instance.reported.landing_absent
                    && instance.body_ended(run)
                {
                    instance.reported.landing_absent = true;
                    trace.scenario("journal-landed", format!("instance={id} kind=Terminal no"));
                }
                continue;
            }
            if !instance.reported.terminal_durable {
                instance.reported.terminal_durable = true;
                if self.armed.journal {
                    trace.scenario("journal-landed", format!("instance={id} kind=Terminal yes"));
                }
            }
            let published = self.seen.terminals.contains_key(id);
            if !published && !live.contains(&instance.correlation) && !instance.reported.unpublished
            {
                instance.reported.unpublished = true;
                trace.scenario("unpublished", format!("instance={id}"));
            }
        }
    }

    /// Observe, then re-issue what the heal left stalled and observe what that did.
    async fn converge(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        self.observe(trace).await?;
        if self.resync(trace).await? {
            settle().await;
            self.observe(trace).await?;
        }
        Ok(())
    }

    /// After the heal, `start` again every instance the armed journal refused and every instance
    /// whose durable `Terminal` has no row and no live task (the lifecycle reconciler re-emits
    /// `StartWorkflow` for both). Whether anything was re-issued.
    async fn resync(&mut self, trace: &mut Trace) -> Result<bool, Violation> {
        if !self.healed || self.armed.journal {
            return Ok(false);
        }
        let live = self.live.engine.live_instances();
        let stalled: Vec<String> = self
            .instances
            .iter()
            .filter(|(id, instance)| {
                let unpublished = has_terminal(self.seen.run(id))
                    && !self.seen.terminals.contains_key(*id)
                    && !live.contains(&instance.correlation);
                instance.deferred || unpublished
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &stalled {
            self.issue_start(id, false, trace).await?;
        }
        Ok(!stalled.is_empty())
    }

    /// `WorkflowEngine::start` for the instance. While the journal fault is armed the engine's
    /// journal load fails and `start` returns the error to its caller; the owner re-issues it
    /// after the heal.
    async fn issue_start(
        &mut self,
        id: &str,
        racing_duplicate: bool,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        let Some(instance) = self.instances.get_mut(id) else {
            unreachable!("a start is issued for a started instance")
        };
        // A first start is raced by a second `start` of the same instance on the paused runtime
        // (DST-6): the engine claims the instance before it loads the journal, so the second
        // finds the claim and is a no-op. A re-issued start is single: on an instance whose
        // `Terminal` is already durable a second one would publish its row a second time.
        let (first, second) = futures::future::join(
            self.live.start(instance, Arc::clone(&instance.attempts)),
            async {
                if racing_duplicate {
                    self.live.start(instance, Arc::clone(&instance.attempts)).await
                } else {
                    Ok(())
                }
            },
        )
        .await;
        match first.and(second) {
            Ok(()) => {
                instance.deferred = false;
                Ok(())
            }
            Err(WorkflowEngineError::LoadJournal(_)) if self.armed.journal => {
                instance.deferred = true;
                instance.disturbed = true;
                trace.scenario("start-refused", format!("instance={id}"));
                Ok(())
            }
            Err(error) => Err(violation(format!("start {id}: {error:?}"))),
        }
    }

    async fn start_workflow(
        &mut self,
        instance: &InstanceSpec,
        trace: &mut Trace,
    ) -> Result<(), Violation> {
        let correlation = CorrelationKey::derive(
            &instance.id,
            &ContentHash::of(instance.shape.spec().name.as_str().as_bytes()),
            "start-workflow",
        );
        let started = Instance::new(instance.clone(), correlation, workflow_id(&instance.id)?);
        trace.scenario(
            "start",
            format!("instance={} shape={}", instance.id, instance.shape.describe()),
        );
        if let Some(reference) = &self.reference {
            reference.stack.start(&started, Arc::default()).await.map_err(|error| {
                violation(format!("start {} on the reference: {error:?}", instance.id))
            })?;
        }
        self.instances.insert(instance.id.clone(), started);
        self.issue_start(&instance.id, true, trace).await
    }

    /// Write the signal row. The write is the scenario's stimulus, not the owner's: it must not
    /// consume a row-write refusal queued for the engine's terminal row, so a write a queued
    /// refusal ate is repeated until one lands and the refusals it ate are queued again.
    async fn write_signal(&mut self, value: &str, trace: &mut Trace) -> Result<(), Violation> {
        trace.scenario("write-signal", format!("value={value}"));
        self.signal_arrived = true;
        let write = || ObservationWrite::Signal {
            key: ProvisionRecordWithSignalEmit::signal_key(),
            value: SignalValue::new(value),
        };
        let mut eaten = 0_usize;
        loop {
            match self.live.obs.write(write()).await {
                Ok(()) => break,
                Err(ObservationStoreError::Unreachable { .. }) if self.armed.row_writes => {
                    eaten += 1;
                }
                Err(error) => return Err(violation(format!("write signal: {error:?}"))),
            }
        }
        for _ in 0..eaten {
            self.live.obs.inject_write_failure(refused_row_write());
        }
        if let Some(reference) = &self.reference {
            reference
                .stack
                .obs
                .write(write())
                .await
                .map_err(|error| violation(format!("write reference signal: {error:?}")))?;
        }
        Ok(())
    }

    fn arm_fsync_failure(&mut self) {
        if !self.armed.journal {
            self.armed_lens =
                self.seen.runs.iter().map(|(id, run)| (id.clone(), run.len())).collect();
            self.armed.journal = true;
        }
        self.live.journal.inject_fsync_failure();
    }

    fn arm_row_write_failures(&mut self, count: u32) {
        for _ in 0..count {
            self.live.obs.inject_write_failure(refused_row_write());
        }
        self.armed.row_writes = true;
    }

    async fn restart_engine(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        // What the dying engine did that its journal never recorded is lost with it: a step's
        // effect and an emitted action fire again in the successor, and a drive in flight, or one
        // whose re-drive record was waiting on the armed journal, is driven again.
        for (id, instance) in &mut self.instances {
            let run = self.seen.run(id);
            if has_terminal(run) {
                continue;
            }
            let recorded_steps = count_kind(run, "RunResult");
            for (index, port) in instance.spec.shape.ports().into_iter().enumerate() {
                let delivered = self.seen.effects.get(&port).copied().unwrap_or(0);
                if index >= recorded_steps && delivered > instance.lost_effects[index] {
                    instance.lost_effects[index] += 1;
                }
            }
            let recorded_emits = count_kind(run, "ActionEmitted");
            if self.seen.emitted(id) > recorded_emits + instance.lost_emits {
                instance.lost_emits += 1;
            }
            // A drive is lost only when it is provably unrecorded: more drives began than the
            // journal's `RetryAttempted` entries and the drives already counted lost explain.
            let recorded_drives = count_kind(run, "RetryAttempted") + instance.lost_drives;
            if instance.spec.shape.is_retrying()
                && instance.attempts.load(Ordering::SeqCst) > recorded_drives
            {
                instance.lost_drives += 1;
            }
            instance.disturbed = true;
        }
        // Replacing the engine drops the old one and its task set: the process died.
        self.live.replace_engine(self.entropy_seed).await;
        settle().await;
        trace.scenario("engine-restarted", "");
        let unfinished: Vec<String> = self
            .instances
            .keys()
            .filter(|id| !self.seen.terminals.contains_key(*id))
            .cloned()
            .collect();
        for id in unfinished {
            self.issue_start(&id, false, trace).await?;
        }
        Ok(())
    }

    fn check_instance_safety(&self, id: &str, instance: &Instance) -> Result<(), Violation> {
        let run = self.seen.run(id);
        check_journal_structure(id, run).map_err(violation)?;
        let retries = count_kind(run, "RetryAttempted");
        check_drives_follow_retries(
            id,
            instance.attempts.load(Ordering::SeqCst),
            retries + instance.lost_drives,
        )
        .map_err(violation)?;
        check_emit_safety(
            id,
            self.seen.emitted(id),
            instance.spec.shape.emits() + instance.lost_emits,
            self.signal_arrived,
        )
        .map_err(violation)?;
        let effects = instance.discount_effects(self.seen.effects_of(&instance.spec.shape));
        check_effects_once(id, &effects).map_err(violation)?;
        let Some(reference) = &self.reference else { return Ok(()) };
        check_journal_agrees(id, run, reference.seen.run(id)).map_err(violation)
    }

    /// The terminal-publication contract of ADR-0403 and ADR-0404 as the instance's journal, row
    /// and claim show it.
    fn check_terminal_publication(&self, id: &str, instance: &Instance) -> Result<(), Violation> {
        let run = self.seen.run(id);
        if let Some(row) = self.seen.terminals.get(id) {
            check_row_equals_journal(id, run, row).map_err(violation)?;
        }
        if let Some(status) = journal_terminal(run) {
            check_decided_by_the_body(id, status, &instance.spec.shape).map_err(violation)?;
        }
        let held = self.live.engine.live_instances().contains(&instance.correlation);
        if !has_terminal(run) && !instance.deferred && !held {
            return Err(violation(format!(
                "{id}: the instance holds no claim and its journal holds no Terminal"
            )));
        }
        Ok(())
    }

    /// With landing off, a failing append never lands: nothing is appended while the fault is
    /// armed, so no step is recorded and no `Terminal` appears under it.
    fn check_nothing_appended_while_armed(&self) -> Result<(), Violation> {
        if !self.armed.journal || self.landing {
            return Ok(());
        }
        for id in self.instances.keys() {
            let entries = self.seen.run(id).len();
            let durable = self.armed_lens.get(id).copied().unwrap_or(0);
            if entries > durable {
                return Err(violation(format!(
                    "{id}: {entries} journal entries under an armed fsync failure, {durable} were \
                     durable when it armed"
                )));
            }
        }
        Ok(())
    }

    fn check_instance_liveness(&self, id: &str, instance: &Instance) -> Result<(), Violation> {
        let run = self.seen.run(id);
        let Some(status) = self.seen.terminals.get(id) else {
            return Err(violation(format!("{id}: no terminal row yet")));
        };
        check_one_terminal_and_row(id, run, status).map_err(violation)?;
        let shape = &instance.spec.shape;
        if let Some(expected) = shape.expected_redrives() {
            let retries = count_kind(run, "RetryAttempted");
            let drives = instance.attempts.load(Ordering::SeqCst);
            if let Shape::PerStepDuration { max_attempts, .. } = shape
                && instance.disturbed
            {
                return check_window_ledger(id, status, drives, retries, *max_attempts)
                    .map_err(violation);
            }
            let exact = expected as usize + 1;
            let ledger_drives = if drives > exact && drives <= exact + instance.lost_drives {
                exact
            } else {
                drives
            };
            return check_retry_ledger(id, status, ledger_drives, retries, expected as usize)
                .map_err(violation);
        }
        if !matches!(status, WorkflowStatus::Completed { .. }) {
            return Err(violation(format!("{id}: terminal {}", status_text(status))));
        }
        let emitted = self.seen.emitted(id).saturating_sub(instance.lost_emits);
        check_emit_liveness(id, emitted, shape.emits()).map_err(violation)?;
        let Some(reference) = &self.reference else {
            check_expected_kinds(id, run, shape).map_err(violation)?;
            let effects = instance.discount_effects(self.seen.effects_of(shape));
            return check_effects_once_each(id, &effects).map_err(violation);
        };
        check_replay_equivalence(
            id,
            &self.seen.record(id, instance, true),
            &reference.seen.record(id, instance, false),
        )
        .map_err(violation)
    }
}

impl<R: WorkflowRows> TimelineWorld for WorkflowWorld<R> {
    type Row = R;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = HEAL_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;

    /// A plan holding a journal fault row adds the retry cap an append parked under the fault
    /// needs to settle after the heal.
    fn liveness_bound_ticks(rows: &[R]) -> u64 {
        let journal =
            rows.iter().any(|row| row.fault_class() == Some(FaultClass::JournalFsyncFailure));
        LIVENESS_BOUND_TICKS + if journal { JOURNAL_RETRY_TICKS } else { 0 }
    }

    fn op(row: &R) -> &'static str {
        row.op()
    }

    fn fault_class(row: &R) -> Option<FaultClass> {
        row.fault_class()
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        let mut left = delta;
        while !left.is_zero() {
            if self.armed.journal {
                self.mark_armed_time();
            }
            let step = left.min(self.step());
            self.live.clock.tick(step);
            if let Some(reference) = &self.reference {
                reference.stack.clock.tick(step);
            }
            settle().await;
            trace.advance(step);
            left = left.saturating_sub(step);
            self.converge(trace).await?;
        }
        Ok(())
    }

    /// The `heal` row clears every fault that remains: the journal's fsync failure and the
    /// queued row-write refusals.
    async fn heal(
        &mut self,
        remaining: &[FaultClass],
        _trace: &mut Trace,
    ) -> Result<(), Violation> {
        if remaining.contains(&FaultClass::JournalFsyncFailure) {
            self.live.journal.clear_fsync_failure();
            self.armed.journal = false;
        }
        if remaining.contains(&FaultClass::ObservationWriteFailure) {
            self.live.obs.clear_write_failures();
            self.armed.row_writes = false;
        }
        self.healed = true;
        Ok(())
    }

    async fn apply(&mut self, row: &R, trace: &mut Trace) -> Result<(), Violation> {
        row.apply(self, trace).await?;
        settle().await;
        self.converge(trace).await
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        for (id, instance) in &self.instances {
            self.check_instance_safety(id, instance)?;
            self.check_terminal_publication(id, instance)?;
        }
        self.check_nothing_appended_while_armed()
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        for (id, instance) in &self.instances {
            self.check_instance_liveness(id, instance)?;
        }
        Ok(())
    }

    async fn final_state(&mut self) -> String {
        let mut parts = Vec::new();
        for (id, run) in &self.seen.runs {
            let terminal =
                self.seen.terminals.get(id).map_or_else(|| "none".to_owned(), status_text);
            let retrying =
                self.instances.get(id).filter(|instance| instance.spec.shape.is_retrying());
            parts.push(retrying.map_or_else(
                || format!("{id}=[{}] terminal={terminal}", kinds(run).join(",")),
                |instance| {
                    format!(
                        "{id} drives={} retries={} terminal={terminal}",
                        instance.attempts.load(Ordering::SeqCst),
                        count_kind(run, "RetryAttempted")
                    )
                },
            ));
        }
        parts.join(";")
    }
}

/// A workflow scenario of kind `K` on the timeline driver.
pub(crate) struct WorkflowScenario<K>(PhantomData<K>);

impl<K: WorkflowKind> TimelineScenario for WorkflowScenario<K>
where
    WorkflowPlan<K::Draws, K::Row>: Into<Body>,
{
    type Plan = WorkflowPlan<K::Draws, K::Row>;
    type World = WorkflowWorld<K::Row>;

    fn plan(seed: RootSeed) -> WorkflowPlan<K::Draws, K::Row> {
        let mut schedule = seed.stream(K::INVARIANT, StreamKind::Schedule);
        let mut workload = seed.stream(K::INVARIANT, StreamKind::Workload);
        let mut ids = seed.stream(K::INVARIANT, StreamKind::Ids);
        let mut faults = seed.stream(K::INVARIANT, StreamKind::Faults);
        let run = RunDraws::draw(&mut schedule, &mut workload, &mut ids);
        let draws = K::draws(run, &mut faults);
        let first_port = 9_000 + 16 * workload.gen_range(0_u16..1_000);
        let mut planner = Draws {
            schedule,
            workload,
            ids,
            faults,
            next_port: first_port,
            taken: BTreeSet::new(),
            grid_ms: K::GRID_MS,
        };
        let rows = K::plan_rows(&mut planner);
        TimelineFile::planned(K::INVARIANT, seed, draws, rows)
    }

    fn execute(plan: &WorkflowPlan<K::Draws, K::Row>) -> impl Future<Output = Execution> {
        run_world(
            K::INVARIANT.as_canonical(),
            WorkflowWorld::<K::Row>::build(plan, K::REFERENCE),
            &plan.row,
        )
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use overdrive_core::workflow::SignalKey;
    use proptest::prelude::*;

    use super::*;

    fn started() -> LoadedEntry {
        let digest = ContentHash::of(b"spec");
        LoadedEntry::Command(JournalCommand::Started { spec_digest: digest, input_digest: digest })
    }

    fn run_result(name: &str, bytes: &[u8]) -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::RunResult {
            name: name.to_owned(),
            result_digest: ContentHash::of(bytes),
            result_bytes: bytes.to_vec(),
        })
    }

    fn sleep_armed(deadline_s: u64) -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::SleepArmed {
            deadline_unix: Duration::from_secs(deadline_s),
        })
    }

    fn signal_key(name: &str) -> SignalKey {
        SignalKey::new(name).expect("valid signal key")
    }

    fn signal_awaited(key: &SignalKey) -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::SignalAwaited { signal_key: key.clone() })
    }

    fn signal_seen(key: &SignalKey) -> LoadedEntry {
        LoadedEntry::Notification(JournalNotification::SignalSeen {
            signal_key: key.clone(),
            value_digest: ContentHash::of(b"v"),
            value: SignalValue::new("v"),
        })
    }

    fn action_emitted() -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::ActionEmitted { action_digest: ContentHash::of(b"a") })
    }

    fn terminal() -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::Terminal {
            status: WorkflowStatus::Completed { output: Vec::new() },
        })
    }

    fn record(journal: Vec<LoadedEntry>) -> InstanceRecord {
        InstanceRecord {
            journal,
            effects: vec![1],
            emits: 0,
            terminal: Some(WorkflowStatus::Completed { output: Vec::new() }),
        }
    }

    fn provision_journal() -> Vec<LoadedEntry> {
        vec![started(), run_result("provision-write", b"ok"), terminal()]
    }

    fn signal_journal(awaited: &SignalKey, seen: &SignalKey) -> Vec<LoadedEntry> {
        vec![started(), signal_awaited(awaited), signal_seen(seen), action_emitted(), terminal()]
    }

    fn budget_exhausted() -> WorkflowStatus {
        WorkflowStatus::Failed { terminal: TerminalError::budget_exhausted("spent") }
    }

    /// `Started`, `n` distinct step results, `Terminal`.
    fn stepped_journal(payloads: &[Vec<u8>]) -> Vec<LoadedEntry> {
        let mut journal = vec![started()];
        journal
            .extend(payloads.iter().enumerate().map(|(i, p)| run_result(&format!("step-{i}"), p)));
        journal.push(terminal());
        journal
    }

    // ---- check_replay_equivalence ----

    #[test]
    fn a_restart_free_execution_is_equivalent_to_itself() {
        let reference = record(provision_journal());
        assert_eq!(check_replay_equivalence("i", &reference.clone(), &reference), Ok(()));
    }

    #[test]
    fn a_resumed_run_with_started_dropped_from_index_0_diverges() {
        let reference = record(provision_journal());
        let observed = record(vec![run_result("provision-write", b"ok"), terminal()]);
        let cause = check_replay_equivalence("i", &observed, &reference)
            .expect_err("a journal without Started at index 0 must be rejected");
        assert!(cause.contains("journal kinds"), "{cause}");
    }

    #[test]
    fn a_diverging_kind_sequence_is_rejected() {
        let reference = record(provision_journal());
        let observed = record(vec![
            started(),
            run_result("provision-write", b"ok"),
            run_result("extra", b"x"),
            terminal(),
        ]);
        let cause = check_replay_equivalence("i", &observed, &reference)
            .expect_err("an extra command must be rejected");
        assert!(cause.contains("a restart-free execution records"), "{cause}");
    }

    #[test]
    fn a_differing_run_result_payload_is_rejected() {
        let reference = record(provision_journal());
        let observed =
            record(vec![started(), run_result("provision-write", b"different"), terminal()]);
        let cause = check_replay_equivalence("i", &observed, &reference)
            .expect_err("a re-run step with a different result must be rejected");
        assert!(cause.contains("the recorded step differs"), "{cause}");
    }

    #[test]
    fn a_rearmed_sleep_deadline_is_rejected_against_a_replayed_one() {
        let reference = record(vec![started(), sleep_armed(30), terminal()]);
        let observed = record(vec![started(), sleep_armed(45), terminal()]);
        let cause = check_replay_equivalence("i", &observed, &reference)
            .expect_err("a re-armed sleep deadline must be rejected");
        assert!(cause.contains("the sleep deadline is"), "{cause}");
    }

    #[test]
    fn a_notification_keyed_to_another_signal_is_rejected() {
        // The recorded SignalSeen cannot be resolved by the awaited key: the kinds agree and the
        // entry itself differs.
        let awaited = signal_key("provision-signal");
        let other = signal_key("unrelated-signal");
        let reference = record(signal_journal(&awaited, &awaited));
        let observed = record(signal_journal(&awaited, &other));
        assert!(check_replay_equivalence("i", &observed, &reference).is_err());
    }

    #[test]
    fn a_notification_consumed_as_a_command_changes_the_kind_sequence() {
        let key = signal_key("provision-signal");
        let reference = record(signal_journal(&key, &key));
        let observed = record(vec![
            started(),
            signal_awaited(&key),
            action_emitted(),
            action_emitted(),
            terminal(),
        ]);
        assert!(check_replay_equivalence("i", &observed, &reference).is_err());
    }

    #[test]
    fn an_interleaved_notification_off_the_command_walk_is_accepted() {
        let key = signal_key("provision-signal");
        let reference = record(signal_journal(&key, &key));
        assert_eq!(check_replay_equivalence("i", &reference.clone(), &reference), Ok(()));
    }

    #[test]
    fn differing_effects_are_rejected() {
        let reference = record(provision_journal());
        let mut doubled = reference.clone();
        doubled.effects = vec![2];
        let cause = check_replay_equivalence("i", &doubled, &reference).expect_err("effects");
        assert!(cause.contains("effects per port"), "{cause}");
    }

    #[test]
    fn differing_emits_are_rejected() {
        let reference = record(provision_journal());
        let mut emitted = reference.clone();
        emitted.emits = 1;
        let cause = check_replay_equivalence("i", &emitted, &reference).expect_err("emits");
        assert!(cause.contains("actions emitted"), "{cause}");
    }

    #[test]
    fn a_differing_terminal_is_rejected() {
        let reference = record(provision_journal());
        let mut failed = reference.clone();
        failed.terminal = Some(budget_exhausted());
        let cause = check_replay_equivalence("i", &failed, &reference).expect_err("terminal");
        assert!(cause.contains("terminal"), "{cause}");

        let mut unfinished = reference.clone();
        unfinished.terminal = None;
        assert!(check_replay_equivalence("i", &unfinished, &reference).is_err());
    }

    proptest! {
        #[test]
        fn identical_journals_are_equivalent_and_any_changed_step_is_not(
            payloads in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..8), 1..6),
            which in any::<prop::sample::Index>(),
        ) {
            let reference = record(stepped_journal(&payloads));
            prop_assert_eq!(check_replay_equivalence("i", &reference.clone(), &reference), Ok(()));

            let mut changed = payloads;
            let index = which.index(changed.len());
            changed[index].push(0xFF);
            let observed = record(stepped_journal(&changed));
            prop_assert!(check_replay_equivalence("i", &observed, &reference).is_err());
        }
    }

    // ---- check_journal_agrees ----

    #[test]
    fn a_journal_ahead_of_the_reference_agrees_over_the_shared_prefix() {
        let full = provision_journal();
        assert_eq!(check_journal_agrees("i", &full, &full[..2]), Ok(()));
        assert_eq!(check_journal_agrees("i", &full[..1], &full), Ok(()));
        assert_eq!(check_journal_agrees("i", &full, &full), Ok(()));
    }

    #[test]
    fn an_entry_recorded_differently_is_rejected() {
        let reference = provision_journal();
        let observed = vec![started(), run_result("provision-write", b"different")];
        let cause = check_journal_agrees("i", &observed, &reference)
            .expect_err("a differing recorded step must be rejected");
        assert!(cause.contains("entry 1"), "{cause}");
    }

    #[test]
    fn a_rearmed_deadline_in_a_journal_ahead_of_the_reference_is_rejected() {
        let reference = vec![started(), sleep_armed(30)];
        let observed = vec![started(), sleep_armed(45), terminal()];
        let cause = check_journal_agrees("i", &observed, &reference).expect_err("deadline");
        assert!(cause.contains("the sleep deadline is"), "{cause}");
    }

    #[test]
    fn a_dropped_started_is_rejected_by_agreement() {
        let reference = provision_journal();
        let observed = vec![run_result("provision-write", b"ok"), terminal()];
        assert!(check_journal_agrees("i", &observed, &reference).is_err());
    }

    proptest! {
        #[test]
        fn any_prefix_agrees_and_a_changed_entry_within_it_does_not(
            payloads in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..8), 1..6),
            cut in any::<prop::sample::Index>(),
        ) {
            let reference = stepped_journal(&payloads);
            let len = cut.index(reference.len()) + 1;
            prop_assert_eq!(check_journal_agrees("i", &reference[..len], &reference), Ok(()));

            let mut changed = payloads;
            changed[0].push(0xFF);
            let observed = stepped_journal(&changed);
            prop_assert!(check_journal_agrees("i", &observed[..len.max(2)], &reference).is_err());
        }
    }

    // ---- check_effects_once ----

    #[test]
    fn at_most_one_datagram_per_port_is_accepted() {
        assert_eq!(check_effects_once("i", &[1, 0, 1]), Ok(()));
        assert_eq!(check_effects_once("i", &[]), Ok(()));
    }

    #[test]
    fn a_double_effect_is_rejected() {
        let cause = check_effects_once("i", &[1, 2]).expect_err("a port fired twice");
        assert!(cause.contains("at most one datagram each"), "{cause}");
    }

    proptest! {
        #[test]
        fn effects_are_once_exactly_when_no_port_exceeds_one(
            effects in prop::collection::vec(0usize..4, 0..5),
        ) {
            prop_assert_eq!(check_effects_once("i", &effects).is_ok(), effects.iter().all(|n| *n <= 1));
        }
    }

    // ---- check_journal_structure ----

    #[test]
    fn a_well_formed_journal_and_its_prefixes_are_accepted() {
        let full = provision_journal();
        assert_eq!(check_journal_structure("i", &full), Ok(()));
        assert_eq!(check_journal_structure("i", &full[..2]), Ok(()));
        assert_eq!(check_journal_structure("i", &[]), Ok(()));
    }

    #[test]
    fn a_journal_not_opening_with_started_is_rejected() {
        let cause =
            check_journal_structure("i", &[run_result("provision-write", b"ok"), terminal()])
                .expect_err("Started must be at index 0");
        assert!(cause.contains("journal opens with RunResult"), "{cause}");
    }

    #[test]
    fn a_second_started_is_rejected() {
        let cause = check_journal_structure("i", &[started(), run_result("s", b"ok"), started()])
            .expect_err("two Started entries");
        assert!(cause.contains("2 Started"), "{cause}");
    }

    #[test]
    fn a_second_terminal_is_rejected() {
        let cause = check_journal_structure("i", &[started(), terminal(), terminal()])
            .expect_err("two Terminal entries");
        assert!(cause.contains("2 Terminal"), "{cause}");
    }

    #[test]
    fn an_entry_appended_past_the_terminal_is_rejected() {
        let cause = check_journal_structure("i", &[started(), terminal(), run_result("s", b"ok")])
            .expect_err("entries after the terminal");
        assert!(cause.contains("appended past the terminal"), "{cause}");
    }

    // ---- check_drives_follow_retries ----

    #[test]
    fn drives_up_to_one_more_than_the_recorded_retries_are_accepted() {
        assert_eq!(check_drives_follow_retries("i", 1, 0), Ok(()));
        assert_eq!(check_drives_follow_retries("i", 3, 2), Ok(()));
        assert_eq!(check_drives_follow_retries("i", 0, 0), Ok(()));
    }

    #[test]
    fn a_drive_with_no_recorded_retry_behind_it_is_rejected() {
        let cause = check_drives_follow_retries("i", 2, 0).expect_err("a redrive without a retry");
        assert!(cause.contains("2 drives after 0 recorded retries"), "{cause}");
        assert!(check_drives_follow_retries("i", 4, 2).is_err());
    }

    proptest! {
        #[test]
        fn drives_follow_retries_exactly_when_at_most_retries_plus_one(
            drives in 0usize..20,
            retries in 0usize..20,
        ) {
            prop_assert_eq!(
                check_drives_follow_retries("i", drives, retries).is_ok(),
                drives <= retries + 1,
            );
        }
    }

    // ---- check_emit_safety / check_emit_liveness ----

    #[test]
    fn an_emit_after_the_signal_within_the_allowance_is_accepted() {
        assert_eq!(check_emit_safety("i", 1, 1, true), Ok(()));
        assert_eq!(check_emit_safety("i", 0, 1, false), Ok(()));
        assert_eq!(check_emit_safety("i", 0, 0, false), Ok(()));
    }

    #[test]
    fn an_emit_before_the_signal_arrived_is_rejected() {
        let cause = check_emit_safety("i", 1, 1, false).expect_err("emit before the signal");
        assert!(cause.contains("before the signal arrived"), "{cause}");
    }

    #[test]
    fn a_double_emit_is_rejected() {
        let cause = check_emit_safety("i", 2, 1, true).expect_err("two emits, one allowed");
        assert!(cause.contains("at most 1"), "{cause}");
        assert!(check_emit_safety("i", 1, 0, true).is_err());
    }

    #[test]
    fn exactly_the_expected_emits_satisfy_liveness() {
        assert_eq!(check_emit_liveness("i", 1, 1), Ok(()));
        assert_eq!(check_emit_liveness("i", 0, 0), Ok(()));
    }

    #[test]
    fn a_missing_or_extra_emit_fails_liveness() {
        let cause = check_emit_liveness("i", 0, 1).expect_err("missing emit");
        assert!(cause.contains("expected 1"), "{cause}");
        assert!(check_emit_liveness("i", 2, 1).is_err());
    }

    proptest! {
        #[test]
        fn emit_safety_and_liveness_match_their_definitions(
            emitted in 0usize..4,
            allowed in 0usize..4,
            arrived in any::<bool>(),
        ) {
            prop_assert_eq!(
                check_emit_safety("i", emitted, allowed, arrived).is_ok(),
                emitted <= allowed && (emitted == 0 || arrived),
            );
            prop_assert_eq!(check_emit_liveness("i", emitted, allowed).is_ok(), emitted == allowed);
        }
    }

    // ---- check_retry_ledger ----

    #[test]
    fn budget_exhaustion_after_exactly_the_implied_redrives_is_accepted() {
        assert_eq!(check_retry_ledger("i", &budget_exhausted(), 4, 3, 3), Ok(()));
    }

    #[test]
    fn a_status_other_than_engine_minted_budget_exhaustion_is_rejected() {
        let completed = WorkflowStatus::Completed { output: Vec::new() };
        let cause = check_retry_ledger("i", &completed, 4, 3, 3).expect_err("completed");
        assert!(cause.contains("expected an engine-minted budget exhaustion"), "{cause}");

        let explicit = WorkflowStatus::Failed { terminal: TerminalError::explicit("no") };
        assert!(check_retry_ledger("i", &explicit, 4, 3, 3).is_err());
    }

    #[test]
    fn a_retry_count_off_by_one_is_rejected() {
        let cause = check_retry_ledger("i", &budget_exhausted(), 4, 4, 3).expect_err("one extra");
        assert!(cause.contains("recorded retries"), "{cause}");
        assert!(check_retry_ledger("i", &budget_exhausted(), 3, 2, 3).is_err());
    }

    #[test]
    fn a_drive_count_off_by_one_is_rejected() {
        assert!(check_retry_ledger("i", &budget_exhausted(), 3, 3, 3).is_err());
        assert!(check_retry_ledger("i", &budget_exhausted(), 5, 3, 3).is_err());
    }

    proptest! {
        #[test]
        fn the_ledger_holds_exactly_at_the_implied_redrives(
            expected in 0usize..40,
            retries in 0usize..45,
            drives in 0usize..45,
        ) {
            prop_assert_eq!(
                check_retry_ledger("i", &budget_exhausted(), drives, retries, expected).is_ok(),
                retries == expected && drives == expected + 1,
            );
        }
    }

    // ---- redrives_within_window ----

    fn window_policy(max_attempts: u32, max_duration: Duration) -> RunRetryPolicy {
        RunRetryPolicy { max_attempts, max_duration, ..RunRetryPolicy::default() }
    }

    #[test]
    fn an_unbounded_window_leaves_the_attempt_budget_to_decide() {
        assert_eq!(redrives_within_window(&RunRetryPolicy::default()), WORKFLOW_RETRY_BUDGET);
    }

    #[test]
    fn a_zero_window_allows_no_redrive() {
        assert_eq!(redrives_within_window(&window_policy(3, Duration::ZERO)), 0);
    }

    #[test]
    fn a_redrive_whose_window_opens_exactly_at_the_limit_is_excluded() {
        // The default backoff is 50ms, then 100ms: the second re-drive opens at a cumulative 50ms.
        assert_eq!(redrives_within_window(&window_policy(3, Duration::from_millis(50))), 1);
        assert_eq!(redrives_within_window(&window_policy(3, Duration::from_millis(51))), 2);
    }

    proptest! {
        #[test]
        fn redrives_never_exceed_the_attempt_budget_and_grow_with_the_window(
            max_attempts in 0u32..20,
            short_ms in 0u64..2_000,
            extra_ms in 0u64..2_000,
        ) {
            let short = redrives_within_window(&window_policy(max_attempts, Duration::from_millis(short_ms)));
            let long = redrives_within_window(
                &window_policy(max_attempts, Duration::from_millis(short_ms + extra_ms)),
            );
            prop_assert!(short <= long);
            prop_assert!(long <= max_attempts);
        }
    }
}
