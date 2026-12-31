//! P-2 probe support: a timestamped timeline and a recording decorator over the node's real
//! `ObservationStore`. The decorator delegates every call; for the two write paths under test it
//! also reads the allocation row as it stands at the instant of the write and records it.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use overdrive_core::CorrelationKey;
use overdrive_core::ca::issue_failure::SvidIssueFailure;
use overdrive_core::ca::issued_certificate_row::IssuedCertificateRow;
use overdrive_core::id::{AllocationId, IssuanceOrdinal, NodeId, ServiceId};
use overdrive_core::observation::ProbeResultRow;
use overdrive_core::public_ingress::{
    GatewayApplicationStatusRowV1, PublicCertifiedKeyId, PublicCertifiedKeyStatusRowV1,
};
use overdrive_core::traits::observation_store::*;

#[derive(Clone)]
pub struct Timeline {
    t0: Instant,
    lines: Arc<Mutex<Vec<(u128, String)>>>,
}

impl Timeline {
    pub fn new() -> Self {
        Self { t0: Instant::now(), lines: Arc::default() }
    }
    pub fn push(&self, line: String) {
        let ms = self.t0.elapsed().as_millis();
        self.lines.lock().unwrap().push((ms, line));
    }
    pub fn lines(&self) -> Vec<(u128, String)> {
        self.lines.lock().unwrap().clone()
    }
    pub fn dump(&self) {
        println!("---- TIMELINE (ms since probe start) ----");
        for (ms, l) in self.lines.lock().unwrap().iter() {
            println!("{ms:>8} ms  {l}");
        }
        println!("---- END TIMELINE ----");
    }
}

pub struct RecordingObs {
    pub inner: Arc<dyn ObservationStore>,
    pub tl: Timeline,
}

fn short(a: &AllocationId) -> String {
    let s = a.to_string();
    s.chars().take(12).collect()
}

#[async_trait]
impl ObservationStore for RecordingObs {
    async fn write(&self, row: ObservationWrite) -> Result<(), ObservationStoreError> {
        self.inner.write(row).await
    }
    async fn public_certified_key_status_row(
        &self,
        id: &PublicCertifiedKeyId,
    ) -> Result<Option<PublicCertifiedKeyStatusRowV1>, ObservationStoreError> {
        self.inner.public_certified_key_status_row(id).await
    }
    async fn gateway_application_status_row(
        &self,
        node_id: &NodeId,
    ) -> Result<Option<GatewayApplicationStatusRowV1>, ObservationStoreError> {
        self.inner.gateway_application_status_row(node_id).await
    }
    async fn record_workload_svid_issue_failure(
        &self,
        alloc_id: &AllocationId,
        node_id: &NodeId,
        failure: SvidIssueFailure,
    ) -> Result<(), ObservationStoreError> {
        self.inner.record_workload_svid_issue_failure(alloc_id, node_id, failure).await
    }
    async fn workload_svid_issue_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<WorkloadSvidIssueStatusRowV1>, ObservationStoreError> {
        self.inner.workload_svid_issue_status_row(alloc_id).await
    }
    async fn write_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        let prior = self.inner.alloc_status_row(&current.alloc_id).await.ok().flatten();
        let prior_desc = prior.as_ref().map_or("ABSENT".to_owned(), |p| format!("{:?}", p.state));
        let prior_terminal = prior.as_ref().is_some_and(|p| p.state.is_terminal());
        let (alloc, new_state, reason) =
            (current.alloc_id.clone(), current.state, format!("{:?}", current.reason));
        let result = self.inner.write_alloc_lifecycle(current, source).await;
        let applied = result.as_ref().map(|o| o.is_some()).unwrap_or(false);
        self.tl.push(format!(
            "OBS write_alloc_lifecycle alloc={} prior={prior_desc} new={new_state:?} source={source:?} reason={reason} prior_terminal={prior_terminal} applied={applied}",
            short(&alloc)
        ));
        result
    }
    async fn alloc_lifecycle_occurrences(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        self.inner.alloc_lifecycle_occurrences(alloc_id).await
    }
    async fn subscribe_all_events(&self) -> Result<LagAwareSubscription, ObservationStoreError> {
        self.inner.subscribe_all_events().await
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
    ) -> Result<Vec<IssuedCertificateRow>, ObservationStoreError> {
        self.inner.issued_certificate_rows().await
    }
    async fn next_issuance_ordinal(&self) -> Result<IssuanceOrdinal, ObservationStoreError> {
        self.inner.next_issuance_ordinal().await
    }
    async fn service_backends_rows(
        &self,
        service_id: &ServiceId,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.service_backends_rows(service_id).await
    }
    async fn all_service_backends_rows(
        &self,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.all_service_backends_rows().await
    }
    async fn write_probe_result(&self, row: ProbeResultRow) -> Result<(), ObservationStoreError> {
        let prior = self.inner.alloc_status_row(&row.alloc_id).await.ok().flatten();
        let prior_desc = prior.as_ref().map_or("ABSENT".to_owned(), |p| format!("{:?}", p.state));
        let prior_terminal = prior.as_ref().is_some_and(|p| p.state.is_terminal());
        let desc = format!("{row:?}");
        let alloc = row.alloc_id.clone();
        let result = self.inner.write_probe_result(row).await;
        self.tl.push(format!(
            "OBS write_probe_result alloc={} alloc_row_at_write={prior_desc} alloc_row_terminal={prior_terminal} ok={} row={}",
            short(&alloc),
            result.is_ok(),
            desc.chars().take(160).collect::<String>()
        ));
        result
    }
    async fn list_probe_results_for_alloc(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<ProbeResultRow>, ObservationStoreError> {
        self.inner.list_probe_results_for_alloc(alloc_id).await
    }
    async fn workflow_terminal_rows(
        &self,
    ) -> Result<Vec<(CorrelationKey, overdrive_core::workflow::WorkflowStatus)>, ObservationStoreError>
    {
        self.inner.workflow_terminal_rows().await
    }
    async fn workflow_signal(
        &self,
        key: &overdrive_core::workflow::SignalKey,
    ) -> Result<Option<overdrive_core::workflow::SignalValue>, ObservationStoreError> {
        self.inner.workflow_signal(key).await
    }
}
