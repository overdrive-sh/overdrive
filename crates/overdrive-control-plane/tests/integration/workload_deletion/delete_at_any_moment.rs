//! Delete at any moment: during an in-flight launch, during crash-loop
//! backoff, while the worker has not yet ended an allocation, racing a
//! restart, and across `serve` restarts.
//!
//! Tier 1: production composition, injected clock advanced by the test. Every
//! state is reached through the public routes and the driver's own scripting
//! (a parked `start`, a held `stop`, a scripted exit and start rejection); no
//! row, head or address is seeded by hand.
//!
//! Not driven here: a delete during a capacity wait (the wait needs the guest
//! network pool filled to its 16,384 cap, a different composition and about a
//! minute of fill; the lane signal that supersedes a parked launch is the same)
//! and during a volume-claim wait (the volume package's).

use std::time::Duration;

use overdrive_core::traits::driver::ExitKind;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{ENDING_ALLOCATIONS, MAX_TICKS, Node, assert_delete_accepted, remaining_of};

const ID: &str = "herdr-box";
/// An id no workload ever declares.
const GHOST: &str = "never-declared";

async fn nothing_live(node: &Node, id: &str) -> bool {
    node.alloc_rows(id).await.iter().all(|row| {
        !matches!(row.state, AllocState::Pending | AllocState::Running | AllocState::Draining)
    })
}

async fn assert_nothing_live(node: &Node, id: &str, what: &str) {
    let rows = node.alloc_rows(id).await;
    assert!(
        nothing_live(node, id).await,
        "{what}: no allocation of {id} may be left Pending, Running or Draining: {rows:?}"
    );
}

/// Outcome anchor: OUT-WD-DELETE-IN-FLIGHT
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job whose launch is in flight (the driver's `start` is held after
///   the tick that dispatched it)
/// When the operator deletes it
/// Then the launch is superseded, nothing is left Pending or Running, and the
///      workload is eventually reported deleted without further action.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_during_an_in_flight_launch_supersedes_the_launch() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let park = node.driver.park_next_start(true);
    let submitted = node.submit_job(ID).await;
    assert!(submitted.ok(), "submit {ID}: {}", submitted.raw);
    node.tick_until("the launch is in flight", || async { park.has_entered() }).await;

    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(&accepted, "a_delete_during_an_in_flight_launch_supersedes_the_launch");
    node.tick_until_deleted(ID).await;

    assert!(park.observed_supersession(), "the in-flight launch was superseded by the delete");
    assert_nothing_live(&node, ID, "after the delete completed").await;
    assert!(
        node.allocation_rows_json(ID).await.is_empty(),
        "a deleted workload has no allocation rows in scope"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-DELETE-BACKOFF
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service that crashed and whose restarts keep being rejected, so it
///   is in crash-loop backoff with restart budget used
/// When the operator deletes it
/// Then no restart is placed after the delete, nothing is left Pending or
///      Running, and the workload is reported deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_looping_service_is_deleted_and_no_restart_is_placed() {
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
    let mut looping = false;
    for _ in 0..MAX_TICKS {
        node.driver.script_next_start_rejection(Some("start rejected by the test"));
        node.tick().await;
        if node.restart_budget(ID).await.is_some_and(|(used, _)| used >= 2) {
            looping = true;
            break;
        }
    }
    assert!(looping, "harness precondition: the Service is crash-looping");
    node.driver.script_next_start_rejection(None);
    let starts_before = node.driver.started_specs().len();

    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(
        &accepted,
        "a_crash_looping_service_is_deleted_and_no_restart_is_placed",
    );
    node.tick_until_deleted(ID).await;

    assert_nothing_live(&node, ID, "after the delete completed").await;
    assert_eq!(
        node.driver.started_specs().len(),
        starts_before,
        "no restart is placed once the delete was accepted"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-DELETE-WAITS-FOR-WORKER
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Job whose allocation the worker cannot end yet (stops fail)
/// When the operator deletes it
/// Then describe keeps reading `deleting` with the allocation-ending stage
///      remaining for as long as the worker has not ended it, no completion
///      happens early, and once the worker can end it the delete completes.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_waits_for_the_worker_to_end_the_allocation() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    node.hold_allocation_stops();

    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(&accepted, "a_delete_waits_for_the_worker_to_end_the_allocation");
    for _ in 0..100 {
        node.tick().await;
        let lifecycle = node.lifecycle(ID).await.expect("describe answers with a lifecycle");
        assert_eq!(
            lifecycle.get("state").and_then(serde_json::Value::as_str),
            Some("deleting"),
            "the delete cannot complete while an allocation is not ended: {lifecycle}"
        );
        assert!(
            remaining_of(&lifecycle).contains(&ENDING_ALLOCATIONS.to_owned()),
            "the allocation-ending stage stays remaining: {lifecycle}"
        );
    }
    node.release_allocation_stops();
    node.tick_until_deleted(ID).await;
    assert_nothing_live(&node, ID, "after the worker ended it").await;
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-BOOT-RECLAIM-FIRST
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a delete accepted while a launch was in flight, and `serve` went down
///   with the launch lost (its row still Pending)
/// When `serve` boots again
/// Then before the first convergence tick no allocation of the workload is
///      Pending (boot reclamation ended it), and teardown then proceeds to
///      deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn boot_reclamation_ends_a_lost_launch_before_the_first_tick_and_teardown_proceeds() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let park = node.driver.park_next_start(false);
    let submitted = node.submit_job(ID).await;
    assert!(submitted.ok(), "submit {ID}: {}", submitted.raw);
    node.tick_until("the launch is in flight", || async { park.has_entered() }).await;
    assert!(
        node.alloc_rows(ID).await.iter().any(|row| row.state == AllocState::Pending),
        "harness precondition: the in-flight launch is a Pending row"
    );
    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(
        &accepted,
        "boot_reclamation_ends_a_lost_launch_before_the_first_tick_and_teardown_proceeds",
    );

    let rebooted = node.reboot_after_crash(&dir).await;
    assert!(
        rebooted.alloc_rows(ID).await.iter().all(|row| row.state != AllocState::Pending),
        "boot reclamation must end the lost launch's Pending row before the first tick"
    );
    rebooted.tick_until_deleted(ID).await;
    assert_nothing_live(&rebooted, ID, "after teardown").await;
    rebooted.shutdown().await;
}

/// Outcome anchor: OUT-WD-DESCRIBE-DURING-COMPLETION
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Job whose delete is accepted and still waiting for the worker to end its
///   allocation, and a describe of it that has made its first read of the workload's
///   stored state and stands there
/// When the worker ends the allocation and production completes the delete while that
///   describe stands there
/// Then the describe answers 200, never 404 for a workload that was declared and deleted,
///      and reads one consistent lifecycle: `deleted` with no allocation rows, or
///      `deleting` with its deletion request.
///
/// Both lifecycles are legal. Which one the describe reads depends on whether its answer
/// is built from the state it read before the completion (`deleting`) or from the state
/// after it (`deleted`); the contract is that the answer is one of the two and agrees with
/// itself, so neither is required. The describe's reads are scoped to its own request by
/// the task that serves it, so the reconcilers' reads of the same workload are never
/// parked and the test does not depend on how many reads a describe makes or of which keys.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_describe_overtaken_by_the_completion_of_the_delete_reads_a_consistent_lifecycle_not_unknown()
 {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    node.hold_allocation_stops();
    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(
        &accepted,
        "a_describe_overtaken_by_the_completion_of_the_delete_reads_a_consistent_lifecycle_not_unknown",
    );
    node.settle(3).await;
    assert_eq!(
        node.lifecycle_state(ID).await.as_deref(),
        Some("deleting"),
        "harness precondition: the delete is waiting"
    );

    // The task that serves a describe, learned from a describe of an id nobody declared:
    // nothing else reads about it, so every read naming it is the request's own. The
    // describe below follows on the same HTTP/1.1 connection, so the same task serves it. The
    // reconcilers keep reading the deleting workload, so its reads cannot name the task.
    node.faults.record_read_tasks_naming(GHOST);
    assert_eq!(
        node.describe_lifecycle_on_one_connection(GHOST).await.status,
        404,
        "an undeclared id is unknown"
    );
    let reads = node.faults.recorded_read_tasks();
    let serving = reads.first().copied().flatten().expect("a describe reads about its id");
    assert!(
        reads.iter().all(|task| *task == Some(serving)),
        "harness precondition: a describe's reads all come from the one task serving it: {reads:?}"
    );

    node.faults.park_after_first_read_of(serving);
    let describe = node.describe_lifecycle_on_one_connection(ID);
    let completion = async {
        for _ in 0..MAX_TICKS {
            if node.faults.has_parked_read() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            node.faults.has_parked_read(),
            "the describe made its first read of the stored workload"
        );
        node.release_allocation_stops();
        let mut completed = false;
        for _ in 0..MAX_TICKS {
            node.tick().await;
            if node.head(ID).await.is_some_and(|head| {
                matches!(
                    head.phase,
                    overdrive_core::aggregate::lineage::LifecyclePhase::Deleted { .. }
                )
            }) {
                completed = true;
                break;
            }
        }
        node.faults.release_parked_read();
        assert!(completed, "production completed the delete while the describe stood parked");
    };
    let (reply, ()) = tokio::join!(describe, completion);

    assert_eq!(
        reply.status, 200,
        "a describe overtaken by the completion answers 200, not unknown: {}",
        reply.raw
    );
    let lifecycle = reply.body.get("lifecycle").expect("the answer carries a lifecycle");
    let rows = reply.body.get("rows").and_then(serde_json::Value::as_array).map_or(0, Vec::len);
    match lifecycle.get("state").and_then(serde_json::Value::as_str) {
        Some("deleted") => {
            assert_eq!(rows, 0, "a workload read as deleted has no allocation rows: {}", reply.raw);
        }
        Some("deleting") => {
            assert!(
                lifecycle.get("requested_at").is_some_and(serde_json::Value::is_string),
                "a workload read as deleting carries its deletion request: {}",
                reply.raw
            );
            assert!(
                lifecycle.get("remaining").is_some_and(serde_json::Value::is_array),
                "a workload read as deleting lists the stages remaining: {}",
                reply.raw
            );
        }
        other => {
            panic!("the overtaken describe reads {other:?}, not deleting or deleted: {}", reply.raw)
        }
    }
    assert_eq!(
        node.lifecycle_state(ID).await.as_deref(),
        Some("deleted"),
        "after the completion a describe reads the workload deleted"
    );
    assert!(
        node.allocation_rows_json(ID).await.is_empty(),
        "a deleted workload has no allocation rows in scope"
    );
    node.shutdown().await;
}
