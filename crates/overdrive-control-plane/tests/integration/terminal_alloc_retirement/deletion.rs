//! Deletion: `workload delete` retires every row before the head is `Deleted`, and a redeclared
//! id starts again at ordinal 1 (D7 ADR-0419, D8 ADR-0420; gate G-3; feature-delta section 5,
//! scenario 9).
//!
//! Tier: production composition in process. Placement: guest group `cgroup-default`.
//! The lease-held deletion cases (`DeleteWaitsForLease`) need a held guest-network lease with its
//! scope standing; they are driven by the Quint conformance driver and by the native-metal
//! expectation (spike P-1), not here: this harness' `SimSharedGuestNetworkOwner` never leaves a
//! lease standing after a stop.

use overdrive_core::aggregate::lineage::LifecyclePhase;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::{Node, assert_delete_accepted};
use super::{
    held_ids, ordinal_of, restart_until_running_at, surviving_families, tick_until_running_at,
};

const ID: &str = "retire-on-delete";

/// Outcome anchor: OUT-TAR-DELETE-HOLDS-NO-ROW (gate G-3; D7).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service restarted twice, so three allocations were issued
/// When the operator deletes it and the delete is reported complete
/// Then no allocation row, occurrence, probe row or SVID-status row of the workload remains.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a Deleted workload still holds rows")]
async fn a_deleted_workload_holds_no_row_of_any_family() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let mut issued = held_ids(&node, ID).await;
    restart_until_running_at(&node, ID, 2).await;
    restart_until_running_at(&node, ID, 3).await;
    issued.extend(held_ids(&node, ID).await);

    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(&accepted, "a_deleted_workload_holds_no_row_of_any_family");
    node.tick_until_deleted(ID).await;

    let head = node.head(ID).await.expect("the tombstone head");
    assert!(matches!(head.phase, LifecyclePhase::Deleted { .. }));
    let mut leftovers = Vec::new();
    for alloc in &issued {
        let families = surviving_families(&node, alloc).await;
        if !families.is_empty() {
            leftovers.push((alloc.to_string(), families));
        }
    }
    assert!(leftovers.is_empty(), "a Deleted workload still holds rows: {leftovers:?}");
    assert!(node.alloc_rows(ID).await.is_empty(), "no row is listed for a Deleted workload");
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-REDEPLOY-ORDINAL-ONE (D8; feature-delta section 5, scenarios 9 and 10).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service restarted twice, deleted and reported deleted
/// When the operator deploys the same id again
/// Then the first allocation of the new incarnation has ordinal 1 and no row of the old
///      incarnation is in the store.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a redeployed id did not start at ordinal 1")]
async fn a_redeployed_id_starts_again_at_ordinal_one_with_no_old_rows() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    restart_until_running_at(&node, ID, 2).await;
    restart_until_running_at(&node, ID, 3).await;
    let old = held_ids(&node, ID).await;
    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(
        &accepted,
        "a_redeployed_id_starts_again_at_ordinal_one_with_no_old_rows",
    );
    node.tick_until_deleted(ID).await;

    node.deploy_running_service(ID, 8080).await;
    let rows = node.alloc_rows(ID).await;
    let ordinals: Vec<u32> = rows.iter().map(ordinal_of).collect();
    assert_eq!(
        ordinals,
        vec![1],
        "a redeployed id did not start at ordinal 1 with no old rows: held ordinals {ordinals:?}"
    );
    assert!(rows.iter().all(|row| !old.contains(&row.alloc_id)), "no old row is in the store");
    tick_until_running_at(&node, ID, 1).await;
    node.shutdown().await;
}

/// Outcome anchor: OUT-TAR-DELETE-RETIRES-BEFORE-DELETED (gate G-3; D7 ordering).
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Service with a Running allocation
/// When the operator deletes it and the clock advances tick by tick
/// Then at no tick does the lifecycle read `deleted` while a row of the workload is still held.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the head was Deleted while rows were still held")]
async fn the_head_is_never_deleted_while_a_row_is_still_held() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(&accepted, "the_head_is_never_deleted_while_a_row_is_still_held");
    for _ in 0..super::super::workload_deletion::support::MAX_TICKS {
        node.tick().await;
        if node.lifecycle_state(ID).await.as_deref() == Some("deleted") {
            let held = node.alloc_rows(ID).await.len();
            assert!(held == 0, "the head was Deleted while rows were still held: {held} rows");
            node.shutdown().await;
            return;
        }
    }
    panic!("the delete never completed");
}
