//! AC2.5 and the Route-set / head interleavings of ADR-0426, as deterministic
//! conformance tests: the three orders the design enumerates (the delete
//! loses, the apply loses, a new incarnation) and the delete-only conflict
//! (feature `refuse-delete-of-a-routed-service`).
//!
//! The composition is production (the exported server handler, the public
//! HTTPS API, the production Route-set owner). The deterministic point is the
//! delegating `IntentStore` the harness injects at the driven port both sides
//! persist through (`GatedIntentStore`, installed through
//! `BootAdapters.stores.intent`): it holds one side's guarded `txn` before the
//! store decides it, and discriminates the two sides by the keys the `txn`
//! puts. The delete's commit puts a `/revisions/` row; the owner's apply
//! commit puts `public-ingress/route-set`. Both carry a `Require`, so "any
//! `Require`" cannot tell them apart. The held side's reply is awaited on a
//! client with no total timeout. No state is written by hand.
//!
//! Evidence tier: in-process conformance; no kernel or wire effect. Every order
//! is enumerated, so no seed exists to print.
//!
//! # Gateway addresses
//!
//! | octet | test |
//! |---|---|
//! | 250 | `a_delete_that_loses_to_a_route_declared_in_the_same_moment_is_refused` |
//! | 251 | `a_route_that_loses_to_a_delete_committed_in_the_same_moment_is_refused` |
//! | 252 | `a_route_held_across_a_delete_and_a_redeploy_is_admitted_against_the_new_incarnation` |
//! | 253 | `a_delete_whose_commits_conflict_twice_on_the_route_set_answers_the_delete_specific_conflict` |

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    reason = "conformance bodies carry CONTRACT_SHAPE markers and diagnostic expectations"
)]

use overdrive_system_conformance::route_reference::{
    ROUTE_ID, RouteNode, assert_delete_accepted, named_by_route, wait_until,
};
use overdrive_testing::overdrive_test;

/// The key fragment of the delete's guarded commit.
const DELETE_COMMIT: &str = "/revisions/";
/// The key fragment of the Route-set owner's guarded commit.
const ROUTE_APPLY_COMMIT: &str = "public-ingress/route-set";

/// Obligation 1 — the delete loses.
///
/// Given a Running Service `api`, and a delete held at its guarded commit
/// When the Route `public-api` naming `api` is declared while the delete is
///   held, and the delete is then released
/// Then the delete's commit conflicts on the Route set, it re-reads and is
///      refused with 409 `workload_named_by_route`,
///  And `api` stays `declared` and Running, and the Route stays declared.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the lifecycle state, the Route
/// set row; expected change: the row names the Route, the lifecycle is unchanged.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the delete that lost the race to a Route declaration must be refused")]
async fn a_delete_that_loses_to_a_route_declared_in_the_same_moment_is_refused() {
    let node = RouteNode::boot_with_gateway(250).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;

    node.commits.hold_next_commits_putting(DELETE_COMMIT, 1);
    let delete = node.delete_patiently("api", false);
    let driver = async {
        wait_until("the delete never reached its guarded commit", || {
            node.commits.has_held_commit()
        })
        .await;
        let route = node.submit_route(ROUTE_ID, "api", 8080).await;
        assert!(
            route.ok(),
            "the Route is declared while the delete is held at its commit: {} {}",
            route.status,
            route.raw
        );
        node.commits.release_held_commit();
    };
    let (delete, ()) = tokio::join!(delete, driver);

    assert!(
        delete.is_refusal(409, "workload_named_by_route"),
        "the delete that lost the race to a Route declaration must be refused with 409 workload_named_by_route: {} {}",
        delete.status,
        delete.raw
    );
    assert_eq!(delete.message(), named_by_route("api", ROUTE_ID));
    node.settle(30).await;
    assert_eq!(
        node.lifecycle_state("api").await.as_deref(),
        Some("declared"),
        "a refused delete never later turns the workload Deleting"
    );
    assert_eq!(node.running_count("api").await, 1);
    let again = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert_eq!(again.text("outcome"), Some("Unchanged"), "the Route stays declared: {}", again.raw);
    node.shutdown().await;
}

/// Obligation 2 — the apply loses.
///
/// Given a Running Service `api`, and a Route declaration held at the owner's
///   guarded commit
/// When the delete of `api` commits through the production handler, and the
///   owner is then released
/// Then the owner's commit conflicts on the head, it re-reads `Deleting` and
///      refuses with 409 `route_target_refused`,
///  And the Route set is byte-identical to what it was.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the lifecycle state, the Route
/// set row; expected change: the lifecycle moves to deleting, the row is unchanged.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the Route apply never reached its guarded commit")]
async fn a_route_that_loses_to_a_delete_committed_in_the_same_moment_is_refused() {
    let node = RouteNode::boot_with_gateway(251).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    let route_set_before = node.route_set_bytes().await;

    node.commits.hold_next_commits_putting(ROUTE_APPLY_COMMIT, 1);
    let route = node.submit_route_patiently(ROUTE_ID, "api", 8080);
    let driver = async {
        wait_until("the Route apply never reached its guarded commit", || {
            node.commits.has_held_commit()
        })
        .await;
        let accepted = node.delete("api", false).await;
        assert_delete_accepted(
            &accepted,
            "a_route_that_loses_to_a_delete_committed_in_the_same_moment_is_refused",
        );
        node.commits.release_held_commit();
    };
    let (route, ()) = tokio::join!(route, driver);

    assert!(
        route.is_refusal(409, "route_target_refused"),
        "the Route that lost the race to a delete must be refused with 409 route_target_refused: {} {}",
        route.status,
        route.raw
    );
    assert_eq!(route.message(), "workload 'api' is being deleted; a Route cannot name it");
    assert_eq!(node.route_set_bytes().await, route_set_before, "the Route set is unchanged");
    node.shutdown().await;
}

/// Obligation 3 — a new incarnation.
///
/// Given a Service `api` and a Route declaration held at the owner's guarded
///   commit
/// When `api` is deleted, its deletion completes and it is deployed again (a
///   new `declared` head that never repeats an earlier head's bytes), and the
///   owner is released
/// Then the owner's commit conflicts (the head bytes differ), it re-reads and
///      admits the Route against the new incarnation,
///  And the delete of the new incarnation is then refused.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the head bytes, the Route set row;
/// expected change: the row names the Route, the head differs from the first incarnation's.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the Route apply never reached its guarded commit")]
async fn a_route_held_across_a_delete_and_a_redeploy_is_admitted_against_the_new_incarnation() {
    let node = RouteNode::boot_with_gateway(252).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    let first_head = node.head_bytes("api").await.expect("the first incarnation's head");

    node.commits.hold_next_commits_putting(ROUTE_APPLY_COMMIT, 1);
    let route = node.submit_route_patiently(ROUTE_ID, "api", 8080);
    let driver = async {
        wait_until("the Route apply never reached its guarded commit", || {
            node.commits.has_held_commit()
        })
        .await;
        let accepted = node.delete("api", false).await;
        assert_delete_accepted(
            &accepted,
            "a_route_held_across_a_delete_and_a_redeploy_is_admitted_against_the_new_incarnation",
        );
        node.tick_until_deleted("api").await;
        let redeployed = node.submit_service("api", &[(8080, "tcp")]).await;
        assert!(redeployed.ok(), "the id is deployed again: {}", redeployed.raw);
        node.commits.release_held_commit();
    };
    let (route, ()) = tokio::join!(route, driver);

    assert_eq!(
        route.text("outcome"),
        Some("Declared"),
        "admitted against the new incarnation: {} {}",
        route.status,
        route.raw
    );
    assert_eq!(node.lifecycle_state("api").await.as_deref(), Some("declared"));
    let new_head = node.head_bytes("api").await.expect("the new incarnation's head");
    assert_ne!(new_head, first_head, "the new incarnation's head never repeats the first's bytes");
    let refused = node.delete("api", false).await;
    assert_eq!(refused.error_code(), Some("workload_named_by_route"), "{}", refused.raw);
    node.shutdown().await;
}

/// G-1 failure projection — the delete-only conflict.
///
/// Given Services `api` and `docs-site`, and the Route `public-api` naming
///   `docs-site`
/// When the delete of `api` is held at its guarded commit and the Route set
///   changes (the Route is replaced, naming `docs-site` still), on each of the
///   delete's two attempts
/// Then the delete's commits conflict on the Route set both times and it
///      answers 409 `conflict` with the delete-specific message,
///  And `api` is still `declared`.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the lifecycle state; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the delete never reached a second guarded commit")]
async fn a_delete_whose_commits_conflict_twice_on_the_route_set_answers_the_delete_specific_conflict()
 {
    let node = RouteNode::boot_with_gateway(253).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    node.deploy_running_service("docs-site", &[(8080, "tcp")]).await;
    assert!(node.submit_route(ROUTE_ID, "docs-site", 8080).await.ok(), "harness precondition");

    node.commits.hold_next_commits_putting(DELETE_COMMIT, 1);
    let delete = node.delete_patiently("api", false);
    let driver = async {
        wait_until("the delete never reached its guarded commit", || {
            node.commits.has_held_commit()
        })
        .await;
        let replaced = node.submit_route_with(ROUTE_ID, "/v2", "docs-site", 8080, "tcp").await;
        assert_eq!(replaced.text("outcome"), Some("Replaced"), "{}", replaced.raw);
        node.commits.hold_next_commits_putting(DELETE_COMMIT, 1);
        node.commits.release_held_commit();
        wait_until("the delete never reached a second guarded commit", || {
            node.commits.has_held_commit()
        })
        .await;
        let replaced = node.submit_route_with(ROUTE_ID, "/v3", "docs-site", 8080, "tcp").await;
        assert_eq!(replaced.text("outcome"), Some("Replaced"), "{}", replaced.raw);
        node.commits.release_held_commit();
    };
    let (delete, ()) = tokio::join!(delete, driver);

    assert!(
        delete.is_refusal(409, "conflict"),
        "an exhausted delete is 409 conflict: {} {}",
        delete.status,
        delete.raw
    );
    assert_eq!(
        delete.message(),
        "workload 'api' or the public Route set changed while the delete was being committed; retry"
    );
    assert_eq!(node.lifecycle_state("api").await.as_deref(), Some("declared"));
    node.shutdown().await;
}
