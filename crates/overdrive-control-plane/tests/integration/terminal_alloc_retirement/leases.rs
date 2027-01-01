//! A held guest-network lease: the lease is the one guard of retirement (D3, D10 A; gate G-1
//! "Unrelated states"; feature-delta section 5, scenarios 3 and 9; model runs `LeaseHolderStaysThenRetires`
//! and `DeleteWaitsForLease`).
//!
//! CONTRACT_SHAPE: bounded-change. Tier: production composition in process (`Node`). The node's OS
//! is the driven port: `Node::host` (`SimVmHostState`) leaves an allocation's cgroup scope standing
//! (`set_scope` plus `hold_scope_while`, which makes `vm-reclamation`'s `kill_scope` answer
//! `ResourceBusy`). The production stop arm then finds the scope present and keeps the lease
//! `Retiring` (`teardown_guest_network`), exactly as it does for a VMM that outlives its stop; when
//! the test lowers the hold, `vm-reclamation` removes the scope on its 30 s resync pass and the
//! reclaim retry releases the lease. Nothing in a row, a lease or a View is written by the test.
//! Placement: guest group `cgroup-default`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use overdrive_core::id::AllocationId;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::{Node, assert_delete_accepted, remaining_of};
use super::{held_ids, held_ordinals, restart_until_running_at, surviving_families};

const ID: &str = "retire-lease";
/// Three resync periods of the injected clock (30 s each), in 100 ms ticks.
const RECLAIM_TICKS: usize = 900;

/// The scope of `alloc` stands until the returned switch is lowered.
fn keep_scope_standing(node: &Node, alloc: &AllocationId) -> Arc<AtomicBool> {
    let standing = Arc::new(AtomicBool::new(true));
    node.host.set_scope(alloc.clone(), BTreeSet::from([4242]));
    node.host.hold_scope_while(alloc, {
        let standing = Arc::clone(&standing);
        move || standing.load(Ordering::SeqCst)
    });
    standing
}

/// Outcome anchor: OUT-TAR-LEASE-HOLDER (boundary scenario 3; gate G-1; D3).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service whose first allocation's scope stands after it is replaced, so its lease is held,
///       and the Service restarted once more
/// When the loop settles, then the scope is removed and the loop settles again
/// Then the first allocation's row stays while its lease is held, a newer superseded row is retired
///      at once and never waits for it, and the first row is retired after the lease is released.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "while an older row held a lease")]
async fn a_leased_row_stays_until_its_lease_is_released_and_never_blocks_a_newer_row() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let first = node.alloc_rows(ID).await.into_iter().next().expect("first allocation").alloc_id;
    let standing = keep_scope_standing(&node, &first);
    restart_until_running_at(&node, ID, 2).await;
    restart_until_running_at(&node, ID, 3).await;
    node.settle(60).await;

    let ordinals = held_ordinals(&node, ID).await;
    assert!(held_ids(&node, ID).await.contains(&first), "the leased row stays: {ordinals:?}");
    assert_eq!(
        ordinals,
        vec![1, 3],
        "a superseded row was not retired while an older row held a lease: held ordinals {ordinals:?}"
    );

    standing.store(false, Ordering::SeqCst);
    node.tick_until("the first allocation's row is retired once its lease is released", || async {
        !held_ids(&node, ID).await.contains(&first)
    })
    .await;
    assert_eq!(surviving_families(&node, &first).await, Vec::<&str>::new());
    assert!(!node.host.has_scope(&first), "vm-reclamation removed the scope before the row went");
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-DELETE-WAITS-FOR-LEASE (boundary scenario 9; gate G-3; D7).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service whose allocation's scope stands after the operator deletes it, so the
///       allocation's lease is held
/// When the clock advances while the scope stands
/// Then the workload is still `deleting` and reports the retiring stage as remaining; once the scope
///      is removed the delete completes and the workload holds no row of any family.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the delete completed while a leased row was held")]
async fn a_delete_waits_for_the_lease_of_a_row_it_retires() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let only = node.alloc_rows(ID).await.into_iter().next().expect("the allocation").alloc_id;
    let standing = keep_scope_standing(&node, &only);
    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(&accepted, "a_delete_waits_for_the_lease_of_a_row_it_retires");

    node.settle(100).await;
    let state = node.lifecycle_state(ID).await;
    assert!(
        state.as_deref() == Some("deleting"),
        "the delete completed while a leased row was held: lifecycle state {state:?}"
    );
    let lifecycle = node.lifecycle(ID).await.expect("the lifecycle object");
    assert!(
        remaining_of(&lifecycle).iter().any(|stage| stage == "retiring_allocations"),
        "the retiring stage is reported while a row is held: {lifecycle}"
    );

    standing.store(false, Ordering::SeqCst);
    node.settle(RECLAIM_TICKS).await;
    assert_eq!(node.lifecycle_state(ID).await.as_deref(), Some("deleted"), "the delete completes");
    assert_eq!(surviving_families(&node, &only).await, Vec::<&str>::new());
    assert!(node.alloc_rows(ID).await.is_empty(), "a Deleted workload holds no row");
    node.shutdown().await;
}
