//! A non-terminal allocation whose supervision claim is free is ended by what its scope holds: a
//! live task is the platform's kill, none is a lost execution (Gate G-7; D16, ADR-0442; feature-delta
//! section 3.4f, "The cause by case").
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's row and the host's scope for it;
//! the oracle is the stored row. The claim is freed at the driven port (`Driver::release_supervision`
//! on the node's driver: the observer that would hold it has released it, or never held it), the scope
//! is what the simulated host (`SimVmHostState`) reports, and the ending comes from the node's own
//! resync pass. No row is seeded.

use std::collections::BTreeSet;

use overdrive_core::id::AllocationId;
use overdrive_core::traits::driver::Driver;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::{StoppedBy, TransitionReason};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;
use super::{row_of, running_alloc};

const ID: &str = "lost-service";

/// A Service running on a node whose claim on the allocation is then free, with the host's scope
/// for it as given (`None`: no scope at all).
async fn node_with_free_claim(dir: &TempDir, scope: Option<BTreeSet<u32>>) -> (Node, AllocationId) {
    let node = Node::boot(dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    if let Some(pids) = scope {
        node.host.set_scope(alloc.clone(), pids);
    }
    node.driver.release_supervision(&alloc);
    (node, alloc)
}

/// One resync period and more of the injected clock.
const PAST_A_RESYNC: usize = 340;

/// Given a `Running` row with a free claim and no host surface at all
/// When a resync pass runs
/// Then the allocation is ended `Failed` with `ExecutionLost`, no claim and no platform kill.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a Running row with no live task and no host surface was never ended")]
async fn a_running_row_with_no_surface_and_no_claim_is_ended_as_a_lost_execution() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = node_with_free_claim(&dir, None).await;
    node.settle(PAST_A_RESYNC).await;
    let row = row_of(&node, ID, &alloc).await;
    assert!(
        row.state.is_terminal(),
        "a Running row with no live task and no host surface was never ended: {:?}",
        row.state
    );
    assert_eq!(row.state, AllocState::Failed);
    assert!(format!("{:?}", row.reason).contains("ExecutionLost"), "got {:?}", row.reason);
    assert_eq!(row.terminal, None);
    node.shutdown().await;
}

/// Given a `Running` row with a free claim whose scope stands with no process in it
/// When a resync pass runs
/// Then the allocation is ended `Failed` with `ExecutionLost`, never as the platform's kill.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "an execution with no live task was recorded as a platform kill")]
async fn a_vacant_scope_over_a_running_row_is_a_lost_execution_not_a_platform_kill() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = node_with_free_claim(&dir, Some(BTreeSet::new())).await;
    node.settle(PAST_A_RESYNC).await;
    let row = row_of(&node, ID, &alloc).await;
    assert!(row.state.is_terminal(), "the vacant scope's allocation was never ended");
    assert_ne!(
        row.reason,
        Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed }),
        "an execution with no live task was recorded as a platform kill"
    );
    assert_eq!(row.state, AllocState::Failed);
    assert!(format!("{:?}", row.reason).contains("ExecutionLost"), "got {:?}", row.reason);
    node.shutdown().await;
}

/// Given a `Running` row with a free claim whose scope holds a live process
/// When a resync pass runs
/// Then the allocation is ended `Terminated` as the platform's kill, and the scope is killed.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_occupied_scope_over_a_running_row_is_the_platforms_kill() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = node_with_free_claim(&dir, Some(BTreeSet::from([4242]))).await;
    node.settle(PAST_A_RESYNC).await;
    let row = row_of(&node, ID, &alloc).await;
    assert_eq!(row.state, AllocState::Terminated, "the orphan was not ended: {:?}", row.state);
    assert_eq!(row.reason, Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed }));
    assert!(!node.host.has_scope(&alloc), "the occupied scope was not killed");
    node.shutdown().await;
}

/// Given a `Running` row whose claim is held by its supervisor
/// When resync passes run and a standing scope is present
/// Then nothing ends the row: a held claim is never reclaimed.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claim_held_by_a_supervisor_is_never_reclaimed() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;
    node.host.set_scope(alloc.clone(), BTreeSet::new());
    node.settle(PAST_A_RESYNC).await;
    assert_eq!(row_of(&node, ID, &alloc).await.state, AllocState::Running);
    node.shutdown().await;
}

/// Given a node that died with a `Running` row and no host surface
/// When the node boots again
/// Then the boot drive ends the row `Failed` with `ExecutionLost` before any reconciler ticks.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the boot left a Running row with no live task and no host surface")]
async fn a_boot_over_a_running_row_with_no_surface_ends_it_as_a_lost_execution() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let alloc = running_alloc(&node, ID).await;

    let rebooted = node.reboot_after_crash(&dir).await;
    let row = row_of(&rebooted, ID, &alloc).await;
    assert!(
        row.state.is_terminal(),
        "the boot left a Running row with no live task and no host surface: {:?}",
        row.state
    );
    assert_eq!(row.state, AllocState::Failed);
    assert!(format!("{:?}", row.reason).contains("ExecutionLost"), "got {:?}", row.reason);
    rebooted.shutdown().await;
}
