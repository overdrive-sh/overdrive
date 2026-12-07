//! A deleted Service stops being served: no dataplane entry, no mesh name, no
//! healthy backend row, the Routes that name it reported and left declared,
//! and a stop that keeps everything a delete removes.
//!
//! Tier 1: production composition (`run_server_with_obs_and_driver`), the Sim
//! dataplane the test keeps a handle to, the injected clock advanced by the
//! test. The dataplane is read through the dataplane port's own accessors, the
//! mesh name through the name index the node's DNS owner is built over, the
//! frontend address through the frontend allocator's read port and the VIP
//! through the allocator's persisted entries. Every row, address and dataplane
//! entry is authored by production.

use std::net::Ipv4Addr;

use overdrive_core::traits::dataplane::DataplaneError;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::support::{
    MAX_TICKS, Node, NodeOptions, PURGING_SERVICE, assert_delete_accepted, mesh_name, remaining_of,
};

const ID: &str = "dns-resolver";

fn vip_of(reply: &super::support::Reply) -> Ipv4Addr {
    reply
        .text("vip")
        .and_then(|vip| vip.parse().ok())
        .unwrap_or_else(|| panic!("the Service submit echoes its VIP: {}", reply.raw))
}

fn digest_of(reply: &super::support::Reply) -> String {
    reply.text("spec_digest").expect("the submit echoes its spec digest").to_owned()
}

/// A Service deployed through the public API, Running and programmed.
struct Deployed {
    vip: Ipv4Addr,
    digest: String,
    frontend: Ipv4Addr,
}

async fn deploy_programmed(node: &Node, id: &str, listeners: &[(u16, &str)]) -> Deployed {
    let reply = node.deploy_running_service_with(id, listeners).await;
    let vip = vip_of(&reply);
    node.tick_until("the Service is programmed in the dataplane", || async {
        node.dataplane.service_backends(vip).is_some_and(|backends| !backends.is_empty())
    })
    .await;
    let digest = digest_of(&reply);
    let frontend = node.frontend_of(id).expect("a Service holds a frontend address at admission");
    assert!(node.vip_held(&digest).await, "harness precondition: the VIP is held while Running");
    Deployed { vip, digest, frontend }
}

async fn assert_not_served(node: &Node, id: &str, deployed: &Deployed) {
    assert!(
        !node.dataplane_holds(deployed.vip),
        "the service map, Maglev and reverse-NAT hold nothing for {} after the delete completed: {:?}",
        deployed.vip,
        node.dataplane_snapshot()
    );
    assert!(
        node.name_is_nxdomain(id).await,
        "the mesh name {} must answer NXDOMAIN after the delete completed",
        mesh_name(id)
    );
    assert!(
        node.service_backend_rows()
            .await
            .iter()
            .filter(|row| row.vip == deployed.vip)
            .all(|row| row.backends.iter().all(|backend| !backend.healthy)),
        "no service_backends row of the deleted Service may report a healthy backend"
    );
}

async fn deleted_service_is_not_served(protocol: &str, test: &str) {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let deployed = deploy_programmed(&node, ID, &[(53, protocol)]).await;
    assert!(
        !node.name_is_nxdomain(ID).await,
        "harness precondition: the Running Service's mesh name resolves"
    );

    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(&accepted, test);
    node.tick_until_deleted(ID).await;

    assert_not_served(&node, ID, &deployed).await;
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-SERVICE-NOT-SERVED
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Service with one TCP listener, programmed in the dataplane,
///   its mesh name resolving
/// When the operator deletes it and the delete completes
/// Then the service map, Maglev and reverse-NAT entries for its VIP are gone,
///  And the mesh name answers NXDOMAIN,
///  And no `service_backends` row of the Service reports a healthy backend
///      (the raw-TCP exposure of the listener goes with the Service).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (a_deleted_tcp_service_leaves_no_dataplane_entry_name_or_healthy_backend)"
)]
async fn a_deleted_tcp_service_leaves_no_dataplane_entry_name_or_healthy_backend() {
    deleted_service_is_not_served(
        "tcp",
        "a_deleted_tcp_service_leaves_no_dataplane_entry_name_or_healthy_backend",
    )
    .await;
}

/// Outcome anchor: OUT-WD-SERVICE-NOT-SERVED
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Service with one UDP listener (a resolver), programmed in
///   the dataplane
/// When the operator deletes it and the delete completes
/// Then the dataplane holds nothing for its VIP, the name answers NXDOMAIN and
///      no healthy backend row remains.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (a_deleted_udp_service_leaves_no_dataplane_entry_name_or_healthy_backend)"
)]
async fn a_deleted_udp_service_leaves_no_dataplane_entry_name_or_healthy_backend() {
    deleted_service_is_not_served(
        "udp",
        "a_deleted_udp_service_leaves_no_dataplane_entry_name_or_healthy_backend",
    )
    .await;
}

/// Outcome anchor: OUT-WD-PURGE-BEFORE-RELEASE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Service, programmed in the dataplane, and the dataplane
///   refusing the first updates the purge makes (a driven-port fault)
/// When the operator deletes it
/// Then at every observation along the teardown, while the dataplane still
///      holds an entry for the VIP, the VIP allocator entry and the frontend
///      address are still held (nothing is released before the purge landed),
///  And once the failures stop the delete completes with every entry gone,
///  And describe lists the purge stage as remaining while the entry stands.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (addresses_and_listener_facts_are_released_only_after_the_dataplane_purge_landed)"
)]
async fn addresses_and_listener_facts_are_released_only_after_the_dataplane_purge_landed() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let deployed = deploy_programmed(&node, ID, &[(53, "udp")]).await;
    for _ in 0..3 {
        node.dataplane.script_update_service_failure(DataplaneError::Busy);
    }

    let accepted = node.delete(ID, false).await;
    assert_delete_accepted(
        &accepted,
        "addresses_and_listener_facts_are_released_only_after_the_dataplane_purge_landed",
    );

    let mut saw_purge_pending = false;
    let mut deleted = false;
    for _ in 0..MAX_TICKS {
        let programmed = node.dataplane_holds(deployed.vip);
        if programmed {
            assert!(
                node.vip_held(&deployed.digest).await,
                "the VIP was released while the dataplane still held an entry for it"
            );
            assert_eq!(
                node.frontend_of(ID),
                Some(deployed.frontend),
                "the frontend address was released while the dataplane still held an entry"
            );
            if let Some(lifecycle) = node.lifecycle(ID).await
                && remaining_of(&lifecycle).contains(&PURGING_SERVICE.to_owned())
            {
                saw_purge_pending = true;
            }
        }
        if node.lifecycle_state(ID).await.as_deref() == Some("deleted") {
            deleted = true;
            break;
        }
        node.tick().await;
    }
    assert!(deleted, "the delete completes once the purge failures stop");
    assert!(
        saw_purge_pending,
        "describe lists the purge stage while the dataplane holds the entry"
    );
    assert_not_served(&node, ID, &deployed).await;
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-ROUTE-REPORTED
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Service `api` and a Route `public-api` that names it,
///   declared through the production route endpoint on a node whose gateway is
///   enabled
/// When the operator deletes `api`
/// Then the delete response `routes` names the Route,
///  And once the delete completes the Route set is byte-identical to what it
///      was, and re-declaring the same Route is `unchanged` (it stays declared).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(
    expected = "workload delete route did not accept the request (a_route_naming_the_deleted_service_is_reported_and_stays_declared)"
)]
async fn a_route_naming_the_deleted_service_is_reported_and_stays_declared() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot_with(
        &dir,
        std::sync::Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
        NodeOptions { gateway_octet: Some(201) },
    )
    .await;
    node.deploy_running_service_with("api", &[(8080, "tcp")]).await;
    let route = node.submit_route("public-api", "api", 8080).await;
    assert!(
        route.ok(),
        "harness precondition: the Route is declared: {} {}",
        route.status,
        route.raw
    );
    let route_set_before = node.route_set_bytes().await.expect("the Route set row");

    let accepted = node.delete("api", false).await;
    assert_delete_accepted(
        &accepted,
        "a_route_naming_the_deleted_service_is_reported_and_stays_declared",
    );
    assert_eq!(
        super::support::delete_response_routes(&accepted, "api", false),
        vec!["public-api".to_owned()],
        "the delete response lists the Route ids that reference the workload, as `POST /v1/routes` returned them: {}",
        accepted.raw
    );

    node.tick_until_deleted("api").await;
    assert_eq!(
        node.route_set_bytes().await,
        Some(route_set_before),
        "the delete withdraws no Route: the Route set is unchanged"
    );
    let again = node.submit_route("public-api", "api", 8080).await;
    assert_eq!(
        again.text("outcome"),
        Some("unchanged"),
        "the Route is still declared: {} {}",
        again.status,
        again.raw
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-STOP-KEEPS-ADDRESSES (regression guard)
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running Service holding a VIP and a frontend address
/// When the operator stops it and then restarts it
/// Then while stopped the dataplane holds no backend for the VIP but the VIP
///      allocator entry and the frontend address stay held,
///  And after the restart the Service is Running again at the same VIP and the
///      same frontend address, programmed in the dataplane.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_and_restart_keep_the_vip_the_frontend_address_and_the_listener() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let deployed = deploy_programmed(&node, ID, &[(53, "udp")]).await;

    node.stop_until_terminated(ID).await;
    node.tick_until("the stopped Service's backend leaves the dataplane", || async {
        node.dataplane.service_backends(deployed.vip).is_none()
    })
    .await;
    node.settle(20).await;
    assert!(node.vip_held(&deployed.digest).await, "a stop releases no VIP");
    assert_eq!(
        node.frontend_of(ID),
        Some(deployed.frontend),
        "a stop releases no frontend address"
    );

    let restarted = node.restart(ID).await;
    assert!(restarted.ok(), "restart of a stopped Service: {} {}", restarted.status, restarted.raw);
    node.tick_until("the restarted Service is Running", || async {
        node.running_count(ID).await == 1
    })
    .await;
    node.tick_until("the restarted Service is programmed at its own VIP", || async {
        node.dataplane.service_backends(deployed.vip).is_some_and(|backends| !backends.is_empty())
    })
    .await;
    assert!(node.vip_held(&deployed.digest).await, "a restart keeps the VIP");
    assert_eq!(
        node.frontend_of(ID),
        Some(deployed.frontend),
        "a restart keeps the frontend address"
    );
    node.shutdown().await;
}
