//! Quint conformance driver — `workflow_terminal` (ADR-0403, ADR-0404, ADR-0405, ADR-0407), conformance
//! main `wt_conf`.
//!
//! Replays `specs/quint/workflow-terminal/workflow_terminal.qnt` in place against the production
//! owner: a real [`WorkflowEngine`] over a faultable in-memory journal double, `SimObservationStore`
//! and `SimClock`, on one paused current-thread runtime. The driver plays the environment the model
//! leaves to it (the journal disk, the row store, the external steps, process death) and
//! re-implements no rule of the engine's publication order.
//!
//! **The journal double is in-crate.** `overdrive_sim::adapters::journal::SimJournalStore`
//! implements the `JournalStore` of the `overdrive-control-plane` library as built for
//! `overdrive-sim`; this module is compiled into the library's own test build, where that trait is
//! a different item, so the sim adapter cannot be handed to the engine here.
//! [`FaultableJournal`] follows the same contract: while its fault is armed `append` and
//! `load_journal` return the retryable `Io`; a failed `append` may have landed (the driver decides,
//! deterministically, per action variant); `clear` restores and keeps what landed.
//!
//! # Action to driving port (feature-delta "Action to driving port (pinned)")
//!
//! | Action | Driver |
//! |---|---|
//! | `Init` | a fresh engine over an empty journal and a fresh row store |
//! | `CStartSettle` | [`WorkflowEngine::start`], then settle the paused runtime. A `start` on a faulty disk needs `Started` durable and the journal readable under the claim, so the fault is lifted for the call and re-armed before the spawned drive runs |
//! | `CStartLive` | [`WorkflowEngine::start`] for a live instance with the fault left armed: the duplicate-start no-op must not touch the journal |
//! | `CStartSettleTermFault` | [`WorkflowEngine::start`]; the test-local body arms the journal fault after its last `ctx` op and before it returns, so the fault lands between the decision and the `Terminal` append, which does not land |
//! | `CStartSettleTermFaultLanded` | the same, and the failed `Terminal` append is durable (the double lands the first failing append) |
//! | `CHealSettle` | clear the journal fault, then advance the injected `SimClock` in bounded steps (each at most 60 s), settling the paused runtime after each, until the instance is quiescent or 300 s of logical time have passed; never one unbounded advance, never `join_all` |
//! | `CObsHealSettle` | `SimObservationStore::clear_write_failures` |
//! | `CDiskFail` | arm the journal fault |
//! | `CObsFail` | arm the row-write failure (re-armed before each action that can write a row, because a queued failure is consumed by one write and the model's `obsFaulty` is sticky) |
//! | `CCrash` | drop the engine (its tasks end) and build a new one over the same journal and a fresh row store |
//! | `CExtSet` | the external steps change behaviour: the model's guard (`s != ext`, two values) makes `ExtSet` a toggle, and `conf_step` carries no payload, so the driver toggles the switch the test-local body reads |
//!
//! # Projection (`State::from_driver`)
//!
//! `journal` <- the first `Terminal` entry of `JournalStore::load_journal` (the fault lifted for the read); `row` <- `ObservationStore::
//! workflow_terminal_rows()` for the correlation; `live` <- `WorkflowEngine::live_instances()`
//! containing the correlation. The journal fault is lifted for the read and restored after it, as `start_settle` does. Model-only, never compared: `ever`, `tcount`, `landed`, `diskFaulty`,
//! `obsFaulty`, `ext`, the fine task phases, `decided`, `pend`, `faults`, `eb`, `conf_step`.
//!
//! # Pending runs
//!
//! `#[should_panic]` runs depend on the DELIVER engine contract (a failed append is retried in
//! place and nothing is published before the `Terminal` is durable); each carries the diverging
//! variable and values the driver reports. DELIVER removes the markers.
//!
//! Lane: `integration-tests`, `cargo xtask metal run --`.

#![allow(
    clippy::expect_used,
    reason = "test-only conformance driver: expect asserts its own preconditions"
)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use itf::Value;
use overdrive_core::id::{ContentHash, CorrelationKey, NodeId};
use overdrive_core::traits::observation_store::{ObservationStore, ObservationStoreError};
use overdrive_core::traits::{Clock, Entropy, Transport};
use overdrive_core::workflow::{
    StepError, TerminalError, Workflow, WorkflowCtx, WorkflowName, WorkflowStart, WorkflowStatus,
};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::transport::SimTransport;
use overdrive_testing::placement;
use parking_lot::Mutex;
use quint_connect::{Config, Driver, Result, State, Step, quint_run, quint_test, switch};
use serde::Deserialize;

use crate::guest_network::quint_itf::{self, ItfError, Qualified};
use crate::journal::{
    JournalCommand, JournalStore, JournalStoreError, LoadedEntry, ProbeError, WorkflowId,
};
use crate::workflow_runtime::{WorkflowEngine, WorkflowRegistry};

placement!(host_pure);

const MAIN: &str = "wt_conf";
const MODULE: &str = "workflow_terminal";

/// A journal that lives in memory and fails on demand (the `SimJournalStore` contract: while the
/// fault is armed `append` and `load_journal` return the retryable `Io`; a failed `append` leaves
/// nothing unless it is told to land; `clear` keeps what landed).
struct FaultableJournal {
    stored: Mutex<BTreeMap<WorkflowId, Vec<LoadedEntry>>>,
    failing: AtomicBool,
    /// The next failing append commits its entry before returning the error (consumed by it).
    land_next_failed_append: AtomicBool,
}

impl FaultableJournal {
    fn new() -> Self {
        Self {
            stored: Mutex::new(BTreeMap::new()),
            failing: AtomicBool::new(false),
            land_next_failed_append: AtomicBool::new(false),
        }
    }

    fn arm(&self) {
        self.failing.store(true, Ordering::SeqCst);
    }

    fn clear(&self) {
        self.failing.store(false, Ordering::SeqCst);
    }

    fn injected(what: &str) -> JournalStoreError {
        JournalStoreError::Io(std::io::Error::other(format!(
            "injected fsync failure (conformance journal {what})"
        )))
    }
}

#[async_trait]
impl JournalStore for FaultableJournal {
    async fn append(
        &self,
        workflow_id: &WorkflowId,
        entry: &LoadedEntry,
    ) -> crate::journal::Result<()> {
        if self.failing.load(Ordering::SeqCst) {
            if self.land_next_failed_append.swap(false, Ordering::SeqCst) {
                self.stored.lock().entry(workflow_id.clone()).or_default().push(entry.clone());
            }
            return Err(Self::injected("append"));
        }
        self.stored.lock().entry(workflow_id.clone()).or_default().push(entry.clone());
        Ok(())
    }

    async fn load_journal(
        &self,
        workflow_id: &WorkflowId,
    ) -> crate::journal::Result<Vec<LoadedEntry>> {
        if self.failing.load(Ordering::SeqCst) {
            return Err(Self::injected("load"));
        }
        Ok(self.stored.lock().get(workflow_id).cloned().unwrap_or_default())
    }

    async fn probe(&self) -> std::result::Result<(), ProbeError> {
        Ok(())
    }
}

/// The external steps' behaviour the model calls `ext`, and the one-shot arrangement that lands the
/// journal fault between the body's decision and the engine's `Terminal` append.
#[derive(Default)]
struct Environment {
    /// Set: the body decides `Failed` (the model's `ext = Failed`); unset: `Completed`.
    steps_fail: AtomicBool,
    /// Set: the body arms the journal fault after its last `ctx` op and before it returns (once).
    arm_fault_after_decision: AtomicBool,
}

/// One durable step, then a decision that depends only on the external steps' behaviour (WA5).
struct DecidedBody {
    journal: Arc<FaultableJournal>,
    env: Arc<Environment>,
}

impl DecidedBody {
    const NAME: &'static str = "wt-conformance-wf";
    fn spec() -> WorkflowStart {
        let mut input = Vec::new();
        ciborium::into_writer(&(), &mut input).expect("CBOR unit");
        WorkflowStart { name: WorkflowName::new(Self::NAME).expect("kebab name"), input }
    }
}

#[async_trait]
impl Workflow for DecidedBody {
    type Output = ();
    type Input = ();
    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> std::result::Result<(), TerminalError> {
        ctx.run("provision", async move { Ok::<(), StepError>(()) }).await?;
        let decision = if self.env.steps_fail.load(Ordering::SeqCst) {
            Err(TerminalError::explicit("the external steps failed"))
        } else {
            Ok(())
        };
        if self.env.arm_fault_after_decision.swap(false, Ordering::SeqCst) {
            self.journal.arm();
        }
        decision
    }
}

fn process_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .expect("current-thread runtime with paused time")
}

fn correlation_and_id() -> (CorrelationKey, WorkflowId) {
    let id = "wf-terminal-conformance";
    (
        CorrelationKey::derive(
            id,
            &ContentHash::of(DecidedBody::NAME.as_bytes()),
            "start-workflow",
        ),
        WorkflowId::new(id).expect("instance id"),
    )
}

/// Longest single clock advance while healing: the engine's retry wait is capped at 60 s.
const HEAL_STEP: Duration = Duration::from_secs(60);
/// Total logical time `CHealSettle` may advance before it gives up waiting for quiescence.
const HEAL_CAP: Duration = Duration::from_secs(300);

struct TerminalDriver {
    journal: Arc<FaultableJournal>,
    env: Arc<Environment>,
    clock: Arc<SimClock>,
    engine: WorkflowEngine,
    /// The row store as the engine sees it (a port); the projection reads rows through this.
    rows: Arc<dyn ObservationStore>,
    /// The same store's fault hooks; used only to play the environment, never to project.
    row_faults: Arc<SimObservationStore>,
    /// Environment the model keeps as `obsFaulty`: set by `CObsFail`, cleared by `CObsHealSettle`
    /// and by a crash (the row store is fresh).
    obs_faulty: bool,
    /// The model's `diskFaulty`.
    disk_faulty: bool,
    /// Last: the runtime outlives every task the engine holds.
    rt: tokio::runtime::Runtime,
}

fn build_engine(
    journal: &Arc<FaultableJournal>,
    env: &Arc<Environment>,
    clock: &Arc<SimClock>,
) -> (WorkflowEngine, Arc<SimObservationStore>) {
    let obs = Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("node id")));
    let mut registry = WorkflowRegistry::new();
    registry.register(DecidedBody::spec().name, {
        let journal = Arc::clone(journal);
        let env = Arc::clone(env);
        move || DecidedBody { journal: Arc::clone(&journal), env: Arc::clone(&env) }
    });
    let journal_port: Arc<dyn JournalStore> = journal.clone();
    let clock_port: Arc<dyn Clock> = clock.clone();
    let transport: Arc<dyn Transport> = Arc::new(SimTransport::new());
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(0x7e57));
    let obs_port: Arc<dyn ObservationStore> = obs.clone();
    (WorkflowEngine::new(journal_port, clock_port, transport, entropy, registry, obs_port), obs)
}

impl TerminalDriver {
    fn fresh() -> Self {
        let journal = Arc::new(FaultableJournal::new());
        let env = Arc::new(Environment::default());
        let clock = Arc::new(SimClock::new());
        let (engine, obs) = build_engine(&journal, &env, &clock);
        Self {
            journal,
            env,
            clock,
            engine,
            rows: obs.clone(),
            row_faults: obs,
            obs_faulty: false,
            disk_faulty: false,
            rt: process_runtime(),
        }
    }

    /// Let every ready task run to its next wait on the paused runtime.
    fn settle(&self) {
        self.rt.block_on(async {
            for _ in 0..128 {
                tokio::task::yield_now().await;
            }
        });
    }

    fn claim_held(&self) -> bool {
        let (correlation, _id) = correlation_and_id();
        self.engine.live_instances().contains(&correlation)
    }

    fn arm_row_write_failure(&self) {
        if self.obs_faulty {
            self.row_faults.clear_write_failures();
            self.row_faults.inject_write_failure(ObservationStoreError::Io(std::io::Error::other(
                "row store down",
            )));
        }
    }

    fn start(&self) -> std::result::Result<(), crate::workflow_runtime::WorkflowEngineError> {
        let (correlation, id) = correlation_and_id();
        self.rt.block_on(self.engine.start(&DecidedBody::spec(), &correlation, &id))
    }

    fn init(&mut self) {
        let fresh = Self::fresh();
        // Replace the whole process; the old runtime drops last.
        *self = fresh;
    }

    fn start_settle(&self) -> Result {
        self.arm_row_write_failure();
        // A `start` needs `Started` durable and the journal readable under the claim, so a
        // faulty disk is healthy for the call and faulty again before the spawned drive runs (the
        // drive runs only when the runtime is next polled, in `settle`).
        if self.disk_faulty {
            self.journal.clear();
        }
        let started = self.start();
        if self.disk_faulty {
            self.journal.arm();
        }
        started?;
        self.settle();
        Ok(())
    }

    fn start_live(&self) -> Result {
        self.arm_row_write_failure();
        // The fault stays armed: a duplicate start while the claim is held is a no-op that must not
        // touch the journal.
        self.start()?;
        self.settle();
        Ok(())
    }

    fn start_settle_term_fault(&mut self, landed: bool) -> Result {
        self.arm_row_write_failure();
        self.journal.land_next_failed_append.store(landed, Ordering::SeqCst);
        self.env.arm_fault_after_decision.store(true, Ordering::SeqCst);
        self.start()?;
        self.settle();
        self.disk_faulty = true;
        Ok(())
    }

    fn heal_settle(&mut self) {
        self.journal.clear();
        self.disk_faulty = false;
        self.arm_row_write_failure();
        self.settle();
        let mut advanced = Duration::ZERO;
        while self.claim_held() && advanced < HEAL_CAP {
            let step = HEAL_STEP.min(HEAL_CAP.saturating_sub(advanced));
            self.clock.tick(step);
            advanced += step;
            self.settle();
        }
    }

    fn obs_heal_settle(&mut self) {
        self.row_faults.clear_write_failures();
        self.obs_faulty = false;
    }

    fn disk_fail(&mut self) {
        self.journal.arm();
        self.disk_faulty = true;
    }

    fn obs_fail(&mut self) {
        self.obs_faulty = true;
        self.arm_row_write_failure();
    }

    fn ext_set(&self) {
        self.env.steps_fail.fetch_xor(true, Ordering::SeqCst);
    }

    fn crash(&mut self) {
        let (engine, obs) = build_engine(&self.journal, &self.env, &self.clock);
        self.engine = engine; // the old engine drops here: its tasks end
        self.rows = obs.clone();
        self.row_faults = obs;
        self.obs_faulty = false;
    }
}

impl Driver for TerminalDriver {
    type State = TerminalState;

    fn config() -> Config {
        Config { state: &[], nondet: &["wt_conf::workflow_terminal::conf_step"] }
    }

    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            Init => self.init(),
            CStartSettle => self.start_settle()?,
            CStartLive => self.start_live()?,
            CStartSettleTermFault => self.start_settle_term_fault(false)?,
            CStartSettleTermFaultLanded => self.start_settle_term_fault(true)?,
            CHealSettle => self.heal_settle(),
            CObsHealSettle => self.obs_heal_settle(),
            CDiskFail => self.disk_fail(),
            CObsFail => self.obs_fail(),
            CCrash => self.crash(),
            CExtSet => self.ext_set(),
        })
    }
}

// ----- the compared state ------------------------------------------------------------------------

/// The compared variables (module doc § Projection): the model's `st.journal`, `st.row`, and
/// whether the claim is held (`st.task` neither `NoTask` nor `Done`).
///
/// `PartialEq` panics on the first diverging variable, naming it and both values: quint-connect
/// reports a mismatch as the bare "State invariant failed" and logs the diff only at verbose
/// levels, which would make every pending run's expected message the same.
#[derive(Debug, Clone, Eq)]
struct TerminalState {
    journal: String,
    row: String,
    live: bool,
}

impl PartialEq for TerminalState {
    fn eq(&self, engine: &Self) -> bool {
        if self.journal != engine.journal {
            diverged("journal", &self.journal, &engine.journal, self, engine);
        }
        if self.row != engine.row {
            diverged("row", &self.row, &engine.row, self, engine);
        }
        if self.live != engine.live {
            diverged("live", &self.live, &engine.live, self, engine);
        }
        true
    }
}

fn diverged(
    variable: &str,
    model: &dyn std::fmt::Debug,
    actual: &dyn std::fmt::Debug,
    model_state: &TerminalState,
    engine_state: &TerminalState,
) -> ! {
    panic!(
        "workflow terminal state diverged on `{variable}`: the model has {model:?}, the engine has \
         {actual:?} (model state {model_state:?}, engine state {engine_state:?})"
    )
}

#[derive(Debug, thiserror::Error)]
enum ProjectionError {
    #[error("ITF: {0}")]
    Itf(#[from] ItfError),
    #[error("{0:?} has no image in the model's status vocabulary")]
    NoImage(WorkflowStatus),
}

fn model_status(status: &WorkflowStatus) -> std::result::Result<String, ProjectionError> {
    match status {
        WorkflowStatus::Completed { .. } => Ok("Completed".to_owned()),
        WorkflowStatus::Failed { .. } => Ok("Failed".to_owned()),
        other => Err(ProjectionError::NoImage(other.clone())),
    }
}

impl TerminalState {
    fn from_value(value: &Value) -> std::result::Result<Self, ProjectionError> {
        let vars = Qualified::of(value, MAIN, MODULE)?;
        let st = vars.var("st")?;
        let task = quint_itf::string(quint_itf::field(st, "task")?)?;
        Ok(Self {
            journal: quint_itf::string(quint_itf::field(st, "journal")?)?,
            row: quint_itf::string(quint_itf::field(st, "row")?)?,
            live: task != "NoTask" && task != "Done",
        })
    }
}

impl<'de> Deserialize<'de> for TerminalState {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

impl State<TerminalDriver> for TerminalState {
    fn from_spec(value: Value) -> Result<Self> {
        Ok(Self::from_value(&value)?)
    }

    fn from_driver(driver: &TerminalDriver) -> Result<Self> {
        let (correlation, id) = correlation_and_id();
        // The journal fault is lifted for the read and restored after it.
        let was_armed = driver.journal.failing.load(Ordering::SeqCst);
        driver.journal.clear();
        let loaded = driver.rt.block_on(driver.journal.load_journal(&id));
        if was_armed {
            driver.journal.arm();
        }
        let first =
            loaded.expect("read the journal through the journal port").iter().find_map(|entry| {
                match entry {
                    LoadedEntry::Command(JournalCommand::Terminal { status }) => {
                        Some(status.clone())
                    }
                    _ => None,
                }
            });
        let rows = driver
            .rt
            .block_on(driver.rows.workflow_terminal_rows())
            .expect("read the rows through the observation port");
        let row = rows.into_iter().find_map(|(c, status)| (c == correlation).then_some(status));
        let none = || "none".to_owned();
        Ok(Self {
            journal: first.as_ref().map_or_else(|| Ok(none()), model_status)?,
            row: row.as_ref().map_or_else(|| Ok(none()), model_status)?,
            live: driver.engine.live_instances().contains(&correlation),
        })
    }
}

// ----- the runs ----------------------------------------------------------------------------------
//
// Each `#[quint_test]` pins one named run of the spec's critical scenarios on `wt_conf`. The runs
// that need the DELIVER engine contract (a failed append retried in place, nothing published before
// the `Terminal` is durable) fail today on the first step where the engine publishes the row of an
// infra-derived or not-yet-durable status (`row`: the model has "none", the engine has "Failed"):
// they carry `#[should_panic]` naming that divergence until DELIVER removes the markers. The runs
// today's engine already satisfies (happy path, crash between append and row write, a `Terminal` in
// the journal is never re-driven) are plain guards.
// `#[quint_run]` replays randomized traces (seed printed on failure).

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workflow-terminal/workflow_terminal.qnt",
    main = "wt_conf",
    test = "happy_path_publishes_after_durable_terminal",
    max_samples = 1
)]
fn workflow_terminal_happy_path_publishes_after_durable_terminal() -> impl Driver {
    TerminalDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workflow-terminal/workflow_terminal.qnt",
    main = "wt_conf",
    test = "failed_terminal_append_then_restart_keeps_the_terminal",
    max_samples = 1
)]
#[should_panic(
    expected = "workflow terminal state diverged on `row`: the model has \"none\", the engine has \"Failed\" (model state TerminalState { journal: \"none\", row: \"none\", live: true }"
)]
fn workflow_terminal_failed_terminal_append_then_restart_keeps_the_terminal() -> impl Driver {
    TerminalDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workflow-terminal/workflow_terminal.qnt",
    main = "wt_conf",
    test = "failed_terminal_append_retried_after_heal_publishes_the_same_status",
    max_samples = 1
)]
#[should_panic(
    expected = "workflow terminal state diverged on `row`: the model has \"none\", the engine has \"Failed\" (model state TerminalState { journal: \"none\", row: \"none\", live: true }"
)]
fn workflow_terminal_failed_terminal_append_retried_after_heal_publishes_the_same_status()
-> impl Driver {
    TerminalDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workflow-terminal/workflow_terminal.qnt",
    main = "wt_conf",
    test = "failed_terminal_append_that_committed_is_idempotent_on_retry",
    max_samples = 1
)]
#[should_panic(
    expected = "workflow terminal state diverged on `row`: the model has \"none\", the engine has \"Failed\" (model state TerminalState { journal: \"Failed\", row: \"none\", live: true }"
)]
fn workflow_terminal_failed_terminal_append_that_committed_is_idempotent_on_retry() -> impl Driver {
    TerminalDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workflow-terminal/workflow_terminal.qnt",
    main = "wt_conf",
    test = "step_append_failure_parks_the_body_and_retries_in_place",
    max_samples = 1
)]
#[should_panic(
    expected = "workflow terminal state diverged on `row`: the model has \"none\", the engine has \"Failed\" (model state TerminalState { journal: \"none\", row: \"none\", live: true }"
)]
fn workflow_terminal_step_append_failure_parks_the_body_and_retries_in_place() -> impl Driver {
    TerminalDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workflow-terminal/workflow_terminal.qnt",
    main = "wt_conf",
    test = "duplicate_start_while_the_claim_is_held_is_a_noop",
    max_samples = 1
)]
#[should_panic(
    expected = "workflow terminal state diverged on `row`: the model has \"none\", the engine has \"Failed\" (model state TerminalState { journal: \"none\", row: \"none\", live: true }"
)]
fn workflow_terminal_duplicate_start_while_the_claim_is_held_is_a_noop() -> impl Driver {
    TerminalDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workflow-terminal/workflow_terminal.qnt",
    main = "wt_conf",
    test = "crash_between_append_and_row_write_republishes_from_journal",
    max_samples = 1
)]
fn workflow_terminal_crash_between_append_and_row_write_republishes_from_journal() -> impl Driver {
    TerminalDriver::fresh()
}

/// CONTRACT_SHAPE: bounded-change.
#[quint_test(
    spec = "../../specs/quint/workflow-terminal/workflow_terminal.qnt",
    main = "wt_conf",
    test = "terminal_in_journal_is_never_redriven",
    max_samples = 1
)]
fn workflow_terminal_terminal_in_journal_is_never_redriven() -> impl Driver {
    TerminalDriver::fresh()
}

/// A randomized trace of the conformance main, pinned by seed and step bound so the first
/// divergence is stable.
/// CONTRACT_SHAPE: bounded-change.
#[quint_run(
    spec = "../../specs/quint/workflow-terminal/workflow_terminal.qnt",
    main = "wt_conf",
    seed = "0x2a",
    max_samples = 1,
    max_steps = 12
)]
#[should_panic(expected = "workflow terminal state diverged on `row`: the model has")]
fn workflow_terminal_wt_conf_randomized() -> impl Driver {
    TerminalDriver::fresh()
}
