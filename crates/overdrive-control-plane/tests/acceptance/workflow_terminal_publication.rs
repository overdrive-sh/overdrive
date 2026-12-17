//! Acceptance — a workflow terminal row is published only from a `Terminal` entry that is durable
//! in the instance's journal, so a reported terminal outcome never changes (ADR-0403,
//! postconditions P1 to P4; `docs/feature/dst-seed-exploration/feature-delta.md` § "Workflow
//! terminal publication").
//!
//! Driving port: `WorkflowEngine::start`. Driven ports faked: the journal (a scripted double over
//! `SimJournalStore`, see `workflow_publication_support`), `SimObservationStore` (the row store,
//! `inject_write_failure`), `SimClock` (the retry park). Oracles are port reads only: the stored
//! journal entries, `ObservationStore::workflow_terminal_rows`, `WorkflowEngine::live_instances`.
//! Evidence tier: Tier 1, default lane, current-thread runtime (the tests settle by yielding; time
//! moves only through `SimClock::tick`, in bounded steps).
//!
//! The fault stimulus is the `Terminal` append failing while the body has already decided: the
//! `Decider` body reads an external fact when it decides, so a re-drive after a restart can decide
//! differently (the counterexample of ADR-0403). A retryable journal failure never reaches the
//! body (ADR-0404), so the fault is placed on the `Terminal` append, not on a step.
//!
//! Pending form: a test that fails today is `#[should_panic(expected = ...)]` with its complete
//! body; the substring is the assertion text that fails against HEAD. DELIVER's engine change
//! removes the marker. Tests without the marker pass today and guard what DELIVER must keep.
//!
//! CONTRACT_SHAPE: bounded-change (declared universe: the instance's journal, the row for the
//! correlation, the live claim for the correlation).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use overdrive_core::traits::observation_store::ObservationStoreError;

use overdrive_testing::placement;

use super::workflow_publication_support::{
    AppendCall, AppendFate, Kind, Process, boot_decider, instance, is_completed, settle, world,
};

placement!(host_pure);

/// A script that fails every `Terminal` append of `target` (or of any instance when `None`) while
/// `down` is set, and lets everything else through.
fn terminal_appends_fail_while(
    down: &Arc<AtomicBool>,
    target: Option<u32>,
) -> impl FnMut(&AppendCall) -> AppendFate + Send + 'static {
    let down = Arc::clone(down);
    move |call| {
        let selected = target.is_none_or(|n| call.id == instance(n).1);
        if selected && call.kind == Kind::Terminal && down.load(Ordering::SeqCst) {
            AppendFate::FailsUnlanded
        } else {
            AppendFate::Lands
        }
    }
}

// ----- P1: the healthy order -------------------------------------------------------------------

/// Contract (P1, gate available): on a healthy disk the row equals the one `Terminal` the journal
/// holds, and the claim is released after it. Oracle: journal, row, live set.
#[tokio::test]
async fn a_healthy_run_publishes_the_row_from_the_one_durable_terminal() {
    let (journal, clock, probes) = world();
    let process = boot_decider(&journal, &clock, &probes);
    process.start(1).await;
    process.engine.join_all().await;

    let durable = journal.terminals(&Process::id(1)).await;
    assert_eq!(durable.len(), 1, "exactly one Terminal entry is journaled");
    assert_eq!(
        process.row(1).await.as_ref(),
        durable.first(),
        "the row equals the journaled Terminal"
    );
    assert!(is_completed(&durable[0]), "a healthy disk completes");
    assert!(!process.live(1), "the claim is released after the row");
}

// ----- P2: a failed Terminal append ------------------------------------------------------------

/// Contract (P2, gate unavailable): while the `Terminal` append fails the instance stays live, no
/// row is written, the journal holds no `Terminal` and the body is not re-driven; the engine keeps
/// re-attempting the append. Fault stimulus: every `Terminal` append fails (retryable). Oracle:
/// live set, row read, stored journal, body entry count, append attempts.
#[tokio::test]
#[should_panic(expected = "the instance must stay live while its Terminal append fails")]
async fn a_failed_terminal_append_keeps_the_instance_live_and_publishes_no_row() {
    let (journal, clock, probes) = world();
    let down = Arc::new(AtomicBool::new(true));
    journal.script_appends(terminal_appends_fail_while(&down, None));
    let process = boot_decider(&journal, &clock, &probes);
    process.start(1).await;
    settle().await;
    process.advance(Duration::from_secs(10)).await;

    assert!(process.live(1), "the instance must stay live while its Terminal append fails");
    assert!(
        process.row(1).await.is_none(),
        "no row may be written while the Terminal is not durable"
    );
    assert!(journal.terminals(&Process::id(1)).await.is_empty(), "the failed append left no entry");
    assert_eq!(probes.entered(), 1, "the body is not re-driven while the append fails");
    assert!(
        journal.append_attempts(&Process::id(1), Kind::Terminal) >= 2,
        "the engine keeps re-attempting the same Terminal append",
    );
}

/// Contract (P1 and P2, retry): the row never appears before the `Terminal` is durable at any
/// observed step; once the journal heals, the engine's retry appends the SAME decided status and
/// only then publishes it; the claim is then released. Fault stimulus: the failure of the test
/// above, then cleared. Oracle: row, stored journal, live set, sampled at every clock step.
#[tokio::test]
#[should_panic(expected = "no row may exist before the Terminal is durable")]
async fn a_failed_terminal_append_retried_after_the_heal_publishes_the_status_it_decided() {
    let (journal, clock, probes) = world();
    let down = Arc::new(AtomicBool::new(true));
    journal.script_appends(terminal_appends_fail_while(&down, None));
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    assert!(process.row(1).await.is_none(), "no row may exist before the Terminal is durable");

    for _ in 0..8 {
        process.advance(Duration::from_secs(1)).await;
        assert!(process.row(1).await.is_none(), "no row may exist before the Terminal is durable");
    }
    down.store(false, Ordering::SeqCst);
    let released = process.advance_until(Duration::from_secs(70), || !process.live(1)).await;

    assert!(released, "the retry appends after the heal and the claim is released");
    let durable = journal.terminals(&id).await;
    assert_eq!(durable.len(), 1, "the retry appended exactly one Terminal");
    assert!(is_completed(&durable[0]), "the decided status is the one the body decided");
    assert_eq!(
        process.row(1).await.as_ref(),
        durable.first(),
        "the row equals the journaled Terminal"
    );
    assert_eq!(probes.entered(), 1, "the body was driven once, never re-driven");
}

/// Contract (P4, no extra start): after the journal heals and with NO further `start`, the
/// instance whose `Terminal` append failed leaves the live set on its own, the journal holds
/// exactly one `Terminal`, and the row equals it. Fault stimulus: the decided `Terminal` append
/// fails, the disk heals, nothing else is called. Oracle: live set, stored journal, row.
#[tokio::test]
#[should_panic(
    expected = "the healed instance must hold exactly one Terminal without a further start"
)]
async fn a_healed_instance_finishes_on_its_own_without_a_further_start() {
    let (journal, clock, probes) = world();
    let down = Arc::new(AtomicBool::new(true));
    journal.script_appends(terminal_appends_fail_while(&down, None));
    let process = boot_decider(&journal, &clock, &probes);
    process.start(1).await;
    settle().await;
    process.advance(Duration::from_secs(3)).await;

    down.store(false, Ordering::SeqCst);
    let released = process.advance_until(Duration::from_secs(70), || !process.live(1)).await;

    let durable = journal.terminals(&Process::id(1)).await;
    assert_eq!(
        durable.len(),
        1,
        "the healed instance must hold exactly one Terminal without a further start"
    );
    assert!(released, "the instance leaves the live set");
    assert_eq!(process.row(1).await.as_ref(), durable.first(), "the row equals the Terminal");
}

// ----- P4: stability across a restart ----------------------------------------------------------

/// Contract (P1 and P4): across a process death between the failed append and the heal, the
/// statuses ever published for the correlation hold at most one distinct value, and the journal
/// holds one `Terminal`. Fault stimulus: the body decides `Failed` (the external fact refuses) while
/// the `Terminal` append fails; the process dies; the external fact changes; the disk heals; the
/// next process starts the instance. Oracle: rows read from both processes, stored journal.
#[tokio::test]
#[should_panic(expected = "a reported terminal changed across the restart")]
async fn a_failed_terminal_append_then_a_restart_never_changes_the_reported_terminal() {
    let (journal, clock, probes) = world();
    let down = Arc::new(AtomicBool::new(true));
    journal.script_appends(terminal_appends_fail_while(&down, None));
    probes.refuse.store(true, Ordering::SeqCst);
    let first = boot_decider(&journal, &clock, &probes);
    first.start(1).await;
    settle().await;
    first.advance(Duration::from_secs(3)).await;
    let mut ever: Vec<_> = first.row(1).await.into_iter().collect();
    drop(first);

    probes.refuse.store(false, Ordering::SeqCst);
    down.store(false, Ordering::SeqCst);
    let second = boot_decider(&journal, &clock, &probes);
    second.start(1).await;
    second.advance_until(Duration::from_secs(70), || !second.live(1)).await;
    ever.extend(second.row(1).await);

    ever.dedup();
    assert!(ever.len() <= 1, "a reported terminal changed across the restart: {ever:?}");
    let durable = journal.terminals(&Process::id(1)).await;
    assert_eq!(durable.len(), 1, "one Terminal in the journal after the restart");
    assert_eq!(
        second.row(1).await.as_ref(),
        durable.first(),
        "the final row is the journaled Terminal"
    );
}

// ----- P3: a journaled Terminal ----------------------------------------------------------------

/// Contract (P3): `start` on a journal that already holds a `Terminal` republishes it and builds
/// nothing: no body entry, no second `Terminal`, no claim. Oracle: row, journal, body count, live.
#[tokio::test]
async fn a_journaled_terminal_is_republished_and_the_body_is_never_redriven() {
    let (journal, clock, probes) = world();
    let first = boot_decider(&journal, &clock, &probes);
    first.start(1).await;
    first.engine.join_all().await;
    let published = first.row(1).await.expect("the first run published");
    let entered_once = probes.entered();
    let entries_before = journal.entries(&Process::id(1)).await.len();
    drop(first);

    let second = boot_decider(&journal, &clock, &probes);
    second.start(1).await;
    settle().await;

    assert_eq!(
        second.row(1).await,
        Some(published),
        "the journaled status is republished unchanged"
    );
    assert_eq!(probes.entered(), entered_once, "the body is never re-driven");
    assert!(!second.live(1), "a republish holds no claim once it ends");
    assert_eq!(
        journal.entries(&Process::id(1)).await.len(),
        entries_before,
        "no Started and no second Terminal were appended"
    );
}

/// Contract (P3, failed row write): a row write that fails after the `Terminal` is durable ends
/// the task and releases the claim; the next `start` republishes the journaled status. Fault
/// stimulus: one queued observation write failure. Oracle: row, journal, live set.
#[tokio::test]
async fn a_failed_row_write_after_a_durable_terminal_releases_the_claim_and_the_next_start_republishes()
 {
    let (journal, clock, probes) = world();
    let process = boot_decider(&journal, &clock, &probes);
    process.start(1).await;
    process
        .obs
        .inject_write_failure(ObservationStoreError::Io(std::io::Error::other("row store down")));
    process.engine.join_all().await;

    let durable = journal.terminals(&Process::id(1)).await;
    assert_eq!(durable.len(), 1, "the Terminal is durable");
    assert!(process.row(1).await.is_none(), "the failed row write left no row");
    assert!(!process.live(1), "the claim is released after the failed row write");

    process.start(1).await;
    settle().await;
    assert_eq!(process.row(1).await.as_ref(), durable.first(), "the next start republishes it");
    assert_eq!(journal.terminals(&Process::id(1)).await.len(), 1, "still exactly one Terminal");
}

// ----- unaffected instances --------------------------------------------------------------------

/// Contract (P2, unrelated state): a failed `Terminal` append of one instance leaves another
/// instance's row, journal and claim alone, through the heal and a restart. Fault stimulus: the
/// failure armed for instance 1 only, after instance 2 finished. Oracle: instance 2's row, journal
/// and claim before and after.
#[tokio::test]
async fn a_second_instance_keeps_its_row_and_journal_through_the_first_ones_append_failure() {
    let (journal, clock, probes) = world();
    let first = boot_decider(&journal, &clock, &probes);
    first.start(2).await;
    first.engine.join_all().await;
    let row_before = first.row(2).await.expect("instance 2 published");
    let journal_before = journal.terminals(&Process::id(2)).await;

    let down = Arc::new(AtomicBool::new(true));
    journal.script_appends(terminal_appends_fail_while(&down, Some(1)));
    first.start(1).await;
    settle().await;
    first.advance(Duration::from_secs(3)).await;
    assert_eq!(first.row(2).await, Some(row_before.clone()), "instance 2's row is untouched");
    assert!(!first.live(2), "instance 2 holds no claim");
    assert_eq!(
        journal.terminals(&Process::id(2)).await,
        journal_before,
        "instance 2's journal is untouched"
    );
    drop(first);

    down.store(false, Ordering::SeqCst);
    let second = boot_decider(&journal, &clock, &probes);
    second.start(2).await;
    settle().await;
    assert_eq!(second.row(2).await, Some(row_before), "instance 2 republishes the same status");
    assert_eq!(journal.terminals(&Process::id(2)).await, journal_before, "and appends nothing");
}
