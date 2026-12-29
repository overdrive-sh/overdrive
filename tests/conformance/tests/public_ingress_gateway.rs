//! What the control plane answers to the Route surface when the gateway is off or the
//! Route id cannot be parsed: `POST /v1/routes` and `DELETE /v1/routes/{id}` on a node
//! started without the gateway, and `POST /v1/routes` with an invalid id on a node with it.
//! The operator CLI's mapping of these answers is the CLI's own surface and is tested in
//! `crates/overdrive-cli`.
//!
//! # Gateway addresses
//!
//! | octet | test |
//! |---|---|
//! | gateway disabled | the two disabled-node tests |
//! | 229 | `a_route_post_with_an_invalid_id_answers_400_validation_naming_the_id` |

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    reason = "conformance bodies carry CONTRACT_SHAPE markers and diagnostic expectations"
)]

use overdrive_system_conformance::route_reference::{ROUTE_ID, RouteNode};
use overdrive_testing::overdrive_test;

/// An id the Route validation refuses.
const INVALID_ROUTE_ID: &str = "Not A Valid Route Id";

/// Every intent key a gateway-disabled node must never write.
async fn route_or_gateway_keys(node: &RouteNode) -> Vec<String> {
    node.intent_entries()
        .await
        .into_keys()
        .filter(|key| key.to_ascii_lowercase().contains("route") || key.contains("gateway"))
        .collect()
}

/// Given a node started without the gateway
/// When a valid Route and a Route the validation would refuse are posted
/// Then both are answered 409 `gateway_disabled` with the fixed message and no offending
///      field, so the refusal comes before the document is validated, and the intent store
///      gains no Route or gateway key.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the response bodies and the intent keys;
/// expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn route_deploy_on_a_gateway_disabled_node_is_rejected_before_the_spec_is_parsed() {
    let node = RouteNode::boot_without_gateway().await;

    let valid = node.submit_route(ROUTE_ID, "api", 8080).await;
    // The Route id and path the Route validation refuses: with the gateway enabled this is a 400.
    let unparsable =
        node.submit_route_with(INVALID_ROUTE_ID, "relative-path", "api", 8080, "tcp").await;
    for (name, reply) in [("valid Route", valid), ("unparsable Route", unparsable)] {
        assert!(
            reply.is_refusal(409, "gateway_disabled"),
            "{name}: {} {}",
            reply.status,
            reply.raw
        );
        assert_eq!(reply.message(), "public ingress gateway is disabled", "{name}: message");
        assert_eq!(reply.text("field"), None, "{name}: no offending field is named");
    }

    let keys = route_or_gateway_keys(&node).await;
    assert!(
        keys.is_empty(),
        "a gateway-disabled node must write no Route or gateway intent, found {keys:?}"
    );
    node.shutdown().await;
}

/// Given a node started without the gateway
/// When a Route whose id cannot be parsed is withdrawn
/// Then the answer is 409 `gateway_disabled`, never 400 (the refusal comes before the id is
///      parsed), and the intent store gains no Route or gateway key.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the response body and the intent keys; expected
/// change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn route_withdraw_on_a_gateway_disabled_node_is_rejected_before_the_id_is_parsed() {
    let node = RouteNode::boot_without_gateway().await;

    let refused = node.withdraw_route("Not%20A%20Valid%20Route%20Id").await;
    assert!(refused.is_refusal(409, "gateway_disabled"), "{} {}", refused.status, refused.raw);
    assert_eq!(refused.message(), "public ingress gateway is disabled");
    assert_eq!(refused.text("field"), None, "no offending field is named");

    let keys = route_or_gateway_keys(&node).await;
    assert!(
        keys.is_empty(),
        "a gateway-disabled node must write no Route or gateway intent, found {keys:?}"
    );
    node.shutdown().await;
}

/// Given a node with the gateway enabled
/// When a Route whose id is invalid is posted
/// Then the answer is 400 `validation` whose message names the invalid Route ID.
///
/// CONTRACT_SHAPE: pure-function. Universe: the response body.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_route_post_with_an_invalid_id_answers_400_validation_naming_the_id() {
    let node = RouteNode::boot_with_gateway(229).await;

    let refused = node.submit_route(INVALID_ROUTE_ID, "api", 8080).await;
    assert!(refused.is_refusal(400, "validation"), "{} {}", refused.status, refused.raw);
    assert!(
        refused.message().contains("invalid Route ID"),
        "the message names the Route id as the invalid input: {}",
        refused.raw
    );
    node.shutdown().await;
}
