//! A crash that loses the last-writer-wins race to a `Stable` row is rebuilt on
//! top of the winner, never dropped.
//!
//! The exit observer reads the allocation's current row, builds its `Failed`
//! successor at `counter + 1`, and writes it. When the reconciler's `Stable`
//! claim for the same allocation lands between that read and that write, the
//! two rows carry the same counter from the same writer, the store keeps the
//! first and rejects the second, and the one-shot exit would be lost: the
//! allocation stays `Running` with its VMM gone and nothing ever restarts it.
//!
//! The interleaving is forced at the observation store port, not timed: the
//! store the observer writes through lands the competing `Stable` row exactly
//! once, immediately before it forwards the observer's `Failed` write. The
//! crash itself arrives through the production exit-event port, and the
//! replacement is placed by the production reconciler.

#![allow(
    clippy::doc_markdown,
    reason = "the required CONTRACT_SHAPE line is an exact repository token"
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use overdrive_control_plane::reconciler_runtime::{
    ReconcilerRuntime, run_convergence_tick_with_guest_network_provisioner_for_test,
};
use overdrive_control_plane::worker::exit_observer;
use overdrive_control_plane::{AppState, noop_heartbeat, workload_lifecycle};
use overdrive_core::aggregate::{DriverInput, ResourcesInput, Service, WorkloadIntent};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{AllocationId, NodeId};
use overdrive_core::reconcilers::TargetResource;
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::{Driver, DriverType, ExitKind};
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRow, AllocState, AllocStatusRow, LagAwareSubscription,
    LogicalTimestamp, NodeHealthRow, ObservationStore, ObservationStoreError, ObservationWrite,
    ServiceBackendRow, TransitionSource, WorkloadSvidIssueStatusRowV1,
};
use overdrive_core::transition_reason::{ProbeWitness, TerminalCondition, TransitionReason};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

/// Delegates every method to the node's own store. When armed, the first
/// `Failed` row offered by a driver-sourced writer is preceded by one
/// reconciler-sourced `Stable` row at the next counter of the same writer: the
/// row the reconciler's first tick after `Running` writes.
struct StableWinsTheRace {
    inner: Arc<dyn ObservationStore>,
    armed: AtomicBool,
    landed: AtomicBool,
}

impl StableWinsTheRace {
    fn over(inner: Arc<dyn ObservationStore>) -> Arc<Self> {
        Arc::new(Self { inner, armed: AtomicBool::new(false), landed: AtomicBool::new(false) })
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn stable_row_landed(&self) -> bool {
        self.landed.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl ObservationStore for StableWinsTheRace {
    async fn write_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        if current.state == AllocState::Failed
            && matches!(source, TransitionSource::Driver(_))
            && self.armed.swap(false, Ordering::SeqCst)
        {
            let winner = self
                .inner
                .alloc_status_row(&current.alloc_id)
                .await?
                .expect("the observer writes a successor of an existing row");
            let mut stable = winner.clone();
            stable.updated_at =
                LogicalTimestamp::dominating(0, winner.node_id.clone(), Some(&winner.updated_at));
            stable.terminal = Some(TerminalCondition::Stable {
                settled_in_ms: 0,
                witness: ProbeWitness {
                    probe_idx: 0,
                    role: "startup".to_owned(),
                    mechanic_summary: "none (opted out)".to_owned(),
                },
            });
            let accepted =
                self.inner.write_alloc_lifecycle(stable, TransitionSource::Reconciler).await?;
            assert!(accepted.is_some(), "the competing Stable row must be the accepted winner");
            self.landed.store(true, Ordering::SeqCst);
        }
        self.inner.write_alloc_lifecycle(current, source).await
    }

    async fn write(&self, row: ObservationWrite) -> Result<(), ObservationStoreError> {
        self.inner.write(row).await
    }

    async fn public_certified_key_status_row(
        &self,
        id: &overdrive_core::public_ingress::PublicCertifiedKeyId,
    ) -> Result<
        Option<overdrive_core::public_ingress::PublicCertifiedKeyStatusRowV1>,
        ObservationStoreError,
    > {
        self.inner.public_certified_key_status_row(id).await
    }

    async fn gateway_application_status_row(
        &self,
        node_id: &NodeId,
    ) -> Result<
        Option<overdrive_core::public_ingress::GatewayApplicationStatusRowV1>,
        ObservationStoreError,
    > {
        self.inner.gateway_application_status_row(node_id).await
    }

    async fn record_workload_svid_issue_failure(
        &self,
        alloc_id: &AllocationId,
        node_id: &NodeId,
        failure: overdrive_core::ca::issue_failure::SvidIssueFailure,
    ) -> Result<(), ObservationStoreError> {
        self.inner.record_workload_svid_issue_failure(alloc_id, node_id, failure).await
    }

    async fn workload_svid_issue_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<WorkloadSvidIssueStatusRowV1>, ObservationStoreError> {
        self.inner.workload_svid_issue_status_row(alloc_id).await
    }

    async fn alloc_lifecycle_occurrences(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        self.inner.alloc_lifecycle_occurrences(alloc_id).await
    }

    async fn workload_terminations(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<
        Vec<overdrive_core::termination_history::TerminationRecord>,
        overdrive_core::traits::observation_store::ObservationStoreError,
    > {
        self.inner.workload_terminations(workload_id, incarnation).await
    }

    async fn workload_placement_refusals(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<
        overdrive_core::termination_history::PlacementRefusalHistory,
        overdrive_core::traits::observation_store::ObservationStoreError,
    > {
        self.inner.workload_placement_refusals(workload_id, incarnation).await
    }

    async fn record_placement_refusal(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
        node_id: &overdrive_core::id::NodeId,
        cause: overdrive_core::termination_history::PlacementRefusalCause,
        refused_at: overdrive_core::UnixInstant,
    ) -> ::core::result::Result<(), overdrive_core::traits::observation_store::ObservationStoreError>
    {
        self.inner
            .record_placement_refusal(workload_id, incarnation, node_id, cause, refused_at)
            .await
    }

    async fn retire_workload_history(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        below: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<(), overdrive_core::traits::observation_store::ObservationStoreError>
    {
        self.inner.retire_workload_history(workload_id, below).await
    }

    async fn subscribe_all_events(&self) -> Result<LagAwareSubscription, ObservationStoreError> {
        self.inner.subscribe_all_events().await
    }

    async fn all_service_backends_rows(
        &self,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.all_service_backends_rows().await
    }

    async fn alloc_status_rows(&self) -> Result<Vec<AllocStatusRow>, ObservationStoreError> {
        self.inner.alloc_status_rows().await
    }

    async fn alloc_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<AllocStatusRow>, ObservationStoreError> {
        self.inner.alloc_status_row(alloc_id).await
    }

    async fn node_health_rows(&self) -> Result<Vec<NodeHealthRow>, ObservationStoreError> {
        self.inner.node_health_rows().await
    }

    async fn issued_certificate_rows(
        &self,
    ) -> Result<
        Vec<overdrive_core::ca::issued_certificate_row::IssuedCertificateRow>,
        ObservationStoreError,
    > {
        self.inner.issued_certificate_rows().await
    }

    async fn next_issuance_ordinal(
        &self,
    ) -> Result<overdrive_core::id::IssuanceOrdinal, ObservationStoreError> {
        self.inner.next_issuance_ordinal().await
    }

    async fn write_probe_result(
        &self,
        row: overdrive_core::observation::ProbeResultRow,
    ) -> Result<(), ObservationStoreError> {
        self.inner.write_probe_result(row).await
    }

    async fn list_probe_results_for_alloc(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<overdrive_core::observation::ProbeResultRow>, ObservationStoreError> {
        self.inner.list_probe_results_for_alloc(alloc_id).await
    }

    async fn workflow_terminal_rows(
        &self,
    ) -> Result<
        Vec<(overdrive_core::id::CorrelationKey, overdrive_core::workflow::WorkflowStatus)>,
        ObservationStoreError,
    > {
        self.inner.workflow_terminal_rows().await
    }

    async fn workflow_signal(
        &self,
        key: &overdrive_core::workflow::SignalKey,
    ) -> Result<Option<overdrive_core::workflow::SignalValue>, ObservationStoreError> {
        self.inner.workflow_signal(key).await
    }

    async fn service_backends_rows(
        &self,
        service_id: &overdrive_core::id::ServiceId,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.service_backends_rows(service_id).await
    }
}

/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_crash_that_loses_the_write_race_to_a_stable_row_is_still_failed_and_replaced() {
    let tmp = TempDir::new().expect("tempdir");
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime");
    runtime.register(noop_heartbeat()).await.expect("register noop");
    runtime.register(workload_lifecycle()).await.expect("register workload-lifecycle");

    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("open store"));
    let race = StableWinsTheRace::over(Arc::new(SimObservationStore::single_peer(
        NodeId::new("local").expect("node id"),
    )));
    let obs: Arc<dyn ObservationStore> = race.clone();
    let sim_clock = Arc::new(SimClock::new());
    let driver_concrete = Arc::new(SimDriver::with_clock(DriverType::Vm, sim_clock.clone()));
    let driver: Arc<dyn Driver> = driver_concrete.clone();

    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let (seam_owner, seam_gate, _seam_supervisor) =
        crate::integration::vm_dispatch::converged_owner_and_open_gate().await;
    let state = AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        driver,
        Arc::new(overdrive_host::SystemClock),
        Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
        Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(0),
        ))),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        overdrive_core::id::NodeId::new("writer-1").unwrap(),
        allocator,
        overdrive_control_plane::test_empty_listener_facts(),
        std::net::Ipv4Addr::LOCALHOST,
        crate::integration::serve_ports::worker(),
        seam_owner.clone(),
        seam_gate.clone(),
        crate::integration::serve_ports::pool(),
        false,
    );
    crate::integration::vm_dispatch::start_shared_mtls_owner(&state).await;

    let _exit_observer = exit_observer::spawn(
        state.obs.clone(),
        state.drivers.get(DriverType::Vm).cloned().expect("registry has a VM entry"),
        state.lifecycle_events.clone(),
        state.clock.clone(),
    );

    let service = Service::from_submit(ServiceSpecInput {
        id: "lostrace".to_string(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/sleep".to_string(),
            args: vec!["3600".to_string()],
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
    declare_workload(&*state.store, &WorkloadIntent::Service(service)).await;

    let target = TargetResource::new("workload/lostrace").expect("valid target");
    let workload_lifecycle_name =
        overdrive_core::reconcilers::ReconcilerName::new("workload-lifecycle")
            .expect("workload-lifecycle reconciler name");
    let start = Instant::now();
    let deadline = start + Duration::from_secs(120);

    // The allocation reaches Running through the production reconciler.
    let mut tick_n = 0_u64;
    let mut running: Option<AllocStatusRow> = None;
    while tick_n < 30 && running.is_none() {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &state,
            &workload_lifecycle_name,
            &target,
            start + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            seam_owner.as_ref(),
        )
        .await
        .expect("tick");
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        running = state
            .obs
            .alloc_status_rows()
            .await
            .expect("read rows")
            .into_iter()
            .find(|r| r.state == AllocState::Running);
        tick_n += 1;
    }
    let prior = running.expect("the allocation must reach Running before the crash");

    // The crash arrives through the exit-event port; the Stable row wins the
    // race against the observer's write.
    race.arm();
    driver_concrete.inject_exit_after(
        &prior.alloc_id,
        Duration::ZERO,
        ExitKind::Crashed { exit_code: None, signal: Some(9) },
    );
    tokio::task::yield_now().await;
    sim_clock.tick(Duration::ZERO);
    tokio::task::yield_now().await;

    let crash_deadline = Instant::now() + Duration::from_secs(20);
    let crash_row = loop {
        if let Some(row) =
            state.obs.alloc_status_row(&prior.alloc_id).await.expect("read predecessor row")
            && row.state == AllocState::Failed
        {
            break row;
        }
        assert!(
            Instant::now() < crash_deadline,
            "the crash lost the write race to a Stable row and was dropped: the allocation is \
             still {:?} with its VMM gone",
            state.obs.alloc_status_row(&prior.alloc_id).await.expect("re-read").map(|r| r.state),
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(race.stable_row_landed(), "the Stable row must have won the race before the crash row");
    assert!(
        matches!(crash_row.reason, Some(TransitionReason::WorkloadCrashedImmediately { .. })),
        "the exit is recorded as a crash: {:?}",
        crash_row.reason,
    );
    assert!(
        crash_row.updated_at.counter > prior.updated_at.counter.saturating_add(1),
        "the crash row is rebuilt above the Stable winner: crash counter {} vs prior {}",
        crash_row.updated_at.counter,
        prior.updated_at.counter,
    );

    // Production places the replacement under a fresh allocation id.
    let mut replaced = false;
    while tick_n < 150 && !replaced {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &state,
            &workload_lifecycle_name,
            &target,
            start + Duration::from_millis(tick_n.saturating_mul(100)),
            tick_n,
            deadline,
            seam_owner.as_ref(),
        )
        .await
        .expect("tick");
        tokio::time::sleep(Duration::from_millis(20)).await;
        replaced = state.obs.alloc_status_rows().await.expect("read rows").iter().any(|r| {
            r.state == AllocState::Running
                && r.workload_id == prior.workload_id
                && r.ordinal > prior.ordinal
        });
        tick_n += 1;
    }
    assert!(replaced, "the crashed allocation is replaced by a Running successor");
}
