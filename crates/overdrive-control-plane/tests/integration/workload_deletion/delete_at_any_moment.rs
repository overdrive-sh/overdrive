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
#[should_panic(
    expected = "workload delete route did not accept the request (a_delete_during_an_in_flight_launch_supersedes_the_launch)"
)]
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
#[should_panic(
    expected = "workload delete route did not accept the request (a_crash_looping_service_is_deleted_and_no_restart_is_placed)"
)]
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
#[should_panic(
    expected = "workload delete route did not accept the request (a_delete_waits_for_the_worker_to_end_the_allocation)"
)]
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
#[should_panic(
    expected = "workload delete route did not accept the request (boot_reclamation_ends_a_lost_launch_before_the_first_tick_and_teardown_proceeds)"
)]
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

    let rebooted = node.reboot_frozen(&dir).await;
    assert!(
        rebooted.alloc_rows(ID).await.iter().all(|row| row.state != AllocState::Pending),
        "boot reclamation must end the lost launch's Pending row before the first tick"
    );
    rebooted.tick_until_deleted(ID).await;
    assert_nothing_live(&rebooted, ID, "after teardown").await;
    rebooted.shutdown().await;
}
