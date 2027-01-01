//! What a standing stop intent shows: the stuck-stop field of `describe` and the backend row the
//! allocation leaves at its intent (ADR-0443; feature-delta sections 3.4e, "Backend membership,
//! capacity, identity" and "The stuck-stop signal").
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the `alloc_status` response's `stop_pending` field and
//! the workload's `service_backends` rows; the oracle is the JSON by field name and the
//! observation store's rows.

use std::time::Duration;

use overdrive_core::traits::clock::Clock as _;
use overdrive_core::traits::stop_intent::STOP_OVERDUE_AFTER;
use serde_json::Value;

use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::event_capture::EventCapture;
use super::super::workload_deletion::support::Node;
use super::{decode, running_alloc, stop_intents};

const ID: &str = "stopper";

async fn stop_pending(node: &Node) -> Option<Value> {
    node.allocation_rows_json(ID).await.into_iter().next()?.get("stop_pending").cloned()
}

/// Given a committed stop whose destruction is not observed
/// When the operator reads the allocation status below and then above the overdue threshold
/// Then the row shows the stop as requested by the operator, not overdue at first and overdue after
/// 108 seconds have passed since the intent was recorded.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the alloc_status row carries no stop_pending for a committed stop")]
async fn a_stuck_stop_is_shown_as_requested_and_marked_overdue_past_the_threshold() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let _alloc = running_alloc(&node, ID).await;

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(3).await;

    let shown = stop_pending(&node)
        .await
        .expect("the alloc_status row carries no stop_pending for a committed stop");
    assert_eq!(shown.get("by").and_then(Value::as_str), Some("operator"), "the stop's class");
    assert!(shown.get("requested_at").is_some(), "the request time is shown");
    assert_eq!(shown.get("overdue").and_then(Value::as_bool), Some(false), "below the threshold");

    node.clock.tick(Duration::from_secs(100));
    let below = stop_pending(&node).await.expect("still shown");
    assert_eq!(
        below.get("overdue").and_then(Value::as_bool),
        Some(false),
        "about 100 s after the request is below the 108 s threshold"
    );

    node.clock.tick(Duration::from_secs(10));
    let above = stop_pending(&node).await.expect("still shown");
    assert_eq!(
        above.get("overdue").and_then(Value::as_bool),
        Some(true),
        "about 110 s after the request is above the 108 s threshold"
    );
    node.shutdown().await;
}

/// Given a running Service whose stop is committed and whose destruction is owed
/// When its backend rows are read
/// Then the allocation has left them at the intent, while its row is still `Running`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the allocation is still a backend of its service at its stop intent")]
async fn the_allocation_leaves_its_backend_row_at_the_stop_intent() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let backends = || async {
        node.service_backend_rows().await.iter().map(|row| row.backends.len()).sum::<usize>()
    };
    node.tick_until("the running service is a backend", || async { backends().await == 1 }).await;

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(5).await;

    assert_eq!(node.running_count(ID).await, 1, "the row is still Running: destruction is owed");
    assert_eq!(
        backends().await,
        0,
        "the allocation is still a backend of its service at its stop intent"
    );
    node.shutdown().await;
}

/// The overdue boundary is `now - recorded_at >= STOP_OVERDUE_AFTER` on the injected clock, so a
/// stop read one millisecond before the threshold is not overdue and one read exactly at it is.
/// Given a committed stop whose destruction is owed, timed from the intent's own `recorded_at`
/// When the clock stands one millisecond short of the threshold, then exactly at it
/// Then `stop_pending.overdue` is false, then true.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "no stop intent stands to time the overdue boundary from")]
async fn a_stuck_stop_is_overdue_exactly_at_the_threshold_and_not_a_millisecond_before() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let alloc = running_alloc(&node, ID).await;

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(3).await;

    let intents = stop_intents(&node, ID).await;
    let bytes =
        intents.get(&alloc).expect("no stop intent stands to time the overdue boundary from");
    let recorded_at = decode(bytes).recorded_at.as_unix_duration();
    let threshold_at = recorded_at + STOP_OVERDUE_AFTER;
    let remaining = threshold_at.saturating_sub(node.clock.unix_now());
    node.clock.tick(remaining.saturating_sub(Duration::from_millis(1)));
    let short = stop_pending(&node).await.expect("the stop is shown");
    assert_eq!(
        short.get("overdue").and_then(Value::as_bool),
        Some(false),
        "one millisecond short of the threshold is not overdue"
    );

    node.clock.tick(Duration::from_millis(1));
    let at = stop_pending(&node).await.expect("the stop is shown");
    assert_eq!(
        at.get("overdue").and_then(Value::as_bool),
        Some(true),
        "exactly at the threshold is overdue (`>=`)"
    );
    node.shutdown().await;
}

/// A wall clock that steps back past a stop's request is not overdue and never panics the handler.
/// Given a committed stop whose destruction is owed
/// When the wall clock steps back an hour and the allocation status is read
/// Then the stop is shown, `overdue` is false and the read succeeds.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the alloc_status row carries no stop_pending for a committed stop")]
async fn a_wall_clock_that_steps_back_is_not_overdue_and_never_panics_the_read() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let _alloc = running_alloc(&node, ID).await;

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(3).await;
    assert!(
        stop_pending(&node).await.is_some(),
        "the alloc_status row carries no stop_pending for a committed stop"
    );

    node.clock.step_wall_clock_back(Duration::from_secs(3_600));
    let shown = stop_pending(&node).await.expect("the stop is still shown after the step back");
    assert_eq!(
        shown.get("overdue").and_then(Value::as_bool),
        Some(false),
        "a request later than now is not overdue"
    );
    node.shutdown().await;
}

/// The arm logs `stop.completion_overdue` on a pass over a committed intent at or past the threshold,
/// and on no pass below it.
/// Given a committed stop whose destruction keeps failing, its passes paced on the injected clock
/// When a pass lands below the threshold, then one lands above it
/// Then the event is absent below and present above, naming the allocation.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the arm emitted no stop.completion_overdue event past the threshold")]
async fn the_arm_logs_a_completion_overdue_event_only_at_or_past_the_threshold() {
    const EVENT: &str = "stop.completion_overdue";
    let capture = EventCapture::install();
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let alloc = running_alloc(&node, ID).await;

    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);
    node.settle(3).await;
    node.clock.tick(Duration::from_secs(60));
    node.settle(3).await;
    assert!(
        capture.named(EVENT).is_empty(),
        "a pass below the threshold logged {EVENT}: {:?}",
        capture.named(EVENT)
    );

    node.clock.tick(Duration::from_secs(60));
    node.settle(5).await;
    let logged = capture.named(EVENT);
    assert!(
        !logged.is_empty(),
        "the arm emitted no stop.completion_overdue event past the threshold"
    );
    assert!(
        logged.iter().any(|event| event.fields.values().any(|v| v.contains(alloc.as_str()))),
        "the event names the allocation, got {logged:?}"
    );
    node.shutdown().await;
}
