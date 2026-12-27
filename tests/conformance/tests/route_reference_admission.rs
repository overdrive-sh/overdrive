//! Route-to-Service reference integrity, Route side: a Route is admitted only
//! for a Declared Service that exposes the named listener (feature
//! `refuse-delete-of-a-routed-service`, US-RDR-3: AC3.1 to AC3.8, G-2,
//! boundary scenarios 1, 2 and 3).
//!
//! One test per target class, so each pending body fails on its own
//! assertion. Every refusal is the same 409 `route_target_refused`; the class
//! is carried in the message (DDD-4). Driven only through the public HTTPS API
//! of the in-process production server handler.
//!
//! # Gateway addresses
//!
//! | octet | test |
//! |---|---|
//! | 240 | `a_route_naming_a_workload_that_was_never_declared_is_refused` |
//! | 241 | `a_route_naming_a_deleting_service_is_refused` |
//! | 242 | `a_route_naming_a_deleted_service_is_refused` |
//! | 243 | `a_route_naming_a_job_is_refused` |
//! | 244 | `a_route_naming_a_listener_the_service_does_not_expose_is_refused` |
//! | 245 | `a_route_naming_a_declared_service_and_its_listener_is_accepted` |
//! | 246 | `a_freshly_deployed_service_and_a_stopped_service_are_admissible` |
//! | 247 | `replacing_the_live_route_with_a_bad_target_is_refused_and_the_live_route_stays` |
//! | 248 | `after_the_delete_completes_and_the_id_is_deployed_again_a_route_naming_it_is_accepted` |
//! | 249 | `a_different_route_with_a_bad_target_is_refused_as_a_slot_conflict_not_as_a_bad_target` |

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    reason = "conformance bodies carry CONTRACT_SHAPE markers and diagnostic expectations"
)]

use bytes::Bytes;
use overdrive_system_conformance::route_reference::{
    ROUTE_ID, Reply, RouteNode, assert_delete_accepted,
};
use overdrive_testing::overdrive_test;
use serde_json::Value;

/// A Route naming `service`:`port` is refused as `route_target_refused` with
/// exactly `message`, and the Route set is byte-identical to `route_set_before`.
async fn assert_refused(
    node: &RouteNode,
    reply: &Reply,
    message: &str,
    route_set_before: Option<&Bytes>,
    what: &str,
) {
    assert!(
        reply.is_refusal(409, "route_target_refused"),
        "{what} must be refused with 409 route_target_refused: {} {}",
        reply.status,
        reply.raw
    );
    assert_eq!(reply.message(), message, "{what}: the refusal text");
    assert!(
        reply.body.get("field").is_none_or(Value::is_null),
        "{what}: the refusal names no field: {}",
        reply.raw
    );
    assert_eq!(
        node.route_set_bytes().await.as_ref(),
        route_set_before,
        "{what}: the Route set is unchanged"
    );
}

/// AC3.2. Given no workload `pay-apii` was ever declared
/// When a Route names it
/// Then the Route is refused and the Route set is unchanged.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a Route naming a never-declared workload must be refused")]
async fn a_route_naming_a_workload_that_was_never_declared_is_refused() {
    let node = RouteNode::boot_with_gateway(240).await;
    let before = node.route_set_bytes().await;

    let reply = node.submit_route(ROUTE_ID, "pay-apii", 8080).await;
    assert_refused(
        &node,
        &reply,
        "workload 'pay-apii' is not declared; deploy the Service before declaring a Route that names it",
        before.as_ref(),
        "a Route naming a never-declared workload",
    )
    .await;
    node.shutdown().await;
}

/// AC3.1. Given a Service `api` that is Deleting (its allocation will not stop)
/// When a Route names it
/// Then the Route is refused and the Route set is unchanged.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a Route naming a Deleting workload must be refused")]
async fn a_route_naming_a_deleting_service_is_refused() {
    let node = RouteNode::boot_with_gateway(241).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    node.hold_allocation_stops();
    let accepted = node.delete("api", false).await;
    assert_delete_accepted(&accepted, "a_route_naming_a_deleting_service_is_refused");
    assert_eq!(
        node.lifecycle_state("api").await.as_deref(),
        Some("deleting"),
        "harness precondition: the Service is Deleting"
    );
    let before = node.route_set_bytes().await;

    let reply = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert_refused(
        &node,
        &reply,
        "workload 'api' is being deleted; a Route cannot name it",
        before.as_ref(),
        "a Route naming a Deleting workload",
    )
    .await;
    node.shutdown().await;
}

/// AC3.3. Given a Service `api` whose delete completed
/// When a Route names it
/// Then the Route is refused and the Route set is unchanged.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a Route naming a Deleted workload must be refused")]
async fn a_route_naming_a_deleted_service_is_refused() {
    let node = RouteNode::boot_with_gateway(242).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    let accepted = node.delete("api", false).await;
    assert_delete_accepted(&accepted, "a_route_naming_a_deleted_service_is_refused");
    node.tick_until_deleted("api").await;
    let before = node.route_set_bytes().await;

    let reply = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert_refused(
        &node,
        &reply,
        "workload 'api' was deleted; deploy the Service before declaring a Route that names it",
        before.as_ref(),
        "a Route naming a Deleted workload",
    )
    .await;
    node.shutdown().await;
}

/// AC3.4. Given a Job `nightly-report`
/// When a Route names it
/// Then the Route is refused and the Route set is unchanged.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a Route naming a Job must be refused")]
async fn a_route_naming_a_job_is_refused() {
    let node = RouteNode::boot_with_gateway(243).await;
    node.deploy_running_job("nightly-report").await;
    let before = node.route_set_bytes().await;

    let reply = node.submit_route(ROUTE_ID, "nightly-report", 8080).await;
    assert_refused(
        &node,
        &reply,
        "workload 'nightly-report' is not a Service; a Route can name only a Service",
        before.as_ref(),
        "a Route naming a Job",
    )
    .await;
    node.shutdown().await;
}

/// AC3.5. Given a Declared Service `api` that exposes 8080/tcp
/// When a Route names its port 9090
/// Then the Route is refused and the Route set is unchanged.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a Route naming a listener the Service does not expose must be refused")]
async fn a_route_naming_a_listener_the_service_does_not_expose_is_refused() {
    let node = RouteNode::boot_with_gateway(244).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    let before = node.route_set_bytes().await;

    let reply = node.submit_route(ROUTE_ID, "api", 9090).await;
    assert_refused(
        &node,
        &reply,
        "Service 'api' does not expose listener 9090/tcp",
        before.as_ref(),
        "a Route naming a listener the Service does not expose",
    )
    .await;
    node.shutdown().await;
}

/// AC3.6, boundary 1 (gate available). Guard: passes today.
///
/// Given a Running Service `api` exposing 8080/tcp
/// When a Route names it, the same Route is applied again, and the Route is
///   applied with a changed path
/// Then the outcomes are `Declared`, `Unchanged` and `Replaced`, as before.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change:
/// the row holds the Route after the first apply and the changed Route after the third.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_route_naming_a_declared_service_and_its_listener_is_accepted() {
    let node = RouteNode::boot_with_gateway(245).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;

    let declared = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert_eq!(declared.status, 201, "{}", declared.raw);
    assert_eq!(declared.text("outcome"), Some("Declared"), "{}", declared.raw);
    let unchanged = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert_eq!(unchanged.status, 200, "{}", unchanged.raw);
    assert_eq!(unchanged.text("outcome"), Some("Unchanged"), "{}", unchanged.raw);
    let replaced = node.submit_route_with(ROUTE_ID, "/v2", "api", 8080, "tcp").await;
    assert_eq!(replaced.text("outcome"), Some("Replaced"), "{}", replaced.raw);
    node.shutdown().await;
}

/// Boundary 3 (G-2 unaffected states). Guard: passes today.
///
/// Given a Service submitted a moment ago whose replica has not started, and a
///   Stopped Service
/// When a Route names each in turn (the first Route withdrawn between)
/// Then both are admitted: admission reads neither the VIP nor a Running state.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change:
/// the row names the Route after each declare.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_freshly_deployed_service_and_a_stopped_service_are_admissible() {
    let node = RouteNode::boot_with_gateway(246).await;
    let submitted = node.submit_service("api", &[(8080, "tcp")]).await;
    assert!(submitted.ok(), "harness precondition: {}", submitted.raw);
    let fresh = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert_eq!(
        fresh.text("outcome"),
        Some("Declared"),
        "a fresh Service is admissible: {}",
        fresh.raw
    );
    assert_eq!(node.withdraw_route(ROUTE_ID).await.text("outcome"), Some("Withdrawn"));

    node.deploy_running_service("docs-site", &[(8080, "tcp")]).await;
    node.stop_until_terminated("docs-site").await;
    let stopped = node.submit_route(ROUTE_ID, "docs-site", 8080).await;
    assert_eq!(
        stopped.text("outcome"),
        Some("Declared"),
        "a Stopped Service is admissible: {}",
        stopped.raw
    );
    node.shutdown().await;
}

/// AC3.7. Given the live Route `public-api` naming Service `api`
/// When the Route is replaced by one naming a never-declared id, a Job, or a
///   listener `api` does not expose
/// Then each replacement is refused and the live Route stays byte-for-byte.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a replacement naming a non-Declared-Service target must be refused")]
async fn replacing_the_live_route_with_a_bad_target_is_refused_and_the_live_route_stays() {
    let node = RouteNode::boot_with_gateway(247).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    node.deploy_running_job("nightly-report").await;
    assert!(node.submit_route(ROUTE_ID, "api", 8080).await.ok(), "harness precondition");
    let live = node.route_set_bytes().await;

    for (service, port, message) in [
        (
            "pay-apii",
            8080,
            "workload 'pay-apii' is not declared; deploy the Service before declaring a Route that names it",
        ),
        (
            "nightly-report",
            8080,
            "workload 'nightly-report' is not a Service; a Route can name only a Service",
        ),
        ("api", 9090, "Service 'api' does not expose listener 9090/tcp"),
    ] {
        let reply = node.submit_route_with(ROUTE_ID, "/v2", service, port, "tcp").await;
        assert_refused(
            &node,
            &reply,
            message,
            live.as_ref(),
            "a replacement naming a non-Declared-Service target",
        )
        .await;
    }
    let again = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert_eq!(
        again.text("outcome"),
        Some("Unchanged"),
        "the live Route still serves: {}",
        again.raw
    );
    node.shutdown().await;
}

/// AC3.8. Given a Service `api` whose delete completed
/// When a Route names `api` (refused), `api` is deployed again, and the Route
///   is declared again
/// Then the Route is accepted against the new incarnation.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change:
/// unchanged by the refusal, naming the Route after the second declare.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "a Route naming a Deleted id must be refused until the id is deployed again"
)]
async fn after_the_delete_completes_and_the_id_is_deployed_again_a_route_naming_it_is_accepted() {
    let node = RouteNode::boot_with_gateway(248).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    let accepted = node.delete("api", false).await;
    assert_delete_accepted(
        &accepted,
        "after_the_delete_completes_and_the_id_is_deployed_again_a_route_naming_it_is_accepted",
    );
    node.tick_until_deleted("api").await;

    let refused = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert!(
        refused.is_refusal(409, "route_target_refused"),
        "a Route naming a Deleted id must be refused until the id is deployed again, with 409 route_target_refused: {} {}",
        refused.status,
        refused.raw
    );

    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    let declared = node.submit_route(ROUTE_ID, "api", 8080).await;
    assert_eq!(declared.text("outcome"), Some("Declared"), "{}", declared.raw);
    node.shutdown().await;
}

/// Slot-conflict precedence (DESIGN apply-commit order: the slot read, then
/// the head read). Guard: passes today, because the slot conflict exists today
/// and admission is not yet added; it keeps passing once admission lands only
/// if admission runs after the slot check.
///
/// Given the live Route `public-api` naming Service `api`
/// When a Route with a different id names a never-declared workload
/// Then the answer is the existing 409 `conflict` (a different Route is live),
///   not `route_target_refused`, and the Route set is unchanged.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the Route set row; expected change: none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_different_route_with_a_bad_target_is_refused_as_a_slot_conflict_not_as_a_bad_target() {
    let node = RouteNode::boot_with_gateway(249).await;
    node.deploy_running_service("api", &[(8080, "tcp")]).await;
    assert!(node.submit_route(ROUTE_ID, "api", 8080).await.ok(), "harness precondition");
    let live = node.route_set_bytes().await;

    let reply = node.submit_route_with("docs-site", "/", "pay-apii", 8080, "tcp").await;
    assert!(
        reply.is_refusal(409, "conflict"),
        "a different Route while one is live is a slot conflict, not a bad target: {} {}",
        reply.status,
        reply.raw
    );
    assert!(
        reply.message().contains("docs-site") && reply.message().contains(ROUTE_ID),
        "the conflict names both Route ids: {}",
        reply.message()
    );
    assert_eq!(node.route_set_bytes().await, live, "the live Route is untouched");
    node.shutdown().await;
}
