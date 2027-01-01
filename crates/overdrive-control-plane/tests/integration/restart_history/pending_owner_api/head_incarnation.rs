//! The head's incarnation advances in the completion transaction (ADR-0437; feature-delta section
//! 3.1 and 3.4), and a redeclared workload's allocations carry the new incarnation.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. Not declared in `restart_history/mod.rs`: it needs
//! `WorkloadHead.incarnation` (the head's in-place layout change) and `AllocStatusRow.incarnation`
//! (stamped by the issuing action). The activating step moves this file up one directory, adds its
//! `mod` line and runs it RED first. Placement: guest group `cgroup-default`.

use overdrive_core::id::IncarnationId;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::workload_deletion::support::Node;

const ID: &str = "incarnation-service";

/// Given a declared workload whose first incarnation ran an allocation
/// When it is deleted and redeclared
/// Then the head names incarnation 1 while it lived, the completed head names 2 and the redeclared
/// allocation carries 2.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deletion_completion_advances_the_incarnation_and_the_redeclared_allocation_carries_it() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_service(ID, 8080).await;
    let first = node.head(ID).await.expect("a head").incarnation;
    assert_eq!(first, IncarnationId::first(), "the first declaration of an id is incarnation 1");
    assert!(
        node.alloc_rows(ID).await.iter().all(|row| row.incarnation == first),
        "an allocation carries the incarnation that issued it"
    );
    let deleted = node.delete(ID, false).await;
    assert!(deleted.ok(), "delete {ID}: {}", deleted.raw);
    node.tick_until_deleted(ID).await;
    let next = first.next().expect("below u64::MAX");
    assert_eq!(node.head(ID).await.expect("a head").incarnation, next, "the completion transaction advances the identity");
    node.deploy_running_service(ID, 8080).await;
    assert_eq!(node.head(ID).await.expect("a head").incarnation, next, "a redeclaration keeps the identity the Deleted head holds");
    assert!(
        node.alloc_rows(ID).await.iter().filter(|row| row.incarnation == next).count() >= 1,
        "the redeclared allocation carries the new incarnation"
    );
    node.shutdown().await;
}
