//! `GET /v1/allocs` lists a workload's allocations in the order they were created, and the
//! restart budget it reports is decided by the newest allocation, never by allocation-id order.
//!
//! Allocation ids are opaque (`alloc-` plus 32 lowercase hex): nothing parses a position out of
//! one and their text order says nothing about creation order. The handler reads the
//! observation store, which keys rows by id, so any ordering the operator sees has to come from
//! the rows themselves.
//!
//! The handler answers for one workload (`?job=<id>`), so the response never mixes workloads.
//!
//! ## Fixture assumption: creation order
//!
//! The allocation row has no ordinal field yet. A fixture in this file states a row's creation
//! order through the order it is written in and through ascending `updated_at` counters, and
//! the expectations list rows in that order. When the ordinal field lands, the same fixtures
//! stamp ordinal `1..=n` in creation order, and set the counters so they disagree with that
//! order, so the assertions bind to the ordinal and not to the per-key stamp.
//!
//! CONTRACT_SHAPE: pure-function over the handler's wire output (the store is only read).

#![allow(clippy::expect_used, clippy::expect_fun_call, clippy::unwrap_used)]
#![allow(clippy::doc_markdown)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use overdrive_control_plane::AppState;
use overdrive_control_plane::api::RestartBudget;
use overdrive_control_plane::handlers::{AllocStatusQuery, alloc_status};
use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
use overdrive_core::TransitionReason;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{DriverInput, Job, JobSpecInput, ResourcesInput, WorkloadKind};
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
};
use overdrive_core::transition_reason::{ServiceFailureReason, TerminalCondition};
use overdrive_reconcilers::RESTART_BACKOFF_CEILING;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use tempfile::TempDir;

use overdrive_testing::placement;

placement!(host_pure);

const WORKLOAD: &str = "payments-v2";
const NEIGHBOUR: &str = "ledger-v1";

/// 32 lowercase hex digits made of one repeated digit: distinct ids whose text order is the
/// digit order.
fn opaque(digit: char) -> AllocationId {
    AllocationId::new(&format!("alloc-{}", digit.to_string().repeat(32))).expect("opaque id")
}

fn node() -> NodeId {
    NodeId::from_str("node-a").expect("node id")
}

fn app_state(tmp: &TempDir) -> AppState {
    let runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(node()));
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));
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
        NodeId::new("writer-1").expect("node id"),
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

async fn install_workload(state: &AppState, id: &str) -> WorkloadId {
    let job = Job::from_submit(JobSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(134_217_728),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/usr/local/bin/payments".to_owned(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    })
    .expect("a valid spec");
    declare_workload(&*state.store, &overdrive_core::aggregate::WorkloadIntent::Job(job.clone()))
        .await;
    job.id
}

/// Write a running row of `workload` under `alloc`, carrying `counter` as its LWW stamp and
/// `terminal` as its claim.
async fn write_row(
    state: &AppState,
    workload: &WorkloadId,
    alloc: AllocationId,
    counter: u64,
    row_state: AllocState,
    terminal: Option<TerminalCondition>,
) {
    let row = AllocStatusRow {
        alloc_id: alloc,
        workload_id: workload.clone(),
        node_id: node(),
        state: row_state,
        updated_at: LogicalTimestamp { counter, writer: node() },
        reason: Some(TransitionReason::Started),
        detail: None,
        terminal,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    };
    state.obs.write_alloc_lifecycle(row, TransitionSource::Reconciler).await.expect("obs write");
}

async fn listed_alloc_ids(state: &AppState, workload: &str) -> Vec<String> {
    alloc_status(State(state.clone()), Query(AllocStatusQuery { job: Some(workload.to_owned()) }))
        .await
        .expect("alloc_status")
        .0
        .rows
        .into_iter()
        .map(|row| row.alloc_id)
        .collect()
}

/// A workload whose three opaque ids sort in the reverse of their creation order lists all three
/// rows, oldest first, and lists nothing of a neighbouring workload whose ids sit between them.
#[tokio::test]
#[should_panic(expected = "every allocation of the workload must be listed")]
async fn opaque_allocation_ids_are_listed_in_creation_order() {
    let tmp = TempDir::new().expect("tmpdir");
    let state = app_state(&tmp);
    let workload = install_workload(&state, WORKLOAD).await;
    let neighbour = install_workload(&state, NEIGHBOUR).await;

    // Creation order: oldest `f`, then `8`, then newest `1`; id order is the reverse.
    let (oldest, middle, newest) = (opaque('f'), opaque('8'), opaque('1'));
    write_row(&state, &workload, oldest.clone(), 2, AllocState::Failed, None).await;
    write_row(&state, &workload, middle.clone(), 3, AllocState::Failed, None).await;
    write_row(&state, &workload, newest.clone(), 4, AllocState::Running, None).await;
    // The neighbour's ids interleave with the workload's: one above the oldest's text, one below
    // the newest's.
    write_row(&state, &neighbour, opaque('a'), 2, AllocState::Failed, None).await;
    write_row(&state, &neighbour, opaque('5'), 3, AllocState::Running, None).await;

    let listed = listed_alloc_ids(&state, WORKLOAD).await;

    let expected = vec![oldest.to_string(), middle.to_string(), newest.to_string()];
    let mut listed_sorted = listed.clone();
    listed_sorted.sort();
    let mut expected_sorted = expected.clone();
    expected_sorted.sort();
    assert_eq!(
        listed_sorted, expected_sorted,
        "every allocation of the workload must be listed, and none of the neighbour's: {listed:?}",
    );
    assert_eq!(
        listed, expected,
        "rows must list in creation order, oldest first, not in allocation-id order",
    );
}

/// Ten allocations in, the allocation created after the ninth carries the lexically smaller
/// text: the listing follows creation order, not the order of the ids' text.
#[tokio::test]
#[should_panic(expected = "rows must list in creation order")]
async fn rows_are_listed_in_creation_order_not_in_id_text_order() {
    let tmp = TempDir::new().expect("tmpdir");
    let state = app_state(&tmp);
    let workload = install_workload(&state, WORKLOAD).await;
    let ninth = AllocationId::new(&format!("alloc-{WORKLOAD}-9")).expect("id");
    let tenth = AllocationId::new(&format!("alloc-{WORKLOAD}-10")).expect("id");
    write_row(&state, &workload, ninth.clone(), 2, AllocState::Failed, None).await;
    write_row(&state, &workload, tenth.clone(), 3, AllocState::Running, None).await;

    let listed = listed_alloc_ids(&state, WORKLOAD).await;

    assert_eq!(
        listed,
        vec![ninth.to_string(), tenth.to_string()],
        "rows must list in creation order, oldest first, not in allocation-id order",
    );
}

/// An older allocation gave up by attempt budget; a newer one was then placed and itself gave
/// up as an early exit. The budget the operator reads is the newest allocation's claim.
#[tokio::test]
#[should_panic(expected = "the restart budget must come from the newest allocation")]
async fn the_newest_allocations_give_up_decides_the_restart_budget() {
    let tmp = TempDir::new().expect("tmpdir");
    let state = app_state(&tmp);
    let workload = install_workload(&state, WORKLOAD).await;
    // The older allocation's id text sorts first; the newer one was created after it.
    let older = AllocationId::new(&format!("alloc-{WORKLOAD}-10")).expect("id");
    let newer = AllocationId::new(&format!("alloc-{WORKLOAD}-9")).expect("id");
    write_row(
        &state,
        &workload,
        older,
        2,
        AllocState::Failed,
        Some(TerminalCondition::BackoffExhausted { attempts: 3 }),
    )
    .await;
    write_row(
        &state,
        &workload,
        newer,
        3,
        AllocState::Failed,
        Some(TerminalCondition::ServiceFailed {
            reason: ServiceFailureReason::EarlyExit { exit_code: Some(1) },
        }),
    )
    .await;

    let budget = alloc_status(
        State(state.clone()),
        Query(AllocStatusQuery { job: Some(WORKLOAD.to_owned()) }),
    )
    .await
    .expect("alloc_status")
    .0
    .restart_budget
    .expect("a restart budget on a read with rows");

    assert_eq!(
        budget,
        RestartBudget {
            used: RESTART_BACKOFF_CEILING,
            max: RESTART_BACKOFF_CEILING,
            exhausted: true
        },
        "the restart budget must come from the newest allocation's claim, not from the first row by id",
    );
}
