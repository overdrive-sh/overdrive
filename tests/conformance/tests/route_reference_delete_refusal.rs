//! Route-to-Service reference integrity, delete side: the delete of a Service
//! a Route names is refused, and the accepted delete no longer reports Routes
//! (feature `refuse-delete-of-a-routed-service`, US-RDR-2: AC2.1 to AC2.7, G-1,
//! boundary scenarios 1, 2, 3 and 6, OQ-5).
//!
//! Contract spanning two owners: the control-plane delete handler and the
//! gateway Route-set owner. Every test starts the exported production server
//! handler in-process with the gateway enabled (or disabled) and drives only
//! the public HTTPS API (`POST /v1/workloads`, `POST /v1/routes`,
//! `DELETE /v1/workloads/{id}` one-shot and NDJSON, `DELETE /v1/routes/{id}`).
//! Nothing is written by hand.
//!
//! Pending bodies are `#[should_panic(expected = ...)]` on the assertion that
//! fails today; guards pass today and stay green after.
//!
//! # Gateway addresses
//!
//! | octet | test |
//! |---|---|
//! | 230 | `a_delete_of_a_service_a_route_names_is_refused_and_writes_nothing` |
//! | 231 | `after_the_route_is_withdrawn_the_same_delete_is_accepted` |
//! | 232 | `a_route_naming_another_workload_does_not_affect_the_delete` |
//! | 233 | `the_refusal_holds_with_the_volumes_flag_and_on_the_streaming_lane` |
//! | 234 | `an_accepted_delete_answers_without_a_routes_field_on_both_lanes` |
//! | 235 | `a_delete_with_the_gateway_enabled_and_no_route_declared_is_accepted` |
//! | 236 | `stop_and_restart_of_a_routed_service_are_unaffected` |
//! | 237 | `the_route_refusal_precedes_the_volumes_flag_refusal` |
//!
//! Each runs in its own disposable `cgroup-default` guest.

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    reason = "conformance bodies carry CONTRACT_SHAPE markers and diagnostic expectations"
)]

use overdrive_system_conformance::route_reference::{
    ROUTE_ID, RouteNode, assert_delete_accepted, named_by_route,
};
use overdrive_testing::overdrive_test;
use serde_json::Value;

/// AC2.1, G-1 gate refusing, boundary 2.
///
/// Given a Running Service `api` and the Route `public-api` that names it
/// When the operator deletes `api`
/// Then the answer is 409 `workload_named_by_route` naming the Route and the
///      withdraw command, with no `field`,
///  And nothing is written: every intent entry is as it was, the Route set is
///      byte-identical, `api` is `declared` and still Running.
///
/// CONTRACT_SHAPE: bounded-change. Universe: every intent entry and the
/// workload's lifecycle state and running replicas; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the delete of a Service a Route names must be refused")]
async fn a_delete_of_a_service_a_route_names_is_refused_and_writes_nothing() {
    let node = RouteNode::boot_with_gateway(230).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    let route = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert!(
        route.ok(),
        "harness precondition: the Route is declared: {} {}",
        route.status,
        route.raw
    );
    let before = node.universe(&["api"]).await;
    let route_set_before = node.route_set_bytes().await.expect("the Route set row");

    let refused = node.delete("api", false).await;
    assert!(
        refused.is_refusal(409, "workload_named_by_route"),
        "the delete of a Service a Route names must be refused with 409 workload_named_by_route: {} {}",
        refused.status,
        refused.raw
    );
    assert_eq!(refused.message(), named_by_route("api", ROUTE_ID));
    assert!(
        refused.body.get("field").is_none_or(Value::is_null),
        "the refusal names no field: {}",
        refused.raw
    );
    assert_eq!(node.universe(&["api"]).await, before, "a refused delete writes nothing");
    assert_eq!(node.route_set_bytes().await, Some(route_set_before), "the Route set is untouched");

    node.settle(20).await;
    assert_eq!(
        node.lifecycle_state("api").await.as_deref(),
        Some("declared"),
        "a refused delete never later turns the workload Deleting"
    );
    assert_eq!(node.running_count("api").await, 1, "the allocation keeps running");
    node.shutdown().await;
}

/// AC2.2, AC2.6, journey `retire-a-workload` step 6.
///
/// Given `api` named by `public-api`, and a delete refused
/// When the operator withdraws `public-api` and deletes `api` again
/// Then the withdraw says `Withdrawn`, the delete is accepted and runs to
///      `deleted`, and the accepted answer carries no `routes` field.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row and the
/// lifecycle state; expected change: the withdraw empties the row, the delete
/// moves the lifecycle to deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the delete must be refused while the Route is declared")]
async fn after_the_route_is_withdrawn_the_same_delete_is_accepted() {
    let node = RouteNode::boot_with_gateway(231).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    assert!(node.submit_route(ROUTE_ID, "api", 8080).await.ok(), "harness precondition");

    let refused = node.delete("api", false).await;
    assert!(
        refused.is_refusal(409, "workload_named_by_route"),
        "the delete must be refused while the Route is declared, with 409 workload_named_by_route: {} {}",
        refused.status,
        refused.raw
    );

    let withdrawn = node.withdraw_route(ROUTE_ID).await;
    assert_eq!(withdrawn.text("outcome"), Some("Withdrawn"), "{}", withdrawn.raw);
    let route_set_after_withdraw = node.route_set_bytes().await;

    let accepted = node.delete("api", false).await;
    assert_delete_accepted(&accepted, "after_the_route_is_withdrawn_the_same_delete_is_accepted");
    assert!(accepted.body.get("routes").is_none(), "no `routes` field: {}", accepted.raw);
    node.tick_until_deleted("api").await;
    assert_eq!(
        node.route_set_bytes().await,
        route_set_after_withdraw,
        "a delete never changes the Route set"
    );
    node.shutdown().await;
}

/// AC2.3, boundary 3 (unrelated state). Guard: passes today.
///
/// Given Services `api` and `docs-site` and a Route `public-api` naming `docs-site`
/// When the operator deletes `api`
/// Then the delete is accepted and completes, the Route set is byte-identical,
///      and re-declaring the Route is `Unchanged` (it is still declared).
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_route_naming_another_workload_does_not_affect_the_delete() {
    let node = RouteNode::boot_with_gateway(232).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    node.deploy_running_service("docs-site", &[(8080, "tcp")]).await;
    assert!(node.submit_route(ROUTE_ID, "docs-site", 8080).await.ok(), "harness precondition");
    let route_set_before = node.route_set_bytes().await;

    let accepted = node.delete("api", false).await;
    assert_delete_accepted(&accepted, "a_route_naming_another_workload_does_not_affect_the_delete");
    node.tick_until_deleted("api").await;

    assert_eq!(node.route_set_bytes().await, route_set_before, "the Route set is unchanged");
    let again = node.submit_route(ROUTE_ID, "docs-site", 8080).await;
    assert_eq!(
        again.text("outcome"),
        Some("Unchanged"),
        "the Route is still declared: {}",
        again.raw
    );
    node.shutdown().await;
}

/// AC2.4. Given `api` named by `public-api`
/// When the operator deletes it with `volumes=true`, and on the NDJSON lane
/// Then each is refused with the same 409 `workload_named_by_route`, before any
///      stream event; nothing is written.
///
/// CONTRACT_SHAPE: bounded-change. Universe: every intent entry and the
/// workload's lifecycle state and running replicas; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the delete of a routed Service must be refused on every lane")]
async fn the_refusal_holds_with_the_volumes_flag_and_on_the_streaming_lane() {
    let node = RouteNode::boot_with_gateway(233).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    assert!(node.submit_route(ROUTE_ID, "api", 8080).await.ok(), "harness precondition");
    let before = node.universe(&["api"]).await;

    let with_volumes = node.delete("api", true).await;
    assert!(
        with_volumes.is_refusal(409, "workload_named_by_route"),
        "the delete of a routed Service must be refused on every lane (volumes=true): {} {}",
        with_volumes.status,
        with_volumes.raw
    );
    let streamed = node.open_delete_stream("api", false).await;
    assert!(
        streamed.is_refusal(409, "workload_named_by_route"),
        "the delete of a routed Service must be refused on every lane (NDJSON): {} {}",
        streamed.status,
        streamed.raw
    );
    assert_eq!(streamed.message(), named_by_route("api", ROUTE_ID));
    assert_eq!(node.universe(&["api"]).await, before, "the refusals write nothing");
    node.shutdown().await;
}

/// AC2.6. Given Services no Route names
/// When the operator deletes one as JSON and the other as NDJSON
/// Then neither the JSON response nor the NDJSON `accepted` event carries a
///      `routes` field.
///
/// CONTRACT_SHAPE: pure-function. Universe: the response and event bodies.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the accepted delete answer carries no `routes` field")]
async fn an_accepted_delete_answers_without_a_routes_field_on_both_lanes() {
    let node = RouteNode::boot_with_gateway(234).await;
    node.deploy_running_service("api-a", &[(8080, "tcp")]).await;
    node.deploy_running_service("api-b", &[(8080, "tcp")]).await;

    let json = node.delete("api-a", false).await;
    assert_delete_accepted(
        &json,
        "an_accepted_delete_answers_without_a_routes_field_on_both_lanes",
    );
    assert!(
        json.body.get("routes").is_none(),
        "the accepted delete answer carries no `routes` field (JSON): {}",
        json.raw
    );
    let stream = node.delete_stream("api-b", false).await;
    let accepted = stream.events.first().expect("the stream opens with the accepted event");
    assert_eq!(accepted.get("event").and_then(Value::as_str), Some("accepted"));
    assert!(
        accepted.get("routes").is_none(),
        "the accepted delete answer carries no `routes` field (NDJSON): {accepted}"
    );
    node.shutdown().await;
}

/// AC2.7, boundary 1 (gate available). Guard: passes today. Given the gateway
/// enabled and no Route declared
/// When the operator deletes a Service
/// Then the delete is accepted and completes, and the Route set is unchanged.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_with_the_gateway_enabled_and_no_route_declared_is_accepted() {
    let node = RouteNode::boot_with_gateway(235).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    let route_set_before = node.route_set_bytes().await;

    let accepted = node.delete("api", false).await;
    assert_delete_accepted(
        &accepted,
        "a_delete_with_the_gateway_enabled_and_no_route_declared_is_accepted",
    );
    node.tick_until_deleted("api").await;
    assert_eq!(node.route_set_bytes().await, route_set_before);
    node.shutdown().await;
}

/// Boundary 6. Guard: passes today. Given a node started without the gateway
/// (no Route-set row) and a Service
/// When the operator deletes it
/// Then the delete is accepted and completes, as before the feature.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the lifecycle state; expected
/// change: declared to deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_on_a_node_without_the_gateway_is_unchanged() {
    let node = RouteNode::boot_without_gateway().await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    assert_eq!(node.route_set_bytes().await, None, "harness precondition: no Route-set row");

    let accepted = node.delete("api", false).await;
    assert_delete_accepted(&accepted, "a_delete_on_a_node_without_the_gateway_is_unchanged");
    node.tick_until_deleted("api").await;
    node.shutdown().await;
}

/// Boundary 3. Guard: passes today. Given a routed Service
/// When the operator stops it and restarts it
/// Then both are accepted: the guard sits at the one irreversible transition,
///      not at stop.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_and_restart_of_a_routed_service_are_unaffected() {
    let node = RouteNode::boot_with_gateway(236).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    assert!(node.submit_route(ROUTE_ID, "api", 8080).await.ok(), "harness precondition");
    let route_set_before = node.route_set_bytes().await;

    node.stop_until_terminated("api").await;
    let restarted = node.restart("api").await;
    assert!(
        restarted.ok(),
        "restart of a routed, stopped Service: {} {}",
        restarted.status,
        restarted.raw
    );
    node.tick_until("the restarted routed Service runs again", || async {
        node.running_count("api").await == 1
    })
    .await;
    assert_eq!(node.running_count("api").await, 1, "the restarted allocation runs again");
    assert_eq!(
        node.route_set_bytes().await,
        route_set_before,
        "neither verb touches the Route set"
    );
    node.shutdown().await;
}

/// OQ-5 / DDD-1. Given a Service that declares a volume, and a Route naming it
/// When the operator deletes it without `--volumes`
/// Then the answer is the Route refusal (409 `workload_named_by_route`), not
///      `volume_requires_flag`: the Route refusal is the one retyping the
///      command cannot fix, so it comes first. Nothing is written.
///
/// CONTRACT_SHAPE: bounded-change. Universe: every intent entry and the
/// workload's lifecycle state and running replicas; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "the Route refusal must precede the --volumes refusal")]
async fn the_route_refusal_precedes_the_volumes_flag_refusal() {
    let node = RouteNode::boot_with_gateway(237).await;
    let submitted = node.submit_volume_service("api", 8080, "40GiB").await;
    assert!(submitted.ok(), "submit api: {}", submitted.raw);
    assert!(node.submit_route(ROUTE_ID, "api", 8080).await.ok(), "harness precondition");
    let before = node.universe(&["api"]).await;

    let refused = node.delete("api", false).await;
    assert!(
        refused.is_refusal(409, "workload_named_by_route"),
        "the Route refusal must precede the --volumes refusal: {} {}",
        refused.status,
        refused.raw
    );
    assert_eq!(node.universe(&["api"]).await, before, "the refusal writes nothing");
    node.shutdown().await;
}
