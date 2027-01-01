//! Shared fixtures of the pending store-contract files: the one row constructor (HEAD's row shape),
//! the seeding helper and the family reader. The one line the activating step regenerates is `row`,
//! when restart-history reshapes the tail of `AllocStatusRow`.
//!
//! PENDING OWNER API, see `write_basis_store.rs`. Not declared in `tests/integration.rs`; the
//! activating step moves the files of this directory up one directory and adds their `mod` lines.

#![allow(clippy::doc_markdown, clippy::expect_used, dead_code)]

use std::collections::BTreeSet;
use std::str::FromStr;

use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::ca::issue_failure::{SvidIssueFailure, SvidIssueFailureCause};
use overdrive_core::id::{AllocationId, AllocationOrdinal, NodeId, WorkloadId};
use overdrive_core::observation::{
    ProbeIdx, ProbeResultRow, ProbeRole, ProbeRunSeq, ProbeStatus, SameStatusRuns,
};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource, WriteBasis,
};

pub fn node() -> NodeId {
    NodeId::from_str("node-a").expect("node id")
}

pub fn workload(name: &str) -> WorkloadId {
    WorkloadId::from_str(name).expect("workload id")
}

pub fn alloc(name: &str) -> AllocationId {
    AllocationId::new(name).expect("alloc id")
}

/// A row of `workload_name` at ordinal `ord` in `state`, in HEAD's row shape.
pub fn row(name: &str, workload_name: &str, ord: u32, state: AllocState) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc(name),
        workload_id: workload(workload_name),
        node_id: node(),
        state,
        updated_at: LogicalTimestamp { counter: u64::from(ord), writer: node() },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(std::time::Duration::from_secs(
            1_700_000_000,
        ))),
        workload_addr: None,
        ordinal: ord.to_string().parse::<AllocationOrdinal>().expect("ordinal"),
        last_terminated: None,
        restart_count: 0,
    }
}

pub fn failure() -> SvidIssueFailure {
    SvidIssueFailure {
        cause: SvidIssueFailureCause::Ca,
        at: UnixInstant::from_unix_duration(std::time::Duration::from_secs(1_700_000_100)),
    }
}

pub fn probe(name: &str, seq: u64) -> ProbeResultRow {
    ProbeResultRow {
        alloc_id: alloc(name),
        probe_idx: ProbeIdx::new(0),
        role: ProbeRole::Liveness,
        status: ProbeStatus::Pass,
        last_observed_at_unix_ms: seq * 1_000,
        run_seq: ProbeRunSeq::new(seq).unwrap_or(ProbeRunSeq::FIRST),
        same_status_runs: SameStatusRuns::ONE,
    }
}

pub async fn issue(store: &impl ObservationStore, name: &str, times: u32) {
    for _ in 0..times {
        store
            .record_workload_svid_issue_failure(&alloc(name), &node(), failure())
            .await
            .expect("record");
    }
}

/// Which row families still hold something for `name`.
pub async fn families(store: &impl ObservationStore, name: &str) -> BTreeSet<&'static str> {
    let id = alloc(name);
    let mut held = BTreeSet::new();
    if store.alloc_status_row(&id).await.expect("row").is_some() {
        held.insert("alloc_status");
    }
    if !store.alloc_lifecycle_occurrences(&id).await.expect("occurrences").is_empty() {
        held.insert("occurrences");
    }
    if !store.list_probe_results_for_alloc(&id).await.expect("probes").is_empty() {
        held.insert("probes");
    }
    if store.workload_svid_issue_status_row(&id).await.expect("status").is_some() {
        held.insert("svid_status");
    }
    held
}

/// A terminated row with a probe row and `fails` recorded SVID issue failures.
pub async fn seed_row(
    store: &impl ObservationStore,
    row: AllocStatusRow,
    fails: u32,
) {
    let name = row.alloc_id.to_string();
    store
        .write_alloc_lifecycle(row, WriteBasis::Create, TransitionSource::Reconciler)
        .await
        .expect("row");
    store.write_probe_result(probe(&name, 3)).await.expect("probe");
    issue(store, &name, fails).await;
}

pub async fn seed(
    store: &impl ObservationStore,
    name: &str,
    workload_name: &str,
    ord: u32,
    fails: u32,
) {
    seed_row(store, row(name, workload_name, ord, AllocState::Terminated), fails).await;
}

/// Expands to one `sim_store` and one `local_store` test per case, so both adapters run the same
/// case against the same specification.
#[macro_export]
macro_rules! run_on_both {
    ($($case:ident),+ $(,)?) => {
        $(
            mod $case {
                use super::*;
                #[tokio::test]
                async fn sim_store() {
                    let store = overdrive_sim::adapters::observation_store::SimObservationStore::single_peer(
                        super::store_support::node(),
                    );
                    super::$case(&store).await;
                }
                #[tokio::test]
                async fn local_store() {
                    let dir = tempfile::TempDir::new().expect("tempdir");
                    let store = overdrive_store_local::LocalObservationStore::open(
                        dir.path().join("obs.redb"),
                    )
                    .expect("open");
                    super::$case(&store).await;
                }
            }
        )+
    };
}
