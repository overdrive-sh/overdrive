//! Step 02-03 / Slice 3A.3 scenario 3.8 — backoff exhaustion.
//!
//! Drives the runtime convergence tick loop against a `SimDriver` that
//! force-fails every `Driver::start` call. After M+1 ticks, the
//! `WorkloadLifecycle` reconciler must STOP emitting `RestartAllocation`
//! actions for the persistently-failing alloc — the alloc state stays
//! Terminated (Phase 1's `Failed`-equivalent) and `Driver::start` is
//! NOT invoked again past the configured ceiling.
//!
//! Default-lane (in-memory). Enters via the runtime tick loop's public
//! API (`run_convergence_tick`) and asserts at the `ObservationStore`
//! boundary. Port-to-port: no internal class is touched by the test
//! harness; the `SimDriver` is the driven-port boundary fixture.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
use overdrive_control_plane::{AppState, noop_heartbeat, workload_lifecycle};
use overdrive_core::aggregate::{DriverInput, ResourcesInput, Service, WorkloadIntent};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::id::{NodeId, WorkloadId};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverType,
    EndObservation, LaunchSupersession, Resources,
};
use overdrive_core::traits::observation_store::{AllocState, ObservationStore};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use tempfile::TempDir;

use overdrive_testing::placement;

placement!(host_pure);

/// SimDriver-shaped driver that records every `Driver::start` call and
/// rejects every one with `StartRejected`. Used by the backoff
/// exhaustion test to count how many start attempts the convergence
/// loop made.
struct AlwaysFailDriver {
    start_count: Arc<Mutex<u32>>,
}

impl AlwaysFailDriver {
    fn new() -> Self {
        Self { start_count: Arc::new(Mutex::new(0)) }
    }

    fn count_handle(&self) -> Arc<Mutex<u32>> {
        Arc::clone(&self.start_count)
    }
}

#[async_trait]
impl Driver for AlwaysFailDriver {
    async fn await_end_observed(&self, _handle: &AllocationHandle) -> EndObservation {
        std::future::pending::<EndObservation>().await
    }

    fn r#type(&self) -> DriverType {
        DriverType::Vm
    }

    async fn start(
        &self,
        _spec: &AllocationSpec,
        _supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        {
            let mut n = self.start_count.lock().expect("mutex");
            *n = n.saturating_add(1);
        }
        Err(DriverError::StartRejected {
            failure: overdrive_core::traits::driver::DriverStartFailure {
                class: overdrive_core::traits::driver::DriverStartClass::Unclassified {
                    driver: DriverType::Vm,
                },
                detail: "deliberate failure injection for backoff test".to_string(),
            },
        })
    }

    async fn stop(&self, _handle: &AllocationHandle) -> Result<(), DriverError> {
        Ok(())
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        Err(DriverError::NotFound { alloc: handle.alloc.clone() })
    }

    async fn resize(
        &self,
        _handle: &AllocationHandle,
        _resources: Resources,
    ) -> Result<(), DriverError> {
        Ok(())
    }
}

async fn build_state_with_driver(tmp: &TempDir, driver: Arc<dyn Driver>) -> AppState {
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime::new");
    runtime.register(noop_heartbeat()).await.expect("register noop-heartbeat");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("open store"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("node id")));

    // Phase 1 single-node: the runtime tick loop's `hydrate_desired`
    // injects a hardcoded baseline `local` node with abundant capacity.
    // Tests do not seed node-registration intent — that would invert
    // the dependency direction.

    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let guest_owner = crate::acceptance::serve_ports::owner();
    overdrive_control_plane::guest_network::SharedGuestNetworkOwner::converge_shared(
        guest_owner.as_ref(),
    )
    .await
    .expect("the fixture's shared guest-network owner is converged");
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
        guest_owner,
        crate::acceptance::serve_ports::exec_gate(),
        crate::acceptance::serve_ports::pool(),
        false,
    )
}

#[tokio::test]
async fn repeatedly_crashing_workload_exhausts_backoff_and_stops_retrying() {
    use overdrive_control_plane::reconciler_runtime::run_convergence_tick;

    let tmp = TempDir::new().expect("tempdir");
    let driver = Arc::new(AlwaysFailDriver::new());
    let count_handle = driver.count_handle();
    let driver_dyn: Arc<dyn Driver> = driver.clone();
    let state = build_state_with_driver(&tmp, driver_dyn).await;

    // Submit a 1-replica service. The submit goes through the IntentStore
    // directly (the test does not need the HTTP boundary here).
    let service = Service::from_submit(ServiceSpecInput {
        id: "payments".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_string() }],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    })
    .expect("valid service spec");
    declare_workload(&*state.store, &WorkloadIntent::Service(service.clone())).await;

    // Drive the convergence tick loop M+1 times. The current ceiling
    // is 5 attempts (per `WorkloadLifecycle::reconcile`'s
    // `RESTART_BACKOFF_CEILING`). At tick 6 the reconciler must
    // recognise the ceiling and emit no further StartAllocation.
    //
    // We use a target tick budget large enough to comfortably exceed
    // the ceiling; the assertion later pins the exact upper bound.
    let target = WorkloadId::new("payments").expect("valid job id");
    let target_resource =
        overdrive_core::reconcilers::TargetResource::new(&format!("workload/{target}"))
            .expect("valid target");
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle")
            .expect("workload-lifecycle reconciler name");
    let now = Instant::now();
    let deadline = now + Duration::from_secs(60);
    for tick_n in 0..20_u64 {
        run_convergence_tick(
            &state,
            &workload_lifecycle_name,
            &target_resource,
            now + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
        )
        .await
        .expect("tick");
    }

    // Assert: the alloc landed in Terminated state (Phase 1's
    // Failed-equivalent) and Driver::start was called at most
    // `RESTART_BACKOFF_CEILING + 1` times — once for the initial
    // start, and at most ceiling-many restarts before exhaustion.
    let rows = state.obs.alloc_status_rows().await.expect("read alloc rows");
    let payments_rows: Vec<_> = rows.iter().filter(|r| r.workload_id == target).collect();
    assert!(!payments_rows.is_empty(), "alloc rows must exist for the submitted job");

    let final_count = *count_handle.lock().expect("mutex");
    assert!(
        final_count <= 6,
        "Driver::start must stop being invoked once backoff is exhausted; got {final_count} starts"
    );
    assert!(final_count >= 1, "Driver::start must be invoked at least once; got {final_count}");

    // Every alloc row for this job must be Failed (no Running). Per
    // ADR-0032 §5 + slice 02 step 02-01 the action shim writes
    // `AllocState::Failed` (not `Terminated`) on driver
    // `StartRejected` — distinguishes operator-stop from driver-
    // could-not-start.
    for row in &payments_rows {
        assert_eq!(
            row.state,
            AllocState::Failed,
            "all-failed allocs must converge to Failed; got {row:?}"
        );
    }
}
