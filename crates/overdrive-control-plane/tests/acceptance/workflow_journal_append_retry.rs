//! Acceptance — a retryable journal failure on any append the engine or `ctx` makes, or on the
//! reload a re-drive performs, is retried in place and never reaches the workflow body
//! (ADR-0404; `docs/feature/dst-seed-exploration/feature-delta.md` § "Workflow terminal
//! publication", P6 to P8). Only a deterministic failure is terminal.
//!
//! Driving port: `WorkflowEngine::start`. Driven ports faked: the journal (a scripted double over
//! `SimJournalStore` that decides each attempt, see `workflow_publication_support`), the
//! observation store, `SimClock`. The retry wait is observed by advancing the injected clock in
//! bounded `STEP`s and reading the logical instant of each append attempt from the double; no
//! test awaits `join_all` while a fault is armed (the instance waits in its retry by design).
//!
//! The wait pinned by the delta: 1 s, doubling per consecutive failure of the same append, capped
//! at 60 s, each wait drawn uniformly from [wait/2, wait]. An observed gap between two attempts is
//! the wait rounded up to the next `STEP`, so the assertions are `W/2 <= gap < W + STEP`.
//!
//! Pending form: a test whose contract the engine does not yet meet is
//! `#[should_panic(expected = ...)]` with its complete body; the substring is the assertion text
//! that fails today. The marker comes off in the step that lands the behaviour. Tests without the
//! marker pass today and guard the contract.
//!
//! CONTRACT_SHAPE: bounded-change (declared universe: the instance's journal, the row for the
//! correlation, the live claim for the correlation).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use overdrive_control_plane::journal::WorkflowId;
use overdrive_core::workflow::{RunRetryPolicy, WorkflowStatus};

use overdrive_testing::placement;

use super::workflow_publication_support::{
    AppendCall, AppendFate, Captured, Flaky, Kind, LoadCall, LoadFate, Probes, Process, Rolling,
    STEP, ScriptedJournal, Sleeper, TwoFlaky, TwoSteps, boot, boot_decider, capture_engine_errors,
    explicit_failure, instance, is_completed, settle, world,
};

placement!(host_pure);

/// Every attempt of the step's `RunResult` append fails retryably while `down` is set.
fn step_appends_fail_while(
    down: &Arc<AtomicBool>,
) -> impl FnMut(&AppendCall) -> AppendFate + Send + 'static {
    let down = Arc::clone(down);
    move |call| {
        if call.kind == Kind::RunResult && down.load(Ordering::SeqCst) {
            AppendFate::FailsUnlanded
        } else {
            AppendFate::Lands
        }
    }
}

fn boot_flaky(
    journal: &Arc<ScriptedJournal>,
    clock: &Arc<overdrive_sim::adapters::clock::SimClock>,
    probes: &Probes,
    failing_drives: usize,
    policy: RunRetryPolicy,
) -> Process {
    let probes = probes.clone();
    boot(journal, clock, 0x5eed, move || Flaky { probes: probes.clone(), failing_drives, policy })
}

/// The engine's retry waits of one persistently failing step append, as the gaps between its
/// attempts, observed by stepping the injected clock. Stops after `attempts` attempts.
async fn gaps_of_a_persistent_step_append_failure(attempts: usize) -> (Vec<f64>, usize) {
    let (journal, clock, probes) = world();
    let down = Arc::new(AtomicBool::new(true));
    journal.script_appends(step_appends_fail_while(&down));
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    process
        .advance_until(Duration::from_secs(600), || {
            journal.append_attempts(&id, Kind::RunResult) >= attempts
        })
        .await;
    let times = journal.append_times(&id, Kind::RunResult);
    let gaps = times.windows(2).map(|pair| (pair[1] - pair[0]).as_secs_f64()).collect();
    (gaps, times.len())
}

/// The window the nth consecutive wait of one append is drawn from: 1 s doubling, capped at 60 s.
fn window(nth: usize) -> f64 {
    (2.0_f64.powi(i32::try_from(nth).unwrap())).min(60.0)
}

// ----- P6: retry in place ----------------------------------------------------------------------

/// Contract (P6, ctx op): a retryable failure of a step's journal append parks the body and is
/// retried in place; the body never sees an error, no terminal status is derived from it, and once
/// the disk heals the run completes. Fault stimulus: the first three `RunResult` appends fail.
/// Oracle: live set, row, stored journal, the body's own record of any `ctx` error.
#[tokio::test]
async fn a_failed_step_append_parks_the_body_and_is_retried_in_place_without_an_infrastructure_terminal()
 {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::RunResult && call.nth_of_kind < 3 {
            AppendFate::FailsUnlanded
        } else {
            AppendFate::Lands
        }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    settle().await;

    assert!(process.live(1), "the instance must stay live while its step append is retried");
    assert!(
        process.row(1).await.is_none(),
        "no row may be published while the step is not durable"
    );
    assert!(journal.terminals(&id).await.is_empty(), "no infrastructure terminal is journaled");

    let released = process.advance_until(Duration::from_secs(30), || !process.live(1)).await;
    assert!(released, "the retry succeeds once the disk lets the append through");
    let row = process.row(1).await.expect("the run published");
    assert!(is_completed(&row), "the run completes as if no fault had occurred: {row:?}");
    assert!(!probes.saw_ctx_error.load(Ordering::SeqCst), "the body never saw a persistence error");
    assert_eq!(probes.entered(), 1, "the body ran once and was parked, not re-driven");
    assert_eq!(
        journal.append_attempts(&id, Kind::RunResult),
        4,
        "three failed attempts then one that landed"
    );
    assert_eq!(journal.stored_count(&id, Kind::RunResult).await, 1, "one step record");
    assert_eq!(journal.terminals(&id).await.len(), 1, "one Terminal");
}

/// Contract (P6, re-drive reload): a retryable failure of the journal reload a re-drive performs
/// is retried in place: no status is decided, the body is not entered again until the reload
/// succeeds. Fault stimulus: the journal cannot be read from the moment the first retry attempt is
/// recorded until healed. Oracle: live set, row, journal, step run count, load attempts.
#[tokio::test]
async fn a_failed_re_drive_reload_is_retried_in_place_and_decides_no_status() {
    let (journal, clock, probes) = world();
    let reload_down = Arc::new(AtomicBool::new(false));
    let arm = Arc::clone(&reload_down);
    journal.script_appends(move |call| {
        if call.kind == Kind::RetryAttempted {
            arm.store(true, Ordering::SeqCst);
        }
        AppendFate::Lands
    });
    let read = Arc::clone(&reload_down);
    journal.script_loads(
        move |_: &LoadCall| {
            if read.load(Ordering::SeqCst) { LoadFate::Io } else { LoadFate::Reads }
        },
    );
    let process = boot_flaky(&journal, &clock, &probes, 1, RunRetryPolicy::default());
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    process.advance(Duration::from_secs(10)).await;

    assert!(process.live(1), "the instance must stay live while the re-drive reload fails");
    assert!(process.row(1).await.is_none(), "no status is decided while the reload fails");
    assert!(
        journal.terminals(&id).await.is_empty(),
        "no Terminal is journaled while the reload fails"
    );
    assert_eq!(probes.step_runs(), 1, "the body is not entered again until the reload succeeds");
    assert!(journal.load_attempts(&id) >= 3, "the reload is re-attempted in place");

    reload_down.store(false, Ordering::SeqCst);
    let released = process.advance_until(Duration::from_secs(70), || !process.live(1)).await;
    assert!(released, "the re-drive proceeds once the journal can be read");
    assert!(
        is_completed(&process.row(1).await.expect("the run published")),
        "the second drive completes"
    );
    assert_eq!(probes.step_runs(), 2, "the step ran once more, after the reload");
    assert!(!probes.saw_ctx_error.load(Ordering::SeqCst), "the body never saw a persistence error");
}

/// Contract (P6, retry bookkeeping): a retryable failure of the `RetryAttempted` append is retried
/// in place; it no longer converges the instance to `Failed`. Fault stimulus: the first two
/// `RetryAttempted` appends fail. Oracle: live set, row, journal, attempts.
#[tokio::test]
async fn a_failed_retry_attempt_record_is_retried_in_place_and_the_re_drive_goes_ahead() {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::RetryAttempted && call.nth_of_kind < 2 {
            AppendFate::FailsUnlanded
        } else {
            AppendFate::Lands
        }
    });
    let process = boot_flaky(&journal, &clock, &probes, 1, RunRetryPolicy::default());
    let id = Process::id(1);
    process.start(1).await;
    settle().await;

    assert!(
        process.live(1),
        "the instance must stay live while the RetryAttempted append is retried"
    );
    assert!(process.row(1).await.is_none(), "a failed attempt record decides no status");

    let released = process.advance_until(Duration::from_secs(30), || !process.live(1)).await;
    assert!(released, "the re-drive goes ahead once the attempt is recorded");
    assert!(is_completed(&process.row(1).await.expect("published")), "the second drive completes");
    assert_eq!(journal.stored_count(&id, Kind::RetryAttempted).await, 1, "one attempt record");
    assert_eq!(
        journal.append_attempts(&id, Kind::RetryAttempted),
        3,
        "two failed attempts then one that landed"
    );
    assert_eq!(probes.step_runs(), 2, "the step ran twice: the failed drive and the re-drive");
    assert!(!probes.saw_ctx_error.load(Ordering::SeqCst), "the body never saw a persistence error");
}

// ----- the retry mechanism ---------------------------------------------------------------------

/// Contract (T1 mechanism, growth, cap, jitter, no limit): consecutive waits of one failing append
/// double from one second and cap at sixty seconds, each wait is drawn from [wait/2, wait] and the
/// draws vary (a constant wait of half or of all of the window is not jitter), and the engine keeps
/// re-attempting without a limit. Fault stimulus: every `RunResult` append fails. Oracle: logical
/// instants of the append attempts.
#[tokio::test]
async fn the_retry_wait_doubles_is_capped_and_is_jittered_within_its_window() {
    let (gaps, attempts) = gaps_of_a_persistent_step_append_failure(12).await;

    assert!(
        attempts >= 12,
        "the engine must keep re-attempting the append with no attempt limit: {attempts} attempts"
    );
    for (nth, gap) in gaps.iter().enumerate() {
        let w = window(nth);
        assert!(
            *gap < w + STEP.as_secs_f64() + 1e-9,
            "wait {nth} was {gap}s but the window is {w}s (1 s doubling, capped at 60 s)"
        );
        assert!(*gap >= w / 2.0 - 1e-9, "wait {nth} was {gap}s, below half of its {w}s window");
    }
    assert!(gaps[8] > 30.0, "the capped waits are drawn from [30 s, 60 s], got {}", gaps[8]);
    // Spread across the draws of windows of 8 s and more, where the clock step is under 4 % of
    // the window: a constant wait (whole window or half of it) has a spread of at most the step.
    let ratios: Vec<f64> = gaps.iter().enumerate().skip(3).map(|(n, g)| g / window(n)).collect();
    let spread = ratios.iter().copied().fold(f64::MIN, f64::max)
        - ratios.iter().copied().fold(f64::MAX, f64::min);
    assert!(spread > 0.1, "the waits do not vary across draws (no jitter): {gaps:?}");
}

/// Contract (T1 mechanism, reset): the wait starts again at one second for the next append: after
/// four failed appends of a body's first step whose waits grew, a failed append of its second step
/// is re-attempted within one second. Fault stimulus: the first four attempts of the first step's
/// `RunResult` append and the first attempt of the second step's fail. Oracle: attempt instants.
#[tokio::test]
async fn the_retry_wait_starts_again_at_one_second_for_the_next_append() {
    let (journal, clock, probes) = world();
    // `nth_of_kind` counts every `RunResult` attempt of the instance: attempts 0 to 3 are the first
    // step's failures, attempt 4 lands it, attempt 5 is the second step's first try.
    journal.script_appends(|call| match call.kind {
        Kind::RunResult if call.nth_of_kind < 4 || call.nth_of_kind == 5 => {
            AppendFate::FailsUnlanded
        }
        _ => AppendFate::Lands,
    });
    let seen = probes.clone();
    let process = boot(&journal, &clock, 0x5eed, move || TwoSteps(seen.clone()));
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(120), || !process.live(1)).await;

    assert!(released, "the run finishes");
    assert_eq!(
        journal.append_attempts(&id, Kind::RunResult),
        7,
        "each step append is re-attempted until it succeeds: five attempts, then two"
    );
    let step_times = journal.append_times(&id, Kind::RunResult);
    let fourth_wait = (step_times[4] - step_times[3]).as_secs_f64();
    assert!(
        fourth_wait >= 4.0,
        "the fourth wait of the first step append drew from [4 s, 8 s]: {fourth_wait}"
    );
    let first_wait = (step_times[6] - step_times[5]).as_secs_f64();
    assert!(
        (0.5..1.0 + STEP.as_secs_f64() + 1e-9).contains(&first_wait),
        "the next append's first wait is drawn from [0.5 s, 1 s], got {first_wait}"
    );
}

/// Contract (T1 mechanism, separate jitter stream): the retry's randomness never changes what the
/// body sees. The same body, run with the same seed once on a healthy disk and once through four
/// failed step appends, returns the same two draws. Oracle: the completed outputs.
#[tokio::test]
async fn retries_never_change_the_randomness_the_body_sees() {
    async fn draws(fail_first_step_appends: usize) -> (u64, u64) {
        let (journal, clock, probes) = world();
        journal.script_appends(move |call| {
            if call.kind == Kind::RunResult && call.nth_of_kind < fail_first_step_appends {
                AppendFate::FailsUnlanded
            } else {
                AppendFate::Lands
            }
        });
        let seen = probes.clone();
        let process = boot(&journal, &clock, 0xfeed, move || Rolling(seen.clone()));
        process.start(1).await;
        process.advance_until(Duration::from_secs(120), || !process.live(1)).await;
        match process.row(1).await {
            Some(WorkflowStatus::Completed { output }) => {
                ciborium::from_reader(output.as_slice()).expect("decode the two draws")
            }
            other => panic!("the faulted run must complete with the body's output, got {other:?}"),
        }
    }

    let healthy = draws(0).await;
    let faulted = draws(4).await;
    assert_eq!(healthy, faulted, "a fault-dependent retry count changed body-visible randomness");
}

// ----- the error event -------------------------------------------------------------------------

/// Every field the first event of instance `n` pins (feature-delta U-22), by name and value:
/// `workflow_id`, `correlation`, `entry_kind` (`Some(label)` when the label is pinned, `None` for a
/// step's own entry, whose label the delta leaves to the label enum), `attempt` 1, `elapsed_ms` 0,
/// `journal_file` and the store `error` with its OS cause. The message gives no free-space advice.
fn assert_first_event_fields(first: &Captured, n: u32, entry_kind: Option<&str>) {
    let (correlation, id) = instance(n);
    let field = |name: &str| first.fields.get(name).unwrap_or_else(|| panic!("field {name}"));
    assert_eq!(*field("workflow_id"), id.to_string());
    assert_eq!(*field("correlation"), correlation.to_string());
    let label = field("entry_kind");
    match entry_kind {
        Some(expected) => assert_eq!(label, expected),
        None => assert!(
            !label.is_empty() && label != "terminal" && label != "reload",
            "the step's own entry kind label, got {label:?}"
        ),
    }
    assert_eq!(*field("attempt"), "1");
    assert_eq!(*field("elapsed_ms"), "0", "no time has passed since the operation's first failure");
    assert_eq!(*field("journal_file"), "workflow-journal.redb");
    assert!(
        field("error").contains("injected fsync failure"),
        "carries the store error and its OS cause: {:?}",
        field("error")
    );
    let message = field("message").to_lowercase();
    for advice in ["free space", "free-space", "free up", "disk space"] {
        assert!(!message.contains(advice), "the message must give no {advice:?} advice: {message}");
    }
}

/// Contract (error event, content): the first failure is logged as the error event
/// `workflow.journal.retry_failed` on target `overdrive::workflow_engine` with the pinned
/// structured fields, asserted by name and value and never by message text: the instance's
/// `workflow_id`, `correlation`, an `entry_kind` that is not `terminal` or `reload` (the step's own
/// entry), `attempt` 1, `elapsed_ms` 0, `journal_file` and the store `error` with its OS cause; the
/// message gives no free-space advice. Fault stimulus: every `RunResult` append
/// fails. Oracle: captured tracing events.
#[tokio::test]
async fn the_first_append_failure_is_logged_with_the_pinned_structured_fields() {
    let (journal, clock, probes) = world();
    let capture = capture_engine_errors(&clock);
    let down = Arc::new(AtomicBool::new(true));
    journal.script_appends(step_appends_fail_while(&down));
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    settle().await;

    let events = capture.retry_failed_for_instance(&id);
    assert!(!events.is_empty(), "the first failure of the append must be logged");
    let first = &events[0];
    assert_eq!(first.at, Duration::ZERO, "the first failure is logged when it happens, not later");
    assert_first_event_fields(first, 1, None);
}

/// Contract (error event, reload): a failing re-drive reload is logged with the same event and
/// `entry_kind` `reload`. Fault stimulus: the journal cannot be read from the moment the first
/// retry attempt is recorded. Oracle: captured tracing events.
#[tokio::test]
async fn a_failed_re_drive_reload_is_logged_with_the_reload_entry_kind() {
    let (journal, clock, probes) = world();
    let capture = capture_engine_errors(&clock);
    let _reload_down = reload_outage_after_the_first_retry_record(&journal);
    let process = boot_flaky(&journal, &clock, &probes, 1, RunRetryPolicy::default());
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    process.advance(Duration::from_secs(10)).await;

    let events = capture.retry_failed_for_instance(&id);
    let first = events.first().expect("the failed reload must be logged");
    assert_first_event_fields(first, 1, Some("reload"));
}

/// Contract (error event, rate limit): while the failure persists the event is emitted at most
/// once per sixty seconds of clock time for the instance, however many attempts are made, and the
/// limit is per instance: a second instance that starts thirty seconds after the first, inside the
/// first's quiet minute, still logs its own first failure. Fault stimulus: every `RunResult`
/// append of both instances fails for 230 s of logical time. Oracle: captured events and attempt
/// counts per instance.
#[tokio::test]
async fn the_append_failure_event_is_rate_limited_to_once_a_minute_per_instance() {
    let (journal, clock, probes) = world();
    let capture = capture_engine_errors(&clock);
    let down = Arc::new(AtomicBool::new(true));
    journal.script_appends(step_appends_fail_while(&down));
    let process = boot_decider(&journal, &clock, &probes);
    let first_id = Process::id(1);
    let second_id = Process::id(2);
    process.start(1).await;
    settle().await;
    process.advance(Duration::from_secs(30)).await;
    process.start(2).await;
    settle().await;
    process.advance(Duration::from_secs(200)).await;

    let number = |e: &Captured, name: &str| -> u64 {
        e.fields[name].parse().unwrap_or_else(|_| panic!("{name} is a number: {:?}", e.fields))
    };
    let assert_limited = |id: &WorkflowId, min_events: usize| {
        let events = capture.retry_failed_for_instance(id);
        assert!(
            events.len() >= min_events,
            "the append failure must be logged again after a minute: {} events",
            events.len()
        );
        for pair in events.windows(2) {
            let apart = pair[1].at.saturating_sub(pair[0].at).as_secs_f64();
            assert!(apart >= 60.0, "two events {apart}s apart for one instance");
            assert!(number(&pair[1], "attempt") > number(&pair[0], "attempt"), "attempt counts up");
        }
        assert_eq!(number(&events[0], "attempt"), 1);
        let attempts = journal.append_attempts(id, Kind::RunResult);
        assert!(
            attempts > 2 * events.len(),
            "{attempts} attempts must produce fewer events than {}",
            events.len()
        );
        events
    };

    let first = assert_limited(&first_id, 3);
    let second = assert_limited(&second_id, 2);
    let gap = second[0].at.saturating_sub(first[0].at);
    assert!(
        gap < Duration::from_secs(60),
        "the second instance's first event falls inside the first instance's minute: {gap:?}"
    );
}

// ----- deterministic failures are terminal -----------------------------------------------------

/// Contract (P6, deterministic ctx op): an append that can never succeed ends the instance as
/// `Failed { Explicit }`, is attempted once and is not retried. Fault stimulus: the step's append
/// returns the deterministic `Unusable`. Oracle: row, journal, attempts, live set.
#[tokio::test]
async fn a_deterministic_step_append_failure_ends_the_instance_failed_and_is_not_retried() {
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::RunResult { AppendFate::Unusable } else { AppendFate::Lands }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    assert!(released, "a deterministic failure ends the instance");
    let row = process.row(1).await.expect("a deterministic failure publishes its terminal");
    assert!(explicit_failure(&row), "the status is Failed {{ Explicit }}: {row:?}");
    assert_eq!(journal.terminals(&id).await, vec![row], "the row equals the journaled Terminal");
    assert_eq!(
        journal.append_attempts(&id, Kind::RunResult),
        1,
        "an unusable store is not retried"
    );
}

/// Contract (P6, deterministic bookkeeping): a `RetryAttempted` append that can never succeed ends
/// the instance as `Failed { Explicit }`, without a second attempt or a re-drive. Fault stimulus:
/// the `RetryAttempted` append returns `Unusable`. Oracle: row, attempts, step run count.
#[tokio::test]
async fn a_deterministic_retry_attempt_record_failure_ends_the_instance_failed_without_a_re_drive()
{
    let (journal, clock, probes) = world();
    journal.script_appends(|call| {
        if call.kind == Kind::RetryAttempted { AppendFate::Unusable } else { AppendFate::Lands }
    });
    let process = boot_flaky(&journal, &clock, &probes, 1, RunRetryPolicy::default());
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    assert!(released, "a deterministic failure ends the instance");
    let row = process.row(1).await.expect("published");
    assert!(explicit_failure(&row), "the status is Failed {{ Explicit }}: {row:?}");
    assert_eq!(journal.append_attempts(&id, Kind::RetryAttempted), 1, "not retried");
    assert_eq!(probes.step_runs(), 1, "no re-drive against an unjournaled attempt");
}

/// Contract (P6, deterministic reload): a re-drive reload that can never succeed ends the instance
/// as `Failed { Explicit }`, is attempted once and does not enter the body again. Fault stimulus:
/// the journal read returns `Unusable` from the first retry attempt on. Oracle: row, loads, step
/// run count.
#[tokio::test]
async fn a_deterministic_re_drive_reload_failure_ends_the_instance_failed_and_is_not_retried() {
    let (journal, clock, probes) = world();
    let unusable = Arc::new(AtomicBool::new(false));
    let arm = Arc::clone(&unusable);
    journal.script_appends(move |call| {
        if call.kind == Kind::RetryAttempted {
            arm.store(true, Ordering::SeqCst);
        }
        AppendFate::Lands
    });
    let read = Arc::clone(&unusable);
    journal.script_loads(move |_: &LoadCall| {
        if read.load(Ordering::SeqCst) { LoadFate::Unusable } else { LoadFate::Reads }
    });
    let process = boot_flaky(&journal, &clock, &probes, 1, RunRetryPolicy::default());
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    assert!(released, "a deterministic failure ends the instance");
    let row = process.row(1).await.expect("published");
    assert!(explicit_failure(&row), "the status is Failed {{ Explicit }}: {row:?}");
    assert_eq!(journal.load_attempts(&id), 2, "the first load and one failed reload, no retry");
    assert_eq!(probes.step_runs(), 1, "the body is not entered again");
}

/// Contract (P6, deterministic `Terminal`): a `Terminal` append that can never succeed is not
/// retried forever: the retry ends with the error event, nothing is published and the claim is
/// released. Fault stimulus: the `Terminal` append returns `Unusable`. Oracle: row, journal,
/// attempts, live set, captured events.
#[tokio::test]
async fn an_unusable_terminal_append_ends_the_retry_with_the_error_event_and_publishes_nothing() {
    let (journal, clock, probes) = world();
    let capture = capture_engine_errors(&clock);
    journal.script_appends(|call| {
        if call.kind == Kind::Terminal { AppendFate::Unusable } else { AppendFate::Lands }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    assert!(
        process.row(1).await.is_none(),
        "no row may be published when the Terminal append is unusable"
    );
    assert!(released, "the claim is released when the retry ends");
    assert!(journal.terminals(&id).await.is_empty(), "no Terminal was stored");
    assert_eq!(journal.append_attempts(&id, Kind::Terminal), 1, "an unusable store is not retried");
    let events = capture.retry_failed_for_instance(&id);
    assert_eq!(events.len(), 1, "the retry ends with exactly one error event");
    assert_eq!(events[0].fields["entry_kind"], "terminal");
    assert_eq!(events[0].fields["attempt"], "1", "attempt is the number of failures so far");
}

/// The two events one instance logs when a retryable failure is followed, inside the sixty seconds
/// of the first event's rate limit, by the deterministic failure that ends the retry: the first
/// failure (attempt 1, at the moment it happened) and the ending one (attempt 2), both of
/// `entry_kind` `kind`.
fn assert_the_ending_failure_is_logged_inside_the_minute(events: &[Captured], kind: Option<&str>) {
    assert_eq!(
        events.len(),
        2,
        "the failure that ends the retry must be logged as its own error event, even inside the \
         minute of the first one: {events:?}"
    );
    assert_first_event_fields(&events[0], 1, kind);
    let ending = &events[1];
    assert_eq!(ending.fields["attempt"], "2", "attempt is the number of failures so far");
    assert_eq!(ending.fields["entry_kind"], events[0].fields["entry_kind"]);
    assert!(
        ending.at.saturating_sub(events[0].at) < Duration::from_secs(60),
        "the ending failure falls inside the first event's rate-limit minute"
    );
}

/// Contract (error event, ending failure, ctx op): a deterministic failure that ends a retry
/// always emits the error event, also within a minute of an earlier retryable failure of the same
/// instance: the rate limit spaces retryable events, it never swallows the failure that ends the
/// retry. Fault stimulus: the step's first `RunResult` append fails retryably, every later one is
/// unusable. Oracle: captured events, row, journal, live set.
#[tokio::test]
async fn a_deterministic_step_append_failure_after_a_retryable_one_still_emits_the_ending_event() {
    let (journal, clock, probes) = world();
    let capture = capture_engine_errors(&clock);
    journal.script_appends(|call| match (call.kind, call.nth_of_kind) {
        (Kind::RunResult, 0) => AppendFate::FailsUnlanded,
        (Kind::RunResult, _) => AppendFate::Unusable,
        _ => AppendFate::Lands,
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    assert!(released, "the deterministic failure ends the instance");
    let row = process.row(1).await.expect("a deterministic failure publishes its terminal");
    assert!(explicit_failure(&row), "the status is Failed {{ Explicit }}: {row:?}");
    assert_eq!(journal.append_attempts(&id, Kind::RunResult), 2, "one retry, then the end");
    assert_the_ending_failure_is_logged_inside_the_minute(
        &capture.retry_failed_for_instance(&id),
        None,
    );
}

/// Contract (error event, ending failure, `Terminal`): the same for the `Terminal` append: after a
/// retryable failure, the deterministic one that ends the retry emits `workflow.journal.retry_failed`
/// with `entry_kind` `terminal`, publishes nothing and releases the claim. Fault stimulus: the first
/// `Terminal` append fails retryably, the next is unusable. Oracle: captured events, row, journal,
/// live set.
#[tokio::test]
async fn an_unusable_terminal_append_after_a_retryable_one_still_emits_the_ending_event() {
    let (journal, clock, probes) = world();
    let capture = capture_engine_errors(&clock);
    journal.script_appends(|call| match (call.kind, call.nth_of_kind) {
        (Kind::Terminal, 0) => AppendFate::FailsUnlanded,
        (Kind::Terminal, _) => AppendFate::Unusable,
        _ => AppendFate::Lands,
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    let released = process.advance_until(Duration::from_secs(10), || !process.live(1)).await;

    assert!(released, "the claim is released when the retry ends");
    assert!(process.row(1).await.is_none(), "no row may be published without a durable Terminal");
    assert!(journal.terminals(&id).await.is_empty(), "no Terminal was stored");
    assert_eq!(journal.append_attempts(&id, Kind::Terminal), 2, "one retry, then the end");
    assert_the_ending_failure_is_logged_inside_the_minute(
        &capture.retry_failed_for_instance(&id),
        Some("terminal"),
    );
}

// ----- P7: cooperative shutdown ----------------------------------------------------------------

/// Contract (P7): `request_shutdown` ends an instance that is waiting in a retry at its next sleep
/// boundary: no `Terminal`, no row, the claim released, the journal unchanged; calling it twice is
/// harmless; the next engine over the same journal re-drives the instance once the disk heals.
/// Fault stimulus: every `RunResult` append fails, then `request_shutdown`, then the heal. Oracle:
/// live set, row, stored journal length, the next engine's row.
#[tokio::test]
async fn request_shutdown_ends_a_waiting_instance_without_a_terminal_a_row_or_a_claim() {
    let (journal, clock, probes) = world();
    let down = Arc::new(AtomicBool::new(true));
    journal.script_appends(step_appends_fail_while(&down));
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    process.advance(Duration::from_secs(3)).await;
    assert!(journal.append_attempts(&id, Kind::RunResult) >= 1, "the step append was attempted");
    let stored_before = journal.entries(&id).await.len();

    process.engine.request_shutdown();
    process.engine.request_shutdown();
    process.advance(Duration::from_secs(70)).await;

    assert!(!process.live(1), "the claim is released when the waiting instance ends");
    process.engine.join_all().await;
    assert!(process.row(1).await.is_none(), "no row is written by a shutdown");
    assert!(journal.terminals(&id).await.is_empty(), "no Terminal is appended by a shutdown");
    assert_eq!(
        journal.entries(&id).await.len(),
        stored_before,
        "the shutdown leaves the journal unchanged"
    );

    down.store(false, Ordering::SeqCst);
    let next = boot_decider(&journal, &clock, &probes);
    next.start(1).await;
    let released = next.advance_until(Duration::from_secs(70), || !next.live(1)).await;
    assert!(released, "the next engine re-drives the instance from the journal");
    assert!(is_completed(&next.row(1).await.expect("published")), "and completes it");
}

/// Contract (P7, in-flight append): an append in flight when `request_shutdown` is called is not
/// interrupted: it completes, its entry is durable, and because it ended retryably the instance
/// reaches the retry's sleep boundary, sees the signal and ends with no `Terminal`, no row and the
/// claim released; the journal holds exactly the in-flight entry and the append is not attempted
/// again; the next engine over the same journal completes the instance from it. Fault stimulus:
/// the first step append is held open, lands, and returns the retryable error; the shutdown is
/// requested while it is held. Oracle: stored entries, append attempts, live set, row, the next
/// engine's row.
#[tokio::test]
async fn an_append_in_flight_at_shutdown_completes_and_the_instance_then_ends_without_a_terminal_a_row_or_a_claim()
 {
    let (journal, clock, probes) = world();
    let release = Arc::new(tokio::sync::Notify::new());
    let held = Arc::clone(&release);
    journal.script_appends(move |call| {
        if call.kind == Kind::RunResult && call.nth_of_kind == 0 {
            AppendFate::HeldUntil(Arc::clone(&held))
        } else {
            AppendFate::Lands
        }
    });
    let process = boot_decider(&journal, &clock, &probes);
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    assert_eq!(journal.append_attempts(&id, Kind::RunResult), 1, "the step append is in flight");
    assert_eq!(journal.stored_count(&id, Kind::RunResult).await, 0, "and nothing of it is stored");

    process.engine.request_shutdown();
    settle().await;
    assert!(process.live(1), "the shutdown does not interrupt the in-flight append");
    release.notify_one();
    process.advance(Duration::from_secs(70)).await;

    assert!(!process.live(1), "the claim is released when the instance ends at the boundary");
    process.engine.join_all().await;
    assert_eq!(
        journal.stored_count(&id, Kind::RunResult).await,
        1,
        "the in-flight entry completed and is durable"
    );
    assert_eq!(
        journal.append_attempts(&id, Kind::RunResult),
        1,
        "the append is not attempted again once the shutdown was requested"
    );
    assert!(process.row(1).await.is_none(), "no row is written by a shutdown");
    assert!(journal.terminals(&id).await.is_empty(), "no Terminal is appended by a shutdown");

    let next = boot_decider(&journal, &clock, &probes);
    next.start(1).await;
    let released = next.advance_until(Duration::from_secs(70), || !next.live(1)).await;
    assert!(released, "the next engine re-drives the instance from the journal");
    assert!(is_completed(&next.row(1).await.expect("published")), "and completes it");
    assert_eq!(
        journal.stored_count(&id, Kind::RunResult).await,
        1,
        "the durable entry is replayed, not appended a second time"
    );
}

/// Contract (P7, unaffected): a task that is not waiting in a retry is unaffected by
/// `request_shutdown`: an instance parked on a clock sleep still completes. Oracle: row, journal.
#[tokio::test]
async fn request_shutdown_leaves_an_instance_that_is_not_waiting_in_a_retry_alone() {
    let (journal, clock, probes) = world();
    let seen = probes.clone();
    let process = boot(&journal, &clock, 0x5eed, move || Sleeper(seen.clone()));
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    assert!(process.live(1), "the instance is parked on its sleep");

    process.engine.request_shutdown();
    let released = process.advance_until(Duration::from_secs(20), || !process.live(1)).await;

    assert!(released, "the sleeping instance finishes");
    let durable = journal.terminals(&id).await;
    assert_eq!(durable.len(), 1, "it journals its Terminal");
    assert_eq!(process.row(1).await.as_ref(), durable.first(), "and publishes it");
}

// ----- P8: the retry wait is not part of the step budget ---------------------------------------

/// The policy of the P8 tests: a ten-second `max_duration`.
const fn ten_second_budget() -> RunRetryPolicy {
    RunRetryPolicy {
        initial_delay: Duration::from_millis(50),
        exponentiation_factor: 2.0,
        max_delay: Duration::from_millis(200),
        max_attempts: 5,
        max_duration: Duration::from_secs(10),
    }
}

/// A journal whose reads fail from the moment the first `RetryAttempted` is recorded until
/// `reload_down` is cleared.
fn reload_outage_after_the_first_retry_record(journal: &Arc<ScriptedJournal>) -> Arc<AtomicBool> {
    let reload_down = Arc::new(AtomicBool::new(false));
    let arm = Arc::clone(&reload_down);
    journal.script_appends(move |call| {
        if call.kind == Kind::RetryAttempted && call.nth_of_kind == 0 {
            arm.store(true, Ordering::SeqCst);
        }
        AppendFate::Lands
    });
    let read = Arc::clone(&reload_down);
    journal.script_loads(
        move |_: &LoadCall| {
            if read.load(Ordering::SeqCst) { LoadFate::Io } else { LoadFate::Reads }
        },
    );
    reload_down
}

/// Contract (P8): the time an instance spends waiting in a retry is excluded from the elapsed time
/// of a step's `max_duration` gate. A step with a ten-second `max_duration` whose re-drive reload
/// waits a hundred seconds on a failing disk is not budget-exhausted by that wait. Fault stimulus:
/// the reload fails for 100 s of logical time. Oracle: row, step run count.
#[tokio::test]
async fn a_long_journal_outage_between_attempts_does_not_exhaust_the_step_budget() {
    let (journal, clock, probes) = world();
    let reload_down = reload_outage_after_the_first_retry_record(&journal);
    let process = boot_flaky(&journal, &clock, &probes, 2, ten_second_budget());
    process.start(1).await;
    settle().await;
    process.advance(Duration::from_secs(100)).await;
    reload_down.store(false, Ordering::SeqCst);
    process.advance_until(Duration::from_secs(70), || !process.live(1)).await;

    let row = process.row(1).await.expect("the instance ended and published");
    assert!(is_completed(&row), "a retry wait must not count toward max_duration: {row:?}");
    assert_eq!(probes.step_runs(), 3, "two failed drives and the drive that succeeded");
    let id = Process::id(1);
    assert_eq!(
        journal.stored_count(&id, Kind::RetryAttempted).await,
        2,
        "the reload retries recorded no step retry attempt: they consume none of max_attempts"
    );
    assert!(
        journal.load_attempts(&id) > usize::try_from(ten_second_budget().max_attempts).unwrap(),
        "the reload was re-attempted more often than max_attempts allows a step"
    );
}

/// Contract (P8, `RetryAttempted` append): the wait inside the append that records a retry attempt
/// is excluded from the elapsed time of the `max_duration` gate as well. A step with a ten-second
/// `max_duration` whose first `RetryAttempted` append waits a hundred seconds on a failing disk is
/// not budget-exhausted by that wait. Fault stimulus: every `RetryAttempted` append fails for 100 s
/// of logical time. Oracle: row, step run count, stored retry records.
#[tokio::test]
async fn a_long_journal_outage_inside_a_retry_attempt_record_does_not_exhaust_the_step_budget() {
    let (journal, clock, probes) = world();
    let down = Arc::new(AtomicBool::new(true));
    let outage = Arc::clone(&down);
    journal.script_appends(move |call| {
        if call.kind == Kind::RetryAttempted && outage.load(Ordering::SeqCst) {
            AppendFate::FailsUnlanded
        } else {
            AppendFate::Lands
        }
    });
    let process = boot_flaky(&journal, &clock, &probes, 2, ten_second_budget());
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    process.advance(Duration::from_secs(100)).await;
    down.store(false, Ordering::SeqCst);
    process.advance_until(Duration::from_secs(70), || !process.live(1)).await;

    let row = process.row(1).await.expect("the instance ended and published");
    assert!(is_completed(&row), "a retry wait must not count toward max_duration: {row:?}");
    assert_eq!(probes.step_runs(), 3, "two failed drives and the drive that succeeded");
    assert_eq!(journal.stored_count(&id, Kind::RetryAttempted).await, 2, "both retries recorded");
    assert!(
        journal.append_attempts(&id, Kind::RetryAttempted)
            > usize::try_from(ten_second_budget().max_attempts).unwrap(),
        "the record was re-attempted more often than max_attempts allows a step"
    );
}

/// Contract (P8, ctx-op append): the wait inside a later step's `RunResult` append is excluded as
/// well. The retry window opens at the instance's first failed step; the next drive's first step
/// succeeds but its record waits a hundred seconds on a failing disk, and the second step then
/// fails retryably inside the same window: that wait must not have used up `max_duration`. Fault
/// stimulus: every `RunResult` append fails for 100 s of logical time, from the moment the first
/// retry is recorded. Oracle: row, drives, stored retry records.
#[tokio::test]
async fn a_long_journal_outage_inside_a_step_record_does_not_exhaust_the_step_budget() {
    let (journal, clock, probes) = world();
    let down = Arc::new(AtomicBool::new(false));
    let outage = Arc::clone(&down);
    journal.script_appends(move |call| {
        if call.kind == Kind::RetryAttempted && call.nth_of_kind == 0 {
            outage.store(true, Ordering::SeqCst);
        }
        if call.kind == Kind::RunResult && outage.load(Ordering::SeqCst) {
            AppendFate::FailsUnlanded
        } else {
            AppendFate::Lands
        }
    });
    let probe = probes.clone();
    let process = boot(&journal, &clock, 0x5eed, move || TwoFlaky {
        probes: probe.clone(),
        policy: ten_second_budget(),
    });
    let id = Process::id(1);
    process.start(1).await;
    settle().await;
    process.advance(Duration::from_secs(100)).await;
    down.store(false, Ordering::SeqCst);
    process.advance_until(Duration::from_secs(70), || !process.live(1)).await;

    let row = process.row(1).await.expect("the instance ended and published");
    assert!(is_completed(&row), "a retry wait must not count toward max_duration: {row:?}");
    assert_eq!(probes.entered(), 3, "the first step fails, the second fails, then both succeed");
    assert_eq!(journal.stored_count(&id, Kind::RetryAttempted).await, 2, "both retries recorded");
    assert!(
        journal.append_attempts(&id, Kind::RunResult)
            > usize::try_from(ten_second_budget().max_attempts).unwrap(),
        "the step record was re-attempted more often than max_attempts allows a step"
    );
}
