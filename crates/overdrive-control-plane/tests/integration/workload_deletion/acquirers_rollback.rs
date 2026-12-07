//! The submit handler's rollback when its guarded create conflicts (feature-delta
//! § "Pins the model required", "Acquirers"): the Quint model abstracts the
//! pre-commit allocation and the rollback into `CreateCommit`, so no model check
//! covers it; these are the named obligations.
//!
//! The interleaving is a real one at the driven port the handler persists
//! through: the first submit's guarded create commit is parked at the intent
//! store (`AllocatorFaultStore::park_next_guarded_commit`, the device the
//! conformance driver uses), other requests run to completion meanwhile, and the
//! parked commit is released. The schedule is fixed, a regression witness; the
//! seeded exploration of lifecycle interleavings is the conformance driver's.
//! Every state is reached through the public routes; nothing is written by hand.
//!
//! Rollback rule under test (the three rows of the table):
//! - re-read head absent or `Deleted`: this call's VIP and `F` are released;
//! - `Declared` or `Deleting` naming a different digest: this call's VIP is
//!   released, `F` is not;
//! - `Declared` or `Deleting` naming the same digest: nothing is released.

use std::time::Duration;

use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{
    Node, assert_delete_accepted, assert_workload_deleting, hex_of, service_spec, vip_entry_key,
};

const ID: &str = "dns-resolver";

/// Wait until the first submit's guarded create commit is parked.
///
/// # Panics
///
/// With `what` when the handler never reaches a guarded commit.
async fn wait_for_parked_commit(node: &Node, what: &str) {
    for _ in 0..2_000 {
        if node.faults.has_parked_commit() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("{what}");
}

const SAME_DIGEST: &str = "a_refused_conflicting_submit_never_frees_the_vip_of_a_deleting_workload";
const OTHER_SPEC: &str = "a_conflicting_submit_of_another_spec_releases_only_its_own_vip";

fn not_guarded(test: &str) -> String {
    format!("the submit handler did not reach a guarded create commit ({test})")
}

/// Outcome anchor: OUT-WD-ACQUIRERS-ROLLBACK-SAME-DIGEST
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given two identical submits of a Service, the first held at its guarded
///   create commit, the second committed, and a delete of the Service accepted
///   (the Service is Deleting, its allocation unable to end yet)
/// When the first submit's commit is released, conflicts, re-reads the Deleting
///   head naming its own digest, and is refused
/// Then the refusal is 409 `workload_deleting`, the VIP of the digest is still
///      held (a refused conflict never frees the VIP of a Deleting workload) and
///      so is `F`, and only the delete's own `ReleasingAddresses` stage frees
///      them: the VIP and `F` are free once the delete completes.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "the submit handler did not reach a guarded create commit (a_refused_conflicting_submit_never_frees_the_vip_of_a_deleting_workload)"
)]
async fn a_refused_conflicting_submit_never_frees_the_vip_of_a_deleting_workload() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.faults.park_next_guarded_commit();

    let (first, digest) = tokio::join!(node.submit(service_spec(ID, 8080)), async {
        wait_for_parked_commit(&node, &not_guarded(SAME_DIGEST)).await;
        let second = node.submit(service_spec(ID, 8080)).await;
        assert!(second.ok(), "the second identical submit commits: {}", second.raw);
        let digest = second.text("spec_digest").expect("the submit echoes its digest").to_owned();
        assert!(node.vip_held(&digest).await, "the committed Service holds its VIP");
        node.hold_allocation_stops();
        let accepted = node.delete(ID, false).await;
        assert_delete_accepted(&accepted, SAME_DIGEST);
        node.faults.release_parked_commit();
        digest
    });

    assert_workload_deleting(&first, ID, "the conflicting identical submit", None);
    node.settle(30).await;
    assert!(
        node.vip_held(&digest).await,
        "a refused conflict must not free the VIP of the Deleting workload"
    );
    assert!(node.frontend_of(ID).is_some(), "nor its frontend address");

    node.release_allocation_stops();
    node.tick_until_deleted(ID).await;
    assert!(!node.vip_held(&digest).await, "the delete's own stage freed the VIP");
    assert!(node.frontend_of(ID).is_none(), "and the frontend address");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-ACQUIRERS-ROLLBACK-OTHER-SPEC
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a submit of a Service held at its guarded create commit (it has
///   already taken its VIP and `F`), and a submit of another spec for the same
///   id that commits
/// When the first commit is released and conflicts against a Declared head
///   naming a different digest
/// Then it is refused 409 `conflict`, only the first call's own VIP is
///      released (the allocator holds exactly the committed Service's entry),
///      and the committed Service keeps its `F`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "the submit handler did not reach a guarded create commit (a_conflicting_submit_of_another_spec_releases_only_its_own_vip)"
)]
async fn a_conflicting_submit_of_another_spec_releases_only_its_own_vip() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.faults.park_next_guarded_commit();

    let (first, committed) = tokio::join!(node.submit(service_spec(ID, 8080)), async {
        wait_for_parked_commit(&node, &not_guarded(OTHER_SPEC)).await;
        let second = node.submit(service_spec(ID, 9090)).await;
        assert!(second.ok(), "the other spec commits: {}", second.raw);
        assert_eq!(node.allocator_entries().await.len(), 2, "both calls hold a VIP entry");
        node.faults.release_parked_commit();
        second.text("spec_digest").expect("the submit echoes its digest").to_owned()
    });

    assert_eq!(first.status, 409, "the losing submit conflicts: {}", first.raw);
    assert_eq!(first.error_code(), Some("conflict"), "{}", first.raw);
    let entries = node.allocator_entries().await;
    assert_eq!(entries.len(), 1, "only the losing call's own VIP was released: {entries:?}");
    assert!(
        entries.contains_key(&hex_of(&vip_entry_key(&committed))),
        "the committed Service keeps its VIP entry"
    );
    assert!(node.frontend_of(ID).is_some(), "the committed Service keeps its frontend address");
    node.shutdown().await;
}
