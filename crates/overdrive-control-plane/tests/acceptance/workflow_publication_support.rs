//! Shared fixtures for the workflow journal-fault acceptance tests (ADR-0403 to ADR-0407;
//! `docs/feature/dst-seed-exploration/feature-delta.md` § "Workflow terminal publication").
//!
//! Test-local only: a scripted journal double, workflow bodies, a process (engine over the given
//! journal and a fresh row store), clock stepping and a `tracing` capture. No production hook is
//! involved. The driving port is `WorkflowEngine::start`; the driven ports faked are the journal
//! (the scripted double over `SimJournalStore`), the observation store and the clock.
//!
//! Evidence tier: Tier 1, default lane, current-thread runtime. Tests settle by yielding; logical
//! time moves only through `SimClock::tick`, in bounded steps.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use parking_lot::Mutex;
use tokio::sync::Notify;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

use overdrive_control_plane::journal::{
    JournalCommand, JournalNotification, JournalStore, JournalStoreError, LoadedEntry, ProbeError,
    WorkflowId,
};
use overdrive_control_plane::workflow_runtime::{
    WorkflowEngine, WorkflowEngineError, WorkflowRegistry,
};

use overdrive_core::id::{ContentHash, CorrelationKey, NodeId};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::traits::{Clock, Entropy, Transport};
use overdrive_core::workflow::{
    RunRetryPolicy, SignalKey, StepError, TerminalError, TerminalErrorKind, Workflow, WorkflowCtx,
    WorkflowName, WorkflowStart, WorkflowStatus,
};

use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::journal::SimJournalStore;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::transport::SimTransport;

/// The one workflow kind every fixture registers.
pub const WF_NAME: &str = "terminal-publication-wf";

/// The logical-time step the tests advance the clock by while an instance waits in a retry.
pub const STEP: Duration = Duration::from_millis(250);

// ----- the scripted journal double --------------------------------------------------------------

/// What kind of entry an append carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Started,
    RunResult,
    RetryAttempted,
    /// The notification `ctx.wait_for_signal` records once the signal arrived.
    SignalSeen,
    Terminal,
}

/// The kind of an entry the scripts decide on; any other entry always lands.
pub const fn kind_of(entry: &LoadedEntry) -> Option<Kind> {
    match entry {
        LoadedEntry::Command(JournalCommand::Started { .. }) => Some(Kind::Started),
        LoadedEntry::Command(JournalCommand::RunResult { .. }) => Some(Kind::RunResult),
        LoadedEntry::Command(JournalCommand::RetryAttempted { .. }) => Some(Kind::RetryAttempted),
        LoadedEntry::Command(JournalCommand::Terminal { .. }) => Some(Kind::Terminal),
        LoadedEntry::Notification(JournalNotification::SignalSeen { .. }) => Some(Kind::SignalSeen),
        _ => None,
    }
}

/// What one append attempt does.
#[derive(Clone, Debug)]
pub enum AppendFate {
    /// The entry is stored and the call returns `Ok`.
    Lands,
    /// The call returns the retryable `Io` and stores nothing.
    FailsUnlanded,
    /// The call returns the retryable `Io` and the whole entry is durable (ADR-0407).
    FailsLanded,
    /// The call returns the deterministic `Unusable` and stores nothing.
    Unusable,
    /// The call parks in flight, storing nothing, until the `Notify` is notified; the whole entry
    /// then lands and the call returns the retryable `Io` (as `FailsLanded`). The double never
    /// cancels the parked call.
    HeldUntil(Arc<Notify>),
}

/// What one `load_journal` call does.
pub enum LoadFate {
    Reads,
    /// The retryable `Io`.
    Io,
    /// The deterministic `Unusable`.
    Unusable,
    /// Read now (a snapshot that goes stale), then return the snapshot only once notified.
    HeldUntil(Arc<Notify>),
}

/// One append attempt as the script sees it.
pub struct AppendCall {
    pub id: WorkflowId,
    pub kind: Kind,
    /// How many attempts of this kind for this instance came before this one.
    pub nth_of_kind: usize,
}

/// One `load_journal` call as the script sees it.
pub struct LoadCall {
    /// How many loads of this instance came before this one.
    pub nth: usize,
}

struct AppendRecord {
    id: WorkflowId,
    kind: Kind,
    at: Instant,
}

type AppendScript = Box<dyn FnMut(&AppendCall) -> AppendFate + Send>;
type LoadScript = Box<dyn FnMut(&LoadCall) -> LoadFate + Send>;

/// A `JournalStore` over a healthy `SimJournalStore` whose every call is decided by a script, so a
/// test chooses the outcome of each attempt (including whether a failed append landed) without
/// seed hunting. `entries` reads the stored entries directly, whatever the script does.
pub struct ScriptedJournal {
    inner: SimJournalStore,
    clock: Arc<SimClock>,
    append_script: Mutex<AppendScript>,
    load_script: Mutex<LoadScript>,
    appends: Mutex<Vec<AppendRecord>>,
    loads: Mutex<Vec<WorkflowId>>,
}

impl ScriptedJournal {
    /// A journal where every call succeeds until a script says otherwise.
    pub fn healthy(clock: &Arc<SimClock>) -> Arc<Self> {
        Arc::new(Self {
            inner: SimJournalStore::new(),
            clock: Arc::clone(clock),
            append_script: Mutex::new(Box::new(|_| AppendFate::Lands)),
            load_script: Mutex::new(Box::new(|_| LoadFate::Reads)),
            appends: Mutex::new(Vec::new()),
            loads: Mutex::new(Vec::new()),
        })
    }

    pub fn script_appends(&self, script: impl FnMut(&AppendCall) -> AppendFate + Send + 'static) {
        *self.append_script.lock() = Box::new(script);
    }

    pub fn script_loads(&self, script: impl FnMut(&LoadCall) -> LoadFate + Send + 'static) {
        *self.load_script.lock() = Box::new(script);
    }

    /// The stored entries of an instance, read around the script.
    pub async fn entries(&self, id: &WorkflowId) -> Vec<LoadedEntry> {
        self.inner.load_journal(id).await.expect("the backing store always reads")
    }

    /// Every stored `Terminal` status of an instance, in order.
    pub async fn terminals(&self, id: &WorkflowId) -> Vec<WorkflowStatus> {
        self.entries(id)
            .await
            .into_iter()
            .filter_map(|entry| match entry {
                LoadedEntry::Command(JournalCommand::Terminal { status }) => Some(status),
                _ => None,
            })
            .collect()
    }

    /// Stored entries of one kind.
    pub async fn stored_count(&self, id: &WorkflowId, kind: Kind) -> usize {
        self.entries(id).await.iter().filter(|entry| kind_of(entry) == Some(kind)).count()
    }

    /// Append attempts of one kind for an instance, whatever their fate.
    pub fn append_attempts(&self, id: &WorkflowId, kind: Kind) -> usize {
        self.appends.lock().iter().filter(|r| &r.id == id && r.kind == kind).count()
    }

    /// The logical instants of the append attempts of one kind for an instance.
    pub fn append_times(&self, id: &WorkflowId, kind: Kind) -> Vec<Instant> {
        self.appends.lock().iter().filter(|r| &r.id == id && r.kind == kind).map(|r| r.at).collect()
    }

    /// `load_journal` calls for an instance, whatever their fate.
    pub fn load_attempts(&self, id: &WorkflowId) -> usize {
        self.loads.lock().iter().filter(|loaded| *loaded == id).count()
    }

    fn injected() -> JournalStoreError {
        JournalStoreError::Io(std::io::Error::other("injected fsync failure (scripted journal)"))
    }
}

#[async_trait]
impl JournalStore for ScriptedJournal {
    async fn append(
        &self,
        workflow_id: &WorkflowId,
        entry: &LoadedEntry,
    ) -> overdrive_control_plane::journal::Result<()> {
        let Some(kind) = kind_of(entry) else {
            return self.inner.append(workflow_id, entry).await;
        };
        let call = {
            let log = self.appends.lock();
            AppendCall {
                id: workflow_id.clone(),
                kind,
                nth_of_kind: log.iter().filter(|r| &r.id == workflow_id && r.kind == kind).count(),
            }
        };
        let fate = {
            let mut script = self.append_script.lock();
            (*script)(&call)
        };
        self.appends.lock().push(AppendRecord {
            id: workflow_id.clone(),
            kind,
            at: self.clock.now(),
        });
        match fate {
            AppendFate::Lands => self.inner.append(workflow_id, entry).await,
            AppendFate::FailsUnlanded => Err(Self::injected()),
            AppendFate::FailsLanded => {
                self.inner.append(workflow_id, entry).await?;
                Err(Self::injected())
            }
            AppendFate::Unusable => Err(JournalStoreError::Unusable {
                message: "injected: the journal store is unusable".to_string(),
            }),
            AppendFate::HeldUntil(release) => {
                release.notified().await;
                self.inner.append(workflow_id, entry).await?;
                Err(Self::injected())
            }
        }
    }

    async fn load_journal(
        &self,
        workflow_id: &WorkflowId,
    ) -> overdrive_control_plane::journal::Result<Vec<LoadedEntry>> {
        let call = LoadCall {
            nth: self.loads.lock().iter().filter(|loaded| *loaded == workflow_id).count(),
        };
        let fate = {
            let mut script = self.load_script.lock();
            (*script)(&call)
        };
        self.loads.lock().push(workflow_id.clone());
        match fate {
            LoadFate::Reads => self.inner.load_journal(workflow_id).await,
            LoadFate::Io => Err(Self::injected()),
            LoadFate::Unusable => Err(JournalStoreError::Unusable {
                message: "injected: the journal store is unusable".to_string(),
            }),
            LoadFate::HeldUntil(release) => {
                let snapshot = self.inner.load_journal(workflow_id).await?;
                release.notified().await;
                Ok(snapshot)
            }
        }
    }

    async fn probe(&self) -> Result<(), ProbeError> {
        self.inner.probe().await
    }
}

// ----- workflow bodies ---------------------------------------------------------------------------

/// Shared probes into the bodies below.
#[derive(Clone, Default)]
pub struct Probes {
    /// Bumped each time a body is entered.
    pub entered: Arc<AtomicUsize>,
    /// The external fact the `Decider` reads when it decides: set means it fails the workflow.
    pub refuse: Arc<AtomicBool>,
    /// Set if a `ctx` operation ever returned an error to the body.
    pub saw_ctx_error: Arc<AtomicBool>,
    /// Bumped each time the `Flaky` step closure runs.
    pub step_runs: Arc<AtomicUsize>,
}

impl Probes {
    pub fn entered(&self) -> usize {
        self.entered.load(Ordering::SeqCst)
    }

    pub fn step_runs(&self) -> usize {
        self.step_runs.load(Ordering::SeqCst)
    }
}

/// One step that always succeeds, then a decision that depends only on the external `refuse` fact:
/// a body whose terminal status can change between two drives.
pub struct Decider(pub Probes);

#[async_trait]
impl Workflow for Decider {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        self.0.entered.fetch_add(1, Ordering::SeqCst);
        let step = ctx.run("provision", async move { Ok::<(), StepError>(()) }).await;
        if step.is_err() {
            self.0.saw_ctx_error.store(true, Ordering::SeqCst);
        }
        step?;
        if self.0.refuse.load(Ordering::SeqCst) {
            return Err(TerminalError::explicit("the external step refused"));
        }
        Ok(())
    }
}

/// Two durable steps in a row, then completion: a body with two ctx-op appends, so the backoff of
/// the first append can be told apart from the backoff of the next.
pub struct TwoSteps(pub Probes);

#[async_trait]
impl Workflow for TwoSteps {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        self.0.entered.fetch_add(1, Ordering::SeqCst);
        ctx.run("provision", async move { Ok::<(), StepError>(()) }).await?;
        ctx.run("configure", async move { Ok::<(), StepError>(()) }).await?;
        Ok(())
    }
}

/// A step that fails retryably for its first `failing_drives` runs, then succeeds.
pub struct Flaky {
    pub probes: Probes,
    pub failing_drives: usize,
    pub policy: RunRetryPolicy,
}

#[async_trait]
impl Workflow for Flaky {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        self.probes.entered.fetch_add(1, Ordering::SeqCst);
        let runs = Arc::clone(&self.probes.step_runs);
        let failing = self.failing_drives;
        let step = ctx
            .run("provision", async move {
                let n = runs.fetch_add(1, Ordering::SeqCst) + 1;
                if n <= failing {
                    Err(StepError::retryable("transient: provision call failed"))
                } else {
                    Ok(())
                }
            })
            .retry_policy(self.policy)
            .await;
        if step.is_err() {
            self.probes.saw_ctx_error.store(true, Ordering::SeqCst);
        }
        step?;
        Ok(())
    }
}

/// A durable step and a signal wait running concurrently (`join!`): two ctx ops of one instance
/// whose journal appends overlap, one of them (the `SignalSeen` record) outside the cursor lock.
pub struct SignalAndStep {
    pub probes: Probes,
    pub key: SignalKey,
}

#[async_trait]
impl Workflow for SignalAndStep {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        self.probes.entered.fetch_add(1, Ordering::SeqCst);
        let key = self.key.clone();
        let (signal, step) = tokio::join!(async { ctx.wait_for_signal(key).await }, async {
            // The step starts once the signal wait is armed, so its record and the signal's
            // overlap in time: a step that took the cursor first would hold the wait back.
            ctx.clock().sleep(Duration::from_millis(10)).await;
            ctx.run("provision", async move { Ok::<(), StepError>(()) }).await
        },);
        if signal.is_err() || step.is_err() {
            self.probes.saw_ctx_error.store(true, Ordering::SeqCst);
        }
        signal?;
        step?;
        Ok(())
    }
}

/// Two retried steps, each under `policy`: the first fails retryably on the first drive, the
/// second on the second drive, and both succeed from the third. The instance's retry window opens
/// at the first failure and is still open when the second step fails.
pub struct TwoFlaky {
    pub probes: Probes,
    pub policy: RunRetryPolicy,
}

#[async_trait]
impl Workflow for TwoFlaky {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        let drive = self.probes.entered.fetch_add(1, Ordering::SeqCst) + 1;
        ctx.run("first", async move {
            if drive == 1 {
                Err(StepError::retryable("transient: first call failed"))
            } else {
                Ok::<(), StepError>(())
            }
        })
        .retry_policy(self.policy)
        .await?;
        ctx.run("second", async move {
            if drive == 2 {
                Err(StepError::retryable("transient: second call failed"))
            } else {
                Ok::<(), StepError>(())
            }
        })
        .retry_policy(self.policy)
        .await?;
        Ok(())
    }
}

/// Draws randomness from `ctx` before and after one durable step and returns both draws.
pub struct Rolling(pub Probes);

#[async_trait]
impl Workflow for Rolling {
    type Output = (u64, u64);
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(u64, u64), TerminalError> {
        self.0.entered.fetch_add(1, Ordering::SeqCst);
        let before = ctx.entropy().u64();
        ctx.run("provision", async move { Ok::<(), StepError>(()) }).await?;
        let after = ctx.entropy().u64();
        Ok((before, after))
    }
}

/// Parks on the injected clock for ten seconds, then completes.
pub struct Sleeper(pub Probes);

#[async_trait]
impl Workflow for Sleeper {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        self.0.entered.fetch_add(1, Ordering::SeqCst);
        ctx.sleep(Duration::from_secs(10)).await?;
        Ok(())
    }
}

pub fn spec() -> WorkflowStart {
    let mut input = Vec::new();
    ciborium::into_writer(&(), &mut input).expect("CBOR-encode unit");
    WorkflowStart { name: WorkflowName::new(WF_NAME).expect("kebab name"), input }
}

pub fn instance(n: u32) -> (CorrelationKey, WorkflowId) {
    let id = format!("wf-terminal-pub-{n:04}");
    let correlation =
        CorrelationKey::derive(&id, &ContentHash::of(WF_NAME.as_bytes()), "start-workflow");
    (correlation, WorkflowId::new(&id).expect("instance id"))
}

pub fn explicit_failure(status: &WorkflowStatus) -> bool {
    matches!(status, WorkflowStatus::Failed { terminal } if terminal.kind() == TerminalErrorKind::Explicit)
}

pub const fn is_completed(status: &WorkflowStatus) -> bool {
    matches!(status, WorkflowStatus::Completed { .. })
}

// ----- the process under test --------------------------------------------------------------------

/// One engine over the given journal and a fresh row store.
pub struct Process {
    pub engine: WorkflowEngine,
    pub obs: Arc<SimObservationStore>,
    pub clock: Arc<SimClock>,
}

/// Build a process whose workflow kind `WF_NAME` is produced by `make`; the entropy handed to
/// workflow bodies is a `SimEntropy` seeded with `entropy_seed`.
pub fn boot<W: Workflow + 'static>(
    journal: &Arc<ScriptedJournal>,
    clock: &Arc<SimClock>,
    entropy_seed: u64,
    make: impl Fn() -> W + Send + Sync + 'static,
) -> Process {
    let obs = Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("node")));
    let mut registry = WorkflowRegistry::new();
    registry.register(spec().name, make);
    let journal_port: Arc<dyn JournalStore> = journal.clone();
    let clock_port: Arc<dyn Clock> = clock.clone();
    let transport: Arc<dyn Transport> = Arc::new(SimTransport::new());
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(entropy_seed));
    let obs_port: Arc<dyn ObservationStore> = obs.clone();
    let engine =
        WorkflowEngine::new(journal_port, clock_port, transport, entropy, registry, obs_port);
    Process { engine, obs, clock: Arc::clone(clock) }
}

/// A process running the `Decider` body.
pub fn boot_decider(
    journal: &Arc<ScriptedJournal>,
    clock: &Arc<SimClock>,
    probes: &Probes,
) -> Process {
    let probes = probes.clone();
    boot(journal, clock, 0x5eed, move || Decider(probes.clone()))
}

/// Let every runnable engine task run to its next park.
pub async fn settle() {
    for _ in 0..128 {
        tokio::task::yield_now().await;
    }
}

impl Process {
    pub async fn try_start(&self, n: u32) -> Result<(), WorkflowEngineError> {
        let (correlation, id) = instance(n);
        self.engine.start(&spec(), &correlation, &id).await
    }

    pub async fn start(&self, n: u32) {
        self.try_start(n).await.expect("start succeeds");
    }

    pub async fn row(&self, n: u32) -> Option<WorkflowStatus> {
        let (correlation, _) = instance(n);
        self.obs
            .workflow_terminal_rows()
            .await
            .expect("read rows")
            .into_iter()
            .find_map(|(c, status)| (c == correlation).then_some(status))
    }

    pub fn live(&self, n: u32) -> bool {
        self.engine.live_instances().contains(&instance(n).0)
    }

    pub fn id(n: u32) -> WorkflowId {
        instance(n).1
    }

    /// Advance the injected clock by `total` in `STEP`-sized steps, settling after each, so a task
    /// parked on the clock gets exactly the attempts its waits allow. Never one unbounded advance.
    pub async fn advance(&self, total: Duration) {
        let mut moved = Duration::ZERO;
        while moved < total {
            self.clock.tick(STEP);
            settle_briefly().await;
            moved += STEP;
        }
    }

    /// Advance in `STEP`-sized steps until `done` holds or `cap` of logical time has passed;
    /// returns whether `done` held.
    pub async fn advance_until(&self, cap: Duration, mut done: impl FnMut() -> bool) -> bool {
        let mut moved = Duration::ZERO;
        settle().await;
        while !done() && moved < cap {
            self.clock.tick(STEP);
            settle_briefly().await;
            moved += STEP;
        }
        done()
    }
}

async fn settle_briefly() {
    for _ in 0..48 {
        tokio::task::yield_now().await;
    }
}

pub fn world() -> (Arc<ScriptedJournal>, Arc<SimClock>, Probes) {
    let clock = Arc::new(SimClock::new());
    (ScriptedJournal::healthy(&clock), clock, Probes::default())
}

// ----- tracing capture ---------------------------------------------------------------------------

/// One captured `tracing::error!` event of target `overdrive::workflow_engine`.
#[derive(Clone, Debug)]
pub struct Captured {
    /// The event's name (`tracing::error!(name: ...)`), the empty string for an unnamed event.
    pub name: String,
    /// Every structured field by name, rendered in its `Display` form (strings unquoted).
    pub fields: std::collections::BTreeMap<String, String>,
    /// The logical time (since the capture began) the event was emitted at.
    pub at: Duration,
}

pub struct EventCapture {
    events: Arc<Mutex<Vec<Captured>>>,
    _guard: tracing::subscriber::DefaultGuard,
}

impl EventCapture {
    /// The pinned retry error events (`workflow.journal.retry_failed`) of the instance, selected
    /// by event name and the `workflow_id` field, never by message text.
    pub fn retry_failed_for_instance(&self, id: &WorkflowId) -> Vec<Captured> {
        let id = id.to_string();
        self.events
            .lock()
            .iter()
            .filter(|e| {
                e.name == RETRY_FAILED_EVENT
                    && e.fields.get("workflow_id").is_some_and(|v| *v == id)
            })
            .cloned()
            .collect()
    }
}

/// The pinned name of the journal retry error event (feature-delta, "retry error event" pin).
pub const RETRY_FAILED_EVENT: &str = "workflow.journal.retry_failed";

struct EngineEvents {
    events: Arc<Mutex<Vec<Captured>>>,
    clock: Arc<SimClock>,
    began: Instant,
}

#[derive(Default)]
struct Fields {
    named: std::collections::BTreeMap<String, String>,
}

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let rendered = format!("{value:?}");
        self.named.insert(field.name().to_owned(), rendered.trim_matches('"').to_owned());
    }
}

impl<S: Subscriber> Layer<S> for EngineEvents {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        let meta = event.metadata();
        if meta.target() != "overdrive::workflow_engine" || *meta.level() != Level::ERROR {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        let at = self.clock.now().saturating_duration_since(self.began);
        self.events.lock().push(Captured {
            name: meta.name().to_owned(),
            fields: fields.named,
            at,
        });
    }
}

/// Capture the engine's error events on this thread until the returned value drops.
pub fn capture_engine_errors(clock: &Arc<SimClock>) -> EventCapture {
    let events = Arc::new(Mutex::new(Vec::new()));
    let layer =
        EngineEvents { events: Arc::clone(&events), clock: Arc::clone(clock), began: clock.now() };
    let guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
    EventCapture { events, _guard: guard }
}
