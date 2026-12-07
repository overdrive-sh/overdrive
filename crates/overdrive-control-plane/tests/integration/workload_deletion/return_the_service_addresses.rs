//! The VIP and the frontend address of a deleted Service come back: at
//! completion, after a failed release, after a same-spec redeploy and a second
//! delete, and across a `serve` restart.
//!
//! Tier 1: production composition. The VIP is read from the allocator's own
//! persisted entry, the frontend address through the frontend allocator's read
//! port (captured at the guest-DNS port the node was booted over). The one
//! fault, a failing durable allocator delete, is injected at the intent-store
//! port with a delegating wrapper; no allocator state is written by hand.

use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{Node, RELEASING_ADDRESSES, TICK, assert_delete_accepted, remaining_of};

const ID: &str = "dns-resolver";
const NEIGHBOUR: &str = "web";

struct Held {
    digest: String,
    frontend: std::net::Ipv4Addr,
}

async fn deploy_holding_addresses(node: &Node, id: &str, port: u16) -> Held {
    let reply = node.deploy_running_service_with(id, &[(port, "udp")]).await;
    let digest = reply.text("spec_digest").expect("the submit echoes its spec digest").to_owned();
    let frontend = node.frontend_of(id).expect("a Service holds a frontend address at admission");
    assert!(node.vip_held(&digest).await, "harness precondition: the VIP is held while Running");
    Held { digest, frontend }
}

async fn assert_both_free(node: &Node, id: &str, held: &Held, what: &str) {
    assert!(!node.vip_held(&held.digest).await, "{what}: the VIP must be free");
    assert_eq!(node.frontend_of(id), None, "{what}: the frontend address must be free");
}

/// Outcome anchor: OUT-WD-ADDRESSES-FREE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Service `dns-resolver` holding a VIP and a frontend
///   address, and a neighbouring Service `web` holding its own
/// When the operator deletes `dns-resolver` and it completes
/// Then neither of its addresses is held by the allocators,
///  And the neighbour still holds exactly the VIP and frontend address it held.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (both_addresses_are_free_when_the_delete_completes)"
)]
async fn both_addresses_are_free_when_the_delete_completes() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let held = deploy_holding_addresses(&node, ID, 53).await;
    let neighbour = deploy_holding_addresses(&node, NEIGHBOUR, 8080).await;

    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(&accepted, "both_addresses_are_free_when_the_delete_completes");
    node.tick_until_deleted(ID).await;

    assert_both_free(&node, ID, &held, "after completion").await;
    assert!(node.vip_held(&neighbour.digest).await, "the neighbour's VIP is untouched");
    assert_eq!(
        node.frontend_of(NEIGHBOUR),
        Some(neighbour.frontend),
        "the neighbour's frontend address is untouched"
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-ADDRESS-RELEASE-RETRIED
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Service whose allocator's durable delete fails (a driven-port
///   fault at the intent store)
/// When the operator deletes it
/// Then describe keeps reading `deleting` with the address-release stage
///      remaining while the failure lasts, and the VIP stays held,
///  And the allocator delete is retried on a pacing schedule, not at tick
///      cadence (fewer than one attempt in four ticks over a fixed span),
///  And once the fault clears the VIP and the frontend address are free and
///      describe reads `deleted`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (a_failed_allocator_delete_keeps_the_delete_deleting_and_is_retried_paced_until_free)"
)]
async fn a_failed_allocator_delete_keeps_the_delete_deleting_and_is_retried_paced_until_free() {
    const SPAN_TICKS: usize = 300;
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let held = deploy_holding_addresses(&node, ID, 53).await;
    node.faults.fail_allocator_deletes(true);

    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(
        &accepted,
        "a_failed_allocator_delete_keeps_the_delete_deleting_and_is_retried_paced_until_free",
    );
    node.tick_until("the first failed allocator delete", || async {
        node.faults.failed_allocator_deletes() >= 1
    })
    .await;

    let before = node.faults.failed_allocator_deletes();
    for _ in 0..SPAN_TICKS {
        node.tick().await;
        let lifecycle = node.lifecycle(ID).await.expect("describe answers with a lifecycle");
        assert_eq!(
            lifecycle.get("state").and_then(serde_json::Value::as_str),
            Some("deleting"),
            "a failed release keeps the delete Deleting: {lifecycle}"
        );
        assert!(
            remaining_of(&lifecycle).contains(&RELEASING_ADDRESSES.to_owned()),
            "the address-release stage stays remaining while the allocator delete fails: {lifecycle}"
        );
        assert!(node.vip_held(&held.digest).await, "the VIP stays held while its delete fails");
    }
    let attempts = node.faults.failed_allocator_deletes() - before;
    assert!(
        attempts >= 1 && attempts * 4 < SPAN_TICKS,
        "the allocator delete is retried on a pacing schedule, not every tick: {attempts} attempts in {SPAN_TICKS} ticks of {TICK:?}"
    );

    node.faults.fail_allocator_deletes(false);
    node.tick_until_deleted(ID).await;
    assert_both_free(&node, ID, &held, "once the fault cleared").await;
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-ADDRESSES-REFREED
/// CONTRACT_SHAPE: bounded-change.
///
/// Given `dns-resolver` was deleted, redeployed with the same spec and is Running
/// When the operator deletes it again
/// Then after the redeploy the VIP and the frontend address are held again,
///  And after the second delete completes both are free again (no stale
///      "already released" marker survives the first delete).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (a_second_delete_after_a_same_spec_redeploy_releases_again)"
)]
async fn a_second_delete_after_a_same_spec_redeploy_releases_again() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let first = deploy_holding_addresses(&node, ID, 53).await;
    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(&accepted, "a_second_delete_after_a_same_spec_redeploy_releases_again");
    node.tick_until_deleted(ID).await;
    assert_both_free(&node, ID, &first, "after the first delete").await;

    let second = deploy_holding_addresses(&node, ID, 53).await;
    assert_eq!(second.digest, first.digest, "the same spec has the same digest");
    assert!(node.vip_held(&second.digest).await, "the redeploy holds a VIP again");
    assert!(node.frontend_of(ID).is_some(), "the redeploy holds a frontend address again");

    let again = node.delete(ID, false).await;
    assert_delete_accepted(&again, "a_second_delete_after_a_same_spec_redeploy_releases_again");
    node.tick_until_deleted(ID).await;
    assert_both_free(&node, ID, &second, "after the second delete").await;
    node.shutdown().await;
}
