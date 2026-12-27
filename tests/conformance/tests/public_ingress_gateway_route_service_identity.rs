//! Public-ingress gateway: a Service restarted or redeployed under the same id
//! is still served through its Route, driven through the production composition
//! in a disposable guest of a Metal run.
//!
//! Contract (`gateway-upstream-identity-pinning`, gate G-1, the not-over-refusing
//! side): a request is delivered to a backend of the workload the Route's Service
//! names, and a new instance of that workload (a restart, or a delete and redeploy
//! of the same spec under the same id) is served and records no refusal event.
//! The refusal arms of the pin (a recycled or changed address held by another
//! workload) are covered at the crate level, because a Route that names a deleted
//! Service is not reachable through the public API.
//!
//! The test starts the exported production server handler in-process (`run_server`
//! over the real cgroupfs, the real `EbpfDataplane`, the kernel-TLS relay and real
//! Cloud Hypervisor VM Services) with the gateway enabled, then drives only the
//! public API (submit, delete, restart, Route) and an external TLS 1.3 client. No
//! test installs a Route entry, map, VIP, receipt or identity. The only simulated
//! edge is the hermetic KEK.
//!
//! # Gateway addresses
//!
//! | octet | test |
//! |---|---|
//! | 126 | `..._still_serves_a_restarted_and_a_same_id_redeployed_service` |
//!
//! It runs in its own disposable `cgroup-default` guest with nested KVM.

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "conformance bodies carry CONTRACT_SHAPE markers and the whole Given/When/Then narrative"
)]

use std::time::Duration;

use overdrive_system_conformance::TraceHistory;
use overdrive_system_conformance::gateway::{DRAIN_DEADLINE, GatewayWorld, GuestKind, SERVICE_ID};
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

/// Not over-refusing: Given `api` serving through its Route; When it is
/// restarted (a new instance of the same workload) and, separately, the Route is
/// withdrawn, `api` is deleted and redeployed with the same spec under the same
/// id, and the Route is declared again; Then every request is served by `api`,
/// and the gate records no refusal event.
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
    world.withdraw_route().await;
    world.delete_workload_and_wait(SERVICE_ID).await;
    world.deploy_service_as(SERVICE_ID, "128MiB").await;
    world.wait_running_service(SERVICE_ID).await;
    assert_eq!(world.service_vip(SERVICE_ID).await, vip, "the same spec gets the same VIP back");
    world.declare_route().await;
    world.wait_until_serving().await;
    assert_eq!(
        world.public_status_once_a_backend_is_selected(PROBE_PATH).await,
        200,
        "a same-id redeploy is served once its Route is declared again"
    );
    assert!(
        trace.snapshot().iter().all(|event| event.name != REFUSAL_EVENT),
        "serving the Route's own Service records no refusal event"
    );
    finish(world, &[SERVICE_ID]).await;
}
