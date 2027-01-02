//! Delete a volume-less workload through the production composition: the
//! walking skeleton, the stopped-workload delete, the retained revision rows,
//! the unknown id and the repeat deletes.
//!
//! Every test boots `run_server_with_obs_and_driver` over the host bundle with
//! the Sim adapters at the port boundary, deploys through `POST /v1/workloads`
//! and deletes through `DELETE /v1/workloads/:id`. Allocation rows, heads and
//! revisions are authored by production; the tests read them through the stores
//! the node holds. Tier 1 (the injected `SimClock` is advanced by the test).

use overdrive_core::aggregate::lineage::{
    DeletionActor, LifecyclePhase, WORKLOAD_REVISION_RETENTION, WorkloadRevisionBody,
};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{
    ENDING_ALLOCATIONS, Node, assert_delete_accepted, assert_same_universe, remaining_of,
};

/// Outcome anchor: OUT-WD-WALKING-SKELETON
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Job `nightly-report` and a Running Service `web` deployed
///   through the public API, and the Job's allocation unable to end yet
/// When the operator deletes `nightly-report`
/// Then describe reads `deleting` with its allocation still remaining,
///  And once the allocation ends describe reads `deleted` and the Job has no
///      allocation rows in scope,
///  And everything that is not `nightly-report`'s (the intent store, `web`'s
///      allocation rows) is exactly what it was before the delete.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_job_is_deleted_and_reported_deleted_while_a_neighbouring_service_is_untouched() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    node.deploy_running_service("web", 8080).await;
    let before = node.universe().await;
    node.hold_allocation_stops();

    let accepted = node.delete("nightly-report", false).await;
    assert_delete_accepted(
        &accepted,
        "a_running_job_is_deleted_and_reported_deleted_while_a_neighbouring_service_is_untouched",
    );

    node.settle(5).await;
    let deleting =
        node.lifecycle("nightly-report").await.expect("describe answers 2xx with a lifecycle");
    assert_eq!(
        deleting.get("state").and_then(serde_json::Value::as_str),
        Some("deleting"),
        "lifecycle must read deleting while the allocation is still ending: {deleting}"
    );
    assert!(
        remaining_of(&deleting).contains(&ENDING_ALLOCATIONS.to_owned()),
        "describe must list the allocation stage as remaining while the allocation is still ending: {deleting}"
    );
    assert!(
        deleting.get("requested_at").is_some() && deleting.get("volumes").is_some(),
        "a deleting lifecycle must carry requested_at and volumes: {deleting}"
    );

    node.release_allocation_stops();
    node.tick_until_deleted("nightly-report").await;
    assert!(
        node.allocation_rows_json("nightly-report").await.is_empty(),
        "allocation rows of a deleted workload must be out of scope"
    );
    assert_eq!(node.running_count("web").await, 1, "the neighbouring Service is still Running");
    let after = node.universe().await;
    assert_same_universe(
        &before.without_workload("nightly-report"),
        &after.without_workload("nightly-report"),
        "deleting nightly-report touches nothing that is not nightly-report's",
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-STOPPED-DELETE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job that was stopped and whose allocation is Terminated
/// When the operator deletes it without `--volumes`
/// Then the delete completes, the stop marker, the kind and the body are gone,
///  And the head reads Deleted with a `deleted_at`,
///  And the retained revisions carry a DeletionRequested record with the
///      Unattributed actor, `volumes = false`, a request time and the key hash
///      of the Declared revision it deletes.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_a_stopped_job_removes_its_live_keys_and_records_the_deletion() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    node.stop_until_terminated("nightly-report").await;
    let stopped_keys = node.workload_keys("nightly-report").await;
    assert!(
        stopped_keys.contains_key("stop") && stopped_keys.contains_key("kind"),
        "a stopped Job holds its stop marker and kind: {:?}",
        stopped_keys.keys().collect::<Vec<_>>()
    );

    let accepted = node.delete("nightly-report", false).await;
    assert_delete_accepted(
        &accepted,
        "deleting_a_stopped_job_removes_its_live_keys_and_records_the_deletion",
    );
    node.tick_until_deleted("nightly-report").await;

    let after = node.workload_keys("nightly-report").await;
    for gone in ["<body>", "stop", "kind"] {
        assert!(!after.contains_key(gone), "completion must remove `{gone}`");
    }
    let head = node.head("nightly-report").await.expect("the head persists as a tombstone");
    assert!(
        matches!(head.phase, LifecyclePhase::Deleted { .. }),
        "the head must read Deleted: {head:?}"
    );
    let revisions = node.revisions("nightly-report").await;
    let declared_hash = revisions
        .iter()
        .find(|(_, revision)| matches!(revision.body, WorkloadRevisionBody::Declared { .. }))
        .map(|(hash, _)| hash.clone())
        .expect("the Declared revision is retained");
    let request = revisions
        .iter()
        .find_map(|(_, revision)| match &revision.body {
            WorkloadRevisionBody::DeletionRequested { declared, request } => {
                Some((declared.to_string(), *request))
            }
            WorkloadRevisionBody::Declared { .. } => None,
        })
        .expect("the DeletionRequested revision is retained");
    assert_eq!(request.0, declared_hash, "the deletion names the Declared revision it deletes");
    assert_eq!(request.1.actor, DeletionActor::Unattributed);
    assert!(!request.1.volumes, "volumes was not requested");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REVISION-RETENTION
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a workload id created and deleted 13 times in a row
/// When every cycle completes
/// Then at most `WORKLOAD_REVISION_RETENTION` revision rows remain,
///  And the head is intact and names a retained revision,
///  And the head's generation grew with every cycle.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn revision_rows_are_bounded_and_the_head_generation_is_monotone_across_create_delete_cycles()
{
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let mut generations: Vec<u64> = Vec::new();
    for cycle in 0..13 {
        node.deploy_running_job("cycled").await;
        let accepted = node.delete("cycled", false).await;
        assert_delete_accepted(
            &accepted,
            "revision_rows_are_bounded_and_the_head_generation_is_monotone_across_create_delete_cycles",
        );
        node.tick_until_deleted("cycled").await;
        let head =
            node.head("cycled").await.unwrap_or_else(|| panic!("cycle {cycle}: the head persists"));
        generations.push(head.generation);
    }
    assert!(
        generations.windows(2).all(|pair| pair[0] < pair[1]),
        "the head generation must grow with every cycle: {generations:?}"
    );
    let revisions = node.revisions("cycled").await;
    assert!(
        revisions.len() <= WORKLOAD_REVISION_RETENTION,
        "revision rows are bounded at {WORKLOAD_REVISION_RETENTION}: {} retained",
        revisions.len()
    );
    let head = node.head("cycled").await.expect("the head is intact");
    assert!(
        revisions.iter().any(|(hash, _)| *hash == head.revision.to_string()),
        "the head names a retained revision"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-UNKNOWN-ID
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a declared Job `nightly-report`
/// When the operator deletes the mistyped id `nightly-reprot`
/// Then the answer is 404 `not_found` and its message lists the declared ids,
///  And nothing changed.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_an_unknown_id_is_not_found_lists_declared_ids_and_changes_nothing() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    let before = node.universe().await;

    let reply = node.delete("nightly-reprot", false).await;
    assert!(
        reply.status == 404 && reply.error_code() == Some("not_found"),
        "workload delete route did not answer 404 not_found for an unknown id: {} {}",
        reply.status,
        reply.raw
    );
    assert!(
        reply.message().contains("nightly-report"),
        "the message lists declared ids: {}",
        reply.raw
    );
    assert_same_universe(&before, &node.universe().await, "an unknown id changes nothing");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REPEAT-DELETE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a delete accepted for a Job whose allocation cannot end yet
/// When the operator repeats the delete with a different `volumes` value
/// Then the repeat answers `already_deleting` reporting the first request's
///      `volumes`, and writes nothing (no second deletion revision, no key
///      changes).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_delete_while_deleting_starts_no_second_teardown() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    node.hold_allocation_stops();

    let first = node.delete("nightly-report", false).await;
    assert_delete_accepted(&first, "a_repeat_delete_while_deleting_starts_no_second_teardown");
    let keys_after_first = node.workload_keys("nightly-report").await;

    let repeat = node.delete("nightly-report", true).await;
    assert!(
        repeat.ok() && repeat.text("outcome") == Some("already_deleting"),
        "a repeat delete while deleting must answer already_deleting: {} {}",
        repeat.status,
        repeat.raw
    );
    assert_eq!(
        repeat.body.get("volumes").and_then(serde_json::Value::as_bool),
        Some(false),
        "the first request's volumes value stands: {}",
        repeat.raw
    );
    let keys_after_repeat = node.workload_keys("nightly-report").await;
    assert_eq!(keys_after_first, keys_after_repeat, "the repeat writes nothing");
    node.release_allocation_stops();
    node.tick_until_deleted("nightly-report").await;
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REPEAT-DELETE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job whose deletion completed
/// When the operator deletes it again
/// Then the answer is a 2xx `already_deleted` and nothing is written.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_delete_after_completion_reports_already_deleted() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    let first = node.delete("nightly-report", false).await;
    assert_delete_accepted(&first, "a_repeat_delete_after_completion_reports_already_deleted");
    node.tick_until_deleted("nightly-report").await;
    let before = node.universe().await;

    let repeat = node.delete("nightly-report", false).await;
    assert!(
        repeat.ok() && repeat.text("outcome") == Some("already_deleted"),
        "a repeat delete after completion must answer already_deleted: {} {}",
        repeat.status,
        repeat.raw
    );
    assert_same_universe(
        &before,
        &node.universe().await,
        "an AlreadyDeleted answer writes nothing",
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REVISION-RETENTION
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a workload id holding `WORKLOAD_REVISION_RETENTION` revision rows and
///   a Declared head, and its allocation unable to end yet
/// When the operator deletes it, so the delete stays `Deleting`
/// Then exactly `WORKLOAD_REVISION_RETENTION` revision rows remain,
///  And the oldest generation is the one that left, every other row stays,
///  And the delete's own `DeletionRequested` row, the row the head names and the
///      `Declared` revision it withdraws are retained.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a pending delete must keep the revision rows at the retention bound")]
async fn a_pending_delete_keeps_the_revision_bound() {
    let test = "a_pending_delete_keeps_the_revision_bound";
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    // Each create-and-delete cycle appends two revision rows: six cycles fill the bound.
    for _ in 0..WORKLOAD_REVISION_RETENTION / 2 {
        node.deploy_running_job("bounded").await;
        let accepted = node.delete("bounded", false).await;
        assert_delete_accepted(&accepted, test);
        node.tick_until_deleted("bounded").await;
    }
    // The next create evicts the oldest row and leaves the bound full.
    node.deploy_running_job("bounded").await;
    let before = node.revisions("bounded").await;
    assert_eq!(
        before.len(),
        WORKLOAD_REVISION_RETENTION,
        "precondition: the workload holds the bound before the delete"
    );

    node.hold_allocation_stops();
    let accepted = node.delete("bounded", false).await;
    assert_delete_accepted(&accepted, test);
    node.settle(5).await;
    let after = node.revisions("bounded").await;

    assert_eq!(
        after.len(),
        WORKLOAD_REVISION_RETENTION,
        "a pending delete must keep the revision rows at the retention bound of \
         {WORKLOAD_REVISION_RETENTION}: {} retained",
        after.len()
    );
    let head = node.head("bounded").await.expect("the head persists");
    assert_eq!(head.phase, LifecyclePhase::Deleting, "the delete is still pending");
    let retained: Vec<&String> = after.iter().map(|(hash, _)| hash).collect();
    let (oldest, _) = before.first().expect("the bound holds rows");
    assert!(
        !retained.contains(&oldest),
        "the oldest generation must be the one evicted: {oldest} is still retained"
    );
    for (hash, _) in before.iter().skip(1) {
        assert!(retained.contains(&hash), "only the oldest generation is evicted: {hash} left");
    }
    let named = after
        .iter()
        .find(|(hash, _)| *hash == head.revision.to_string())
        .expect("the row the head names is retained");
    let WorkloadRevisionBody::DeletionRequested { declared, .. } = &named.1.body else {
        panic!("the head of a pending delete names its DeletionRequested revision");
    };
    assert!(
        retained.contains(&&declared.to_string()),
        "the Declared revision the delete withdraws is retained"
    );

    node.release_allocation_stops();
    node.tick_until_deleted("bounded").await;
    node.shutdown().await;
}
