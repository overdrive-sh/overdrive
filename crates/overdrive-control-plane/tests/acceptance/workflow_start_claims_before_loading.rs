//! Acceptance — `WorkflowEngine::start` resolves the workflow, takes the instance claim, and only
//! then loads the journal, so a stale load can never append a second `Terminal` (ADR-0405, P5;
//! `docs/feature/dst-seed-exploration/feature-delta.md` § "Workflow terminal publication").
//!
//! Driving port: `WorkflowEngine::start`. Driven ports faked: the scripted journal double (a load
//! can be held after it read, so the snapshot goes stale; a load or the `Started` append can fail),
//! the observation store, `SimClock`. Oracles: live set, stored journal, rows, the error `start`
//! returns.
//!
//! Pending form: a test that fails today is `#[should_panic(expected = ...)]` with its complete
//! body; tests without the marker pass today and guard what DELIVER must keep.
//!
//! CONTRACT_SHAPE: bounded-change (declared universe: the instance's journal, the row for the
//! correlation, the live claim for the correlation).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;

use overdrive_control_plane::workflow_runtime::WorkflowEngineError;

use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::workflow::{WorkflowName, WorkflowStart};

use overdrive_testing::placement;

use super::workflow_publication_support::{
    AppendFate, Kind, LoadCall, LoadFate, Process, boot_decider, instance, is_completed, settle,
    spec, world,
};

placement!(host_pure);

/// Contract (P5, the order inside `start`): the instance is claimed before its journal load
/// begins. Fault stimulus: the first load is held after it read. Oracle: live set while the load
/// is in flight, then the row after the release.
#[tokio::test]
#[should_panic(expected = "the instance must be claimed before its journal load begins")]
async fn start_claims_the_instance_before_it_loads_the_journal() {
    let (journal, clock, probes) = world();
    let release = Arc::new(Notify::new());
    let hold = Arc::clone(&release);
    journal.script_loads(move |call: &LoadCall| {
        if call.nth == 0 { LoadFate::HeldUntil(Arc::clone(&hold)) } else { LoadFate::Reads }
    });
    let process = boot_decider(&journal, &clock, &probes);

    tokio::join!(async { process.start(1).await }, async {
        settle().await;
        assert!(process.live(1), "the instance must be claimed before its journal load begins");
        release.notify_one();
    });
    let released = process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    assert!(released, "the drive ends and releases the claim");
    assert!(is_completed(&process.row(1).await.expect("published")), "the run completes");
}

/// Contract (P5 and P4, ADR-0405 trace): a second `start` for the same instance that arrives while
/// the first one's journal load is in flight cannot make the journal hold a second `Terminal` or
/// the row a second status, even though the first load's snapshot goes stale before it is used.
/// Fault stimulus: the first load is held after it read the (then empty) journal; the second
/// `start` runs while it is held; the first is then released. Oracle: stored journal, rows.
#[tokio::test]
#[should_panic(expected = "a stale load must not produce a second Terminal entry")]
async fn a_second_start_during_a_stale_load_cannot_append_a_second_terminal() {
    let (journal, clock, probes) = world();
    let release = Arc::new(Notify::new());
    let hold = Arc::clone(&release);
    journal.script_loads(move |call: &LoadCall| {
        if call.nth == 0 { LoadFate::HeldUntil(Arc::clone(&hold)) } else { LoadFate::Reads }
    });
    let process = boot_decider(&journal, &clock, &probes);

    tokio::join!(async { process.start(1).await }, async {
        settle().await;
        process.start(1).await;
        settle().await;
        release.notify_one();
    });
    settle().await;
    process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    let id = Process::id(1);
    assert_eq!(
        journal.terminals(&id).await.len(),
        1,
        "a stale load must not produce a second Terminal entry"
    );
    assert_eq!(journal.stored_count(&id, Kind::Started).await, 1, "one Started entry");
    let (correlation, _) = instance(1);
    let rows = process.obs.workflow_terminal_rows().await.expect("read rows");
    assert_eq!(
        rows.iter().filter(|(c, _)| *c == correlation).count(),
        1,
        "one row for the instance"
    );
    assert_eq!(probes.entered(), 1, "the body ran once");
}

/// Contract (P5, the same order for a journaled `Terminal`): the claim is held while the journal
/// of an already-finished instance loads, and the republish builds nothing, appends nothing and
/// releases the claim when it ends. Fault stimulus: the second process's load is held after it
/// read. Oracle: live set while the load is in flight, then row, stored journal, body count.
#[tokio::test]
#[should_panic(expected = "the instance must be claimed while a journaled Terminal is loaded")]
async fn a_republish_holds_the_claim_while_its_journal_loads_and_releases_it_when_it_ends() {
    let (journal, clock, probes) = world();
    let first = boot_decider(&journal, &clock, &probes);
    first.start(1).await;
    first.engine.join_all().await;
    let published = first.row(1).await.expect("the first run published");
    let id = Process::id(1);
    let entries_before = journal.entries(&id).await.len();
    let entered_once = probes.entered();
    drop(first);

    let release = Arc::new(Notify::new());
    let hold = Arc::clone(&release);
    let first_republish_load = journal.load_attempts(&id);
    journal.script_loads(move |call: &LoadCall| {
        if call.nth == first_republish_load {
            LoadFate::HeldUntil(Arc::clone(&hold))
        } else {
            LoadFate::Reads
        }
    });
    let second = boot_decider(&journal, &clock, &probes);

    tokio::join!(async { second.start(1).await }, async {
        settle().await;
        assert!(
            second.live(1),
            "the instance must be claimed while a journaled Terminal is loaded"
        );
        release.notify_one();
    });
    settle().await;

    assert_eq!(second.row(1).await, Some(published), "the journaled status is republished");
    assert!(!second.live(1), "the claim is released when the republish ends");
    assert_eq!(journal.entries(&id).await.len(), entries_before, "nothing was appended");
    assert_eq!(probes.entered(), entered_once, "the body is never re-driven");
}

/// Contract (P5, the one load): a healthy `start` loads the journal exactly once and the terminal
/// check and the drive use that load; no second load runs after the claim. Oracle: load attempts,
/// the row.
#[tokio::test]
async fn a_healthy_start_loads_the_journal_once_and_the_drive_uses_that_load() {
    let (journal, clock, probes) = world();
    let process = boot_decider(&journal, &clock, &probes);

    process.start(1).await;
    process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    assert!(is_completed(&process.row(1).await.expect("published")), "the run completes");
    assert_eq!(
        journal.load_attempts(&Process::id(1)),
        1,
        "one load serves the check and the drive"
    );
}

/// Contract (P5, the resolve comes first): a workflow kind that is not registered is refused
/// before any claim is taken or any load is made. Oracle: the returned error, live set, load
/// attempts, stored journal.
#[tokio::test]
async fn an_unregistered_workflow_is_refused_before_any_claim_or_load() {
    let (journal, clock, probes) = world();
    let process = boot_decider(&journal, &clock, &probes);
    let (correlation, id) = instance(1);
    let unknown = WorkflowStart {
        name: WorkflowName::new("not-a-registered-workflow").expect("kebab name"),
        input: spec().input,
    };

    let outcome = process.engine.start(&unknown, &correlation, &id).await;

    assert!(
        matches!(outcome, Err(WorkflowEngineError::UnknownWorkflow { .. })),
        "start refuses an unregistered workflow"
    );
    assert!(!process.live(1), "no claim was taken");
    assert_eq!(journal.load_attempts(&id), 0, "no load was made");
    assert!(journal.entries(&id).await.is_empty(), "nothing was appended");
}

/// Contract (P5, load error): a journal load that fails during `start` returns the error and
/// releases the claim; nothing was appended; the next `start` runs the instance. Fault stimulus:
/// the first load fails retryably. Oracle: the returned error, live set, stored journal, row.
#[tokio::test]
async fn a_failed_journal_load_in_start_returns_the_error_and_releases_the_claim() {
    let (journal, clock, probes) = world();
    journal.script_loads(
        |call: &LoadCall| {
            if call.nth == 0 { LoadFate::Io } else { LoadFate::Reads }
        },
    );
    let process = boot_decider(&journal, &clock, &probes);

    let outcome = process.try_start(1).await;
    assert!(
        matches!(outcome, Err(WorkflowEngineError::LoadJournal(_))),
        "start returns the load error"
    );
    assert!(!process.live(1), "the claim is released when the load fails");
    assert!(journal.entries(&Process::id(1)).await.is_empty(), "nothing was appended");

    process.start(1).await;
    process.advance_until(Duration::from_secs(10), || !process.live(1)).await;
    assert!(
        is_completed(&process.row(1).await.expect("published")),
        "the next start runs the instance"
    );
}

/// Contract (P5, `Started` append): a failed `Started` append returns the error to the caller and
/// releases the claim; it is not retried in place (it runs before any task exists). The next
/// `start` appends it and runs the instance. Fault stimulus: the first `Started` append fails
/// retryably. Oracle: the returned error, live set, append attempts, stored journal, row.
#[tokio::test]
async fn a_failed_started_append_returns_the_error_and_releases_the_claim() {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::Started && call.nth_of_kind == 0 {
            AppendFate::FailsUnlanded
        } else {
            AppendFate::Lands
        }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);

    let outcome = process.try_start(1).await;
    assert!(outcome.is_err(), "start returns the append error to the caller");
    assert!(!process.live(1), "the claim is released when the Started append fails");
    assert_eq!(
        journal.append_attempts(&id, Kind::Started),
        1,
        "the caller's append is not retried in place"
    );
    assert_eq!(journal.stored_count(&id, Kind::Started).await, 0, "no Started entry is stored");

    process.start(1).await;
    process.advance_until(Duration::from_secs(10), || !process.live(1)).await;
    assert_eq!(journal.stored_count(&id, Kind::Started).await, 1, "the next start appends it once");
    assert!(is_completed(&process.row(1).await.expect("published")), "and runs the instance");
}
