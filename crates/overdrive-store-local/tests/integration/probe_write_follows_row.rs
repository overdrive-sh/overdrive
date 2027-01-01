//! A probe write follows the allocation row (terminal-alloc-retirement D11, ADR-0448; feature-delta
//! section 3.1a, boundary scenario 4).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the probe rows of one allocation and the observation
//! event stream; the oracle is `list_probe_results_for_alloc` and `subscribe_all_events`, the read
//! ports the production consumers use. Both adapters run the same cases, one after the other, because
//! the trait contract is the specification.
//!
//! Evidence tier: Tier 1/2 store contract (single redb transaction on the local adapter, `BTreeMap`
//! on the simulation adapter). The cases that name an allocation with no row are PENDING: they fail
//! today (a probe write for an absent row creates a probe row), so each carries
//! `#[should_panic(expected = ...)]` naming that failure; the DELIVER step that adds the conditional
//! write removes the marker. The held-row case is a regression guard that holds today.

#![allow(clippy::doc_markdown, clippy::expect_used)]

use std::str::FromStr;
use std::time::Duration;

use futures::StreamExt;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::id::{AllocationId, AllocationOrdinal, NodeId, WorkloadId};
use overdrive_core::observation::{
    ProbeIdx, ProbeResultRow, ProbeRole, ProbeRunSeq, ProbeStatus, SameStatusRuns,
};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationRow, ObservationStore,
    SubscriptionEvent, TransitionSource,
};
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalObservationStore;
use tempfile::TempDir;

fn alloc(id: &str) -> AllocationId {
    AllocationId::new(id).expect("alloc id parses")
}

fn probe_row(alloc_id: &AllocationId, run: u64) -> ProbeResultRow {
    ProbeResultRow {
        alloc_id: alloc_id.clone(),
        probe_idx: ProbeIdx::new(0),
        role: ProbeRole::Liveness,
        status: ProbeStatus::Pass,
        last_observed_at_unix_ms: run * 1_000,
        run_seq: ProbeRunSeq::new(run).unwrap_or(ProbeRunSeq::FIRST),
        same_status_runs: SameStatusRuns::ONE,
    }
}

fn running_row(alloc_id: &AllocationId) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc_id.clone(),
        workload_id: WorkloadId::from_str("payments").expect("workload id"),
        node_id: NodeId::from_str("node-a").expect("node id"),
        state: AllocState::Running,
        updated_at: LogicalTimestamp {
            counter: 1,
            writer: NodeId::from_str("node-a").expect("writer id"),
        },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: AllocationOrdinal::first(),
    }
}

/// Given an allocation that holds no row (it was retired, or never had one)
/// When a probe tick that began while it ran writes its result
/// Then no probe row exists afterwards and no observation event is emitted.
async fn late_probe_write_leaves_nothing<S: ObservationStore>(store: &S, adapter: &str) {
    let retired = alloc("retired-service-alloc");
    let mut events = store.subscribe_all_events().await.expect("subscribe");

    store
        .write_probe_result(probe_row(&retired, 7))
        .await
        .expect("the late write is accepted as a no-op");

    let rows = store.list_probe_results_for_alloc(&retired).await.expect("list probe rows");
    assert!(
        rows.is_empty(),
        "{adapter}: a probe write for an allocation with no row created a probe row: {rows:?}"
    );
    let event = tokio::time::timeout(Duration::from_millis(100), events.next()).await;
    assert!(
        event.is_err(),
        "{adapter}: a probe write for an allocation with no row emitted an event: {event:?}"
    );
}

/// Given an allocation that holds a row
/// When its probe result is written
/// Then the probe row is stored and the committed row is emitted.
async fn probe_write_for_a_held_row_is_accepted<S: ObservationStore>(store: &S, adapter: &str) {
    let held = alloc("held-service-alloc");
    store
        .write_alloc_lifecycle(running_row(&held), TransitionSource::Reconciler)
        .await
        .expect("the allocation row is written");
    let mut events = store.subscribe_all_events().await.expect("subscribe");

    store.write_probe_result(probe_row(&held, 3)).await.expect("probe write");

    let rows = store.list_probe_results_for_alloc(&held).await.expect("list probe rows");
    assert_eq!(rows, vec![probe_row(&held, 3)], "{adapter}: the held allocation's probe row");
    let first = tokio::time::timeout(Duration::from_secs(1), events.next())
        .await
        .unwrap_or_else(|_| panic!("{adapter}: the accepted probe write emits an event"))
        .expect("subscription stays open");
    assert_eq!(first, SubscriptionEvent::Row(ObservationRow::ProbeResult(probe_row(&held, 3))));
}

/// Given an allocation whose row was written, then a probe row, then a stale probe write
/// When the probe write that follows the row arrives after another accepted write
/// Then last-write-wins by run sequence is unchanged (the conditional write adds no new loser).
async fn newer_probe_run_still_dominates<S: ObservationStore>(store: &S, adapter: &str) {
    let held = alloc("lww-service-alloc");
    store
        .write_alloc_lifecycle(running_row(&held), TransitionSource::Reconciler)
        .await
        .expect("the allocation row is written");
    store.write_probe_result(probe_row(&held, 5)).await.expect("first");
    store.write_probe_result(probe_row(&held, 9)).await.expect("newer");
    store.write_probe_result(probe_row(&held, 6)).await.expect("stale is a no-op");
    let rows = store.list_probe_results_for_alloc(&held).await.expect("list");
    assert_eq!(rows, vec![probe_row(&held, 9)], "{adapter}: run 9 dominates");
}

fn sim_store() -> SimObservationStore {
    SimObservationStore::single_peer(NodeId::from_str("node-a").expect("node id"))
}

fn local_store(dir: &TempDir) -> LocalObservationStore {
    LocalObservationStore::open(dir.path().join("obs.redb")).expect("open the local store")
}

#[tokio::test]
#[should_panic(expected = "a probe write for an allocation with no row created a probe row")]
async fn sim_store_drops_a_late_probe_write_for_an_allocation_with_no_row() {
    late_probe_write_leaves_nothing(&sim_store(), "SimObservationStore").await;
}

#[tokio::test]
#[should_panic(expected = "a probe write for an allocation with no row created a probe row")]
async fn local_store_drops_a_late_probe_write_for_an_allocation_with_no_row() {
    let dir = TempDir::new().expect("tempdir");
    late_probe_write_leaves_nothing(&local_store(&dir), "LocalObservationStore").await;
}

#[tokio::test]
async fn sim_store_accepts_a_probe_write_for_a_held_allocation() {
    probe_write_for_a_held_row_is_accepted(&sim_store(), "SimObservationStore").await;
}

#[tokio::test]
async fn local_store_accepts_a_probe_write_for_a_held_allocation() {
    let dir = TempDir::new().expect("tempdir");
    probe_write_for_a_held_row_is_accepted(&local_store(&dir), "LocalObservationStore").await;
}

#[tokio::test]
async fn sim_store_keeps_probe_last_write_wins_for_a_held_allocation() {
    newer_probe_run_still_dominates(&sim_store(), "SimObservationStore").await;
}

#[tokio::test]
async fn local_store_keeps_probe_last_write_wins_for_a_held_allocation() {
    let dir = TempDir::new().expect("tempdir");
    newer_probe_run_still_dominates(&local_store(&dir), "LocalObservationStore").await;
}
