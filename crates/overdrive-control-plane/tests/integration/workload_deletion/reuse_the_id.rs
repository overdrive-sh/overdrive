//! Reusing a workload id after its deletion completed: the redeploy is a first
//! deploy, and a redeploy during the Deleting window is refused.
//!
//! Tier 1: production composition, injected clock advanced by the test. Every
//! state (a deleted head, old observation rows, crash facts, an exhausted
//! budget) is reached through the routes and the driver's scripting, never by
//! writing a store.

use std::collections::BTreeMap;
use std::time::Duration;

use overdrive_core::aggregate::lineage::{LifecyclePhase, WorkloadRevisionBody};
use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::observation_store::AllocStatusRow;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{Node, assert_delete_accepted, assert_same_universe, job_spec};

const ID: &str = "nightly-report";

async fn delete_and_complete(node: &Node, id: &str, test: &str) {
    let accepted = node.delete(id, false).await;
    assert_delete_accepted(&accepted, test);
    node.tick_until_deleted(id).await;
}

fn attempt_index(alloc_id: &str) -> u32 {
    alloc_id
        .rsplit('-')
        .next()
        .and_then(|suffix| suffix.parse().ok())
        .unwrap_or_else(|| panic!("`{alloc_id}` ends in a numeric attempt index"))
}

fn row_map(rows: Vec<AllocStatusRow>) -> BTreeMap<String, AllocStatusRow> {
    rows.into_iter().map(|row| (row.alloc_id.to_string(), row)).collect()
}

async fn declared_hashes(node: &Node, id: &str) -> Vec<String> {
    node.revisions(id)
        .await
        .into_iter()
        .filter(|(_, revision)| matches!(revision.body, WorkloadRevisionBody::Declared { .. }))
        .map(|(hash, _)| hash)
        .collect()
}

/// Outcome anchor: OUT-WD-REUSE-ID
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job that was deployed, deleted and reported deleted
/// When the operator deploys byte-identical bytes under the same id
/// Then it is a fresh declare (`inserted`, never `unchanged`), the head is
///      Declared again with a higher generation and the floor the completion raised, and
///      the new Declared revision row is distinct from the first.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (redeploying_identical_bytes_after_completion_is_a_fresh_declare)"
)]
async fn redeploying_identical_bytes_after_completion_is_a_fresh_declare() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    delete_and_complete(
        &node,
        ID,
        "redeploying_identical_bytes_after_completion_is_a_fresh_declare",
    )
    .await;
    let deleted_head = node.head(ID).await.expect("the tombstone head");
    assert!(matches!(deleted_head.phase, LifecyclePhase::Deleted { .. }));
    let first_declared = declared_hashes(&node, ID).await;

    let redeploy = node.submit(job_spec(ID)).await;
    assert!(
        redeploy.ok() && redeploy.text("outcome") == Some("inserted"),
        "identical bytes after completion are a fresh declare: {} {}",
        redeploy.status,
        redeploy.raw
    );
    let head = node.head(ID).await.expect("the head");
    assert_eq!(head.phase, LifecyclePhase::Declared);
    assert!(head.generation > deleted_head.generation, "the spec generation never regresses");
    assert_eq!(
        head.alloc_floor, deleted_head.alloc_floor,
        "the floor the completion raised carries over"
    );
    let new_rows = declared_hashes(&node, ID)
        .await
        .into_iter()
        .filter(|hash| !first_declared.contains(hash))
        .count();
    assert_eq!(new_rows, 1, "a new Declared revision row, distinct for identical bytes");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REUSE-ID
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a deleted Job id
/// When it is deployed again and its replica is Running
/// Then the one in-scope allocation is new (attempt index at or above the raised
///      floor, above every old attempt), has restart count 0, no old allocation
///      is in scope, and the id is not pre-stopped.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (a_redeployed_workload_gets_a_fresh_allocation_above_the_raised_floor)"
)]
async fn a_redeployed_workload_gets_a_fresh_allocation_above_the_raised_floor() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    let old_ids: Vec<String> =
        node.alloc_rows(ID).await.iter().map(|row| row.alloc_id.to_string()).collect();
    delete_and_complete(
        &node,
        ID,
        "a_redeployed_workload_gets_a_fresh_allocation_above_the_raised_floor",
    )
    .await;
    let floor: u32 = node
        .head(ID)
        .await
        .expect("the tombstone head")
        .alloc_floor
        .to_string()
        .parse()
        .expect("a numeric floor");
    assert!(
        old_ids.iter().all(|id| attempt_index(id) < floor),
        "completion raises the floor above every row of the deleted incarnation: floor {floor}, rows {old_ids:?}"
    );

    node.deploy_running_job(ID).await;
    let keys = node.workload_keys(ID).await;
    assert!(!keys.contains_key("stop"), "the redeployed id is not pre-stopped");
    let rows = node.allocation_rows_json(ID).await;
    assert_eq!(rows.len(), 1, "only the new incarnation's allocation is in scope: {rows:?}");
    let alloc = rows[0].get("alloc_id").and_then(serde_json::Value::as_str).expect("alloc id");
    assert!(!old_ids.iter().any(|old| old == alloc), "the allocation is new");
    assert!(attempt_index(alloc) >= floor, "the new allocation index is at or above the floor");
    assert_eq!(rows[0].get("restart_count").and_then(serde_json::Value::as_u64), Some(0));
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REUSE-ID
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a Job with an allocation row, deleted and then redeployed
/// When the new replica is Running
/// Then every allocation row of the old incarnation is still in the
///      observation store, unchanged (deletion and redeploy delete no row).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (deletion_and_redeploy_delete_no_observation_row_of_the_old_incarnation)"
)]
async fn deletion_and_redeploy_delete_no_observation_row_of_the_old_incarnation() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    delete_and_complete(
        &node,
        ID,
        "deletion_and_redeploy_delete_no_observation_row_of_the_old_incarnation",
    )
    .await;
    let old = row_map(node.alloc_rows(ID).await);
    assert!(!old.is_empty(), "the deleted incarnation left its rows");

    node.deploy_running_job(ID).await;
    let now = row_map(node.alloc_rows(ID).await);
    for (alloc, row) in &old {
        assert_eq!(now.get(alloc), Some(row), "old row {alloc} is still there and unchanged");
    }
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REUSE-ID
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service whose replica crashed once (a Failed row of the old
///   incarnation), deleted and redeployed
/// When the new replica is Running
/// Then no in-scope row is the old crash or carries a restart count or a
///      last-terminated record.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (old_crash_facts_are_not_visible_after_a_redeploy)"
)]
async fn old_crash_facts_are_not_visible_after_a_redeploy() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let running =
        node.alloc_rows(ID).await.into_iter().next().expect("a Running allocation").alloc_id;
    node.driver.inject_exit_after(
        &running,
        Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(3), signal: None },
    );
    node.tick_until("the crash is recorded as a Failed row of the old incarnation", || async {
        node.allocation_rows_json(ID)
            .await
            .iter()
            .any(|row| row.get("state").and_then(serde_json::Value::as_str) == Some("failed"))
    })
    .await;
    delete_and_complete(&node, ID, "old_crash_facts_are_not_visible_after_a_redeploy").await;

    node.deploy_running_service(ID, 8080).await;
    let rows = node.allocation_rows_json(ID).await;
    assert!(!rows.is_empty(), "the redeployed replica is in scope");
    for row in &rows {
        assert_eq!(row.get("restart_count").and_then(serde_json::Value::as_u64), Some(0), "{row}");
        assert!(row.get("last_terminated").is_none(), "no old crash facts: {row}");
        assert_ne!(
            row.get("state").and_then(serde_json::Value::as_str),
            Some("failed"),
            "the old crash is not visible: {row}"
        );
    }
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REUSE-ID
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job whose restart budget is exhausted, deleted and redeployed
/// When the new replica is Running
/// Then the restart budget reads zero used and not exhausted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (an_exhausted_restart_budget_does_not_carry_over_to_the_redeployed_workload)"
)]
async fn an_exhausted_restart_budget_does_not_carry_over_to_the_redeployed_workload() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let running =
        node.alloc_rows(ID).await.into_iter().next().expect("a Running allocation").alloc_id;
    node.driver.script_next_start_rejection(Some("start rejected by the test"));
    node.driver.inject_exit_after(
        &running,
        Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(3), signal: None },
    );
    let mut exhausted = false;
    for _ in 0..super::support::MAX_TICKS {
        node.driver.script_next_start_rejection(Some("start rejected by the test"));
        node.tick().await;
        if node.restart_budget(ID).await.is_some_and(|(_, done)| done) {
            exhausted = true;
            break;
        }
    }
    node.driver.script_next_start_rejection(None);
    assert!(exhausted, "the restart budget is exhausted before the delete");
    delete_and_complete(
        &node,
        ID,
        "an_exhausted_restart_budget_does_not_carry_over_to_the_redeployed_workload",
    )
    .await;

    node.deploy_running_service(ID, 8080).await;
    assert_eq!(
        node.restart_budget(ID).await,
        Some((0, false)),
        "the redeployed workload starts with a fresh budget"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REUSE-ID-REFUSED
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job that is Deleting
/// When the operator deploys the same id again
/// Then it is refused with 409 `workload_deleting`, the message names the
///      Deleting state, and nothing is written.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (redeploying_during_deleting_is_refused_naming_the_state_and_writes_nothing)"
)]
async fn redeploying_during_deleting_is_refused_naming_the_state_and_writes_nothing() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    node.hold_allocation_stops();
    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(
        &accepted,
        "redeploying_during_deleting_is_refused_naming_the_state_and_writes_nothing",
    );
    let before = node.universe().await;

    let redeploy = node.submit(job_spec(ID)).await;
    super::support::assert_workload_deleting(
        &redeploy,
        ID,
        "a redeploy",
        Some(&[super::support::ENDING_ALLOCATIONS]),
    );
    assert_same_universe(&before, &node.universe().await, "the refused redeploy writes nothing");
    node.shutdown().await;
}
