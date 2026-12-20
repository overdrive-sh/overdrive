//! The head-transition table of the workload lifecycle, one test per row.
//!
//! Each test asserts the exact key-set diff of one lifecycle call over the
//! declared universe: every key under `workloads/<id>/` (the body, its live
//! siblings, the head and the revision rows). Rows that hold today are plain
//! regression guards; rows that need the head and the revision lineage are
//! proven RED until it exists. Tier 1: production composition, injected clock.

use std::collections::BTreeSet;

use overdrive_core::aggregate::lineage::{AllocFloor, LifecyclePhase, WorkloadRevisionBody};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{
    Node, Reply, assert_delete_accepted, job_spec, key_diff, key_shape, other_job_spec,
};

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// Outcome anchor: OUT-WD-HEAD-CREATE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given an id that was never declared
/// When the operator submits a Job
/// Then the body, the kind, the head and one Declared revision are written
///      together; the head is generation 1, Declared, the allocation floor is zero.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn creating_a_workload_writes_the_body_the_kind_the_head_and_a_declared_revision() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let reply = node.submit(job_spec("nightly-report")).await;
    assert!(reply.ok(), "submit: {}", reply.raw);

    let keys = node.workload_keys("nightly-report").await;
    assert_eq!(
        key_shape(keys.keys().cloned()),
        set(&["<body>", "kind", "current", "revisions/*"]),
        "create must write the head and the Declared revision in one transaction"
    );
    let head = node.head("nightly-report").await.expect("the head exists");
    assert_eq!(head.generation, 1);
    assert_eq!(head.phase, LifecyclePhase::Declared);
    assert_eq!(head.alloc_floor, AllocFloor::ZERO);
    let revisions = node.revisions("nightly-report").await;
    assert_eq!(revisions.len(), 1, "one Declared revision");
    assert!(matches!(revisions[0].1.body, WorkloadRevisionBody::Declared { .. }));
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-HEAD-SAME-BYTES
/// CONTRACT_SHAPE: bounded-change.
/// GUARD: green today.
///
/// Given a declared Job
/// When the operator submits the same bytes again
/// Then the outcome is `unchanged` and no key under the id changed.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resubmitting_the_same_bytes_to_a_declared_workload_writes_nothing() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    let before = node.workload_keys("nightly-report").await;

    let again = node.submit(job_spec("nightly-report")).await;
    assert!(again.ok() && again.text("outcome") == Some("unchanged"), "unchanged: {}", again.raw);
    let diff = key_diff(&before, &node.workload_keys("nightly-report").await);
    assert!(diff.is_empty(), "same bytes write nothing: {diff:?}");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-HEAD-OTHER-SPEC
/// CONTRACT_SHAPE: bounded-change.
/// GUARD: green today.
///
/// Given a declared Job
/// When the operator submits other bytes for the same id
/// Then the answer is 409 `conflict` and no key under the id changed.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn submitting_another_spec_to_a_declared_workload_conflicts_and_writes_nothing() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    let before = node.workload_keys("nightly-report").await;

    let other = node.submit(other_job_spec("nightly-report")).await;
    assert_eq!(other.status, 409, "other bytes conflict: {}", other.raw);
    assert!(key_diff(&before, &node.workload_keys("nightly-report").await).is_empty());
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-HEAD-STOP
/// CONTRACT_SHAPE: bounded-change.
/// GUARD: green today.
///
/// Given a declared Job
/// When the operator stops it
/// Then exactly the stop marker is added under the id.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_a_declared_workload_writes_only_the_stop_marker() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    let before = node.workload_keys("nightly-report").await;

    let stop = node.stop("nightly-report").await;
    assert!(stop.ok(), "stop: {}", stop.raw);
    let diff = key_diff(&before, &node.workload_keys("nightly-report").await);
    assert_eq!(
        (diff.added, diff.removed, diff.changed),
        (set(&["stop"]), BTreeSet::new(), BTreeSet::new()),
        "stop writes only /stop"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-HEAD-RESTART
/// CONTRACT_SHAPE: bounded-change.
/// GUARD: green today.
///
/// Given a stopped Job
/// When the operator restarts it
/// Then the restart counter is added and the stop marker removed, nothing else.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restarting_a_stopped_workload_bumps_the_restart_counter_and_clears_the_stop_marker() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    node.stop_until_terminated("nightly-report").await;
    let before = node.workload_keys("nightly-report").await;

    let restart = node.restart("nightly-report").await;
    assert!(restart.ok(), "restart: {}", restart.raw);
    let diff = key_diff(&before, &node.workload_keys("nightly-report").await);
    assert_eq!(
        (diff.added, diff.removed, diff.changed),
        (set(&["generation"]), set(&["stop"]), BTreeSet::new()),
        "restart bumps /generation and clears /stop"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-HEAD-DELETE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a declared Job whose allocation cannot end yet
/// When the operator deletes it
/// Then exactly one revision row is added, the head changes to Deleting, and
///      nothing is removed.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_a_declared_workload_appends_the_deletion_revision_and_moves_the_head_to_deleting()
{
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    node.hold_allocation_stops();
    let before = node.workload_keys("nightly-report").await;

    let accepted = node.delete("nightly-report", false).await;
    assert_delete_accepted(
        &accepted,
        "deleting_a_declared_workload_appends_the_deletion_revision_and_moves_the_head_to_deleting",
    );
    let diff = key_diff(&before, &node.workload_keys("nightly-report").await);
    assert_eq!(diff.added.len(), 1, "one revision row is added: {diff:?}");
    assert_eq!(key_shape(diff.added), set(&["revisions/*"]));
    assert_eq!(diff.changed, set(&["current"]), "the head moves");
    assert!(diff.removed.is_empty(), "nothing is removed at the delete call: {:?}", diff.removed);
    assert_eq!(node.head("nightly-report").await.expect("head").phase, LifecyclePhase::Deleting);
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-HEAD-COMPLETE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Deleting Job whose allocation then ends
/// When the deletion completes
/// Then the body and the kind are removed, the head changes to Deleted, and no
///      revision row is added or removed.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn completing_a_deletion_removes_the_live_keys_and_moves_the_head_to_deleted() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("nightly-report").await;
    node.hold_allocation_stops();
    let accepted = node.delete("nightly-report", false).await;
    assert_delete_accepted(
        &accepted,
        "completing_a_deletion_removes_the_live_keys_and_moves_the_head_to_deleted",
    );
    let deleting = node.workload_keys("nightly-report").await;

    node.release_allocation_stops();
    node.tick_until_deleted("nightly-report").await;
    let diff = key_diff(&deleting, &node.workload_keys("nightly-report").await);
    assert_eq!(diff.removed, set(&["<body>", "kind"]), "completion removes the live keys");
    assert_eq!(diff.changed, set(&["current"]), "the head moves to Deleted");
    assert!(diff.added.is_empty(), "completion adds no key: {:?}", diff.added);
    node.shutdown().await;
}

#[derive(Clone, Copy, Debug)]
enum Verb {
    Stop,
    Restart,
}

impl Verb {
    const fn label(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }

    async fn call(self, node: &Node, id: &str) -> Reply {
        match self {
            Self::Stop => node.stop(id).await,
            Self::Restart => node.restart(id).await,
        }
    }
}

/// Outcome anchor: OUT-WD-HEAD-STOP-RACING-DELETE (and OUT-WD-DELETE-WINS-RESTART)
/// CONTRACT_SHAPE: bounded-change.
///
/// Given Running Jobs, each with a stop (or a restart) and a delete issued
///   together
/// When the race resolves
/// Then the delete is accepted, the stop or restart either succeeds or is
///      refused with `workload_deleting` (never `conflict`), a refused one
///      started no new allocation, and after completion no stop marker or body
///      of the id remains.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_or_a_restart_racing_a_delete_leaves_exactly_one_outcome_and_no_stray_marker() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    for verb in [Verb::Stop, Verb::Restart] {
        for round in 0..4 {
            let id = format!("{}-racer-{round}", verb.label());
            node.deploy_running_job(&id).await;
            let rows_before = node.alloc_rows(&id).await.len();
            let (reply, delete) = tokio::join!(verb.call(&node, &id), node.delete(&id, false));
            assert_delete_accepted(
                &delete,
                "a_stop_or_a_restart_racing_a_delete_leaves_exactly_one_outcome_and_no_stray_marker",
            );
            if !reply.ok() {
                super::support::assert_workload_deleting(&reply, &id, "the racing verb", None);
                assert_eq!(
                    node.alloc_rows(&id).await.len(),
                    rows_before,
                    "{verb:?} round {round}: a refused {} started no new allocation",
                    verb.label()
                );
            }
            node.tick_until_deleted(&id).await;
            let keys = node.workload_keys(&id).await;
            assert!(
                !keys.contains_key("stop") && !keys.contains_key("<body>"),
                "{verb:?} round {round}: no stray stop marker or body after completion: {:?}",
                keys.keys().collect::<Vec<_>>()
            );
        }
    }
    node.shutdown().await;
}

/// Wait until `what` holds, polling the real clock.
///
/// # Panics
///
/// With `label` when the condition never holds.
async fn wait_until(label: &str, mut what: impl FnMut() -> bool) {
    for _ in 0..2_000 {
        if what() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    panic!("{label}");
}

/// Outcome anchor: OUT-WD-HEAD-STOP-CONFLICT-REREAD
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a declared Job and a stop (the subject) that has read the stop marker
///   absent and is held at its guarded commit, a first stop that commits,
///   the subject's commit run against the store and conflicting with the first
///   stop's marker (its answer held back), and a restart that clears the marker
///   before the subject learns of the conflict
/// When the subject retries, reads the marker absent and is held at its second
///   guarded commit, and a second stop commits the marker again
/// Then the subject's second commit conflicts too, and it answers 200
///      `already_stopped`, never a spurious 409 `conflict`: only the stop
///      marker moved, and it is present, which is what a stop asks for. Both
///      other stops answer `stopped`, the restart answers `resumed`, and the
///      marker is present once at the end.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_whose_commits_conflict_only_on_the_stop_marker_answers_already_stopped() {
    const ID: &str = "nightly-report";
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let submitted = node.submit(job_spec(ID)).await;
    assert!(submitted.ok(), "submit: {}", submitted.raw);
    let not_reached = |what: &str| {
        format!(
            "a_stop_whose_commits_conflict_only_on_the_stop_marker_answers_already_stopped: {what}"
        )
    };

    node.faults.park_next_guarded_commit();
    let subject = node.stop(ID);
    let driver = async {
        wait_until(&not_reached("the subject stop never reached its guarded commit"), || {
            node.faults.has_parked_commit()
        })
        .await;

        let first = node.stop(ID).await;
        assert!(first.ok(), "the first stop commits: {}", first.raw);
        assert_eq!(first.text("outcome"), Some("stopped"), "{}", first.raw);

        node.faults.hold_next_guarded_reply();
        node.faults.release_parked_commit();
        wait_until(&not_reached("the subject's commit never ran against the store"), || {
            node.faults.has_held_reply()
        })
        .await;

        let restarted = node.restart(ID).await;
        assert!(restarted.ok(), "the restart clears the marker: {}", restarted.raw);
        assert_eq!(restarted.text("outcome"), Some("resumed"), "{}", restarted.raw);

        node.faults.park_next_guarded_commit();
        node.faults.release_held_reply();
        wait_until(&not_reached("the subject never retried to a second guarded commit"), || {
            node.faults.has_parked_commit()
        })
        .await;

        let second = node.stop(ID).await;
        assert!(second.ok(), "the second stop commits the marker again: {}", second.raw);
        assert_eq!(second.text("outcome"), Some("stopped"), "{}", second.raw);
        node.faults.release_parked_commit();
    };
    let (subject, ()) = tokio::join!(subject, driver);

    assert!(
        subject.ok(),
        "a stop that lost every commit to another stop's marker is not a conflict: {} {}",
        subject.status,
        subject.raw
    );
    assert_eq!(subject.text("outcome"), Some("already_stopped"), "{}", subject.raw);
    let keys = node.workload_keys(ID).await;
    assert!(keys.contains_key("stop"), "the stop marker is present at the end: {keys:?}");
    node.shutdown().await;
}
