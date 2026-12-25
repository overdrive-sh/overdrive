//! Acceptance — a retried journal append is idempotent by journal length (ADR-0407; delta §
//! "Journal port contract and redb recovery" § 2): a failed append may have committed the whole
//! entry, so before each re-attempt the engine reloads the journal and treats a run that is one
//! entry longer than it expects as the earlier attempt having committed. The first attempt of an
//! append does not reload; the reload itself retries.
//!
//! Driving port: `WorkflowEngine::start`. Driven ports faked: the scripted journal double, which
//! decides per attempt whether a failing append landed (no seed hunting), the observation store,
//! `SimClock`. Oracles: stored journal entries, append and load attempts, the row, the live set.
//! The unlanded `Terminal` retry is covered by `workflow_terminal_publication`.
//!
//! Pending form: a test that fails today is `#[should_panic(expected = ...)]` with its complete
//! body; the substring is the assertion text that fails against HEAD.
//!
//! CONTRACT_SHAPE: bounded-change (declared universe: the instance's journal, the row for the
//! correlation, the live claim for the correlation).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use overdrive_testing::placement;

use overdrive_core::workflow::RunRetryPolicy;

use super::workflow_publication_support::{
    AppendFate, Flaky, Kind, LoadCall, LoadFate, Process, TwoSteps, boot, boot_decider,
    is_completed, settle, world,
};

placement!(host_pure);

/// Contract (ADR-0407, ctx op that landed): a step append that failed but committed is success on
/// retry: exactly one step record, no second append call, the run completes. Fault stimulus: the
/// first `RunResult` append fails after it landed. Oracle: stored entries, append and load
/// attempts, the row.
#[tokio::test]
#[should_panic(expected = "exactly one step record")]
async fn a_failed_step_append_that_landed_is_success_on_retry_with_exactly_one_entry() {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::RunResult && call.nth_of_kind == 0 {
            AppendFate::FailsLanded
        } else {
            AppendFate::Lands
        }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(30), || !process.live(1)).await;

    let row = process.row(1).await;
    assert!(
        released && row.as_ref().is_some_and(is_completed),
        "the retry of a landed step append must complete the run: {row:?}"
    );
    assert_eq!(journal.stored_count(&id, Kind::RunResult).await, 1, "exactly one step record");
    assert_eq!(
        journal.append_attempts(&id, Kind::RunResult),
        1,
        "a committed attempt is not appended again"
    );
    assert!(journal.load_attempts(&id) >= 2, "the engine reloaded before deciding to re-attempt");
    assert!(!probes.saw_ctx_error.load(Ordering::SeqCst), "the body never saw a persistence error");
}

/// Contract (ADR-0407, ctx op that did not land): a step append that failed without committing is
/// appended once on retry: exactly one step record, two append calls. Fault stimulus: the first
/// `RunResult` append fails without landing. Oracle: stored entries, append attempts, the row.
#[tokio::test]
async fn a_failed_step_append_that_did_not_land_is_appended_once_on_retry() {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::RunResult && call.nth_of_kind == 0 {
            AppendFate::FailsUnlanded
        } else {
            AppendFate::Lands
        }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(30), || !process.live(1)).await;

    let row = process.row(1).await;
    assert!(
        released && row.as_ref().is_some_and(is_completed),
        "the retry of an unlanded step append must complete the run: {row:?}"
    );
    assert_eq!(journal.stored_count(&id, Kind::RunResult).await, 1, "exactly one step record");
    assert_eq!(
        journal.append_attempts(&id, Kind::RunResult),
        2,
        "the failed attempt and one retry"
    );
}

/// Contract (ADR-0407, the count is shared and covers every append): a step append that failed
/// but committed is counted when the retry confirms it, so a later append of the same instance
/// that also fails and is retried reloads to the length it expects (a mis-counted `p` would hit
/// the unreachable arm and end the run as a failure). Fault stimulus: the first step append fails
/// after it landed; the second step's first append fails without landing. Oracle: stored entries,
/// append and load attempts, the row.
#[tokio::test]
#[should_panic(expected = "exactly two step records")]
async fn a_confirmed_landed_append_is_counted_for_the_next_append_of_the_instance() {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| match (call.kind, call.nth_of_kind) {
        (Kind::RunResult, 0) => AppendFate::FailsLanded,
        (Kind::RunResult, 1) => AppendFate::FailsUnlanded,
        _ => AppendFate::Lands,
    });
    let probes_for_body = probes.clone();
    let process = boot(&journal, &clock, 0x5eed, move || TwoSteps(probes_for_body.clone()));
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(30), || !process.live(1)).await;

    let row = process.row(1).await;
    assert!(
        released && row.as_ref().is_some_and(is_completed),
        "both retried step appends must complete the run: {row:?}"
    );
    assert_eq!(journal.stored_count(&id, Kind::RunResult).await, 2, "exactly two step records");
    assert_eq!(
        journal.append_attempts(&id, Kind::RunResult),
        3,
        "the landed attempt is not repeated; the second step takes its failed attempt and one retry"
    );
    assert_eq!(journal.load_attempts(&id), 3, "the start load and one reload per retried append");
}

/// Contract (ADR-0407, the reload before a re-attempt): a reload happens before every re-attempt
/// and never before the first attempt of an append. Fault stimulus: the first two attempts of the
/// step append fail without landing. Oracle: append and load attempts, stored entries, the row.
#[tokio::test]
#[should_panic(
    expected = "one reload precedes each re-attempt and none precedes the first attempt"
)]
async fn a_step_append_that_fails_twice_is_preceded_by_a_reload_before_each_re_attempt() {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::RunResult && call.nth_of_kind < 2 {
            AppendFate::FailsUnlanded
        } else {
            AppendFate::Lands
        }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(30), || !process.live(1)).await;

    let row = process.row(1).await;
    assert!(
        released && row.as_ref().is_some_and(is_completed),
        "the third attempt completes the run: {row:?}"
    );
    assert_eq!(journal.append_attempts(&id, Kind::RunResult), 3, "two failures and one success");
    assert_eq!(journal.stored_count(&id, Kind::RunResult).await, 1, "exactly one step record");
    assert_eq!(
        journal.load_attempts(&id),
        3,
        "one reload precedes each re-attempt and none precedes the first attempt"
    );
}

/// Contract (ADR-0407, the reload retries): when the reload that confirms a landed step append
/// itself fails twice, the engine keeps retrying it and still writes no second step record. Fault
/// stimulus: the first step append fails after it landed, then the next two loads fail. Oracle:
/// stored entries, append and load attempts, the row, the live set.
#[tokio::test]
#[should_panic(expected = "exactly one step record")]
async fn the_reload_that_confirms_a_landed_step_append_is_itself_retried() {
    let (journal, clock, probes) = world();
    let loads_to_fail = Arc::new(AtomicUsize::new(0));
    let arm = Arc::clone(&loads_to_fail);
    journal.script_appends(move |call| {
        if call.kind == Kind::RunResult && call.nth_of_kind == 0 {
            arm.store(2, Ordering::SeqCst);
            AppendFate::FailsLanded
        } else {
            AppendFate::Lands
        }
    });
    let remaining = Arc::clone(&loads_to_fail);
    journal.script_loads(move |_: &LoadCall| {
        let left = remaining.load(Ordering::SeqCst);
        if left > 0 {
            remaining.store(left - 1, Ordering::SeqCst);
            LoadFate::Io
        } else {
            LoadFate::Reads
        }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    assert!(process.live(1), "the instance stays live while the confirming reload fails");
    assert!(process.row(1).await.is_none(), "no row while the step is unconfirmed");

    let released = process.advance_until(Duration::from_secs(30), || !process.live(1)).await;

    let row = process.row(1).await;
    assert!(
        released && row.as_ref().is_some_and(is_completed),
        "the retry ends once a reload succeeds and the run completes: {row:?}"
    );
    assert_eq!(journal.stored_count(&id, Kind::RunResult).await, 1, "exactly one step record");
    assert_eq!(
        journal.append_attempts(&id, Kind::RunResult),
        1,
        "the committed step record is not appended again"
    );
    assert_eq!(
        journal.load_attempts(&id),
        4,
        "the start load, two failed reloads and one that reads"
    );
}

/// Contract (ADR-0407, the count covers every kind of append, not only step results): a
/// `RetryAttempted` append that failed but committed is success on retry: one retry record, no
/// second append call. Fault stimulus: the first `RetryAttempted` append fails after it landed
/// (the step fails retryably once before). Oracle: stored entries, append attempts, the row.
#[tokio::test]
#[should_panic(expected = "exactly one retry record")]
async fn a_failed_retry_record_append_that_landed_is_success_on_retry_with_exactly_one_entry() {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::RetryAttempted && call.nth_of_kind == 0 {
            AppendFate::FailsLanded
        } else {
            AppendFate::Lands
        }
    });
    let probes_for_body = probes.clone();
    let process = boot(&journal, &clock, 0x5eed, move || Flaky {
        probes: probes_for_body.clone(),
        failing_drives: 1,
        policy: RunRetryPolicy::default(),
    });
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(30), || !process.live(1)).await;

    let row = process.row(1).await;
    assert!(
        released && row.as_ref().is_some_and(is_completed),
        "the retry of a landed retry record must complete the run: {row:?}"
    );
    assert_eq!(
        journal.stored_count(&id, Kind::RetryAttempted).await,
        1,
        "exactly one retry record"
    );
    assert_eq!(
        journal.append_attempts(&id, Kind::RetryAttempted),
        1,
        "a committed attempt is not appended again"
    );
    assert_eq!(probes.step_runs(), 2, "one failed run of the step and one that succeeds");
}

/// Contract (ADR-0407 and P1, `Terminal` that landed): a `Terminal` append that failed but
/// committed is not published before the retry's reload confirms it, and is never appended a
/// second time. Fault stimulus: the first `Terminal` append fails after it landed. Oracle: row
/// right after the failure, then stored terminals, append and load attempts, the row.
#[tokio::test]
#[should_panic(expected = "the row must wait for the retry to confirm the landed Terminal")]
async fn a_failed_terminal_append_that_landed_is_confirmed_by_reload_and_never_appended_twice() {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::Terminal && call.nth_of_kind == 0 {
            AppendFate::FailsLanded
        } else {
            AppendFate::Lands
        }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    settle().await;

    assert!(
        process.row(1).await.is_none(),
        "the row must wait for the retry to confirm the landed Terminal"
    );
    assert!(process.live(1), "the instance stays live until the Terminal is confirmed");
    let loads_before = journal.load_attempts(&id);

    let released = process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    assert!(released, "the retry confirms the Terminal and releases the claim");
    let durable = journal.terminals(&id).await;
    assert_eq!(durable.len(), 1, "exactly one Terminal entry");
    assert_eq!(
        journal.append_attempts(&id, Kind::Terminal),
        1,
        "the committed Terminal is not appended again"
    );
    assert!(journal.load_attempts(&id) > loads_before, "the retry reloaded the journal first");
    assert_eq!(
        process.row(1).await.as_ref(),
        durable.first(),
        "the row equals the journaled Terminal"
    );
}

/// Contract (ADR-0407, the reload retries): when the reload that confirms a landed `Terminal`
/// itself fails twice, the engine keeps retrying it and still writes no second `Terminal`. Fault
/// stimulus: the first `Terminal` append fails after it landed, then the next two loads fail.
/// Oracle: stored terminals, append attempts, the row, the live set.
#[tokio::test]
#[should_panic(expected = "the instance must stay live while the confirming reload fails")]
async fn the_reload_that_confirms_a_landed_terminal_is_itself_retried() {
    let (journal, clock, probes) = world();
    let loads_to_fail = Arc::new(AtomicUsize::new(0));
    let arm = Arc::clone(&loads_to_fail);
    journal.script_appends(move |call| {
        if call.kind == Kind::Terminal && call.nth_of_kind == 0 {
            arm.store(2, Ordering::SeqCst);
            AppendFate::FailsLanded
        } else {
            AppendFate::Lands
        }
    });
    let remaining = Arc::clone(&loads_to_fail);
    journal.script_loads(move |_: &LoadCall| {
        let left = remaining.load(Ordering::SeqCst);
        if left > 0 {
            remaining.store(left - 1, Ordering::SeqCst);
            LoadFate::Io
        } else {
            LoadFate::Reads
        }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    assert!(process.live(1), "the instance must stay live while the confirming reload fails");
    assert!(process.row(1).await.is_none(), "no row while the Terminal is unconfirmed");

    let released = process.advance_until(Duration::from_secs(30), || !process.live(1)).await;

    assert!(released, "the retry ends once a reload succeeds");
    let durable = journal.terminals(&id).await;
    assert_eq!(durable.len(), 1, "exactly one Terminal entry");
    assert_eq!(
        journal.append_attempts(&id, Kind::Terminal),
        1,
        "the committed Terminal is not appended again"
    );
    assert_eq!(
        process.row(1).await.as_ref(),
        durable.first(),
        "the row equals the journaled Terminal"
    );
}
