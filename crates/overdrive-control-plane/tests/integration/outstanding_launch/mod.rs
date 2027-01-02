//! An outstanding launch is ended in every branch and a persistently failing cleanup is re-emitted on
//! the teardown backoff (`docs/feature/restart-history-across-replacement`, D8, ADR-0433;
//! feature-delta section 3.4a; Gates G-2 and G-3), driven through the production composition.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the launch's own allocation rows, the workload's
//! lifecycle state and the driver's stop calls. One `Node` is one lifetime of `run_server`
//! (`workload_deletion::support`): the public HTTPS routes, the injected clock and a `SimDriver`
//! scripted only at the driven port. The lost-end fault enters at the observation store's port
//! (`IssueFaultStore::fail_next_lifecycle_write_of`: the launch's `Running` row write never reaches
//! the store, so its `Pending` row stands with the dispatch returned); the cleanup failure enters at
//! the driver's port (`hold_allocation_stops`). No row, key or View entry is seeded.
//!
//! Every scenario is PENDING: at HEAD nothing ends a `Pending` row in the stopped, withdrawn and
//! `Deleting` branches, the run branch mints a successor over it, and a failing stop is re-emitted
//! every evaluation. Each test fails at the assertion that names the missing behaviour and carries
//! `#[should_panic(expected = ...)]` with that text. Placement: guest group `cgroup-default`, as every
//! body that boots `run_server`.
//!
//! Not authored here, with the reason: the seeded `overdrive-sim` invariants for the stuck-`Pending`
//! deletion (G-2) and the pacing (G-3, G-4): registering a scenario is an in-place edit of the
//! `Invariant` enum and the schedule and harness registries (see the scenario catalogue), so the
//! composed cases below, on the injected clock, stand in; the `Deleting` planner branch of the
//! `EndLaunch` emission needs the crate-private `Deletion`, so it is asserted here through the node.

#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::sync::Arc;

use overdrive_control_plane::stop_intents::PersistentStopIntents;
use overdrive_core::id::WorkloadId;
use overdrive_core::traits::clock::Clock as _;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};
use overdrive_core::traits::stop_intent::{
    FailureDecider, IntendedEnd, StopIntentCommit as _, StopIntentView as _,
};
use overdrive_core::transition_reason::FailureReason;
use overdrive_core::wall_clock::UnixInstant;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::issue_fault_store::IssueFaultStore;
use super::workload_deletion::support::{BootDoubles, Node};

const ID: &str = "stuck-launch";

type Slot = Arc<std::sync::Mutex<Option<Arc<IssueFaultStore>>>>;

fn doubles_into(slot: &Slot) -> BootDoubles {
    let captured = Arc::clone(slot);
    BootDoubles {
        observation: Some(Box::new(move |inner| {
            let faults = IssueFaultStore::over(inner);
            *captured.lock().expect("fault slot") = Some(Arc::clone(&faults));
            faults
        })),
        ca_factory: None,
        driver_wrap: None,
    }
}

fn faults_of(slot: &Slot) -> Arc<IssueFaultStore> {
    slot.lock().expect("fault slot").clone().expect("the boot built the decorator")
}

fn ordinal_of(row: &AllocStatusRow) -> u32 {
    row.ordinal.to_string().parse().expect("an ordinal prints as its number")
}

/// Boot a node whose first `Running` row write is lost, deploy a Service, and tick until the launch's
/// `Pending` row stands. The successor, if the planner mints one over it, has not yet been minted:
/// the check runs after the tick that dispatched the launch.
async fn node_with_a_stuck_launch(dir: &TempDir) -> (Node, Arc<IssueFaultStore>) {
    let slot: Slot = Arc::default();
    let node = Node::boot_with(dir, doubles_into(&slot)).await;
    let faults = faults_of(&slot);
    faults.fail_next_lifecycle_write_of(AllocState::Running);
    let reply = node.submit_service(ID, 8080).await;
    assert!(reply.ok(), "submit {ID}: {}", reply.raw);
    node.tick_until("the launch's Pending row stands", || async {
        node.alloc_rows(ID).await.iter().any(|row| row.state == AllocState::Pending)
    })
    .await;
    (node, faults)
}

/// Given a launch whose `Running` write was lost, so its `Pending` row stands with the dispatch
/// returned, in a workload that runs
/// When the convergence loop evaluates
/// Then the launch ends `Failed` with `LaunchDispositionLost` before any successor allocation exists,
/// and only then does the restart path issue the next ordinal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a successor was minted over an outstanding launch")]
async fn a_stuck_launch_is_ended_before_any_successor_exists() {
    let dir = TempDir::new().expect("tempdir");
    let (node, _faults) = node_with_a_stuck_launch(&dir).await;

    let mut ended_reason = None;
    for _ in 0..60 {
        let rows = node.alloc_rows(ID).await;
        let first = rows.iter().find(|row| ordinal_of(row) == 1).expect("the first launch's row");
        if first.state == AllocState::Pending {
            assert!(
                rows.iter().all(|row| ordinal_of(row) == 1),
                "a successor was minted over an outstanding launch: {rows:?}"
            );
        } else {
            ended_reason = Some((first.state, format!("{:?}", first.reason)));
            break;
        }
        node.tick().await;
    }

    let (state, reason) = ended_reason.expect("the outstanding launch was never ended");
    assert_eq!(state, AllocState::Failed, "the lost launch ends Failed");
    assert!(reason.contains("LaunchDispositionLost"), "the end's reason, got {reason}");
}

/// Given the same stuck launch, in a workload the operator then stops
/// When the convergence loop evaluates
/// Then the `Pending` row ends (the stopped workload has no other owner for it) and nothing is
/// minted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the stuck Pending launch was not ended in the stopped workload")]
async fn a_stuck_launch_of_a_stopped_workload_is_ended() {
    let dir = TempDir::new().expect("tempdir");
    let (node, _faults) = node_with_a_stuck_launch(&dir).await;
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);

    for _ in 0..100 {
        if node.alloc_rows(ID).await.iter().all(|row| row.state.is_terminal()) {
            return;
        }
        node.tick().await;
    }
    panic!("the stuck Pending launch was not ended in the stopped workload");
}

/// Given the same stuck launch, in a workload the operator then deletes
/// When the convergence loop evaluates
/// Then the stuck `Pending` row ends and the deletion completes: `EndingAllocations` is satisfied
/// without a reboot.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "lifecycle must read deleted once teardown completes")]
async fn a_stuck_launch_does_not_block_the_deletion_of_its_workload() {
    let dir = TempDir::new().expect("tempdir");
    let (node, _faults) = node_with_a_stuck_launch(&dir).await;
    let reply = node.delete(ID, false).await;
    assert!(reply.ok(), "delete {ID}: {}", reply.raw);

    node.tick_until_deleted(ID).await;
}

/// Given a running allocation whose every stop fails at the driver
/// When the operator stops it and the injected clock advances ten seconds
/// Then the stop was attempted at once and then only on the teardown backoff (at t, t+1, t+3 and
/// t+8: four attempts in ten seconds), nothing was minted meanwhile, and after the driver recovers
/// the allocation ends with the operator's claim.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a persistently failing stop was re-emitted inside its backoff window")]
async fn a_persistently_failing_stop_is_re_emitted_on_the_backoff_not_every_evaluation() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job(ID).await;
    node.hold_allocation_stops();
    let reply = node.stop(ID).await;
    assert!(reply.ok(), "stop {ID}: {}", reply.raw);

    node.settle(100).await;

    let attempts = node.driver.stop_calls().len();
    assert!(attempts >= 1, "the first emission is immediate: {attempts} stop attempts");
    assert!(
        attempts <= 4,
        "a persistently failing stop was re-emitted inside its backoff window: {attempts} \
         attempts in ten seconds of injected time"
    );
    assert_eq!(node.alloc_rows(ID).await.len(), 1, "nothing is minted while the stop is owed");

    node.release_allocation_stops();
    node.tick_until("the stopped allocation ends once the driver recovers", || async {
        node.alloc_rows(ID).await.iter().all(|row| row.state.is_terminal())
    })
    .await;
}

/// Given a launch whose failing site committed its intended end as the allocation's stop intent
/// (through the concrete adapter of the five ports) and then the process died, so the `Pending` row
/// stands beside the intent
/// When the node boots again
/// Then boot's closer ends the row with the standing intent's end, the intent alongside, and clears
/// the key after its write.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "boot's closer did not write the standing intent's end")]
async fn after_a_process_death_boots_closer_ends_the_pending_row_with_the_standing_intents_end() {
    let dir = TempDir::new().expect("tempdir");
    let (node, faults) = node_with_a_stuck_launch(&dir).await;
    let launch = node
        .alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| row.state == AllocState::Pending)
        .expect("the stuck launch's Pending row");
    let workload: WorkloadId = ID.parse().expect("workload id");
    let ports = PersistentStopIntents::new(Arc::clone(&node.faults) as Arc<dyn IntentStore>);
    let end = IntendedEnd::Failed {
        reason: FailureReason::DriverInternalError { detail: "start refused".to_owned() },
        detail: Some("stage=start".to_owned()),
        decider: FailureDecider::LaunchEnded,
    };
    let now = UnixInstant::from_unix_duration(node.clock.unix_now());
    ports
        .commit(&workload, &launch.alloc_id, end, now)
        .await
        .expect("the failing site's intent is committed before the process dies");
    // The first lifetime's handles must be gone before its data directory is reopened.
    drop(ports);
    drop(faults);

    let node = node.reboot_after_crash(&dir).await;

    let row = node
        .alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| row.alloc_id == launch.alloc_id)
        .expect("the launch's row");
    let reason = format!("{:?}", row.reason);
    assert!(
        row.state == AllocState::Failed && reason.contains("DriverInternalError"),
        "boot's closer did not write the standing intent's end: {:?} {reason}",
        row.state
    );
    let after = PersistentStopIntents::new(Arc::clone(&node.faults) as Arc<dyn IntentStore>);
    assert!(
        after.standing(&workload, &launch.alloc_id).await.expect("a readable key").is_none(),
        "the closer left the intent standing after writing the row"
    );
    node.shutdown().await;
}

/// Given the same stuck launch and no intent at the process death
/// When the node boots again
/// Then boot's closer ends the row `Terminated` with `LaunchLostWithControlPlane`, as it does at
/// HEAD. GUARD.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_no_intent_boots_closer_ends_the_pending_row_as_lost_with_the_control_plane() {
    let dir = TempDir::new().expect("tempdir");
    let (node, faults) = node_with_a_stuck_launch(&dir).await;
    let launch = node
        .alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| row.state == AllocState::Pending)
        .expect("the stuck launch's Pending row");
    drop(faults);

    let node = node.reboot_after_crash(&dir).await;

    let row = node
        .alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| row.alloc_id == launch.alloc_id)
        .expect("the launch's row");
    assert_eq!(
        row.state,
        AllocState::Terminated,
        "a launch lost with the control plane is stopped"
    );
    assert!(
        format!("{:?}", row.reason).contains("LaunchLostWithControlPlane"),
        "the closer's reason, got {:?}",
        row.reason
    );
    node.shutdown().await;
}
