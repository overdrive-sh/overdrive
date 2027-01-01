//! What `GET /v1/allocs?job=<id>` (the data `overdrive workload describe` renders) shows of a
//! workload's termination history, for a workload deployed and ended through the production entry
//! points (feature-delta section 3.3 and the acceptance criteria of "Observable behaviour").
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the response's `terminations` and `placement_refusals`
//! blocks and the workload's own rows; the oracle is the JSON by field name.

use overdrive_core::traits::driver::ExitKind;
use overdrive_testing::overdrive_test;
use serde_json::Value;
use tempfile::TempDir;

use super::super::terminal_alloc_retirement::restart_until_running_at;
use super::super::workload_deletion::support::Node;
use super::{crash_until_running_at, running_alloc, termination_count, terminations};

const ID: &str = "history-service";

fn retained(block: &Value) -> Vec<Value> {
    block.get("retained").and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Outcome anchor: three crashes (acceptance criterion 2; D1, D2).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service deployed through `serve` that crashed three times and was replaced each time
/// When the operator reads its allocation status
/// Then it shows three terminations, three restarts and three entries, each naming its allocation.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "alloc_status carries no terminations block")]
async fn three_crashes_show_three_restarts_three_terminations_and_three_entries() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let mut crashed = Vec::new();
    for next in 2..=4 {
        crashed.push(running_alloc(&node, ID).await);
        crash_until_running_at(&node, ID, next).await;
    }
    let block = terminations(&node, ID).await.expect("alloc_status carries no terminations block");
    assert_eq!(
        block.get("count").and_then(Value::as_u64),
        Some(3),
        "terminations.count after three crashes"
    );
    assert_eq!(
        block.get("restarts").and_then(Value::as_u64),
        Some(3),
        "terminations.restarts after three crashes"
    );
    let entries = retained(&block);
    let shown: Vec<String> = entries
        .iter()
        .filter_map(|e| e.get("alloc_id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let expected: Vec<String> = crashed.iter().map(ToString::to_string).collect();
    assert_eq!(shown, expected, "the history names the three crashed allocations, oldest first");
    for entry in &entries {
        assert_eq!(
            entry.get("state").and_then(Value::as_str),
            Some("failed"),
            "a crash ends Failed"
        );
    }
    node.shutdown().await;
}

/// Outcome anchor: more than ten terminations (acceptance criterion 2; D3).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service replaced twelve times by operator restart
/// When the operator reads its allocation status
/// Then the count is exactly twelve, the history shows the newest ten, and the restarts are twelve.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "alloc_status carries no terminations block")]
async fn more_than_ten_terminations_show_the_exact_count_and_the_newest_ten() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    for next in 2..=13 {
        restart_until_running_at(&node, ID, next).await;
    }
    let block = terminations(&node, ID).await.expect("alloc_status carries no terminations block");
    assert_eq!(
        block.get("count").and_then(Value::as_u64),
        Some(12),
        "the count stays exact beyond the window"
    );
    assert_eq!(
        block.get("restarts").and_then(Value::as_u64),
        Some(12),
        "restarts after twelve replacements"
    );
    assert_eq!(retained(&block).len(), 10, "the history shows the newest ten entries");
    node.shutdown().await;
}

/// Outcome anchor: writer paths (acceptance criteria 4 and 5; D1).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job that completes, and a Service that an operator stops
/// When each is read
/// Then each shows exactly one termination: the natural exit and the operator stop are both counted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "alloc_status carries no terminations block")]
async fn a_completed_job_and_an_operator_stop_add_one_termination_each() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("history-job").await;
    let job_alloc = running_alloc(&node, "history-job").await;
    node.driver.inject_exit_after(&job_alloc, std::time::Duration::ZERO, ExitKind::CleanExit);
    node.tick_until("the job's allocation ends", || async {
        node.alloc_rows("history-job").await.iter().all(|row| row.state.is_terminal())
    })
    .await;
    assert_eq!(
        termination_count(&node, "history-job").await,
        1,
        "a completed Job adds one termination"
    );

    node.deploy_running_service(ID, 8080).await;
    node.stop_until_terminated(ID).await;
    assert_eq!(termination_count(&node, ID).await, 1, "an operator stop adds one termination");
    node.shutdown().await;
}

/// Outcome anchor: the history survives a control-plane restart (acceptance criterion 6; R3).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service with three terminations
/// When the control plane is restarted over the same data directory
/// Then the count, the restarts and the entries read the same.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "alloc_status carries no terminations block")]
async fn the_history_survives_a_control_plane_restart() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    for next in 2..=4 {
        crash_until_running_at(&node, ID, next).await;
    }
    let before = terminations(&node, ID).await.expect("alloc_status carries no terminations block");
    let node = node.reboot_frozen(&dir).await;
    node.tick_until("the restarted node serves the workload", || async {
        node.lifecycle_state(ID).await.is_some()
    })
    .await;
    let after = terminations(&node, ID)
        .await
        .expect("alloc_status carries no terminations block after the restart");
    assert_eq!(after, before, "the history changed across a control-plane restart");
    node.shutdown().await;
}

/// Outcome anchor: incarnation reset (acceptance criterion 7; D4, D11).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service with two terminations that is deleted and then redeclared under the same id
/// When the operator reads the redeclared workload
/// Then terminations, restarts and refused placements are zero and the history is empty.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "alloc_status carries no terminations block")]
async fn a_deleted_and_redeclared_workload_starts_with_no_history() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    for next in 2..=3 {
        crash_until_running_at(&node, ID, next).await;
    }
    assert_eq!(
        termination_count(&node, ID).await,
        2,
        "the first incarnation shows its two terminations"
    );
    let deleted = node.delete(ID, false).await;
    assert!(deleted.ok(), "delete {ID}: {}", deleted.raw);
    node.tick_until_deleted(ID).await;

    node.deploy_running_service(ID, 8080).await;
    let block = terminations(&node, ID)
        .await
        .expect("alloc_status carries no terminations block for the redeclared workload");
    assert_eq!(
        block.get("count").and_then(Value::as_u64),
        Some(0),
        "a redeclared workload starts at zero terminations"
    );
    assert_eq!(
        block.get("restarts").and_then(Value::as_u64),
        Some(0),
        "a redeclared workload starts at zero restarts"
    );
    assert!(retained(&block).is_empty(), "a redeclared workload starts with an empty history");
    let refusals = node
        .describe_lifecycle(ID)
        .await
        .body
        .get("placement_refusals")
        .and_then(|b| b.get("count"))
        .and_then(Value::as_u64);
    assert_eq!(refusals, Some(0), "a redeclared workload starts with no refused placements");
    node.shutdown().await;
}

/// Outcome anchor: Deleting shows the exact history and no Restarts (acceptance criterion 9; D4).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service with two terminations whose delete cannot finish (the driver refuses to stop)
/// When the operator reads the deleting workload
/// Then the count and the entries are exact and `restarts` is absent.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "alloc_status carries no terminations block")]
async fn a_deleting_workload_shows_its_exact_history_and_no_restarts() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    for next in 2..=3 {
        crash_until_running_at(&node, ID, next).await;
    }
    node.hold_allocation_stops();
    let deleted = node.delete(ID, false).await;
    assert!(deleted.ok() || deleted.status == 409, "delete {ID}: {}", deleted.raw);
    node.settle(20).await;
    assert_eq!(
        node.lifecycle_state(ID).await.as_deref(),
        Some("deleting"),
        "the delete cannot finish while the stop is held"
    );
    let block = terminations(&node, ID)
        .await
        .expect("alloc_status carries no terminations block while deleting");
    assert_eq!(
        block.get("count").and_then(Value::as_u64),
        Some(2),
        "a deleting workload's count stays exact"
    );
    assert!(
        block.get("restarts").is_none_or(Value::is_null),
        "a deleting workload shows no Restarts: {block}"
    );
    node.release_allocation_stops();
    node.shutdown().await;
}
