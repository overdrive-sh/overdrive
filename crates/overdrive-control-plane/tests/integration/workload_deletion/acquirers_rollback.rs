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
//! The holder rule (feature-delta § "Holder rule"): two creates of one new id in
//! flight together both stand between their acquisitions and their commit, so the
//! device parks **both** guarded commits, fails the first with a hard store error
//! and lets the second commit once the first's rollback has returned.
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
use overdrive_core::api::submit::SubmitSpecInput;
use tokio::sync::oneshot;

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
#[should_panic(expected = "the delete's own stage freed the VIP")]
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

const IDENTICAL_FAILED_CREATE: &str =
    "a_failed_create_never_frees_the_addresses_an_identical_create_still_holds";
const DIFFERENT_FAILED_CREATE: &str =
    "a_failed_create_frees_only_its_own_vip_and_leaves_the_addresses_of_the_create_that_commits";

/// Wait until `count` guarded creates are parked at the intent store.
///
/// # Panics
///
/// With `what` when the handlers never park that many.
async fn wait_for_parked_commits(node: &Node, count: usize, what: &str) {
    for _ in 0..2_000 {
        if node.faults.parked_commit_count() >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("{what}");
}

/// Two submits of the id, both parked at their guarded create commit (so both
/// have acquired their addresses), the first failed with a hard store error and
/// its rollback returned, then the second released. Returns the replies of the
/// first and the second.
async fn failed_create_beside_a_committing_create(
    node: &Node,
    first_spec: SubmitSpecInput,
    second_spec: SubmitSpecInput,
    test: &str,
) -> (super::support::Reply, super::support::Reply) {
    node.faults.park_next_guarded_commits(2);
    let (first_done, first_returned) = oneshot::channel::<()>();
    tokio::join!(
        async {
            let reply = node.submit(first_spec).await;
            first_done.send(()).expect("the driver waits for the failed create");
            reply
        },
        async {
            wait_for_parked_commits(node, 1, &not_guarded(test)).await;
            let second = node.submit(second_spec);
            let driver = async {
                wait_for_parked_commits(node, 2, &not_guarded(test)).await;
                node.faults.fail_parked_commit();
                first_returned.await.expect("the failed create returns");
                node.faults.release_parked_commit();
            };
            let (reply, ()) = tokio::join!(second, driver);
            reply
        }
    )
}

/// Outcome anchor: OUT-WD-ACQUIRERS-HOLDER-IDENTICAL
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given two identical submits of a new Service id, both held at their guarded
///   create commit (both have taken `F` and the digest's VIP entry)
/// When the first commit fails with a hard store error and that call returns,
///   and then the second commit runs
/// Then the failed submit is answered 500, the second commits, the VIP of the
///      digest and `F` are still held (the failed call was not the last holder),
///      `describe` answers 200, and the dataplane and the mesh name serve the
///      Service.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_create_never_frees_the_addresses_an_identical_create_still_holds() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;

    let (first, second) = failed_create_beside_a_committing_create(
        &node,
        service_spec(ID, 8080),
        service_spec(ID, 8080),
        IDENTICAL_FAILED_CREATE,
    )
    .await;

    assert_eq!(first.status, 500, "the create whose commit failed is answered 500: {}", first.raw);
    assert!(second.ok(), "the identical create commits: {}", second.raw);
    let digest = second.text("spec_digest").expect("the submit echoes its digest").to_owned();
    let vip: std::net::Ipv4Addr = second
        .text("vip")
        .and_then(|vip| vip.parse().ok())
        .unwrap_or_else(|| panic!("the committed Service echoes its VIP: {}", second.raw));
    assert!(
        node.vip_held(&digest).await,
        "a failed create must not free the VIP entry of the identical create that committed"
    );
    assert!(
        node.frontend_of(ID).is_some(),
        "a failed create must not free the frontend address of the create that committed"
    );
    let described = node.describe_workload(ID).await;
    assert_eq!(described.status, 200, "the committed Service is described: {}", described.raw);
    node.tick_until("the committed Service is programmed in the dataplane", || async {
        node.dataplane.service_backends(vip).is_some_and(|backends| !backends.is_empty())
    })
    .await;
    assert!(
        !node.name_is_nxdomain(ID).await,
        "the mesh name of the committed Service must resolve"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-ACQUIRERS-HOLDER-DIFFERENT
/// CONTRACT_SHAPE: bounded-change.
///
/// Given two submits of a new Service id with different specs, both held at
///   their guarded create commit
/// When the first commit fails with a hard store error and that call returns,
///   and then the second commit runs
/// Then the loser's VIP entry is free, the winner's VIP entry is held, and the
///      winner keeps `F` (the id is shared and the winner still held it).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_create_frees_only_its_own_vip_and_leaves_the_addresses_of_the_create_that_commits()
 {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;

    let (first, second) = failed_create_beside_a_committing_create(
        &node,
        service_spec(ID, 8080),
        service_spec(ID, 9090),
        DIFFERENT_FAILED_CREATE,
    )
    .await;

    assert_eq!(first.status, 500, "the create whose commit failed is answered 500: {}", first.raw);
    assert!(second.ok(), "the other spec commits: {}", second.raw);
    let winner = second.text("spec_digest").expect("the submit echoes its digest").to_owned();
    let entries = node.allocator_entries().await;
    assert_eq!(entries.len(), 1, "only the winner's VIP entry remains: {entries:?}");
    assert!(
        entries.contains_key(&hex_of(&vip_entry_key(&winner))),
        "the winner keeps its VIP entry"
    );
    assert!(
        node.frontend_of(ID).is_some(),
        "a failed create must not free the frontend address of the create that committed"
    );
    node.shutdown().await;
}

const CANCELLED_SUBMIT: &str =
    "a_submit_cancelled_at_its_commit_still_releases_the_addresses_it_acquired";

/// Outcome anchor: OUT-WD-ACQUIRERS-CANCELLED-SUBMIT
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a submit of a new Service held at its guarded create commit (it has
///   already taken `F` and the digest's VIP entry), and its client gives up
///   (the request is cancelled while the commit waits)
/// When the held commit then fails with a hard store error
/// Then the cancelled submit still settles: the VIP entry and `F` are free,
///      the allocator holds nothing, and no head exists for the id, so repeated
///      cancelled submits of distinct specs cannot exhaust the address pools.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_submit_cancelled_at_its_commit_still_releases_the_addresses_it_acquired() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.faults.park_next_guarded_commit();

    let not_reached = not_guarded(CANCELLED_SUBMIT);
    tokio::select! {
        reply = node.submit(service_spec(ID, 8080)) => {
            panic!("the submit answered before its commit was released: {}", reply.raw);
        }
        () = wait_for_parked_commit(&node, &not_reached) => {}
    }
    assert_eq!(
        node.allocator_entries().await.len(),
        1,
        "the held submit acquired its VIP entry before the client gave up"
    );
    assert!(node.frontend_of(ID).is_some(), "and its frontend address");

    // The request is dropped. Give the server the time it needs to notice the disconnect and, if
    // it is going to, drop the handler (and with it the held commit) before the commit fails.
    for _ in 0..2_000 {
        if node.faults.abandoned_commit_count() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    node.faults.fail_parked_commit();
    for _ in 0..2_000 {
        if node.frontend_of(ID).is_none() && node.allocator_entries().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    let entries = node.allocator_entries().await;
    assert!(entries.is_empty(), "a cancelled submit left its VIP entry held: {entries:?}");
    assert!(
        node.frontend_of(ID).is_none(),
        "a cancelled submit left its frontend address assigned"
    );
    assert!(node.head(ID).await.is_none(), "the failed create left no head");
    node.shutdown().await;
}
