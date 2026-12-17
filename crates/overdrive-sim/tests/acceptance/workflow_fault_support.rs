//! Test support for the workflow journal-fault acceptance tests that drive the real
//! `WorkflowEngine` over `SimJournalStore` (ADR-0403, ADR-0404, ADR-0407): bounded logical-time
//! stepping, reading the journal around the armed fault.
//!
//! Test-local only; no production hook is involved. While `SimJournalStore::inject_fsync_failure`
//! is armed `load_journal` fails by contract, so a test that wants to know what is durable at that
//! moment reads around the fault: `peek_entries` clears the flag, loads, and re-arms it. The sim
//! store never suspends, so no engine task runs between the clear and the re-arm on the
//! current-thread runtime these tests use.

#![allow(dead_code, clippy::expect_used, clippy::unwrap_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;

use overdrive_control_plane::journal::{
    JournalCommand, JournalStore, JournalStoreError, LoadedEntry, WorkflowId,
};
use overdrive_control_plane::workflow_runtime::{WorkflowEngine, WorkflowRegistry};
use overdrive_core::id::NodeId;
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::traits::{Clock, Entropy, Transport};
use overdrive_core::workflow::{
    StepError, TerminalError, Workflow, WorkflowCtx, WorkflowName, WorkflowStart, WorkflowStatus,
};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::journal::SimJournalStore;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::transport::SimTransport;

/// The logical-time step the tests advance the clock by: one second, so the 1 s first retry wait
/// is reached exactly and no step overshoots the 60 s cap.
pub const TICK: Duration = Duration::from_secs(1);

/// Logical time that covers any retry wait the engine parks on (the cap is 60 s, jitter only
/// shortens a wait) plus the one re-attempt that follows it.
pub const PAST_RETRY_CAP: Duration = Duration::from_secs(130);

/// Let every runnable task run to its next park.
pub async fn settle() {
    for _ in 0..128 {
        tokio::task::yield_now().await;
    }
}

/// Advance the injected clock by `total` in `TICK` steps, settling after each step: never one
/// unbounded advance.
pub async fn advance(clock: &SimClock, total: Duration) {
    advance_until(clock, total, || false).await;
}

/// Advance in `TICK` steps until `done` holds or `cap` of logical time has passed; returns
/// whether `done` held.
pub async fn advance_until(
    clock: &SimClock,
    cap: Duration,
    mut done: impl FnMut() -> bool,
) -> bool {
    settle().await;
    let mut moved = Duration::ZERO;
    while !done() && moved < cap {
        clock.tick(TICK);
        settle().await;
        moved += TICK;
    }
    done()
}

/// The entries durable for `id`, read around an armed fault (see the module note).
pub async fn peek_entries(journal: &SimJournalStore, id: &WorkflowId) -> Vec<LoadedEntry> {
    match journal.load_journal(id).await {
        Ok(entries) => entries,
        Err(JournalStoreError::Io(_)) => {
            journal.clear_fsync_failure();
            let entries = journal.load_journal(id).await.expect("a healthy load");
            journal.inject_fsync_failure();
            entries
        }
        Err(other) => panic!("the sim journal fails only with the retryable Io: {other:?}"),
    }
}

/// The `Terminal` statuses among `entries`, in order.
pub fn terminals(entries: &[LoadedEntry]) -> Vec<WorkflowStatus> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            LoadedEntry::Command(JournalCommand::Terminal { status }) => Some(status.clone()),
            _ => None,
        })
        .collect()
}

/// How many `RunResult` entries `entries` holds.
pub fn run_results(entries: &[LoadedEntry]) -> usize {
    entries
        .iter()
        .filter(|entry| matches!(entry, LoadedEntry::Command(JournalCommand::RunResult { .. })))
        .count()
}

/// An engine over the given journal and clock, a fresh row store and a fresh transport; the
/// entropy handed to workflow bodies is a `SimEntropy` seeded with `entropy_seed`.
pub fn engine_over(
    journal: &Arc<SimJournalStore>,
    clock: &Arc<SimClock>,
    transport: SimTransport,
    entropy_seed: u64,
    registry: WorkflowRegistry,
) -> (WorkflowEngine, Arc<SimObservationStore>) {
    let obs = Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("node"), 0));
    let journal_port: Arc<dyn JournalStore> = journal.clone();
    let clock_port: Arc<dyn Clock> = clock.clone();
    let transport_port: Arc<dyn Transport> = Arc::new(transport);
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(entropy_seed));
    let obs_port: Arc<dyn ObservationStore> = obs.clone();
    (
        WorkflowEngine::new(journal_port, clock_port, transport_port, entropy, registry, obs_port),
        obs,
    )
}

/// Two ordered durable steps: a `provision-write` that sends one datagram, then a `second-step`
/// whose run proves the body advanced past the first. Completes once both recorded.
pub struct OrderedSteps {
    pub target: SocketAddr,
    pub second_runs: Arc<AtomicUsize>,
}

impl OrderedSteps {
    pub const NAME: &'static str = "ordered-steps";

    pub fn spec() -> WorkflowStart {
        let mut input = Vec::new();
        ciborium::into_writer(&(), &mut input).expect("CBOR unit");
        WorkflowStart { name: WorkflowName::new(Self::NAME).expect("name"), input }
    }
}

#[async_trait]
impl Workflow for OrderedSteps {
    type Output = ();
    type Input = ();

    async fn run(&self, ctx: &WorkflowCtx, _input: ()) -> Result<(), TerminalError> {
        let transport = Arc::clone(ctx.transport());
        let target = self.target;
        ctx.run("provision-write", async move {
            Ok(transport
                .send_datagram(target, bytes::Bytes::from_static(b"provision-record"))
                .await?)
        })
        .await?;
        let second_runs = Arc::clone(&self.second_runs);
        ctx.run("second-step", async move {
            second_runs.fetch_add(1, Ordering::SeqCst);
            Ok::<(), StepError>(())
        })
        .await?;
        Ok(())
    }
}
