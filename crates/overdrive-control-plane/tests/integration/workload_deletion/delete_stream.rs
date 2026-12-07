//! The NDJSON progress stream of `DELETE /v1/workloads/:id`.
//!
//! Tier 1: production composition, injected clock advanced by the test.

use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{Node, remaining_of};

/// Outcome anchor: OUT-WD-STREAM
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Job whose allocation ends only after a while
/// When the operator deletes it asking for NDJSON
/// Then the first event is `accepted`, every later event but the last is a
///      `progress` whose `remaining` differs from the previous one, and the
///      last is `deleted`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete stream did not accept the request (the_delete_stream_reports_accepted_then_progress_on_change_then_deleted)"
)]
async fn the_delete_stream_reports_accepted_then_progress_on_change_then_deleted() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;

    let stream = node.delete_stream("nightly-report", false).await;
    assert!(
        (200..300).contains(&stream.status) && !stream.events.is_empty(),
        "workload delete stream did not accept the request (the_delete_stream_reports_accepted_then_progress_on_change_then_deleted): {} {}",
        stream.status,
        stream.raw
    );
    let tags = stream.tags();
    assert_eq!(
        tags.first().map(String::as_str),
        Some("accepted"),
        "accepted comes first: {tags:?}"
    );
    assert_eq!(tags.last().map(String::as_str), Some("deleted"), "deleted is terminal: {tags:?}");
    let accepted = &stream.events[0];
    assert_eq!(
        accepted.get("workload_id").and_then(serde_json::Value::as_str),
        Some("nightly-report"),
        "`accepted` names the workload: {accepted}"
    );
    assert_eq!(
        accepted.get("volumes").and_then(serde_json::Value::as_bool),
        Some(false),
        "`accepted` carries the recorded `volumes`: {accepted}"
    );
    assert!(
        accepted.get("routes").is_some_and(serde_json::Value::is_array),
        "`accepted` carries the `routes` list: {accepted}"
    );
    let deleted = &stream.events[stream.events.len() - 1];
    assert_eq!(
        deleted.get("workload_id").and_then(serde_json::Value::as_str),
        Some("nightly-report"),
        "`deleted` names the workload: {deleted}"
    );
    let middle = &stream.events[1..stream.events.len() - 1];
    assert!(!middle.is_empty(), "at least one progress event: {tags:?}");
    assert!(
        middle.iter().all(|event| event.get("event").and_then(serde_json::Value::as_str) == Some("progress")),
        "every event between accepted and deleted is progress: {tags:?}"
    );
    let remaining: Vec<Vec<String>> = middle.iter().map(remaining_of).collect();
    assert!(
        remaining.windows(2).all(|pair| pair[0] != pair[1]),
        "progress is emitted on change only: {remaining:?}"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-STREAM-DISCONNECT
/// CONTRACT_SHAPE: bounded-change.
///
/// Given an NDJSON delete whose client has read `accepted` while the
///   allocation cannot end yet
/// When the client disconnects and the allocation then ends
/// Then the delete still completes and describe reads `deleted`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete stream did not accept the request (a_disconnected_delete_stream_does_not_cancel_the_delete)"
)]
async fn a_disconnected_delete_stream_does_not_cancel_the_delete() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    node.hold_allocation_stops();

    let mut response = node.open_delete_stream("nightly-report", false).await;
    assert!(
        response.status().is_success(),
        "workload delete stream did not accept the request (a_disconnected_delete_stream_does_not_cancel_the_delete): {}",
        response.status()
    );
    let first = response.chunk().await.expect("the stream yields a chunk").expect("a first chunk");
    assert!(
        String::from_utf8_lossy(&first).contains("accepted"),
        "the first chunk is the accepted event"
    );
    drop(response);

    node.release_allocation_stops();
    node.tick_until_deleted("nightly-report").await;
    node.shutdown().await;
}
