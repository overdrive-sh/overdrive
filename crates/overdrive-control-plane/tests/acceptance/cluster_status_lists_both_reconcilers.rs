//! Step 02-02 / Slice 3A.2 scenario 3.14 — `cluster status` enumerates
//! both `noop-heartbeat` AND `workload-lifecycle` reconcilers from the
//! runtime registry.
//!
//! Default-lane (in-process server fixture). The test enters via the
//! `cluster_status` axum handler against an `AppState` whose runtime
//! has both reconcilers registered, and asserts the rendered
//! `ClusterStatus.reconcilers` Vec contains both names in canonical
//! Ord order (`BTreeMap` iteration).
//!
//! This is the walking-skeleton driver for 02-02: until the runtime
//! boot path actually registers `WorkloadLifecycle`, the test fails because
//! the rendered list contains only `noop-heartbeat`.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use overdrive_control_plane::api::ClusterStatus;
use overdrive_control_plane::handlers::cluster_status;
use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
use overdrive_control_plane::{AppState, noop_heartbeat, workload_lifecycle};
use overdrive_core::id::NodeId;
use overdrive_core::traits::driver::DriverType;
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use tempfile::TempDir;

use overdrive_testing::placement;

placement!(host_pure);

async fn build_app_state(tmp: &TempDir) -> AppState {
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime::new");
    runtime.register(noop_heartbeat()).await.expect("register noop-heartbeat");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("LocalIntentStore::open"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("NodeId")));
    let driver: Arc<dyn overdrive_core::traits::driver::Driver> =
        Arc::new(SimDriver::new(DriverType::Vm));
    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        driver,
        Arc::new(SimClock::new()),
        Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
        Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(0),
        ))),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        overdrive_core::id::NodeId::new("writer-1").unwrap(),
        allocator,
        overdrive_control_plane::test_empty_listener_facts(),
        std::net::Ipv4Addr::LOCALHOST,
        crate::acceptance::serve_ports::worker(),
        crate::acceptance::serve_ports::owner(),
        crate::acceptance::serve_ports::exec_gate(),
        crate::acceptance::serve_ports::pool(),
        false,
    )
}

#[tokio::test]
async fn cluster_status_renders_workload_lifecycle_alongside_noop_heartbeat() {
    let tmp = TempDir::new().expect("tmpdir");
    let state = build_app_state(&tmp).await;

    let Json(body): Json<ClusterStatus> =
        cluster_status(State(state)).await.expect("cluster_status handler ok");

    // BTreeMap iteration → canonical Ord order — `noop-heartbeat` < `workload-lifecycle`
    // alphabetically.
    assert_eq!(
        body.reconcilers,
        vec!["noop-heartbeat".to_string(), "workload-lifecycle".to_string()],
        "cluster status must enumerate both registered reconcilers in canonical order"
    );
}
