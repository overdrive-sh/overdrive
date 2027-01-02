//! A stuck launch does not block its workload's deletion, and boot's closer ends a `Pending` row left
//! by a process death (`docs/feature/restart-history-across-replacement`, D8, ADR-0433;
//! feature-delta section 3.4a; Gate G-2), driven through the production composition.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the launch's own allocation rows and the workload's
//! lifecycle state. One `Node` is one lifetime of `run_server` (`workload_deletion::support`): the
//! public HTTPS routes, the injected clock and a `SimDriver` scripted only at the driven port. The
//! lost-end fault enters at the observation store's port
//! (`IssueFaultStore::fail_next_lifecycle_write_of`: the launch's `Running` row write never reaches
//! the store, so its `Pending` row stands with the dispatch returned). No row, key or View entry is
//! seeded.
//!
//! Not authored here, with the reason: the run and stopped branches of `EndLaunch`, the successor
//! withheld while a launch stands and the cleanup pacing are covered by the planner cases
//! (`overdrive-reconcilers` `pending_owner_api/outstanding_launch_planner.rs`) and by the seeded
//! `outstanding-launch-ends` scenario; the `Deleting` planner branch needs the crate-private
//! `Deletion`, so it is asserted here through the node. Placement: guest group `cgroup-default`, as
//! every body that boots `run_server`.

#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::sync::Arc;

use overdrive_control_plane::stop_intents::PersistentStopIntents;
use overdrive_core::id::WorkloadId;
use overdrive_core::traits::clock::Clock as _;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::AllocState;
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

/// Boot a node whose first `Running` row write is lost, deploy a Service, and tick until the launch's
/// `Pending` row stands.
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
/// returned, in a workload the operator then deletes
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
