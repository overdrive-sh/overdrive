//! The exit observer's degraded escalation names the workload of the allocation's own row.
//!
//! When the observer cannot write an allocation's exit row it escalates through a degraded
//! `LifecycleEvent` so a `submit --watch` subscriber sees the failure instead of an allocation
//! silently stuck `Running`. The event must name the workload the allocation belongs to, read
//! from the allocation's row, because allocation ids are opaque (`alloc-` plus 32 lowercase hex)
//! and nothing parses a workload out of one. When that row cannot be read, the event carries the
//! `unknown-job` sentinel with `from = Pending`, which the streaming handlers drop for every real
//! workload.
//!
//! The faults enter through the existing driven port, a delegating observation store: it refuses
//! the exit row's write and then answers the observer's follow-up row read as scripted. The crash
//! arrives through the production exit-event port of the driver.
//!
//! Allocation ids in this file are opaque literals whose text carries no `-<N>` suffix. The
//! workload of such an allocation is recoverable only from its row.
//!
//! CONTRACT_SHAPE: bounded-change.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use std::io;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::StreamExt as _;
use overdrive_control_plane::AppState;
use overdrive_control_plane::action_shim::LifecycleEvent;
use overdrive_control_plane::api::{AllocStateWire, IdempotencyOutcome};
use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
use overdrive_control_plane::streaming::{build_workload_accepted, build_workload_stream};
use overdrive_control_plane::worker::exit_observer;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{AllocationId, NodeId, SpiffeId, WorkloadId};
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, Driver, DriverPayload, DriverType, ExitKind, Resources,
    VmPayload,
};
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRow, AllocState, AllocStatusRow, LagAwareSubscription,
    LogicalTimestamp, NodeHealthRow, ObservationStore, ObservationStoreError, ObservationWrite,
    ServiceBackendRow, TransitionSource, WorkloadSvidIssueStatusRowV1,
};
use overdrive_core::transition_reason::TransitionReason;
use overdrive_sim::adapters::SimLaunchSupersession;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::placement;
use tempfile::TempDir;

placement!(host_pure);

/// An allocation id with no `-<N>` suffix: the workload cannot be read out of its text.
const OPAQUE_ALLOC: &str = "alloc-0123456789abcdef0123456789abcdef";
/// The workload the opaque allocation's row names.
const ROW_WORKLOAD: &str = "payments-v2";
/// A different workload whose submit is being watched.
const WATCHED_WORKLOAD: &str = "watched-job";
/// The sentinel workload id of an escalation whose row could not be read.
const UNKNOWN_WORKLOAD: &str = "unknown-job";

fn node() -> NodeId {
    NodeId::from_str("node-a").expect("node id")
}

/// How the observer's row read answers after its exit write was refused.
#[derive(Clone, Copy)]
enum ReadAfterRefusedWrite {
    /// The row is readable, as a store that refused one write is.
    Readable,
    /// The store answers that the allocation has no row.
    NoRow,
    /// The read fails.
    Failing,
}

/// Delegates to the node's own store. Once armed, the first allocation lifecycle write is refused
/// with a non-retryable error; every later read of an allocation row answers as scripted.
struct EscalationFaultStore {
    inner: Arc<dyn ObservationStore>,
    refuse_next_lifecycle_write: AtomicBool,
    write_refused: AtomicBool,
    read_after_refusal: ReadAfterRefusedWrite,
}

impl EscalationFaultStore {
    fn over(
        inner: Arc<dyn ObservationStore>,
        read_after_refusal: ReadAfterRefusedWrite,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner,
            refuse_next_lifecycle_write: AtomicBool::new(false),
            write_refused: AtomicBool::new(false),
            read_after_refusal,
        })
    }

    fn arm(&self) {
        self.refuse_next_lifecycle_write.store(true, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl ObservationStore for EscalationFaultStore {
    async fn write_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        if self.refuse_next_lifecycle_write.swap(false, Ordering::SeqCst) {
            self.write_refused.store(true, Ordering::SeqCst);
            return Err(ObservationStoreError::Io(io::Error::from(
                io::ErrorKind::PermissionDenied,
            )));
        }
        self.inner.write_alloc_lifecycle(current, source).await
    }

    async fn alloc_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<AllocStatusRow>, ObservationStoreError> {
        if !self.write_refused.load(Ordering::SeqCst) {
            return self.inner.alloc_status_row(alloc_id).await;
        }
        match self.read_after_refusal {
            ReadAfterRefusedWrite::Readable => self.inner.alloc_status_row(alloc_id).await,
            ReadAfterRefusedWrite::NoRow => Ok(None),
            ReadAfterRefusedWrite::Failing => {
                Err(ObservationStoreError::Io(io::Error::from(io::ErrorKind::PermissionDenied)))
            }
        }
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

fn vm_spec(alloc: &AllocationId) -> AllocationSpec {
    AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: alloc.clone(),
        identity: SpiffeId::from_str("spiffe://overdrive.local/test/escalation")
            .expect("valid SpiffeId"),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/bin/true".to_owned(),
            args: vec![],
            kernel: std::path::PathBuf::from("/kernel"),
            rootfs: std::path::PathBuf::from("/rootfs"),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(32 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        transport: None,
    }
}

/// A running opaque allocation of `ROW_WORKLOAD` whose exit the observer is watching, over a store
/// that refuses the exit write.
struct Rig {
    _tmp: TempDir,
    state: AppState,
    store: Arc<EscalationFaultStore>,
    driver: Arc<SimDriver>,
    clock: Arc<SimClock>,
    handle: AllocationHandle,
}

impl Rig {
    async fn new(read_after_refusal: ReadAfterRefusedWrite) -> Self {
        let tmp = TempDir::new().expect("tmpdir");
        let runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
            tmp.path(),
            std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
        )
        .expect("runtime");
        let store_path = tmp.path().join("intent.redb");
        let intent = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
        let store = EscalationFaultStore::over(
            Arc::new(SimObservationStore::single_peer(node())),
            read_after_refusal,
        );
        let clock = Arc::new(SimClock::new());
        let driver = Arc::new(SimDriver::with_clock(DriverType::Vm, clock.clone()));
        let driver_port: Arc<dyn Driver> = driver.clone();
        let allocator = overdrive_control_plane::test_default_allocator(
            Arc::clone(&intent) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
        );
        let state = AppState::new(
            intent,
            store_path,
            store.clone(),
            Arc::new(runtime),
            driver_port.clone(),
            clock.clone(),
            Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
            Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
                overdrive_sim::adapters::entropy::SimEntropy::new(0),
            ))),
            Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
            NodeId::new("writer-1").expect("node id"),
            allocator,
            overdrive_control_plane::test_empty_listener_facts(),
            std::net::Ipv4Addr::LOCALHOST,
            crate::acceptance::serve_ports::worker(),
            crate::acceptance::serve_ports::owner(),
            crate::acceptance::serve_ports::exec_gate(),
            crate::acceptance::serve_ports::pool(),
            false,
        );
        exit_observer::spawn(
            state.obs.clone(),
            driver_port,
            state.lifecycle_events.clone(),
            clock.clone(),
        );

        let alloc = AllocationId::new(OPAQUE_ALLOC).expect("opaque allocation id");
        let row = AllocStatusRow {
            alloc_id: alloc.clone(),
            workload_id: WorkloadId::new(ROW_WORKLOAD).expect("workload id"),
            node_id: node(),
            state: AllocState::Running,
            updated_at: LogicalTimestamp { counter: 1, writer: node() },
            reason: Some(TransitionReason::Started),
            detail: None,
            terminal: None,
            stderr_tail: None,
            kind: WorkloadKind::Service,
            listeners: Vec::new(),
            started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
            workload_addr: None,
            last_terminated: None,
            restart_count: 0,
            ordinal: overdrive_core::id::AllocationOrdinal::first(),
        };
        state
            .obs
            .write_alloc_lifecycle(row, TransitionSource::Reconciler)
            .await
            .expect("the running row is written before any fault is armed");
        let handle = driver
            .start(&vm_spec(&alloc), &SimLaunchSupersession::new())
            .await
            .expect("the driver starts the allocation");
        Self { _tmp: tmp, state, store, driver, clock, handle }
    }

    /// The allocation crashes while the store refuses the exit row; returns the event the
    /// observer escalates with.
    async fn crash_while_the_exit_write_is_refused(&self) -> LifecycleEvent {
        let mut events = self.state.lifecycle_events.subscribe();
        self.store.arm();
        self.driver.inject_exit_after(
            &self.handle.alloc,
            Duration::ZERO,
            ExitKind::Crashed { exit_code: Some(1), signal: None },
        );
        self.driver.release_for_exit_emission(&self.handle).await;
        tokio::task::yield_now().await;
        self.clock.tick(Duration::ZERO);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let event = events.recv().await.expect("the lifecycle bus stays open");
                if event.alloc_id == self.handle.alloc {
                    return event;
                }
            }
        })
        .await
        .expect("a refused exit write must escalate through a degraded lifecycle event")
    }
}

fn assert_degraded_failure(event: &LifecycleEvent) {
    assert_eq!(event.to, AllocStateWire::Failed, "the escalation reports the allocation failed");
    assert!(
        matches!(event.reason, TransitionReason::DriverInternalError { .. }),
        "the escalation carries a driver-internal-error reason: {:?}",
        event.reason,
    );
}

/// A refused exit write over a readable row escalates under the workload the row names, even
/// though the allocation id says nothing about its workload.
#[tokio::test]
async fn a_refused_exit_write_over_a_readable_row_escalates_under_the_rows_workload() {
    let rig = Rig::new(ReadAfterRefusedWrite::Readable).await;

    let event = rig.crash_while_the_exit_write_is_refused().await;

    assert_degraded_failure(&event);
    assert_eq!(event.from, AllocStateWire::Running, "the escalation starts from the row's state");
    assert_eq!(
        event.workload_id.as_str(),
        ROW_WORKLOAD,
        "the degraded event must name the workload of the allocation's own row",
    );
}

/// A watcher of one real workload, subscribed before the crash.
struct Watcher {
    lines: tokio::sync::mpsc::UnboundedReceiver<String>,
}

impl Watcher {
    async fn subscribe(state: &AppState) -> Self {
        let head = crate::acceptance::declared_workload::floor_zero_head();
        let accepted = build_workload_accepted(
            "digest".to_owned(),
            format!("workloads/{WATCHED_WORKLOAD}"),
            IdempotencyOutcome::Inserted,
        );
        let stream = build_workload_stream(
            state.clone(),
            WorkloadId::new(WATCHED_WORKLOAD).expect("workload id"),
            head,
            accepted,
        );
        let (tx, lines) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut stream = Box::pin(stream);
            while let Some(item) = stream.next().await {
                let line = item.expect("the stream carries no error");
                if tx.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                    return;
                }
            }
        });
        let mut watcher = Self { lines };
        let accepted = watcher.next_line().await;
        assert!(
            accepted.contains("accepted"),
            "the watched stream opens with accepted: {accepted}"
        );
        // The stream subscribes to the lifecycle bus after its first line.
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        watcher
    }

    async fn next_line(&mut self) -> String {
        tokio::time::timeout(Duration::from_secs(10), self.lines.recv())
            .await
            .expect("the watched stream stays live")
            .expect("the watched stream stays open")
    }

    /// Whether the stream has produced a line since the last read, after letting it drain.
    async fn has_pending_line(&mut self) -> bool {
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        self.lines.try_recv().is_ok()
    }
}

/// The escalation of an allocation whose row cannot be read names no real workload, so a watcher
/// of a real workload never receives it; the same watcher still receives its own workload's
/// events.
async fn escalation_without_a_row_reaches_no_real_workload(read: ReadAfterRefusedWrite) {
    let rig = Rig::new(read).await;
    let mut watcher = Watcher::subscribe(&rig.state).await;

    let event = rig.crash_while_the_exit_write_is_refused().await;

    assert_degraded_failure(&event);
    assert_eq!(
        event.workload_id.as_str(),
        UNKNOWN_WORKLOAD,
        "an escalation whose row cannot be read carries the unknown-job sentinel",
    );
    assert_eq!(
        event.from,
        AllocStateWire::Pending,
        "an escalation whose row cannot be read starts from Pending",
    );
    assert!(
        !watcher.has_pending_line().await,
        "a watcher of a real workload must not receive the sentinel escalation",
    );

    let control = LifecycleEvent {
        alloc_id: AllocationId::new("alloc-fedcba9876543210fedcba9876543210")
            .expect("opaque allocation id"),
        workload_id: WorkloadId::new(WATCHED_WORKLOAD).expect("workload id"),
        from: AllocStateWire::Pending,
        to: AllocStateWire::Running,
        reason: TransitionReason::Started,
        detail: None,
        source: overdrive_control_plane::api::TransitionSource::Reconciler,
        at: "1@writer-1".to_owned(),
        terminal: None,
    };
    rig.state.lifecycle_events.send(control).expect("the watcher is subscribed");
    let line = watcher.next_line().await;
    assert!(line.contains("running"), "the watcher still receives its own workload: {line}");
}

#[tokio::test]
async fn a_refused_exit_write_over_an_absent_row_escalates_under_the_unknown_job_sentinel() {
    escalation_without_a_row_reaches_no_real_workload(ReadAfterRefusedWrite::NoRow).await;
}

#[tokio::test]
async fn a_refused_exit_write_and_a_failing_row_read_escalate_under_the_unknown_job_sentinel() {
    escalation_without_a_row_reaches_no_real_workload(ReadAfterRefusedWrite::Failing).await;
}
