//! What a standing stop intent shows: the stuck-stop field of `describe` and the backend row the
//! allocation leaves at its intent (ADR-0443; feature-delta sections 3.4e, "Backend membership,
//! capacity, identity" and "The stuck-stop signal").
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the `alloc_status` response's `stop_pending` field and
//! the workload's `service_backends` rows; the oracle is the JSON by field name and the
//! observation store's rows.

use std::time::Duration;

use serde_json::Value;

use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::running_alloc;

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
