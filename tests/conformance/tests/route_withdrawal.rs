//! What the control plane answers to `DELETE /v1/routes/{id}`, the surface
//! `overdrive route withdraw <ID>` calls (feature
//! `refuse-delete-of-a-routed-service`, US-RDR-1, AC1.1 to AC1.5). The
//! operator-facing text and the CLI's mapping of these answers are the CLI's
//! own surface and are tested in `crates/overdrive-cli`.
//!
//! Guards: the endpoint exists before the feature and stays unchanged; the
//! verb is the new operator route to it.
//!
//! # Gateway addresses
//!
//! | octet | test |
//! |---|---|
//! | 225 | `withdrawing_the_live_route_ends_its_public_exposure` |
//! | 226 | `withdrawing_when_no_route_is_declared_reports_unchanged` |
//! | 227 | `withdrawing_a_different_route_id_is_refused_and_the_live_route_stays` |
//! | 228 | `a_malformed_route_id_is_refused_by_validation_naming_the_id_field` |
//! | gateway disabled | `withdrawing_on_a_gateway_disabled_node_answers_gateway_disabled` |

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    reason = "conformance bodies carry CONTRACT_SHAPE markers and diagnostic expectations"
)]

use overdrive_system_conformance::route_reference::{ROUTE_ID, RouteNode};
use overdrive_testing::overdrive_test;

/// AC1.1. Given the Service `api` and the Route `public-api` that names it
/// When the Route is withdrawn
/// Then the answer is `Withdrawn`, and the Route is no longer declared: the
///      same Route declares afresh.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected
/// change: the Route is gone.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn withdrawing_the_live_route_ends_its_public_exposure() {
    let node = RouteNode::boot_with_gateway(225).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    assert_eq!(
        node.submit_route(ROUTE_ID, "api", 8080).await.text("outcome"),
        Some("Declared"),
        "harness precondition"
    );

    let withdrawn = node.withdraw_route(ROUTE_ID).await;
    assert_eq!(withdrawn.text("route_id"), Some(ROUTE_ID), "{}", withdrawn.raw);
    assert_eq!(withdrawn.text("outcome"), Some("Withdrawn"), "{}", withdrawn.raw);
    assert_eq!(
        node.submit_route(ROUTE_ID, "api", 8080).await.text("outcome"),
        Some("Declared"),
        "after the withdrawal the Route is not declared: the same Route declares afresh"
    );
    node.shutdown().await;
}

/// AC1.2. Given no Route is declared
/// When the Route is withdrawn
/// Then the answer is `Unchanged` and succeeds.
///
/// CONTRACT_SHAPE: pure-function. Universe: the response body.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn withdrawing_when_no_route_is_declared_reports_unchanged() {
    let node = RouteNode::boot_with_gateway(226).await;

    let withdrawn = node.withdraw_route(ROUTE_ID).await;
    assert!(withdrawn.ok(), "{}", withdrawn.raw);
    assert_eq!(withdrawn.text("outcome"), Some("Unchanged"), "{}", withdrawn.raw);
    node.shutdown().await;
}

/// AC1.3. Given the Route `public-api` is live
/// When the Route `docs-site` is withdrawn
/// Then the answer is 409 `conflict` naming both ids, and `public-api` is still
///      declared.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn withdrawing_a_different_route_id_is_refused_and_the_live_route_stays() {
    let node = RouteNode::boot_with_gateway(227).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    assert!(node.submit_route(ROUTE_ID, "api", 8080).await.ok(), "harness precondition");
    let live = node.route_set_bytes().await;

    let refused = node.withdraw_route("docs-site").await;
    assert!(refused.is_refusal(409, "conflict"), "{} {}", refused.status, refused.raw);
    assert!(
        refused.message().contains("docs-site") && refused.message().contains(ROUTE_ID),
        "the message names both Route ids: {}",
        refused.message()
    );
    assert_eq!(node.route_set_bytes().await, live, "the live Route is untouched");
    node.shutdown().await;
}

/// AC1.4. Given a node started without the gateway
/// When a Route is withdrawn
/// Then the answer is 409 `gateway_disabled`.
///
/// CONTRACT_SHAPE: pure-function. Universe: the response body.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn withdrawing_on_a_gateway_disabled_node_answers_gateway_disabled() {
    let node = RouteNode::boot_without_gateway().await;

    let refused = node.withdraw_route(ROUTE_ID).await;
    assert!(refused.is_refusal(409, "gateway_disabled"), "{} {}", refused.status, refused.raw);
    assert_eq!(refused.message(), "public ingress gateway is disabled");
    node.shutdown().await;
}

/// AC1.5. Given a node with the gateway enabled
/// When the Route `Not%20A%20Valid%20Route%20Id` is withdrawn
/// Then the answer is 400 `validation` naming the `id` field.
///
/// CONTRACT_SHAPE: pure-function. Universe: the response body.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_malformed_route_id_is_refused_by_validation_naming_the_id_field() {
    let node = RouteNode::boot_with_gateway(228).await;

    let refused = node.withdraw_route("Not%20A%20Valid%20Route%20Id").await;
    assert!(refused.is_refusal(400, "validation"), "{} {}", refused.status, refused.raw);
    assert_eq!(refused.text("field"), Some("id"), "{}", refused.raw);
    node.shutdown().await;
}
