//! What every other lifecycle entry point answers while a workload is Deleting
//! or after it is Deleted, and what describe and alloc-status report.
//!
//! Tier 1: production composition, injected clock advanced by the test. The
//! Deleting window is held open by scripting the driver's stop to fail (a
//! driven-port fault); no head is written by hand.

use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{Node, assert_delete_accepted, assert_same_universe, job_spec};

async fn deleting_node(dir: &TempDir, test: &str) -> Node {
    let node = Node::boot(dir).await;
    node.deploy_running_job("nightly-report").await;
    node.hold_allocation_stops();
    let accepted = node.delete("nightly-report", false).await;
    assert_delete_accepted(&accepted, test);
    node
}

/// Outcome anchor: OUT-WD-DELETING-REFUSALS
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job that is Deleting
/// When the operator submits it, stops it, restarts it or opens a tunnel to it
/// Then each answers 409 `workload_deleting` and writes nothing.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (submit_stop_restart_and_tunnel_of_a_deleting_workload_are_refused_and_write_nothing)"
)]
async fn submit_stop_restart_and_tunnel_of_a_deleting_workload_are_refused_and_write_nothing() {
    let dir = TempDir::new().expect("tempdir");
    let node = deleting_node(
        &dir,
        "submit_stop_restart_and_tunnel_of_a_deleting_workload_are_refused_and_write_nothing",
    )
    .await;
    let before = node.universe().await;

    let submit = node.submit(job_spec("nightly-report")).await;
    let stop = node.stop("nightly-report").await;
    let restart = node.restart("nightly-report").await;
    let tunnel = node.tunnel("nightly-report").await;
    for (verb, reply) in
        [("submit", submit), ("stop", stop), ("restart", restart), ("tunnel", tunnel)]
    {
        super::support::assert_workload_deleting(&reply, "nightly-report", verb, None);
    }
    assert_same_universe(&before, &node.universe().await, "the refusals write nothing");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-DELETED-REFUSALS
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job whose deletion completed
/// When the operator stops it, restarts it or opens a tunnel to it
/// Then each answers 404 `not_found`, as for any undeclared id, and writes
///      nothing.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (stop_restart_and_tunnel_of_a_deleted_workload_answer_not_found)"
)]
async fn stop_restart_and_tunnel_of_a_deleted_workload_answer_not_found() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    let accepted = node.delete("nightly-report", false).await;
    assert_delete_accepted(
        &accepted,
        "stop_restart_and_tunnel_of_a_deleted_workload_answer_not_found",
    );
    node.tick_until_deleted("nightly-report").await;
    let before = node.universe().await;

    let stop = node.stop("nightly-report").await;
    let restart = node.restart("nightly-report").await;
    let tunnel = node.tunnel("nightly-report").await;
    for (verb, reply) in [("stop", stop), ("restart", restart), ("tunnel", tunnel)] {
        assert!(
            reply.status == 404 && reply.error_code() == Some("not_found"),
            "{verb} of a deleted workload must answer 404 not_found: {} {}",
            reply.status,
            reply.raw
        );
    }
    assert_same_universe(&before, &node.universe().await, "the refusals write nothing");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-DESCRIBE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job that is Deleting, then deleted
/// When the operator describes it (`GET /v1/workloads/:id`)
/// Then it returns the spec while Deleting and 404 `not_found` once Deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (describe_returns_the_spec_while_deleting_and_not_found_once_deleted)"
)]
async fn describe_returns_the_spec_while_deleting_and_not_found_once_deleted() {
    let dir = TempDir::new().expect("tempdir");
    let node =
        deleting_node(&dir, "describe_returns_the_spec_while_deleting_and_not_found_once_deleted")
            .await;

    let deleting = node.describe_workload("nightly-report").await;
    assert!(
        deleting.ok(),
        "describe returns the spec while Deleting: {} {}",
        deleting.status,
        deleting.raw
    );
    assert!(deleting.body.get("spec_digest").is_some(), "the described spec carries its digest");

    node.release_allocation_stops();
    node.tick_until_deleted("nightly-report").await;
    let deleted = node.describe_workload("nightly-report").await;
    assert!(
        deleted.status == 404 && deleted.error_code() == Some("not_found"),
        "describe of a deleted workload is 404 not_found: {} {}",
        deleted.status,
        deleted.raw
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-DESCRIBE
/// CONTRACT_SHAPE: pure-function.
///
/// Given a declared Job
/// When the operator reads its allocations
/// Then the answer carries `lifecycle.state = declared`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "alloc-status must carry a declared lifecycle")]
async fn alloc_status_of_a_declared_workload_carries_the_declared_lifecycle() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    assert_eq!(
        node.lifecycle_state("nightly-report").await.as_deref(),
        Some("declared"),
        "alloc-status must carry a declared lifecycle"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-DESCRIBE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job whose deletion completed
/// When the operator reads its allocations
/// Then the call is 200 with `lifecycle.state = deleted`, a `deleted_at`, and
///      no rows, never 404.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (alloc_status_of_a_deleted_workload_is_ok_with_a_deleted_lifecycle_and_no_rows)"
)]
async fn alloc_status_of_a_deleted_workload_is_ok_with_a_deleted_lifecycle_and_no_rows() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    let accepted = node.delete("nightly-report", false).await;
    assert_delete_accepted(
        &accepted,
        "alloc_status_of_a_deleted_workload_is_ok_with_a_deleted_lifecycle_and_no_rows",
    );
    node.tick_until_deleted("nightly-report").await;

    let reply = node.describe_lifecycle("nightly-report").await;
    assert!(reply.ok(), "a deleted workload answers 200: {} {}", reply.status, reply.raw);
    let lifecycle = reply.body.get("lifecycle").expect("a lifecycle block");
    assert!(lifecycle.get("deleted_at").is_some(), "deleted carries deleted_at: {lifecycle}");
    assert!(node.allocation_rows_json("nightly-report").await.is_empty(), "no rows are in scope");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-DESCRIBE
/// CONTRACT_SHAPE: pure-function.
/// GUARD: green today.
///
/// Given an id that was never declared
/// When the operator reads its allocations
/// Then the answer is 404.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn alloc_status_of_a_never_declared_id_is_not_found() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let reply = node.describe_lifecycle("ghost").await;
    assert_eq!(reply.status, 404, "a never-declared id is 404: {}", reply.raw);
    node.shutdown().await;
}
