//! Every control-plane site that picks "the newest" allocation of a workload picks it by the
//! `ordinal` its rows carry, never by the id text, the id-keyed iteration order or the per-row
//! `updated_at` stamp.
//!
//! Allocation ids are opaque (`alloc-` plus 32 lowercase hex): their text order says nothing
//! about creation order. Every fixture here gives its rows ids whose text order disagrees with
//! the ordinal order, and `updated_at` counters that disagree with it too, so each site is
//! forced to read the ordinal:
//!
//! * the tunnel's instance selection tie-break,
//! * the deploy stream's terminal read from the observation snapshot,
//! * the deploy stream's best-effort attempt count when it ends without an event,
//! * the restart budget `GET /v1/allocs` reports.
//!
//! CONTRACT_SHAPE: pure-function over each site's wire or return value (the store is only read).

#![allow(clippy::expect_used, clippy::expect_fun_call, clippy::unwrap_used)]
#![allow(clippy::doc_markdown)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::net::Ipv4Addr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use bytes::Bytes;
use futures::StreamExt as _;
use overdrive_control_plane::AppState;
use overdrive_control_plane::api::{IdempotencyOutcome, RestartBudget};
use overdrive_control_plane::handlers::{AllocStatusQuery, alloc_status};
use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
use overdrive_control_plane::streaming::{JobSubmitEvent, build_workload_stream};
use overdrive_control_plane::tunnel::select::select_tunnel_allocation;
use overdrive_core::TransitionReason;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::lineage::{AllocFloor, LifecyclePhase, WorkloadHead};
use overdrive_core::aggregate::{DriverInput, Job, JobSpecInput, ResourcesInput, WorkloadKind};
use overdrive_core::id::{AllocationId, AllocationOrdinal, ContentHash, NodeId, WorkloadId};
use overdrive_core::reconcilers::TargetResource;
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
};
use overdrive_core::transition_reason::{ServiceFailureReason, TerminalCondition};
use overdrive_reconcilers::{RESTART_BACKOFF_CEILING, WorkloadLifecycleView};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use tempfile::TempDir;

use overdrive_testing::placement;

placement!(host_pure);

const WORKLOAD: &str = "payments-v2";

/// 32 lowercase hex digits made of one repeated digit: distinct ids whose text order is the
/// digit order.
fn opaque(digit: char) -> AllocationId {
    AllocationId::new(&format!("alloc-{}", digit.to_string().repeat(32))).expect("opaque id")
}

/// An id in the attempt-suffix form (`alloc-<workload>-<n>`): still a valid id, and still inside
/// the incarnation scope the rows are read through today. Its text order and its number say
/// nothing about the ordinal the fixture gives its row.
fn suffixed(n: u32) -> AllocationId {
    AllocationId::new(&format!("alloc-{WORKLOAD}-{n}")).expect("suffixed id")
}

fn ord(n: u32) -> AllocationOrdinal {
    n.to_string().parse().expect("a valid ordinal")
}

fn node() -> NodeId {
    NodeId::from_str("node-a").expect("node id")
}

fn app_state(tmp: &TempDir) -> (AppState, Arc<SimClock>) {
    let runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(node()));
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));
    let allocator = overdrive_control_plane::test_default_allocator(
        Arc::clone(&store) as Arc<dyn overdrive_core::traits::intent_store::IntentStore>
    );
    let clock = Arc::new(SimClock::new());
    let state = AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        driver,
        Arc::clone(&clock) as Arc<dyn overdrive_core::traits::clock::Clock>,
        Arc::new(overdrive_sim::adapters::dataplane::SimDataplane::new()),
        Arc::new(overdrive_sim::adapters::ca::SimCa::new(Arc::new(
            overdrive_sim::adapters::entropy::SimEntropy::new(0),
        ))),
        Arc::new(overdrive_control_plane::identity_mgr::IdentityMgr::new(None)),
        NodeId::new("writer-1").expect("node id"),
        allocator,
        overdrive_control_plane::test_empty_listener_facts(),
        Ipv4Addr::LOCALHOST,
        crate::acceptance::serve_ports::worker(),
        crate::acceptance::serve_ports::owner(),
        crate::acceptance::serve_ports::exec_gate(),
        crate::acceptance::serve_ports::pool(),
        false,
    );
    (state, clock)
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

/// A row of `workload` under `alloc`, the `ordinal`-th allocation, stamped `counter`.
fn make_row(
    workload: &WorkloadId,
    alloc: AllocationId,
    ordinal: u32,
    counter: u64,
    row_state: AllocState,
    terminal: Option<TerminalCondition>,
) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc,
        workload_id: workload.clone(),
        node_id: node(),
        state: row_state,
        updated_at: LogicalTimestamp { counter, writer: node() },
        reason: Some(TransitionReason::Started),
        detail: None,
        terminal,
        stderr_tail: None,
        kind: WorkloadKind::Job,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: ord(ordinal),
    }
}

async fn write(state: &AppState, row: AllocStatusRow) {
    state.obs.write_alloc_lifecycle(row, TransitionSource::Reconciler).await.expect("obs write");
}

fn head() -> WorkloadHead {
    WorkloadHead {
        generation: 1,
        revision: ContentHash::of(b"selection-by-ordinal"),
        phase: LifecyclePhase::Declared,
        alloc_floor: AllocFloor::ZERO,
    }
}

fn accepted() -> JobSubmitEvent {
    JobSubmitEvent::Accepted {
        spec_digest: "0".repeat(64),
        intent_key: format!("workloads/{WORKLOAD}"),
        outcome: IdempotencyOutcome::Inserted,
    }
}

/// Seed the restart counts the runtime's View holds for the workload.
fn seed_restart_counts(state: &AppState, workload: &WorkloadId, counts: &[(&AllocationId, u32)]) {
    let target = TargetResource::new(&format!("workload/{workload}")).expect("target");
    let mut view = WorkloadLifecycleView::default();
    for (alloc, count) in counts {
        view.restart_counts.insert((*alloc).clone(), *count);
    }
    state.runtime.seed_workload_lifecycle_view_for_test(&target, view);
}

fn decode_lines(lines: &[Result<Bytes, std::io::Error>]) -> Vec<JobSubmitEvent> {
    lines
        .iter()
        .flat_map(|line| {
            let bytes = line.as_ref().expect("a stream line");
            String::from_utf8(bytes.to_vec())
                .expect("utf-8")
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .map(|line| serde_json::from_str::<JobSubmitEvent>(&line).expect("a stream event"))
        .collect()
}

/// Two instances of one workload are Running on the node with an identical `updated_at`; the
/// older instance holds the greater id text. The tunnel dials the newer one.
///
/// Pending-RED until the tie-break reads ordinals (activating step: 02-02): today an identical
/// timestamp falls to the greater id text.
#[test]
#[should_panic(expected = "the tunnel must dial the Running instance with the greatest ordinal")]
fn the_tunnel_dials_the_greatest_ordinal_when_timestamps_tie() {
    let workload = WorkloadId::new(WORKLOAD).expect("workload id");
    let (older, newer) = (opaque('f'), opaque('1'));
    let running = |alloc: &AllocationId, ordinal: u32| {
        let mut row = make_row(&workload, alloc.clone(), ordinal, 5, AllocState::Running, None);
        row.workload_addr = Some(Ipv4Addr::new(10, 250, 0, 2));
        row
    };
    let rows = vec![running(&older, 1), running(&newer, 2)];

    let chosen = select_tunnel_allocation(&rows, &workload, &node(), None).expect("an instance");

    assert_eq!(
        chosen, newer,
        "the tunnel must dial the Running instance with the greatest ordinal, not the greater id text",
    );
}

/// The workload's allocations all hold a terminal claim; the older one was stamped last. The
/// stream's pre-subscribe snapshot ends with the newest allocation's claim and attempt count.
///
/// Pending-RED until the snapshot read selects by ordinal (activating step: 02-02): today it
/// takes the row with the greatest `updated_at` counter.
#[tokio::test]
#[should_panic(expected = "the snapshot terminal must come from the newest allocation")]
async fn the_snapshot_terminal_comes_from_the_newest_allocation() {
    let tmp = TempDir::new().expect("tmpdir");
    let (state, _clock) = app_state(&tmp);
    let workload = WorkloadId::new(WORKLOAD).expect("workload id");
    let (older, newer) = (suffixed(9), suffixed(1));
    write(
        &state,
        make_row(
            &workload,
            older.clone(),
            1,
            9,
            AllocState::Failed,
            Some(TerminalCondition::Failed { exit_code: Some(7) }),
        ),
    )
    .await;
    write(
        &state,
        make_row(
            &workload,
            newer.clone(),
            2,
            3,
            AllocState::Failed,
            Some(TerminalCondition::Failed { exit_code: Some(9) }),
        ),
    )
    .await;
    seed_restart_counts(&state, &workload, &[(&older, 5), (&newer, 2)]);

    let lines: Vec<_> =
        build_workload_stream(state.clone(), workload.clone(), head(), accepted()).collect().await;
    let events = decode_lines(&lines);

    let terminal = events.last().expect("a terminal event");
    match terminal {
        JobSubmitEvent::Failed { exit_code, attempts, .. } => {
            assert_eq!(
                (*exit_code, *attempts),
                (Some(9), 3),
                "the snapshot terminal must come from the newest allocation: {events:?}",
            );
        }
        other => {
            panic!("the snapshot terminal must be a failure of the newest allocation: {other:?}")
        }
    }
}

/// No terminal claim exists and the stream reaches its cap: the attempt count it reports is the
/// newest allocation's, although the older one was stamped last.
///
/// Pending-RED until the attempt count reads the newest allocation by ordinal (activating step:
/// 02-02): today it takes the row with the greatest `updated_at` counter.
#[tokio::test]
#[should_panic(expected = "the best-effort attempt count must be the newest allocation's")]
async fn the_best_effort_attempt_count_is_the_newest_allocations() {
    let tmp = TempDir::new().expect("tmpdir");
    let (mut state, clock) = app_state(&tmp);
    state.streaming_cap = Duration::from_secs(5);
    let workload = WorkloadId::new(WORKLOAD).expect("workload id");
    let (older, newer) = (suffixed(9), suffixed(1));
    write(&state, make_row(&workload, older.clone(), 1, 9, AllocState::Failed, None)).await;
    write(&state, make_row(&workload, newer.clone(), 2, 3, AllocState::Failed, None)).await;
    seed_restart_counts(&state, &workload, &[(&older, 5), (&newer, 2)]);

    let stream = build_workload_stream(state.clone(), workload.clone(), head(), accepted());
    let collecting = tokio::spawn(async move { stream.collect::<Vec<_>>().await });
    for _ in 0..20 {
        for _ in 0..256 {
            tokio::task::yield_now().await;
        }
        if collecting.is_finished() {
            break;
        }
        clock.tick(Duration::from_secs(1));
    }
    let lines = collecting.await.expect("the stream ends at its cap");
    let events = decode_lines(&lines);

    match events.last().expect("a terminal event") {
        JobSubmitEvent::Failed { attempts, .. } => {
            assert_eq!(
                *attempts, 3,
                "the best-effort attempt count must be the newest allocation's: {events:?}",
            );
        }
        other => panic!("the stream must end with a failure at its cap: {other:?}"),
    }
}

/// Three allocations in creation order carry the attempt numbers 2, 9, 1. The newest holding a
/// claim is the second; the oldest also holds one and sorts before it. The restart budget the
/// operator reads is the newest claim's.
///
/// Pending-RED until the restart budget scans by ordinal (activating step: 02-02): today it
/// scans the rows in id-text order and finds the oldest allocation's claim first.
#[tokio::test]
#[should_panic(
    expected = "the restart budget must come from the newest allocation holding a claim"
)]
async fn the_restart_budget_comes_from_the_newest_allocation_holding_a_claim() {
    let tmp = TempDir::new().expect("tmpdir");
    let (state, _clock) = app_state(&tmp);
    let workload = install_workload(&state, WORKLOAD).await;
    write(
        &state,
        make_row(
            &workload,
            suffixed(2),
            1,
            4,
            AllocState::Failed,
            Some(TerminalCondition::BackoffExhausted { attempts: 1 }),
        ),
    )
    .await;
    write(
        &state,
        make_row(
            &workload,
            suffixed(9),
            2,
            3,
            AllocState::Failed,
            Some(TerminalCondition::ServiceFailed {
                reason: ServiceFailureReason::EarlyExit { exit_code: Some(1) },
            }),
        ),
    )
    .await;
    write(&state, make_row(&workload, suffixed(1), 3, 2, AllocState::Failed, None)).await;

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
        "the restart budget must come from the newest allocation holding a claim, not from the first row by id",
    );
}
