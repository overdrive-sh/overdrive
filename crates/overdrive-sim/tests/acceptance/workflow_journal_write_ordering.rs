//! Slice 01 / US-WP-2 AC2 — the journal write does not advance the cursor when the fsync fails
//! (durability write-ordering); slice-01 AC2. Re-baselined to ADR-0404.
//!
//! The `WorkflowJournalWriteOrdering` DST invariant (ADR-0064 §6, mirroring ADR-0035
//! `WriteThroughOrdering`): while the journal's fsync failure is armed, a `ctx.run` step whose
//! record fails is retried in place. The body does not advance past the step (the cursor does not
//! advance), the instance keeps its claim, nothing durable is added (no phantom half-written
//! entry), no terminal row appears and the step's effect fires once. After the heal the retry
//! completes and the instance finishes. The observable that carries ordering moved from an error
//! returned to the body to a retried attempt (ADR-0404);
//! fsync-then-suspend is still load-bearing (ADR-0066 §4).
//!
//! Two surfaces are asserted:
//!
//! 1. The named-invariant catalogue surface: the invariant is a NAMED `Invariant` variant on the
//!    `cargo dst` critical path with a GREEN, seed-reproducible harness verdict. The sibling
//!    `WorkflowExactlyOnceEffectOnResume` (US-WP-4 AC4) is also named.
//! 2. The behavioural surface (port-to-port): `WorkflowEngine::start` over `SimJournalStore`,
//!    `SimObservationStore` and `SimClock`. The journal is read around the armed fault (see
//!    `workflow_fault_support`), the row store and the live set are port reads.
//!
//! Pending form: a test that fails against the engine as it stands is
//! `#[should_panic(expected = ...)]` with its complete body (RED-real); DELIVER removes the
//! marker. Evidence tier: Tier 1, default lane, current-thread runtime.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use overdrive_control_plane::journal::{JournalStore, WorkflowId};
use overdrive_control_plane::workflow_runtime::WorkflowRegistry;
use overdrive_core::id::{ContentHash, CorrelationKey};
use overdrive_sim::RootSeed;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::journal::SimJournalStore;
use overdrive_sim::adapters::transport::{SimInbox, SimTransport};
use overdrive_sim::harness::{Harness, InvariantStatus};
use overdrive_sim::invariants::Invariant;
use overdrive_testing::placement;

use super::workflow_fault_support::{
    OrderedSteps, PAST_RETRY_CAP, TICK, advance, advance_until, engine_over, peek_entries,
    run_results, settle, terminals,
};

placement!(host_pure);

const TARGET: &str = "127.0.0.1:9000";

async fn delivered_count(inbox: &mut SimInbox) -> usize {
    let mut count = 0usize;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), inbox.recv()).await {
        count += 1;
    }
    count
}

// ----- the named-catalogue surface -----------------------------------------------------------------

/// A named variant on the critical path whose harness verdict is GREEN and seed-reproducible.
fn assert_named_green_and_reproducible(variant: Invariant, name: &str) {
    const SEED: u64 = 0x0124_5678_9abc_def0;

    assert_eq!(
        Invariant::from_str(name).expect("resolves by canonical name"),
        variant,
        "{name} maps to its named variant"
    );
    assert!(Invariant::ALL.contains(&variant), "{name} is on the critical path");

    let report_a = Harness::new().only(variant).run(RootSeed::new(SEED)).expect("harness composes");
    let result_a =
        report_a.invariants.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("{name} ran"));
    assert_eq!(result_a.status, InvariantStatus::Pass, "{name} GREEN: {:?}", result_a.cause);

    let report_b =
        Harness::new().only(variant).run(RootSeed::new(SEED)).expect("harness composes (2nd)");
    let result_b =
        report_b.invariants.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("{name}"));
    assert_eq!(result_a, result_b, "{name} verdict is seed-reproducible");
}

#[test]
fn write_ordering_is_a_named_critical_path_invariant_with_a_green_reproducible_verdict() {
    assert_named_green_and_reproducible(
        Invariant::WorkflowJournalWriteOrdering,
        "workflow-journal-write-ordering",
    );
}

/// GREEN-guard: the exactly-once sibling does not arm the journal fault and passes today.
#[test]
fn exactly_once_is_a_named_critical_path_invariant_with_a_green_reproducible_verdict() {
    assert_named_green_and_reproducible(
        Invariant::WorkflowExactlyOnceEffectOnResume,
        "workflow-exactly-once-effect-on-resume",
    );
}

// ----- the behavioural surface -----------------------------------------------------------------------

struct Run {
    journal: Arc<SimJournalStore>,
    clock: Arc<SimClock>,
    engine: overdrive_control_plane::workflow_runtime::WorkflowEngine,
    obs: Arc<overdrive_sim::adapters::observation_store::SimObservationStore>,
    inbox: SimInbox,
    second_runs: Arc<AtomicUsize>,
    correlation: CorrelationKey,
    id: WorkflowId,
}

async fn started_run(journal: SimJournalStore) -> Run {
    let journal = Arc::new(journal);
    let clock = Arc::new(SimClock::new());
    let target: SocketAddr = TARGET.parse().expect("addr");
    let transport = SimTransport::new();
    let inbox = transport.bind_inbox(target).await.expect("bind");
    let second_runs = Arc::new(AtomicUsize::new(0));
    let for_factory = Arc::clone(&second_runs);
    let mut registry = WorkflowRegistry::new();
    registry.register(OrderedSteps::spec().name, move || OrderedSteps {
        target,
        second_runs: Arc::clone(&for_factory),
    });
    let (engine, obs) = engine_over(&journal, &clock, transport, 0x5eed, registry);
    let id = WorkflowId::new("wf-ordering-0001").expect("valid id");
    let correlation = CorrelationKey::derive(
        "wf-ordering-0001",
        &ContentHash::of(OrderedSteps::NAME.as_bytes()),
        "start-workflow",
    );
    engine.start(&OrderedSteps::spec(), &correlation, &id).await.expect("start on a healthy disk");
    Run { journal, clock, engine, obs, inbox, second_runs, correlation, id }
}

/// Arm the fault right after `start`, so the first append that can fail is the first step record;
/// let the body run for ninety seconds of logical time; check the armed-phase contract; heal and
/// let the instance finish. Returns the journal's durable entries after the heal.
async fn fail_the_first_step_record_then_heal(
    run: &mut Run,
) -> Vec<overdrive_control_plane::journal::LoadedEntry> {
    run.journal.inject_fsync_failure();
    advance(&run.clock, Duration::from_secs(90)).await;

    assert!(
        run.engine.live_instances().contains(&run.correlation),
        "the instance must stay live while its step append is retried"
    );
    assert_eq!(
        run.second_runs.load(Ordering::SeqCst),
        0,
        "the body must not advance past a step whose record is not durable"
    );
    let rows = overdrive_core::traits::observation_store::ObservationStore::workflow_terminal_rows(
        run.obs.as_ref(),
    )
    .await
    .expect("rows");
    assert!(rows.is_empty(), "no terminal row while the step append fails: {rows:?}");
    assert_eq!(
        delivered_count(&mut run.inbox).await,
        1,
        "the step's effect fires once; only its append is retried"
    );
    let armed = peek_entries(&run.journal, &run.id).await;
    assert!(
        terminals(&armed).is_empty(),
        "no infrastructure terminal is journaled while the append fails: {armed:?}"
    );

    run.journal.clear_fsync_failure();
    let finished = advance_until(&run.clock, PAST_RETRY_CAP, || {
        !run.engine.live_instances().contains(&run.correlation)
    })
    .await;
    assert!(finished, "the instance must finish within the retry cap after the heal");
    run.journal.load_journal(&run.id).await.expect("healthy load after the heal")
}

/// Contract: a failed step record (landing off: it left nothing) is retried in place. The body
/// does not advance, nothing durable is added, no row appears, and the effect fires once; after
/// the heal the two steps are recorded once each and the instance completes. Fault stimulus:
/// `inject_fsync_failure` right after `start`, then `clear_fsync_failure`. Oracle: live set, row
/// store, inbox, journal read around the fault. `CONTRACT_SHAPE`: bounded-change (the instance's
/// journal, row and claim). RED-real.
#[tokio::test]
#[should_panic(expected = "the instance must stay live while its step append is retried")]
async fn a_failed_step_record_is_retried_in_place_and_the_body_does_not_advance() {
    let mut run = started_run(SimJournalStore::new()).await;

    let healed = fail_the_first_step_record_then_heal(&mut run).await;

    assert_eq!(run_results(&healed), 2, "each step recorded exactly once: {healed:?}");
    assert_eq!(terminals(&healed).len(), 1, "one Terminal: {healed:?}");
    assert_eq!(run.second_runs.load(Ordering::SeqCst), 1);
    assert_eq!(delivered_count(&mut run.inbox).await, 0, "the healed retry did not re-fire it");
    let rows = overdrive_core::traits::observation_store::ObservationStore::workflow_terminal_rows(
        run.obs.as_ref(),
    )
    .await
    .expect("rows");
    assert_eq!(
        rows.first().map(|(_, status)| status.clone()),
        terminals(&healed).first().cloned(),
        "the row is the journaled Terminal"
    );
}

/// GREEN-guard: with no fault the same instance records its two steps in order and completes, so
/// the armed-phase assertions above fail for the fault, not for the fixture. Oracle: journal,
/// live set.
#[tokio::test]
async fn on_a_healthy_journal_the_instance_records_both_steps_and_completes() {
    let mut run = started_run(SimJournalStore::new()).await;

    settle().await;
    let finished = advance_until(&run.clock, TICK * 5, || {
        !run.engine.live_instances().contains(&run.correlation)
    })
    .await;

    assert!(finished, "a healthy instance completes");
    let entries = run.journal.load_journal(&run.id).await.expect("load");
    assert_eq!(run_results(&entries), 2);
    assert_eq!(terminals(&entries).len(), 1);
    assert_eq!(delivered_count(&mut run.inbox).await, 1, "the effect fired once");
}
