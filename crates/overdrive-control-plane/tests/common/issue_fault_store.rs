//! A delegating `ObservationStore` whose faults are scoped to one write or one
//! read, every other method delegating to the node's own store, and which
//! counts the two status point reads the status handler can issue.
//!
//! The faults enter through the existing driven port (the observation store the
//! composition was built over), never through a production seam:
//!
//! * `fail_issued_certificate_writes` fails only the `issued_certificates`
//!   audit write, so a status or failure-record write still succeeds (the
//!   `Audit` stimulus);
//! * `fail_failure_record` fails only the workload failure-record operation
//!   (the unrecorded arm);
//! * `fail_issue_status_reads` fails only the workload failure-row point read;
//! * `fail_gateway_status_writes` / `fail_gateway_status_reads` fail only the
//!   gateway status row write / point read; `fail_certified_key_status_reads`
//!   fails only the certified-key status point read;
//! * `fail_probe_reads` fails only `list_probe_results_for_alloc`, and
//!   `probe_reads` records every allocation whose probe rows were read (so a
//!   test can count the probe-row reads one hydration performs);
//! * `fail_next_pending_row_write` fails only the next `Pending` allocation-row write, once (the
//!   lost-dispatch stimulus: the successor's id was issued and persisted in the View, its first row
//!   never reached the store);
//! * `fail_next_lifecycle_write_of` fails only the next allocation-row write of a row in the named
//!   state, once (the lost-end stimulus: the launch's `Running` or terminal write never reached the
//!   store, its `Pending` row stands);
//! * `park_next_lifecycle_write_where` parks the next allocation-row write that matches a
//!   predicate at the port, after the writer's own read and before the store sees the write, until
//!   the test releases it, and records what the store answered (the late-writer stimulus: a writer
//!   that read a row before a retirement and writes after it);
//! * `fail_retire_workload_history` fails every history reclamation and `retire_calls` records each
//!   one offered (the completion executor's and the boot step's reclaim);
//! * `fail_terminal_writes_for` fails every terminal allocation-row write of the named allocations
//!   (a store that is down for one writer's row) and counts each refused write; `record_into` appends
//!   `row:<alloc>:<state>` to a shared ledger for every terminal write the store accepts, so a test
//!   can order the row against the other components' entries (the driver's hook and release, the
//!   intent store's clear);
//! * `status_point_read_count` counts the two point reads
//!   `GET /v1/gateway/status` can issue (nothing else, so concurrent
//!   reconciler or interest-router reads never perturb it);
//!   `gateway_status_writes` keeps every gateway status row offered to
//!   `write`, accepted or refused.
//!
//! `#[path]`-included by each test binary that needs it.

#![allow(dead_code, reason = "each including test binary uses a subset of the faults")]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use overdrive_core::ca::issue_failure::SvidIssueFailure;
use overdrive_core::id::{AllocationId, IncarnationId, NodeId, ServiceId, WorkloadId};
use overdrive_core::public_ingress::{
    GatewayApplicationStatusRowV1, PublicCertifiedKeyId, PublicCertifiedKeyStatusRowV1,
};
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRow, AllocState, AllocStatusRow, LagAwareSubscription, NodeHealthRow,
    ObservationStore, ObservationStoreError, ObservationWrite, ServiceBackendRow, TransitionSource,
    WorkloadSvidIssueStatusRowV1,
};

/// The text every injected fault carries; no operator surface may contain it.
pub const ISSUE_FAULT_MARKER: &str = "issue-fault-store-marker";

/// One allocation-row write held at the port (see `park_next_lifecycle_write_where`).
pub struct ParkedWrite {
    matches: Box<dyn Fn(&AllocStatusRow) -> bool + Send + Sync>,
    entered: Notify,
    release: Notify,
    finished: Notify,
    outcome: Mutex<Option<Result<Option<AllocLifecycleOccurrenceRow>, String>>>,
}

impl ParkedWrite {
    /// Resolves once the matching write has reached the port and is held.
    pub async fn entered(&self) {
        self.entered.notified().await;
    }

    /// Lets the held write through to the store.
    pub fn release(&self) {
        self.release.notify_one();
    }

    /// Resolves once the released write returned, with what the store answered (`Ok(None)` is a
    /// write the store applied as a no-op; an error is its `Display`).
    pub async fn completed(&self) -> Result<Option<AllocLifecycleOccurrenceRow>, String> {
        self.finished.notified().await;
        self.outcome.lock().expect("parked outcome").take().expect("the write recorded its outcome")
    }
}

pub struct IssueFaultStore {
    pub inner: Arc<dyn ObservationStore>,
    /// Fails the next `Pending` allocation-row write, once.
    pub fail_next_pending_row_write: AtomicBool,
    parked: Mutex<Option<Arc<ParkedWrite>>>,
    fail_next_write_in_state: Mutex<Option<AllocState>>,
    pub fail_issued_certificate_writes: AtomicBool,
    pub fail_failure_record: AtomicBool,
    pub fail_issue_status_reads: AtomicBool,
    pub fail_gateway_status_writes: AtomicBool,
    pub fail_gateway_status_reads: AtomicBool,
    pub fail_certified_key_status_reads: AtomicBool,
    pub fail_probe_reads: AtomicBool,
    /// Fails every `retire_workload_history` call while set; every call is recorded either way.
    pub fail_retire_workload_history: AtomicBool,
    retire_calls: Mutex<Vec<(WorkloadId, IncarnationId)>>,
    /// Allocations whose terminal row writes fail while named.
    fail_terminal_for: Mutex<std::collections::BTreeSet<AllocationId>>,
    refused_terminal_writes: AtomicUsize,
    ledger: Mutex<Option<Arc<Mutex<Vec<String>>>>>,
    sequence: Mutex<Vec<String>>,
    probe_reads: Mutex<Vec<AllocationId>>,
    status_point_reads: AtomicUsize,
    pub gateway_status_writes: Mutex<Vec<GatewayApplicationStatusRowV1>>,
}

impl IssueFaultStore {
    /// Fail the next allocation-row write of a row in `state`, once.
    pub fn fail_next_lifecycle_write_of(&self, state: AllocState) {
        *self.fail_next_write_in_state.lock().expect("state fault slot") = Some(state);
    }

    #[must_use]
    pub fn over(inner: Arc<dyn ObservationStore>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            fail_next_pending_row_write: AtomicBool::new(false),
            parked: Mutex::new(None),
            fail_next_write_in_state: Mutex::new(None),
            fail_issued_certificate_writes: AtomicBool::new(false),
            fail_failure_record: AtomicBool::new(false),
            fail_issue_status_reads: AtomicBool::new(false),
            fail_gateway_status_writes: AtomicBool::new(false),
            fail_gateway_status_reads: AtomicBool::new(false),
            fail_certified_key_status_reads: AtomicBool::new(false),
            fail_probe_reads: AtomicBool::new(false),
            fail_retire_workload_history: AtomicBool::new(false),
            retire_calls: Mutex::new(Vec::new()),
            fail_terminal_for: Mutex::new(std::collections::BTreeSet::new()),
            refused_terminal_writes: AtomicUsize::new(0),
            ledger: Mutex::new(None),
            sequence: Mutex::new(Vec::new()),
            probe_reads: Mutex::new(Vec::new()),
            status_point_reads: AtomicUsize::new(0),
            gateway_status_writes: Mutex::new(Vec::new()),
        })
    }

    /// Fail every terminal row write of `allocs` from now (replacing the earlier set); an empty
    /// set lets them through.
    pub fn fail_terminal_writes_for(&self, allocs: impl IntoIterator<Item = AllocationId>) {
        *self.fail_terminal_for.lock().expect("terminal fault set") = allocs.into_iter().collect();
    }

    /// How many terminal row writes the fault has refused.
    #[must_use]
    pub fn refused_terminal_writes(&self) -> usize {
        self.refused_terminal_writes.load(Ordering::SeqCst)
    }

    /// Append `row:<alloc>:<state>` to `ledger` for every accepted terminal write from now.
    pub fn record_into(&self, ledger: Arc<Mutex<Vec<String>>>) {
        *self.ledger.lock().expect("ledger slot") = Some(ledger);
    }

    /// Every gateway-status and certified-key-status point read served so far.
    #[must_use]
    pub fn status_point_read_count(&self) -> usize {
        self.status_point_reads.load(Ordering::SeqCst)
    }

    /// Holds the next allocation-row write for which `matches` is true at the port until
    /// `release`; at most one write is parked at a time.
    pub fn park_next_lifecycle_write_where(
        &self,
        matches: impl Fn(&AllocStatusRow) -> bool + Send + Sync + 'static,
    ) -> Arc<ParkedWrite> {
        let parked = Arc::new(ParkedWrite {
            matches: Box::new(matches),
            entered: Notify::new(),
            release: Notify::new(),
            finished: Notify::new(),
            outcome: Mutex::new(None),
        });
        *self.parked.lock().expect("parked slot") = Some(Arc::clone(&parked));
        parked
    }

    /// The order of the reclamations (`retire:<workload>`) and of the boot closer's ends of a lost
    /// launch (`lost-launch:<allocation>`) this store saw.
    #[must_use]
    pub fn sequence(&self) -> Vec<String> {
        self.sequence.lock().expect("sequence").clone()
    }

    /// Every `retire_workload_history` call offered to this store, in order, failed or not.
    #[must_use]
    pub fn retire_calls(&self) -> Vec<(WorkloadId, IncarnationId)> {
        self.retire_calls.lock().expect("retire calls").clone()
    }

    /// Every allocation whose probe rows were read, in order.
    #[must_use]
    pub fn probe_reads(&self) -> Vec<AllocationId> {
        self.probe_reads.lock().expect("probe reads").clone()
    }

    /// Forget the recorded probe reads.
    pub fn clear_probe_reads(&self) {
        self.probe_reads.lock().expect("probe reads").clear();
    }

    /// Every gateway status row offered to `write`, in order.
    #[must_use]
    pub fn offered_gateway_status_rows(&self) -> Vec<GatewayApplicationStatusRowV1> {
        self.gateway_status_writes.lock().expect("offered status rows").clone()
    }
}

fn fault() -> ObservationStoreError {
    ObservationStoreError::Unreachable { peer: ISSUE_FAULT_MARKER.to_owned() }
}

#[async_trait::async_trait]
impl ObservationStore for IssueFaultStore {
    async fn public_certified_key_status_row(
        &self,
        id: &PublicCertifiedKeyId,
    ) -> Result<Option<PublicCertifiedKeyStatusRowV1>, ObservationStoreError> {
        self.status_point_reads.fetch_add(1, Ordering::SeqCst);
        if self.fail_certified_key_status_reads.load(Ordering::SeqCst) {
            return Err(fault());
        }
        self.inner.public_certified_key_status_row(id).await
    }

    async fn gateway_application_status_row(
        &self,
        node_id: &NodeId,
    ) -> Result<Option<GatewayApplicationStatusRowV1>, ObservationStoreError> {
        self.status_point_reads.fetch_add(1, Ordering::SeqCst);
        if self.fail_gateway_status_reads.load(Ordering::SeqCst) {
            return Err(fault());
        }
        self.inner.gateway_application_status_row(node_id).await
    }

    async fn record_workload_svid_issue_failure(
        &self,
        alloc_id: &AllocationId,
        node_id: &NodeId,
        failure: SvidIssueFailure,
    ) -> Result<(), ObservationStoreError> {
        if self.fail_failure_record.load(Ordering::SeqCst) {
            return Err(fault());
        }
        self.inner.record_workload_svid_issue_failure(alloc_id, node_id, failure).await
    }

    async fn workload_svid_issue_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<WorkloadSvidIssueStatusRowV1>, ObservationStoreError> {
        if self.fail_issue_status_reads.load(Ordering::SeqCst) {
            return Err(fault());
        }
        self.inner.workload_svid_issue_status_row(alloc_id).await
    }

    async fn write(&self, row: ObservationWrite) -> Result<(), ObservationStoreError> {
        match &row {
            ObservationWrite::IssuedCertificate(_)
                if self.fail_issued_certificate_writes.load(Ordering::SeqCst) =>
            {
                return Err(fault());
            }
            ObservationWrite::GatewayApplicationStatus(status) => {
                self.gateway_status_writes
                    .lock()
                    .expect("offered status rows")
                    .push(status.clone());
                if self.fail_gateway_status_writes.load(Ordering::SeqCst) {
                    return Err(fault());
                }
            }
            _ => {}
        }
        self.inner.write(row).await
    }

    async fn write_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        if current.state == AllocState::Pending
            && self.fail_next_pending_row_write.swap(false, Ordering::SeqCst)
        {
            return Err(fault());
        }
        let armed_now = {
            let mut armed = self.fail_next_write_in_state.lock().expect("state fault slot");
            if *armed == Some(current.state) { armed.take().is_some() } else { false }
        };
        if armed_now {
            return Err(fault());
        }
        if current.state.is_terminal()
            && self
                .fail_terminal_for
                .lock()
                .expect("terminal fault set")
                .contains(&current.alloc_id)
        {
            self.refused_terminal_writes.fetch_add(1, Ordering::SeqCst);
            return Err(fault());
        }
        let parked = {
            let mut slot = self.parked.lock().expect("parked slot");
            if slot.as_ref().is_some_and(|parked| (parked.matches)(&current)) {
                slot.take()
            } else {
                None
            }
        };
        let Some(parked) = parked else {
            if current.state == AllocState::Terminated
                && current.reason
                    == Some(overdrive_core::transition_reason::TransitionReason::LaunchLostWithControlPlane)
            {
                self.sequence.lock().expect("sequence").push(format!("lost-launch:{}", current.alloc_id));
            }
            let entry = current
                .state
                .is_terminal()
                .then(|| format!("row:{}:{:?}", current.alloc_id, current.state));
            let answer = self.inner.write_alloc_lifecycle(current, source).await;
            if let (Some(entry), Ok(Some(_))) = (entry, &answer)
                && let Some(ledger) = self.ledger.lock().expect("ledger slot").as_ref()
            {
                ledger.lock().expect("ledger").push(entry);
            }
            return answer;
        };
        parked.entered.notify_one();
        parked.release.notified().await;
        let answer = self.inner.write_alloc_lifecycle(current, source).await;
        *parked.outcome.lock().expect("parked outcome") =
            Some(answer.as_ref().map(Clone::clone).map_err(ToString::to_string));
        parked.finished.notify_one();
        answer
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
        self.retire_calls.lock().expect("retire calls").push((workload_id.clone(), below));
        self.sequence.lock().expect("sequence").push(format!("retire:{workload_id}"));
        if self.fail_retire_workload_history.load(Ordering::SeqCst) {
            return Err(fault());
        }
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
        self.probe_reads.lock().expect("probe reads").push(alloc_id.clone());
        if self.fail_probe_reads.load(Ordering::SeqCst) {
            return Err(fault());
        }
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
        service_id: &ServiceId,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.service_backends_rows(service_id).await
    }
}
