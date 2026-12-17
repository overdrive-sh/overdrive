//! Slice 01 — WALKING SKELETON. US-WP-3 AC1 (O1) / AC2 (O4) / AC3 (O2
//! single-node) / AC4 (re-hydrate); slice-01 AC1/AC2/AC5.
//!
//! Scenario S-WP-01-06 — the headline durable-execution journey: kill the
//! process AFTER `ctx.run` records but BEFORE terminal, restart on the
//! SAME node, and the external effect is NOT repeated (`SimTransport` call
//! count == 1), the resumed `WorkflowStatus` is byte-identical to the
//! uninterrupted run, and the `ObservationStore` carries a terminal-result
//! row keyed by `CorrelationKey`. This is the `WorkflowExactlyOnceEffect
//! OnResume` DST invariant (ADR-0064 §6). K1(O1), K3(O4), K2(O2
//! single-node).
//!
//! SINGLE-NODE SCOPE (D3 / #205): the kill-and-restart is process-local
//! on ONE node. No cross-node resume is claimed; the redb-journal design
//! does not preclude it but it is not demonstrated across nodes here.
//!
//! # Port-to-port
//!
//! The driving port is `WorkflowEngine::start` (the async executor driven
//! off the shim) for the uninterrupted + resumed runs; the "crash" between
//! them drives `WorkflowCtx::run` once via the engine's own
//! `JournalCursorHandle` and then drops the future before terminal — a
//! process-local kill modelled honestly (no production crash-hook). The
//! driven ports observed are the bound `SimInbox` (the `SimTransport`
//! effect: exactly one datagram delivered across all three runs) and the
//! `SimObservationStore` (the `WorkflowTerminal` row keyed by
//! `CorrelationKey`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures::StreamExt;

use overdrive_control_plane::journal::{JournalCommand, JournalStore, LoadedEntry, WorkflowId};

/// Whether `run` contains a `RunResult` command. Helper so the assertions
/// stay one-liners (the typed `LoadedEntry::Command(JournalCommand::…)`
/// matcher would otherwise wrap across three lines each).
fn has_run_result(run: &[LoadedEntry]) -> bool {
    run.iter().any(|e| matches!(e, LoadedEntry::Command(JournalCommand::RunResult { .. })))
}

/// Whether `run` contains a `Terminal` command.
fn has_terminal(run: &[LoadedEntry]) -> bool {
    run.iter().any(|e| matches!(e, LoadedEntry::Command(JournalCommand::Terminal { .. })))
}
use overdrive_control_plane::workflow_runtime::{
    JournalCursorHandle, JournalRetryEnv, WorkflowEngine, WorkflowRegistry,
};

use overdrive_core::id::{ContentHash, CorrelationKey, NodeId};
use overdrive_core::testing::workflow::ProvisionRecord;
use overdrive_core::traits::observation_store::{
    LagAwareSubscription, ObservationRow, ObservationStore, SubscriptionEvent,
};
use overdrive_core::traits::{Clock, Entropy, Transport};
use overdrive_core::workflow::{JournalCursor, WorkflowCtx, WorkflowStatus};

use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::journal::SimJournalStore;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::transport::{SimInbox, SimTransport};
use tokio_util::sync::CancellationToken;

use overdrive_testing::placement;

placement!(host_pure);

const TARGET: &str = "127.0.0.1:9000";

/// Build a `WorkflowEngine` over fresh `Sim*` ports, a SHARED journal +
/// observation store, and a freshly-bound transport inbox (so each "boot"
/// observes its OWN delivered-datagram count — the per-boot effect-fire
/// surface). The engine resolves `ProvisionRecord` addressed at `TARGET`.
async fn engine_on(
    journal: Arc<dyn JournalStore>,
    obs: Arc<dyn ObservationStore>,
) -> (WorkflowEngine, SimInbox) {
    let target: SocketAddr = TARGET.parse().expect("addr");
    let sim_transport = SimTransport::new();
    let inbox = sim_transport.bind_inbox(target).await.expect("bind inbox");

    let transport: Arc<dyn Transport> = Arc::new(sim_transport);
    let clock: Arc<dyn Clock> = Arc::new(SimClock::new());
    let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(0x5eed));

    let mut registry = WorkflowRegistry::new();
    registry.register(ProvisionRecord::spec().name, move || ProvisionRecord::new(target));

    let engine = WorkflowEngine::new(journal, clock, transport, entropy, registry, obs);
    (engine, inbox)
}

/// Drain the `WorkflowTerminal` row for `correlation` off a subscription
/// taken BEFORE the run drove to terminal. Returns the terminal status.
async fn terminal_status(
    subscription: &mut LagAwareSubscription,
    correlation: &CorrelationKey,
) -> WorkflowStatus {
    for _ in 0..8 {
        match tokio::time::timeout(Duration::from_secs(1), subscription.next()).await {
            Ok(Some(SubscriptionEvent::Row(ObservationRow::WorkflowTerminal {
                correlation: got,
                status,
            }))) if &got == correlation => {
                return status;
            }
            Ok(Some(SubscriptionEvent::Row(_))) => {}
            // Single-workflow drain — lag is structurally impossible; surface it
            // loudly rather than skipping (a real lag would silently drop the
            // terminal row and fail the test for the wrong reason).
            Ok(Some(SubscriptionEvent::Lagged { missed })) => {
                panic!("subscription lagged ({missed}) draining a single workflow terminal row")
            }
            Ok(None) | Err(_) => break,
        }
    }
    panic!("no WorkflowTerminal row arrived for {correlation:?}");
}

/// Count datagrams currently sitting in `inbox` without blocking past the
/// drain budget — the per-boot `SimTransport` effect-fire count.
async fn delivered_count(inbox: &mut SimInbox) -> usize {
    let mut count = 0usize;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), inbox.recv()).await {
        count += 1;
    }
    count
}

/// Drive `ctx.run` once so the journal records step 0, then drop the context before the workflow
/// would have returned terminal: a process-local kill modelled honestly, the journal carrying the
/// `RunResult` but no `Terminal` entry.
async fn crash_after_recording_step(
    journal: &Arc<dyn JournalStore>,
    workflow_id: &WorkflowId,
    transport_b: SimTransport,
    crash_target: SocketAddr,
) {
    let cursor: Arc<dyn JournalCursor> = Arc::new(JournalCursorHandle::new(
        Arc::clone(journal),
        workflow_id.clone(),
        Vec::new(),
        JournalRetryEnv {
            clock: Arc::new(SimClock::new()),
            entropy: Arc::new(SimEntropy::new(0x5eed)),
            shutdown: CancellationToken::new(),
        },
    ));
    let ctx = WorkflowCtx::new(
        Arc::new(SimClock::new()),
        Arc::new(transport_b) as Arc<dyn Transport>,
        Arc::new(SimEntropy::new(0x5eed)),
        cursor,
    );
    // The provision-write `ctx.run` durable step ProvisionRecord performs (step 0).
    let transport = Arc::clone(ctx.transport());
    let payload = Bytes::from_static(ProvisionRecord::PAYLOAD);
    let recorded: usize =
        ctx.run("provision-write", async move {
            Ok(transport.send_datagram(crash_target, payload).await?)
        })
        .await
        .expect("crash-run records step 0");
    assert_eq!(recorded, ProvisionRecord::PAYLOAD.len(), "crash-run effect succeeded");
    // <-- "crash": ctx + future dropped here, BEFORE the workflow
    //     would have returned terminal. No Terminal entry written.
}

#[tokio::test]
async fn killing_after_step_records_does_not_repeat_the_effect_on_resume() {
    let correlation = CorrelationKey::derive(
        "wf-provision-0001",
        &ContentHash::of(ProvisionRecord::WORKFLOW_NAME.as_bytes()),
        "start-workflow",
    );
    let workflow_id = WorkflowId::new("wf-provision-0001").expect("valid id");
    let spec = ProvisionRecord::spec();

    // ---- Run A: uninterrupted, capturing the terminal trajectory ----
    let journal_a: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let obs_a: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("node")));
    let (engine_a, mut inbox_a) = engine_on(Arc::clone(&journal_a), Arc::clone(&obs_a)).await;
    let mut sub_a = obs_a.subscribe_all_events().await.expect("subscribe");

    engine_a.start(&spec, &correlation, &workflow_id).await.expect("start A");
    engine_a.join_all().await;

    let uninterrupted_status = terminal_status(&mut sub_a, &correlation).await;
    let uninterrupted_journal = journal_a.load_journal(&workflow_id).await.expect("load A");
    let uninterrupted_fires = delivered_count(&mut inbox_a).await;
    assert_eq!(uninterrupted_fires, 1, "uninterrupted run fires the effect exactly once");

    // ---- Run B: crash — drive ctx.run once (records step 0), drop the
    //      future BEFORE terminal. A process-local kill modelled honestly:
    //      the journal carries the RunResult but NO Terminal entry. ----
    let journal_b: Arc<dyn JournalStore> = Arc::new(SimJournalStore::new());
    let obs_b: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("node")));
    let crash_target: SocketAddr = TARGET.parse().expect("addr");
    let sim_transport_b = SimTransport::new();
    let mut inbox_b = sim_transport_b.bind_inbox(crash_target).await.expect("bind B");
    crash_after_recording_step(&journal_b, &workflow_id, sim_transport_b, crash_target).await;
    let crash_fires = delivered_count(&mut inbox_b).await;
    assert_eq!(crash_fires, 1, "the pre-crash run fired the effect once (the recorded step)");

    let pre_resume_journal = journal_b.load_journal(&workflow_id).await.expect("load B");
    assert!(
        has_run_result(&pre_resume_journal),
        "the crash left a recorded RunResult: {pre_resume_journal:?}"
    );
    assert!(
        !has_terminal(&pre_resume_journal),
        "the crash happened BEFORE terminal — no Terminal entry: {pre_resume_journal:?}"
    );

    // ---- Run C: RESUME on the SAME node from the persisted journal_b.
    //      The engine load_journals the RunResult into the replay buffer;
    //      ctx.run short-circuits (replay) WITHOUT re-firing the effect. ----
    let (engine_c, mut inbox_c) = engine_on(Arc::clone(&journal_b), Arc::clone(&obs_b)).await;
    let mut sub_c = obs_b.subscribe_all_events().await.expect("subscribe C");

    engine_c.start(&spec, &correlation, &workflow_id).await.expect("start C (resume)");
    engine_c.join_all().await;

    // K1 / O1 — EXACTLY ONCE: the resumed boot fired the effect ZERO
    // additional times (replay short-circuited the recorded run). Across
    // all boots the effect fired exactly once (crash run's single fire).
    let resume_fires = delivered_count(&mut inbox_c).await;
    assert_eq!(
        resume_fires, 0,
        "resume must NOT re-fire the recorded ctx.run effect (exactly-once on resume)"
    );

    // K3 / O4 — the resumed WorkflowStatus is byte-identical to the
    // uninterrupted run.
    let resumed_status = terminal_status(&mut sub_c, &correlation).await;
    assert_eq!(
        resumed_status, uninterrupted_status,
        "resumed terminal status must be byte-identical to the uninterrupted run"
    );
    // ProvisionRecord's `Output = ()` projects to `Completed { output: cbor(()) }`.
    assert!(
        matches!(resumed_status, WorkflowStatus::Completed { .. }),
        "ProvisionRecord runs to a Completed terminal, got {resumed_status:?}"
    );

    // AC5 / O2 — the resumed run reached terminal and the journal now
    // carries a Terminal entry alongside the (single, replayed) RunResult.
    let resumed_journal = journal_b.load_journal(&workflow_id).await.expect("load C");
    assert!(
        has_terminal(&resumed_journal),
        "the resumed run reached terminal: {resumed_journal:?}"
    );
    let run_results = resumed_journal
        .iter()
        .filter(|e| matches!(e, LoadedEntry::Command(JournalCommand::RunResult { .. })))
        .count();
    assert_eq!(
        run_results, 1,
        "resume must not append a second RunResult — the recorded one is replayed: {resumed_journal:?}"
    );

    // Cross-run journal byte-equality on the recorded step: the resumed
    // run's RunResult is the one the crash recorded (K2 — committed step
    // not lost), and matches the uninterrupted run's recorded step.
    let recorded_run = |run: &[LoadedEntry]| -> Option<LoadedEntry> {
        run.iter()
            .find(|e| matches!(e, LoadedEntry::Command(JournalCommand::RunResult { .. })))
            .cloned()
    };
    assert_eq!(
        recorded_run(&resumed_journal),
        recorded_run(&uninterrupted_journal),
        "the replayed RunResult is byte-equal to the uninterrupted run's recorded step"
    );
}
