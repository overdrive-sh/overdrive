//! Public-ingress gateway: a Route's hostname reaches only the Service the
//! Route names, driven through the production composition in a disposable guest
//! of a Metal run.
//!
//! Contract (`gateway-upstream-identity-pinning`, gate G-1): a request is
//! delivered only to a backend of the workload the Route's Service names. When
//! the address the gateway froze for a Route is held by another workload
//! (because the Service was deleted and its VIP reused, or because the Service
//! was redeployed with a changed spec onto a new VIP), the public client gets a
//! status-only `502 Bad Gateway`, and the other workload receives no request.
//! A Service restarted or redeployed under the same id is still served.
//!
//! Every test starts the exported production server handler in-process
//! (`run_server` over the real cgroupfs, the real `EbpfDataplane`, the
//! kernel-TLS relay and real Cloud Hypervisor VM Services) with the gateway
//! enabled, then drives only the public API (submit, delete, restart, Route)
//! and an external TLS 1.3 client. No test installs a Route entry, map, VIP,
//! receipt or identity: the recycled address is produced by the production
//! allocator after a production delete, never seeded. The only simulated edge is
//! the hermetic KEK.
//!
//! The oracle for "no request reaches the other workload" is that workload's
//! own request counter. The conformance guest counts every request whose head
//! it read (`GET /count`); the test reads `docs-site`'s counter through its own
//! Route after the refusal, so the counter is the receiving workload's side, not
//! the gateway's record.
//!
//! # Gateway addresses
//!
//! | octet | test |
//! |---|---|
//! | 124 | `..._refuses_a_deleted_services_hostname_once_another_workload_holds_its_address` |
//! | 125 | `..._refuses_a_redeployed_services_old_address_held_by_another_workload` |
//! | 126 | `..._still_serves_a_restarted_and_a_same_id_redeployed_service` |
//!
//! Each runs in its own disposable `cgroup-default` guest with nested KVM.

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "conformance bodies carry CONTRACT_SHAPE markers and the whole Given/When/Then narrative"
)]

use std::time::Duration;

use overdrive_system_conformance::TraceHistory;
use overdrive_system_conformance::gateway::{
    DRAIN_DEADLINE, GatewayWorld, GuestKind, OTHER_SERVICE_ID, ROUTE_ID, SERVICE_ID,
};
use overdrive_testing::overdrive_test;

/// The refusal event the gate records.
const REFUSAL_EVENT: &str = "gateway.upstream.identity_refused";

/// A request the public client makes; the guest answers it `200` and counts it.
const PROBE_PATH: &str = "/exact";

/// Stop `ids`, withdraw the Route and shut the server down, asserting the
/// graceful shutdown converges.
async fn finish(world: GatewayWorld, ids: &[&str]) {
    world.withdraw_route().await;
    for id in ids {
        world.api().stop_workload(id).await;
    }
    for id in ids {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(response) = world.api().get(&format!("/v1/allocs?job={id}")).await
                    && let Ok(status) = response.json::<serde_json::Value>().await
                    && status["replicas_running"] == 0
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{id} stops within 30 s"));
    }
    let (elapsed, result) = world.shutdown().await;
    result.expect("the graceful shutdown converges");
    assert!(elapsed <= DRAIN_DEADLINE + Duration::from_secs(2), "one drain: {elapsed:?}");
}

/// Name `docs-site` in the Route and read its own request counter through it:
/// the number of requests the other workload's guest has read.
async fn other_workload_request_count(world: &GatewayWorld) -> u64 {
    world.declare_route_to(OTHER_SERVICE_ID).await;
    world.wait_until_serving().await;
    world.workload_request_count().await
}

/// At least one refusal event, naming the Route, the Service it names and the
/// workload the dataplane selected. The test cannot say "exactly one": the
/// 60 s bound runs on the node's real clock and the public-status poll may
/// span an interval boundary, so a second event is legitimate here. Exactly
/// one per interval is proven on the injected clock at the exchange tier.
fn assert_refusal_event(trace: &TraceHistory) {
    let refusals: Vec<_> =
        trace.snapshot().into_iter().filter(|event| event.name == REFUSAL_EVENT).collect();
    assert!(!refusals.is_empty(), "the gate recorded {REFUSAL_EVENT}");
    let event = &refusals[0];
    assert_eq!(event.fields.get("route_id").map(String::as_str), Some(ROUTE_ID), "{event:?}");
    assert_eq!(
        event.fields.get("expected_service").map(String::as_str),
        Some(SERVICE_ID),
        "{event:?}"
    );
    assert_eq!(
        event.fields.get("selected_identity").map(String::as_str),
        Some("spiffe://overdrive.local/workload/docs-site"),
        "{event:?}"
    );
}

/// Recycled address: Given Service `api` with a Route is serving and then
/// deleted (its Route stays declared) and `docs-site` is deployed afterwards
/// and is allocated `api`'s freed VIP and the same port; When an external
/// client requests the Route's hostname; Then it receives a status-only 502,
/// the gate records a refusal event naming `api` and `docs-site`, and
/// `docs-site`'s own request counter shows it received no request.
///
/// Fault stimulus: the production delete, then the production deploy that the
/// allocator hands the freed VIP. Oracle: public status, the refusal event,
/// `docs-site`'s counter. Tier: Tier 3, real kernel selection on native metal.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the public response, the
/// refusal event, `docs-site`'s request counter.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[should_panic(expected = "the gate recorded gateway.upstream.identity_refused")]
async fn native_metal_kvm_public_ingress_gateway_refuses_a_deleted_services_hostname_once_another_workload_holds_its_address()
 {
    let trace = TraceHistory::install_global();
    let world = GatewayWorld::serving(&trace, 124, GuestKind::Conformance).await;
    let route_vip = world.service_vip(SERVICE_ID).await;
    assert_eq!(world.public_status_once_a_backend_is_selected(PROBE_PATH).await, 200);

    world.delete_workload_and_wait(SERVICE_ID).await;
    world.deploy_service_as(OTHER_SERVICE_ID, "128MiB").await;
    world.wait_running_service(OTHER_SERVICE_ID).await;
    assert_eq!(
        world.service_vip(OTHER_SERVICE_ID).await,
        route_vip,
        "premise: the production allocator handed docs-site the freed VIP of api"
    );

    let status = world.public_status_once_a_backend_is_selected(PROBE_PATH).await;
    assert_eq!(status, 502, "the recycled address answers a status-only 502");
    assert_refusal_event(&trace);
    assert_eq!(
        other_workload_request_count(&world).await,
        0,
        "docs-site received no request through the Route that names api"
    );
    finish(world, &[OTHER_SERVICE_ID]).await;
}

/// New VIP: Given `api` was deleted, `docs-site` took its VIP, and `api` was
/// redeployed under the same id with a changed spec, so it holds a different VIP
/// while the gateway still holds the frontend it resolved earlier; When an
/// external client requests the Route's hostname; Then it receives a
/// status-only 502 and `docs-site` received no request.
///
/// CONTRACT_SHAPE: bounded-change. Universe: as the recycled-address test.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[should_panic(expected = "the gate recorded gateway.upstream.identity_refused")]
async fn native_metal_kvm_public_ingress_gateway_refuses_a_redeployed_services_old_address_held_by_another_workload()
 {
    let trace = TraceHistory::install_global();
    let world = GatewayWorld::serving(&trace, 125, GuestKind::Conformance).await;
    let route_vip = world.service_vip(SERVICE_ID).await;

    world.delete_workload_and_wait(SERVICE_ID).await;
    world.deploy_service_as(OTHER_SERVICE_ID, "128MiB").await;
    world.wait_running_service(OTHER_SERVICE_ID).await;
    assert_eq!(
        world.service_vip(OTHER_SERVICE_ID).await,
        route_vip,
        "premise: docs-site holds the freed VIP of api"
    );
    world.deploy_service_as(SERVICE_ID, "129MiB").await;
    world.wait_running_service(SERVICE_ID).await;
    assert_ne!(
        world.service_vip(SERVICE_ID).await,
        route_vip,
        "premise: the changed spec digest gave api a different VIP"
    );

    let status = world.public_status_once_a_backend_is_selected(PROBE_PATH).await;
    assert_eq!(status, 502, "the old address answers a status-only 502");
    assert_refusal_event(&trace);
    assert_eq!(
        other_workload_request_count(&world).await,
        0,
        "docs-site received no request through the Route that names api"
    );
    finish(world, &[SERVICE_ID, OTHER_SERVICE_ID]).await;
}

/// Not over-refusing: Given `api` serving through its Route; When it is
/// restarted (a new instance of the same workload) and, separately, deleted and
/// redeployed with the same spec under the same id, with the Route never
/// touched; Then every request is served by `api`, and the gate records no
/// refusal event.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the public statuses and the
/// event stream.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn native_metal_kvm_public_ingress_gateway_still_serves_a_restarted_and_a_same_id_redeployed_service()
 {
    let trace = TraceHistory::install_global();
    let world = GatewayWorld::serving(&trace, 126, GuestKind::Conformance).await;
    assert_eq!(world.public_status_once_a_backend_is_selected(PROBE_PATH).await, 200);

    world.restart_workload(SERVICE_ID).await;
    world.wait_running_service(SERVICE_ID).await;
    assert_eq!(
        world.public_status_once_a_backend_is_selected(PROBE_PATH).await,
        200,
        "a new instance of the Route's own Service is served"
    );

    let vip = world.service_vip(SERVICE_ID).await;
    world.delete_workload_and_wait(SERVICE_ID).await;
    world.deploy_service_as(SERVICE_ID, "128MiB").await;
    world.wait_running_service(SERVICE_ID).await;
    assert_eq!(world.service_vip(SERVICE_ID).await, vip, "the same spec gets the same VIP back");
    assert_eq!(
        world.public_status_once_a_backend_is_selected(PROBE_PATH).await,
        200,
        "a same-id redeploy is served with the Route untouched"
    );
    assert!(
        trace.snapshot().iter().all(|event| event.name != REFUSAL_EVENT),
        "serving the Route's own Service records no refusal event"
    );
    finish(world, &[SERVICE_ID]).await;
}
