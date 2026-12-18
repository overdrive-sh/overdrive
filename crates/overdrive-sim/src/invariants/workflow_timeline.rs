//! Seeded timeline scenarios for the workflow durability invariants.
//!
//! Replay equivalence of the provision-record family, journal write ordering under an fsync
//! failure, exactly-once effects across an engine restart, budget exhaustion and the per-step
//! retry policy.
//!
//! All five run the production `WorkflowEngine` (the journal write ordering scenario drives a raw
//! `WorkflowCtx`) over in-memory `Sim*` ports on the world's one `SimClock`. Instances are started
//! by rows; parked work (a sleep, a signal poll, a retry backoff) wakes only on driver advances,
//! and the world reads the journal, the transport inboxes, the emit channel and the observation
//! store after each settle. Nothing joins an engine task: a wait for a terminal is a heal-phase
//! liveness check.
//!
//! Safety, after every row and heal tick: no journal holds more entries of a kind than the
//! instance's shape records, no effect fires more often than the started instances record it, and
//! no instance appends past its terminal. Liveness, from the `heal` row: every started instance
//! reached the terminal its shape implies, with the journal and effect counts of a restart-free,
//! fault-free execution.

use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::FutureExt as _;
use overdrive_control_plane::journal::{
    JournalCommand, JournalNotification, JournalStore, LoadedEntry, WorkflowId,
};
use overdrive_control_plane::workflow_runtime::{
    ActionEmitReceiver, JournalCursorHandle, JournalRetryEnv, WORKFLOW_RETRY_BUDGET,
    WorkflowEngine, WorkflowRegistry,
};
use overdrive_core::id::{ContentHash, CorrelationKey, NodeId};
use overdrive_core::reconcilers::Action;
use overdrive_core::testing::workflow::{
    ProvisionRecord, ProvisionRecordWithSignalEmit, ProvisionRecordWithSleep,
};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::entropy::Entropy;
use overdrive_core::traits::observation_store::{ObservationStore, ObservationWrite};
use overdrive_core::traits::transport::Transport;
use overdrive_core::workflow::{
    JournalCursor, RunRetryPolicy, SignalValue, StepError, TerminalError, TerminalErrorKind,
    Workflow, WorkflowCtx, WorkflowName, WorkflowStart, WorkflowStatus,
};
use parking_lot::Mutex;
use rand::{Rng as _, RngCore as _};
use tokio_util::sync::CancellationToken;

use crate::RootSeed;
use crate::adapters::clock::SimClock;
use crate::adapters::entropy::SimEntropy;
use crate::adapters::journal::SimJournalStore;
use crate::adapters::observation_store::SimObservationStore;
use crate::adapters::transport::{SimInbox, SimTransport};
use crate::harness::{
    Execution, TimelineScenario, TimelineWorld, Trace, Violation, run_world, settle,
};
use crate::invariants::Invariant;
use crate::seed::StreamKind;

/// The world's node name: the host a verdict names.
const HOST: &str = "host-0";
/// One heal-phase tick.
const HEAL_TICK: Duration = Duration::from_secs(1);
/// Heal ticks the liveness check may consume: the longest drawn sleep plus the longest retry
/// chain, with slack.
const LIVENESS_BOUND_TICKS: u64 = 400;
/// The largest clock step one advance takes, so a long gap wakes chained timers in order.
const CLOCK_STEP: Duration = Duration::from_secs(1);
/// Offsets, in whole milliseconds, instances are started within.
const START_WINDOW_MS: u64 = 2_000;
/// No row is placed before this offset, so a restart can precede every start.
const FIRST_ROW_MS: u64 = 100;
/// The datagram payload the raw-context step sends.
const STEP_PAYLOAD: &[u8] = b"provision-record";

/// The shape of one workflow instance.
#[derive(Debug, Clone)]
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
    const fn label(&self) -> &'static str {
        match self {
            Self::Provision { .. } => "provision",
            Self::ProvisionSleep { .. } => "provision-sleep",
            Self::ProvisionSignal => "provision-signal",
            Self::AlwaysTransient => "always-transient",
            Self::PerStepAttempts { .. } => "per-step-attempts",
            Self::PerStepDuration { .. } => "per-step-duration",
        }
    }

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

    /// Entries of each kind a complete, restart-free, fault-free run records: the upper bound
    /// safety holds and the exact count liveness requires. Kinds not listed are not checked.
    const fn recorded(&self) -> &'static [(&'static str, usize)] {
        match self {
            Self::Provision { .. } => &[("Started", 1), ("RunResult", 1), ("Terminal", 1)],
            Self::ProvisionSleep { .. } => {
                &[("Started", 1), ("RunResult", 2), ("SleepArmed", 1), ("Terminal", 1)]
            }
            Self::ProvisionSignal => &[
                ("Started", 1),
                ("SignalAwaited", 1),
                ("SignalSeen", 1),
                ("ActionEmitted", 1),
                ("Terminal", 1),
            ],
            Self::AlwaysTransient | Self::PerStepAttempts { .. } | Self::PerStepDuration { .. } => {
                &[("Started", 1), ("Terminal", 1)]
            }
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
#[derive(Debug, Clone)]
pub(crate) struct InstanceSpec {
    id: String,
    shape: Shape,
}

/// One row of the scenario's timeline.
#[derive(Debug, Clone)]
pub(crate) enum WorkflowRow {
    /// `WorkflowEngine::start` for the instance.
    StartWorkflow { at_ms: u64, instance: InstanceSpec },
    /// Write the signal row the signal instance waits for.
    WriteSignal { at_ms: u64, value: &'static str },
    /// Drop the engine, build a successor over the same stores, and resume every unfinished
    /// instance.
    RestartEngine { at_ms: u64 },
    /// One step of a raw `WorkflowCtx` over the shared journal, on `port`.
    CtxRun { at_ms: u64, id: String, port: u16 },
    /// Arm the journal's fsync failure.
    FaultJournalFsyncFailure { at_ms: u64 },
    /// The fault phase ends.
    Heal { at_ms: u64 },
}

/// A planned run: the run-time draws and the rows.
pub(crate) struct WorkflowPlan {
    runtime_rng_seed: u64,
    entropy_seed: u64,
    /// `Some` for the scenarios whose store lands failing appends by a seeded draw.
    journal_landing_seed: Option<u64>,
    ports: BTreeSet<u16>,
    rows: Vec<WorkflowRow>,
}

/// One scenario of the family: its invariant and its planner.
pub(crate) trait WorkflowKind: 'static {
    const INVARIANT: Invariant;
    fn plan_rows(draws: &mut Draws) -> Vec<WorkflowRow>;
    /// Whether failing journal appends land by a seeded draw.
    const LANDING: bool = false;
}

/// The four seed streams a planner draws from.
pub(crate) struct Draws {
    schedule: rand_chacha::ChaCha8Rng,
    workload: rand_chacha::ChaCha8Rng,
    ids: rand_chacha::ChaCha8Rng,
    next_port: u16,
    taken: BTreeSet<String>,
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

    fn start_at(&mut self) -> u64 {
        self.schedule.gen_range(FIRST_ROW_MS..START_WINDOW_MS)
    }

    fn sleep_shape(&mut self, sleep_s: std::ops::RangeInclusive<u64>) -> Shape {
        Shape::ProvisionSleep {
            pre: self.port(),
            post: self.port(),
            sleep_s: self.workload.gen_range(sleep_s),
        }
    }
}

const SIGNAL_TOKENS: [&str; 4] =
    ["provision-signal-ready", "cert-ready", "dns-propagated", "validated"];

fn heal_after(rows: &[WorkflowRow], extra_ms: u64) -> WorkflowRow {
    let last = rows.iter().map(WorkflowRow::at_ms).max().unwrap_or(0);
    WorkflowRow::Heal { at_ms: last + extra_ms }
}

impl WorkflowRow {
    const fn at_ms(&self) -> u64 {
        match self {
            Self::StartWorkflow { at_ms, .. }
            | Self::WriteSignal { at_ms, .. }
            | Self::RestartEngine { at_ms }
            | Self::CtxRun { at_ms, .. }
            | Self::FaultJournalFsyncFailure { at_ms }
            | Self::Heal { at_ms } => *at_ms,
        }
    }

    const fn op(&self) -> &'static str {
        match self {
            Self::StartWorkflow { .. } => "start-workflow",
            Self::WriteSignal { .. } => "write-signal",
            Self::RestartEngine { .. } => "restart-engine",
            Self::CtxRun { .. } => "ctx-run",
            Self::FaultJournalFsyncFailure { .. } => "fault-journal-fsync-failure",
            Self::Heal { .. } => "heal",
        }
    }
}

// ---------------------------------------------------------------------------
// Planners
// ---------------------------------------------------------------------------

/// Replay equivalence of the provision-record family.
pub(crate) struct ReplayEquivalence;

impl WorkflowKind for ReplayEquivalence {
    const INVARIANT: Invariant = Invariant::ReplayEquivalenceProvisionRecord;

    fn plan_rows(draws: &mut Draws) -> Vec<WorkflowRow> {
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
                let value = SIGNAL_TOKENS[draws.workload.gen_range(0..SIGNAL_TOKENS.len())];
                rows.push(WorkflowRow::WriteSignal { at_ms: write_at, value });
                signal_window = Some((at_ms, write_at));
            }
            let id = draws.id();
            rows.push(WorkflowRow::StartWorkflow { at_ms, instance: InstanceSpec { id, shape } });
        }
        let settled_by = rows.iter().map(WorkflowRow::at_ms).max().unwrap_or(0);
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
            rows.push(WorkflowRow::RestartEngine { at_ms });
        }
        rows.push(heal_after(&rows, 1_000));
        rows
    }
}

/// Exactly-once effects across restarts.
pub(crate) struct ExactlyOnceOnResume;

impl WorkflowKind for ExactlyOnceOnResume {
    const INVARIANT: Invariant = Invariant::WorkflowExactlyOnceEffectOnResume;

    fn plan_rows(draws: &mut Draws) -> Vec<WorkflowRow> {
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
            rows.push(WorkflowRow::StartWorkflow { at_ms, instance: InstanceSpec { id, shape } });
        }
        if with_signal {
            let at_ms = draws.start_at();
            let early = draws.workload.gen_bool(0.5);
            let span = if early {
                draws.schedule.gen_range(300..1_000)
            } else {
                draws.schedule.gen_range(3_000..15_000)
            };
            let value = SIGNAL_TOKENS[draws.workload.gen_range(0..SIGNAL_TOKENS.len())];
            rows.push(WorkflowRow::WriteSignal { at_ms: at_ms + span, value });
            windows.push((at_ms, span));
            let id = draws.id();
            rows.push(WorkflowRow::StartWorkflow {
                at_ms,
                instance: InstanceSpec { id, shape: Shape::ProvisionSignal },
            });
        }
        for _ in 0..draws.workload.gen_range(1..=2) {
            let (start, span) = windows[draws.workload.gen_range(0..windows.len())];
            // Strictly inside the parked window, after the instance's first recorded step.
            let at_ms = start + 1 + draws.schedule.gen_range(0..span.max(2) - 1);
            rows.push(WorkflowRow::RestartEngine { at_ms });
        }
        rows.push(heal_after(&rows, 1_000));
        rows
    }
}

/// Engine-owned retry up to the global budget.
pub(crate) struct BudgetExhaustion;

impl WorkflowKind for BudgetExhaustion {
    const INVARIANT: Invariant = Invariant::WorkflowBudgetExhaustionMintsTerminal;
    const LANDING: bool = true;

    fn plan_rows(draws: &mut Draws) -> Vec<WorkflowRow> {
        let mut rows = Vec::new();
        for _ in 0..draws.workload.gen_range(1..=3) {
            let at_ms = draws.start_at();
            let id = draws.id();
            rows.push(WorkflowRow::StartWorkflow {
                at_ms,
                instance: InstanceSpec { id, shape: Shape::AlwaysTransient },
            });
        }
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
                max_attempts: draws.workload.gen_range(50..=100),
                max_duration_ms: draws.workload.gen_range(1..=900),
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
    const LANDING: bool = true;

    fn plan_rows(draws: &mut Draws) -> Vec<WorkflowRow> {
        let mut gates = vec![false, true];
        for _ in 0..draws.workload.gen_range(0..=2) {
            gates.push(draws.workload.gen_bool(0.5));
        }
        let mut rows = Vec::new();
        for duration in gates {
            let shape = Self::gate(draws, duration);
            let at_ms = draws.start_at();
            let id = draws.id();
            rows.push(WorkflowRow::StartWorkflow { at_ms, instance: InstanceSpec { id, shape } });
        }
        rows.push(heal_after(&rows, 1_000));
        rows
    }
}

/// Journal write ordering under an fsync failure, on a raw context (the interim form).
pub(crate) struct JournalWriteOrdering;

impl WorkflowKind for JournalWriteOrdering {
    const INVARIANT: Invariant = Invariant::WorkflowJournalWriteOrdering;

    fn plan_rows(draws: &mut Draws) -> Vec<WorkflowRow> {
        let fault_at = draws.schedule.gen_range(1_000..1_500);
        let mut rows = vec![WorkflowRow::FaultJournalFsyncFailure { at_ms: fault_at }];
        for index in 0..draws.workload.gen_range(1..=2) {
            let id = draws.id();
            let port = draws.port();
            // The first instance always steps under the fault: the failing append is the
            // scenario's defining case. A second instance steps before or under it.
            let under_fault = index == 0 || draws.workload.gen_bool(0.5);
            let at_ms = if under_fault {
                fault_at + draws.schedule.gen_range(100..1_000)
            } else {
                draws.schedule.gen_range(FIRST_ROW_MS..1_000)
            };
            rows.push(WorkflowRow::CtxRun { at_ms, id, port });
        }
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

/// A workflow whose `ctx.run` step always fails transiently: each drive bumps `attempts`.
struct AlwaysTransientFailure {
    attempts: Arc<AtomicUsize>,
}

impl AlwaysTransientFailure {
    const WORKFLOW_NAME: &'static str = "always-transient-failure";
}

#[async_trait::async_trait]
impl Workflow for AlwaysTransientFailure {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        let attempts = Arc::clone(&self.attempts);
        let _step: Result<(), _> = ctx
            .run("provision", async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err::<(), StepError>(StepError::retryable("transient: provision call failed"))
            })
            .await;
        Ok(())
    }
}

/// [`AlwaysTransientFailure`] with a per-step [`RunRetryPolicy`].
struct PerStepPolicyTransient {
    attempts: Arc<AtomicUsize>,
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
        let attempts = Arc::clone(&self.attempts);
        ctx.run("provision", async move {
            attempts.fetch_add(1, Ordering::SeqCst);
            Err::<(), StepError>(StepError::retryable("transient: provision call failed"))
        })
        .retry_policy(self.policy)
        .await?;
        Ok(())
    }
}

fn registry(pending: &PendingCell) -> WorkflowRegistry {
    let mut registry = WorkflowRegistry::new();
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
    registry.register(ProvisionRecordWithSignalEmit::spec().name, || {
        ProvisionRecordWithSignalEmit::new(
            ProvisionRecordWithSignalEmit::signal_key(),
            Action::Noop,
        )
    });
    let cell = Arc::clone(pending);
    registry.register(unit_spec(AlwaysTransientFailure::WORKFLOW_NAME).name, move || {
        AlwaysTransientFailure { attempts: pending_shape(&cell).attempts }
    });
    let cell = Arc::clone(pending);
    registry.register(unit_spec(PerStepPolicyTransient::WORKFLOW_NAME).name, move || {
        let pending = pending_shape(&cell);
        let policy = match pending.shape {
            Shape::PerStepAttempts { max_attempts } => {
                RunRetryPolicy { max_attempts, ..Default::default() }
            }
            Shape::PerStepDuration { max_attempts, max_duration_ms } => RunRetryPolicy {
                max_attempts,
                max_duration: Duration::from_millis(max_duration_ms),
                ..Default::default()
            },
            _ => unreachable!("a per-step start sets a per-step shape"),
        };
        PerStepPolicyTransient { attempts: pending.attempts, policy }
    });
    registry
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
}

/// One raw-context step runner the journal write ordering scenario drives.
struct RawContext {
    ctx: WorkflowCtx,
    port: u16,
    calls: usize,
    successes: usize,
}

struct WorkflowWorld {
    clock: Arc<SimClock>,
    journal: Arc<SimJournalStore>,
    obs: Arc<SimObservationStore>,
    transport: SimTransport,
    entropy_seed: u64,
    pending: PendingCell,
    engine: WorkflowEngine,
    emits: Option<ActionEmitReceiver>,
    inboxes: BTreeMap<u16, SimInbox>,
    instances: BTreeMap<String, Instance>,
    contexts: BTreeMap<String, RawContext>,
    retry_pending: Vec<String>,
    armed: bool,
    // Observed at the last settle.
    runs: BTreeMap<String, Vec<LoadedEntry>>,
    reported_entries: BTreeMap<String, usize>,
    effects: BTreeMap<u16, usize>,
    emitted: usize,
    terminals: BTreeMap<String, WorkflowStatus>,
}

fn violation(cause: String) -> Violation {
    Violation { host: HOST.to_owned(), cause }
}

fn node() -> Result<NodeId, Violation> {
    NodeId::new("local").map_err(|error| violation(format!("node id: {error:?}")))
}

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
        registry(pending),
        Arc::clone(obs) as Arc<dyn ObservationStore>,
    )
}

impl WorkflowWorld {
    async fn build(plan: &WorkflowPlan) -> Result<Self, Violation> {
        let clock = Arc::new(SimClock::new());
        let journal = Arc::new(
            plan.journal_landing_seed
                .map_or_else(SimJournalStore::new, SimJournalStore::with_landing),
        );
        let obs = Arc::new(SimObservationStore::single_peer(node()?));
        let transport = SimTransport::new();
        let mut inboxes = BTreeMap::new();
        for port in &plan.ports {
            let inbox = transport
                .bind_inbox(socket(*port))
                .await
                .map_err(|error| violation(format!("bind inbox {port}: {error:?}")))?;
            inboxes.insert(*port, inbox);
        }
        let pending: PendingCell = Arc::new(Mutex::new(None));
        let engine = build_engine(&journal, &clock, &transport, plan.entropy_seed, &obs, &pending);
        let emits = engine.take_action_emit_receiver().await;
        Ok(Self {
            clock,
            journal,
            obs,
            transport,
            entropy_seed: plan.entropy_seed,
            pending,
            engine,
            emits,
            inboxes,
            instances: BTreeMap::new(),
            contexts: BTreeMap::new(),
            retry_pending: Vec::new(),
            armed: false,
            runs: BTreeMap::new(),
            reported_entries: BTreeMap::new(),
            effects: BTreeMap::new(),
            emitted: 0,
            terminals: BTreeMap::new(),
        })
    }

    fn workflow_id(id: &str) -> Result<WorkflowId, Violation> {
        WorkflowId::new(id).map_err(|error| violation(format!("workflow id {id}: {error:?}")))
    }

    /// Start (or resume) `id` on the current engine.
    async fn start(&self, id: &str) -> Result<(), Violation> {
        let Some(instance) = self.instances.get(id) else {
            return Err(violation(format!("start of unknown instance {id}")));
        };
        *self.pending.lock() = Some(Pending {
            shape: instance.spec.shape.clone(),
            attempts: Arc::clone(&instance.attempts),
        });
        let spec = instance.spec.shape.spec();
        let correlation = instance.correlation.clone();
        let workflow_id = instance.workflow_id.clone();
        self.engine
            .start(&spec, &correlation, &workflow_id)
            .await
            .map_err(|error| violation(format!("start {id}: {error:?}")))
    }

    /// The instance's journal, read around an armed fault: while the failure is armed a load
    /// fails by contract, so the flag is cleared for the load and re-armed. The sim store never
    /// suspends, so no engine task runs in between.
    async fn peek(&self, workflow_id: &WorkflowId) -> Result<Vec<LoadedEntry>, Violation> {
        if self.armed {
            self.journal.clear_fsync_failure();
        }
        let run = self.journal.load_journal(workflow_id).await;
        if self.armed {
            self.journal.inject_fsync_failure();
        }
        run.map_err(|error| violation(format!("load journal {workflow_id}: {error:?}")))
    }

    /// Read the owners' effects after a settle and record what is new.
    async fn observe(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        let mut known: Vec<(String, WorkflowId)> = self
            .instances
            .iter()
            .map(|(id, instance)| (id.clone(), instance.workflow_id.clone()))
            .collect();
        for id in self.contexts.keys() {
            known.push((id.clone(), Self::workflow_id(id)?));
        }
        for (id, workflow_id) in known {
            let run = self.peek(&workflow_id).await?;
            let seen = self.reported_entries.entry(id.clone()).or_default();
            for (index, entry) in run.iter().enumerate().skip(*seen) {
                trace.scenario(
                    "journal",
                    format!("instance={id} idx={index} kind={}", entry_kind(entry)),
                );
            }
            *seen = run.len();
            self.runs.insert(id, run);
        }
        for (port, inbox) in &mut self.inboxes {
            while let Some(Some(datagram)) = inbox.recv().now_or_never() {
                *self.effects.entry(*port).or_default() += 1;
                trace.scenario("effect", format!("port={port} bytes={}", datagram.payload.len()));
            }
        }
        for (id, instance) in &mut self.instances {
            let drives = instance.attempts.load(Ordering::SeqCst);
            if drives != instance.reported_drives {
                instance.reported_drives = drives;
                trace.scenario("drive", format!("instance={id} n={drives}"));
            }
        }
        let signal_instance = self
            .instances
            .iter()
            .find(|(_, instance)| matches!(instance.spec.shape, Shape::ProvisionSignal))
            .map(|(id, _)| id.clone());
        if let Some(emits) = &mut self.emits {
            while emits.try_recv().is_ok() {
                self.emitted += 1;
                let id = signal_instance.clone().unwrap_or_default();
                trace.scenario("emit", format!("instance={id}"));
            }
        }
        let rows = self
            .obs
            .workflow_terminal_rows()
            .await
            .map_err(|error| violation(format!("read terminal rows: {error:?}")))?;
        for (id, instance) in &self.instances {
            let Some((_, status)) = rows.iter().find(|(key, _)| *key == instance.correlation)
            else {
                continue;
            };
            if self.terminals.insert(id.clone(), status.clone()).is_none() {
                trace.scenario(
                    "terminal-row",
                    format!("instance={id} status={}", status_text(status)),
                );
            }
        }
        Ok(())
    }

    async fn restart_engine(&mut self, trace: &mut Trace) -> Result<(), Violation> {
        // Replacing the engine drops the old one and its task set: the process died.
        self.engine = build_engine(
            &self.journal,
            &self.clock,
            &self.transport,
            self.entropy_seed,
            &self.obs,
            &self.pending,
        );
        self.emits = self.engine.take_action_emit_receiver().await;
        settle().await;
        trace.scenario("engine-restarted", "");
        let unfinished: Vec<String> =
            self.instances.keys().filter(|id| !self.terminals.contains_key(*id)).cloned().collect();
        for id in unfinished {
            self.start(&id).await?;
        }
        Ok(())
    }

    async fn ctx_run(&mut self, id: &str, port: u16, trace: &mut Trace) -> Result<(), Violation> {
        if !self.contexts.contains_key(id) {
            let workflow_id = Self::workflow_id(id)?;
            let cursor: Arc<dyn JournalCursor> = Arc::new(JournalCursorHandle::new(
                Arc::clone(&self.journal) as Arc<dyn JournalStore>,
                workflow_id,
                Vec::new(),
                JournalRetryEnv {
                    clock: Arc::clone(&self.clock) as Arc<dyn Clock>,
                    entropy: Arc::new(SimEntropy::new(self.entropy_seed)),
                    shutdown: CancellationToken::new(),
                },
            ));
            let ctx = WorkflowCtx::new(
                Arc::clone(&self.clock) as Arc<dyn Clock>,
                Arc::new(self.transport.clone()) as Arc<dyn Transport>,
                Arc::new(SimEntropy::new(self.entropy_seed)),
                cursor,
            );
            self.contexts.insert(id.to_owned(), RawContext { ctx, port, calls: 0, successes: 0 });
        }
        self.run_step(id, trace).await
    }

    /// One `provision-write` step; a record failure is observed, never swallowed.
    async fn run_step(&mut self, id: &str, trace: &mut Trace) -> Result<(), Violation> {
        let armed = self.armed;
        let Some(raw) = self.contexts.get_mut(id) else {
            return Err(violation(format!("step of unknown context {id}")));
        };
        raw.calls += 1;
        let transport = Arc::clone(raw.ctx.transport());
        let target = socket(raw.port);
        let outcome = raw
            .ctx
            .run("provision-write", async move {
                let payload = bytes::Bytes::from_static(STEP_PAYLOAD);
                Ok(transport
                    .send_datagram(target, payload)
                    .await
                    .map_err(|error| error.to_string()))
            })
            .await;
        match outcome {
            Ok(Ok(_)) if armed => {
                return Err(violation(format!(
                    "live record of {id} succeeded under an armed fsync failure"
                )));
            }
            Ok(Ok(bytes_sent)) => {
                raw.successes += 1;
                trace.scenario("ctx-run", format!("instance={id} recorded bytes={bytes_sent}"));
            }
            Ok(Err(effect)) => return Err(violation(format!("effect of {id} failed: {effect}"))),
            Err(_) if armed => {
                trace.scenario("ctx-run", format!("instance={id} record-failed"));
                self.retry_pending.push(id.to_owned());
            }
            Err(error) => {
                return Err(violation(format!("record of {id} failed unarmed: {error:?}")));
            }
        }
        Ok(())
    }

    fn effect_ceiling(&self, port: u16) -> usize {
        let engine: usize = self
            .instances
            .values()
            .filter(|instance| instance.spec.shape.ports().contains(&port))
            .count();
        let raw: usize =
            self.contexts.values().filter(|raw| raw.port == port).map(|raw| raw.calls).sum();
        engine + raw
    }

    fn check_instance_safety(&self, id: &str, instance: &Instance) -> Result<(), Violation> {
        let run = self.runs.get(id).map_or(&[][..], Vec::as_slice);
        if let Some(first) = run.first()
            && entry_kind(first) != "Started"
        {
            return Err(violation(format!("{id}: journal opens with {}", entry_kind(first))));
        }
        for (kind, ceiling) in instance.spec.shape.recorded() {
            let count = count_kind(run, kind);
            if count > *ceiling {
                return Err(violation(format!("{id}: {count} {kind} entries, at most {ceiling}")));
            }
        }
        if let Some(position) = run.iter().position(|entry| entry_kind(entry) == "Terminal")
            && position + 1 != run.len()
        {
            return Err(violation(format!("{id}: entries appended past the terminal")));
        }
        let retries = count_kind(run, "RetryAttempted");
        let drives = instance.attempts.load(Ordering::SeqCst);
        if drives > retries + 1 {
            return Err(violation(format!(
                "{id}: {drives} drives after {retries} recorded retries"
            )));
        }
        Ok(())
    }

    fn check_instance_liveness(&self, id: &str, instance: &Instance) -> Result<(), Violation> {
        let run = self.runs.get(id).map_or(&[][..], Vec::as_slice);
        for (kind, count) in instance.spec.shape.recorded() {
            let seen = count_kind(run, kind);
            if seen != *count {
                return Err(violation(format!("{id}: {seen} {kind} entries, expected {count}")));
            }
        }
        let Some(status) = self.terminals.get(id) else {
            return Err(violation(format!("{id}: no terminal row yet")));
        };
        let retries = count_kind(run, "RetryAttempted");
        let drives = instance.attempts.load(Ordering::SeqCst);
        match &instance.spec.shape {
            Shape::AlwaysTransient => {
                Self::expect_exhausted(id, status)?;
                Self::expect_redrives(id, drives, retries, WORKFLOW_RETRY_BUDGET as usize)
            }
            Shape::PerStepAttempts { max_attempts } => {
                Self::expect_exhausted(id, status)?;
                Self::expect_redrives(id, drives, retries, *max_attempts as usize)
            }
            Shape::PerStepDuration { max_attempts, .. } => {
                Self::expect_exhausted(id, status)?;
                if retries >= *max_attempts as usize {
                    return Err(violation(format!(
                        "{id}: {retries} retries reached max_attempts {max_attempts}; the duration gate must fire first"
                    )));
                }
                Ok(())
            }
            _ if matches!(status, WorkflowStatus::Completed { .. }) => Ok(()),
            _ => Err(violation(format!("{id}: terminal {}", status_text(status)))),
        }
    }

    fn expect_exhausted(id: &str, status: &WorkflowStatus) -> Result<(), Violation> {
        match status {
            WorkflowStatus::Failed { terminal }
                if terminal.kind() == TerminalErrorKind::BudgetExhausted =>
            {
                Ok(())
            }
            other => Err(violation(format!(
                "{id}: expected an engine-minted budget exhaustion, got {}",
                status_text(other)
            ))),
        }
    }

    fn expect_redrives(
        id: &str,
        drives: usize,
        retries: usize,
        budget: usize,
    ) -> Result<(), Violation> {
        if retries != budget || drives != budget + 1 {
            return Err(violation(format!(
                "{id}: {drives} drives and {retries} recorded retries, expected {} and {budget}",
                budget + 1
            )));
        }
        Ok(())
    }
}

impl TimelineWorld for WorkflowWorld {
    type Row = WorkflowRow;

    const HOST: &'static str = HOST;
    const HEAL_TICK: Duration = HEAL_TICK;
    const LIVENESS_BOUND_TICKS: u64 = LIVENESS_BOUND_TICKS;

    fn at_ms(row: &WorkflowRow) -> u64 {
        row.at_ms()
    }

    fn op(row: &WorkflowRow) -> &'static str {
        row.op()
    }

    async fn advance(&mut self, delta: Duration, trace: &mut Trace) -> Result<(), Violation> {
        let mut left = delta;
        while !left.is_zero() {
            let step = left.min(CLOCK_STEP);
            self.clock.tick(step);
            settle().await;
            trace.advance(step);
            left = left.saturating_sub(step);
            if !self.armed {
                for id in std::mem::take(&mut self.retry_pending) {
                    self.run_step(&id, trace).await?;
                }
                settle().await;
            }
            self.observe(trace).await?;
        }
        Ok(())
    }

    async fn apply(&mut self, row: &WorkflowRow, trace: &mut Trace) -> Result<(), Violation> {
        match row {
            WorkflowRow::StartWorkflow { instance, .. } => {
                let workflow_id = Self::workflow_id(&instance.id)?;
                let correlation = CorrelationKey::derive(
                    &instance.id,
                    &ContentHash::of(instance.shape.spec().name.as_str().as_bytes()),
                    "start-workflow",
                );
                self.instances.insert(
                    instance.id.clone(),
                    Instance {
                        spec: instance.clone(),
                        correlation,
                        workflow_id,
                        attempts: Arc::new(AtomicUsize::new(0)),
                        reported_drives: 0,
                    },
                );
                trace.scenario(
                    "start",
                    format!("instance={} shape={}", instance.id, instance.shape.describe()),
                );
                self.start(&instance.id).await?;
            }
            WorkflowRow::WriteSignal { value, .. } => {
                trace.scenario("write-signal", format!("value={value}"));
                self.obs
                    .write(ObservationWrite::Signal {
                        key: ProvisionRecordWithSignalEmit::signal_key(),
                        value: SignalValue::new(*value),
                    })
                    .await
                    .map_err(|error| violation(format!("write signal: {error:?}")))?;
            }
            WorkflowRow::RestartEngine { .. } => self.restart_engine(trace).await?,
            WorkflowRow::CtxRun { id, port, .. } => self.ctx_run(id, *port, trace).await?,
            WorkflowRow::FaultJournalFsyncFailure { .. } => {
                self.journal.inject_fsync_failure();
                self.armed = true;
                trace.scenario("fault", "journal fsync armed");
            }
            WorkflowRow::Heal { .. } => {
                if self.armed {
                    self.journal.clear_fsync_failure();
                    self.armed = false;
                    trace.scenario("fault", "journal fsync cleared");
                }
            }
        }
        settle().await;
        self.observe(trace).await
    }

    async fn safety(&mut self) -> Result<(), Violation> {
        for (id, instance) in &self.instances {
            self.check_instance_safety(id, instance)?;
        }
        for (port, count) in &self.effects {
            let ceiling = self.effect_ceiling(*port);
            if *count > ceiling {
                return Err(violation(format!("port {port}: {count} effects, at most {ceiling}")));
            }
        }
        if self.emitted
            > usize::from(
                self.instances.values().any(|i| matches!(i.spec.shape, Shape::ProvisionSignal)),
            )
        {
            return Err(violation(format!(
                "{} actions emitted for one signal instance",
                self.emitted
            )));
        }
        for (id, raw) in &self.contexts {
            let entries = self.runs.get(id).map_or(0, Vec::len);
            if entries != raw.successes {
                return Err(violation(format!(
                    "{id}: {entries} journal entries after {} recorded steps",
                    raw.successes
                )));
            }
        }
        Ok(())
    }

    async fn liveness(&mut self) -> Result<(), Violation> {
        for (id, instance) in &self.instances {
            self.check_instance_liveness(id, instance)?;
        }
        for (port, count) in &self.effects {
            let ceiling = self.effect_ceiling(*port);
            if *count != ceiling {
                return Err(violation(format!("port {port}: {count} effects, expected {ceiling}")));
            }
        }
        for (id, raw) in &self.contexts {
            if raw.successes != 1 || !self.retry_pending.is_empty() {
                return Err(violation(format!(
                    "{id}: {} steps recorded, a step is still failing",
                    raw.successes
                )));
            }
        }
        Ok(())
    }

    async fn final_state(&mut self) -> String {
        let mut parts = Vec::new();
        for (id, run) in &self.runs {
            let kinds: Vec<&str> = run.iter().map(entry_kind).collect();
            let terminal = self.terminals.get(id).map_or_else(|| "none".to_owned(), status_text);
            parts.push(format!("{id}=[{}] terminal={terminal}", kinds.join(",")));
        }
        parts.join(";")
    }
}

/// A workflow scenario of kind `K` on the timeline driver.
pub(crate) struct WorkflowScenario<K>(PhantomData<K>);

impl<K: WorkflowKind> TimelineScenario for WorkflowScenario<K> {
    type Plan = WorkflowPlan;

    fn runtime_rng_seed(plan: &WorkflowPlan) -> u64 {
        plan.runtime_rng_seed
    }

    fn plan(seed: RootSeed) -> WorkflowPlan {
        let mut schedule = seed.stream(K::INVARIANT, StreamKind::Schedule);
        let mut workload = seed.stream(K::INVARIANT, StreamKind::Workload);
        let ids = seed.stream(K::INVARIANT, StreamKind::Ids);
        let mut faults = seed.stream(K::INVARIANT, StreamKind::Faults);
        let runtime_rng_seed = schedule.next_u64();
        let entropy_seed = workload.next_u64();
        let journal_landing_seed = K::LANDING.then(|| faults.next_u64());
        let first_port = 9_000 + 16 * workload.gen_range(0_u16..1_000);
        let mut draws =
            Draws { schedule, workload, ids, next_port: first_port, taken: BTreeSet::new() };
        let rows = K::plan_rows(&mut draws);
        let ports = rows
            .iter()
            .flat_map(|row| match row {
                WorkflowRow::StartWorkflow { instance, .. } => instance.shape.ports(),
                WorkflowRow::CtxRun { port, .. } => vec![*port],
                _ => Vec::new(),
            })
            .collect();
        WorkflowPlan { runtime_rng_seed, entropy_seed, journal_landing_seed, ports, rows }
    }

    fn execute(plan: &WorkflowPlan) -> impl Future<Output = Execution> {
        run_world(K::INVARIANT.as_canonical(), WorkflowWorld::build(plan), &plan.rows)
    }
}
