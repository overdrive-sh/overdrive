//! Late success cannot resurrect or overwrite a newer terminal state (feature
//! `workload-deletion`, design.md boundary scenario 4; feature-delta § "Boundary
//! scenarios the model does not encode"): the `CompleteWorkloadDeletion` executor
//! meeting a head that is not `Deleting` (a repeated or late action after the
//! completion already landed, a head that was never deleted, an id never
//! declared) writes nothing and answers `Ok`.
//!
//! Driving port: the action-shim dispatch seam the reconcilers' actions go
//! through (`dispatch_with_guest_network_provisioner_for_test`), over a real
//! `LocalIntentStore`. The head is the executor's input: a `Deleted` head is
//! what a completed delete leaves, a `Declared` head what a deploy leaves; the
//! test seeds the head bytes because the executor reads them and nothing else.
//!
//! The executor is a RED scaffold today (`RED scaffold: workload-deletion action
//! executors are not implemented`), and the head key constructor is one too; a
//! test that reaches either re-panics with its own contract message.
//!
//! CONTRACT_SHAPE: bounded-change (no write: universe = every key of the store).

#![allow(clippy::expect_used, clippy::doc_markdown)]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use overdrive_control_plane::AppState;
use overdrive_control_plane::action_shim::dispatch_with_guest_network_provisioner_for_test;
use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::lineage::{
    AllocFloor, DeletionActor, DeletionRequest, LifecyclePhase, WORKLOAD_REVISION_RETENTION,
    WorkloadHeadEnvelope, WorkloadHeadV1, WorkloadRevision, WorkloadRevisionBody,
    WorkloadRevisionEnvelope, in_scope_alloc_rows,
};
use overdrive_core::aggregate::{IntentKey, WorkloadKind};
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::{AllocationId, ContentHash, CorrelationKey, NodeId, WorkloadId};
use overdrive_core::reconcilers::{Action, TickContext};
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::placement;
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;
use tempfile::TempDir;

placement!(host_pure);

const WORKLOAD: &str = "nightly-report";
const NO_OP: &str = "completion executor on a non-Deleting head must be a no-op that answers Ok";

fn app_state(tmp: &TempDir) -> AppState {
    let runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::from_str("node-a").expect("node id")));
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));
    let allocator =
        overdrive_control_plane::test_default_allocator(Arc::clone(&store) as Arc<dyn IntentStore>);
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

fn workload() -> WorkloadId {
    WorkloadId::new(WORKLOAD).expect("a valid workload id")
}

/// Seed the head the executor reads. The key constructor is a scaffold today: its
/// panic becomes this test's own contract message.
async fn seed_head(state: &AppState, phase: LifecyclePhase, case: &str) {
    seed_head_with_floor(state, phase, AllocFloor::ZERO, case).await;
}

async fn seed_head_with_floor(
    state: &AppState,
    phase: LifecyclePhase,
    alloc_floor: AllocFloor,
    case: &str,
) {
    let key = catch_unwind(AssertUnwindSafe(|| IntentKey::for_workload_head(&workload())))
        .unwrap_or_else(|_| {
            panic!("{NO_OP} ({case}): the head key `IntentKey::for_workload_head` must exist to seed it")
        });
    let head = WorkloadHeadV1 {
        generation: 4,
        revision: ContentHash::from_bytes([0x44; 32]),
        phase,
        alloc_floor,
    };
    let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadHeadEnvelope::latest(head))
        .expect("archive the head");
    state.store.put(key.as_bytes(), &bytes).await.expect("seed the head");
}

async fn every_entry(state: &AppState) -> Vec<(Bytes, Bytes)> {
    state.store.export_snapshot().await.expect("the store snapshots").entries
}

/// Dispatch one `CompleteWorkloadDeletion` through the shim and return its result.
async fn complete(state: &AppState, case: &str) -> Result<(), String> {
    let correlation = CorrelationKey::derive(
        "workload-lifecycle/nightly-report",
        &ContentHash::from_bytes([0x44; 32]),
        "complete-workload-deletion",
    );
    let action = Action::CompleteWorkloadDeletion { workload_id: workload(), correlation };
    let now = Instant::now();
    let tick = TickContext {
        now,
        now_unix: UnixInstant::from_unix_duration(Duration::from_secs(0)),
        tick: 0,
        deadline: now + Duration::from_secs(1),
        nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
    };
    let owner = crate::acceptance::serve_ports::owner();
    let state = state.clone();
    // The executor is a scaffold that panics: the join error becomes the contract message.
    tokio::spawn(async move {
        dispatch_with_guest_network_provisioner_for_test(
            vec![action],
            &state,
            &tick,
            owner.as_ref(),
        )
        .await
        .map_err(|error| error.to_string())
    })
    .await
    .unwrap_or_else(|_| panic!("{NO_OP} ({case}): the executor must exist"))
}

/// Outcome anchor: OUT-WD-COMPLETION-LATE-SUCCESS
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a deletion that already completed (the head is `Deleted`)
/// When a repeated or late `CompleteWorkloadDeletion` for the id is dispatched
/// Then it answers `Ok` and no key of the store changed, so the completed
///      deletion is neither overwritten nor resurrected.
#[tokio::test]
async fn a_late_completion_on_a_deleted_head_is_a_no_op() {
    let tmp = TempDir::new().expect("tempdir");
    let state = app_state(&tmp);
    seed_head(
        &state,
        LifecyclePhase::Deleted {
            deleted_at: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000)),
        },
        "deleted head",
    )
    .await;
    let before = every_entry(&state).await;

    let result = complete(&state, "deleted head").await;

    assert_eq!(result, Ok(()), "{NO_OP} (deleted head)");
    assert_eq!(every_entry(&state).await, before, "{NO_OP} (deleted head): no key changed");
}

/// Outcome anchor: OUT-WD-COMPLETION-LATE-SUCCESS
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a workload that was deleted, completed and deployed again (the head is
///   `Declared` once more)
/// When a late `CompleteWorkloadDeletion` of the earlier deletion is dispatched
/// Then it answers `Ok` and writes nothing: the redeployed workload keeps its
///      declaration.
#[tokio::test]
async fn a_late_completion_on_a_redeployed_head_is_a_no_op() {
    let tmp = TempDir::new().expect("tempdir");
    let state = app_state(&tmp);
    seed_head(&state, LifecyclePhase::Declared, "redeployed head").await;
    let before = every_entry(&state).await;

    let result = complete(&state, "redeployed head").await;

    assert_eq!(result, Ok(()), "{NO_OP} (redeployed head)");
    assert_eq!(every_entry(&state).await, before, "{NO_OP} (redeployed head): no key changed");
}

/// Outcome anchor: OUT-WD-COMPLETION-LATE-SUCCESS
/// CONTRACT_SHAPE: bounded-change.
///
/// Given an id that has no head at all
/// When a `CompleteWorkloadDeletion` for it is dispatched
/// Then it answers `Ok` and writes nothing (an absent head is not `Deleting`).
#[tokio::test]
async fn a_completion_for_an_id_without_a_head_is_a_no_op() {
    let tmp = TempDir::new().expect("tempdir");
    let state = app_state(&tmp);
    let before = every_entry(&state).await;

    let result = complete(&state, "head absent").await;

    assert_eq!(result, Ok(()), "{NO_OP} (head absent)");
    assert_eq!(every_entry(&state).await, before, "{NO_OP} (head absent): no key changed");
}

// ---------------------------------------------------------------------------
// The floor a completed deletion leaves (the properties `AllocFloor::raised_above`
// used to be asserted on directly, now asserted through the head the executor writes)
// ---------------------------------------------------------------------------
//
// Mapping of the two direct tests these replace (both lived in
// `crates/overdrive-core/tests/acceptance/workload_lineage_contract.rs`):
//
// * `raising_a_floor_puts_it_above_every_row_without_lowering_it`
//   -> `completion_puts_the_floor_one_above_the_greatest_ordinal_without_lowering_it`
// * `raising_a_floor_twice_over_the_same_rows_changes_nothing`
//   -> `completing_again_changes_nothing_and_no_rows_leave_the_floor_as_it_was`

const OTHER_WORKLOAD: &str = "other-workload";

fn floor_of(n: u32) -> AllocFloor {
    AllocFloor::from_str(&n.to_string()).expect("a base-10 u32 is a valid floor")
}

/// A Terminated row of `workload`: its `ordinal`-th allocation, under an id in the
/// attempt-suffix form whose attempt is one below the ordinal.
fn ended_row(workload: &WorkloadId, ordinal: u32) -> AllocStatusRow {
    let node = NodeId::new("writer-1").expect("node id");
    AllocStatusRow {
        alloc_id: AllocationId::new(&format!("alloc-{}-{}", workload.as_str(), ordinal - 1))
            .expect("a minted allocation id is valid"),
        workload_id: workload.clone(),
        node_id: node.clone(),
        state: AllocState::Terminated,
        updated_at: LogicalTimestamp { counter: u64::from(ordinal), writer: node },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Job,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: ordinal.to_string().parse().expect("a non-zero ordinal"),
    }
}

async fn write_row(state: &AppState, row: AllocStatusRow) {
    state.obs.write_alloc_lifecycle(row, TransitionSource::Reconciler).await.expect("obs write");
}

async fn read_head(state: &AppState) -> WorkloadHeadV1 {
    let key = IntentKey::for_workload_head(&workload());
    let bytes = state.store.get(key.as_bytes()).await.expect("head read").expect("a head");
    let envelope = rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
        .expect("the head decodes through its envelope");
    envelope.into_latest().expect("the head envelope projects to its latest payload")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime")
}

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: 32,
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config())]

    /// Outcome anchor: OUT-WD-COMPLETION-FLOOR
    /// CONTRACT_SHAPE: bounded-change.
    ///
    /// Given a Deleting workload whose head floor is `f`, with allocation rows of its
    ///   incarnation (and a row of another workload with a greater ordinal)
    /// When the completion is dispatched
    /// Then the head is Deleted and its floor is the greater of `f` and one above the
    ///      greatest ordinal among the workload's rows (never lower than `f`, and no
    ///      other workload's row counts), no row of the workload is in scope for that
    ///      head, and the first ordinal the next incarnation issues, the floor itself,
    ///      is in scope.
    #[test]
    fn completion_puts_the_floor_one_above_the_greatest_ordinal_without_lowering_it(
        floor in 0u32..30,
        ordinals in prop::collection::vec(1u32..40, 1..8),
        other_ordinal in 40u32..80,
    ) {
        runtime().block_on(async {
            let tmp = TempDir::new().expect("tempdir");
            let state = app_state(&tmp);
            seed_head_with_floor(&state, LifecyclePhase::Deleting, floor_of(floor), "raise").await;
            let mut rows: Vec<AllocStatusRow> =
                ordinals.iter().map(|ordinal| ended_row(&workload(), *ordinal)).collect();
            rows.push(ended_row(&WorkloadId::new(OTHER_WORKLOAD).expect("workload id"), other_ordinal));
            for row in &rows {
                write_row(&state, row.clone()).await;
            }

            let result = complete(&state, "raise").await;
            let head = read_head(&state).await;

            let greatest = ordinals.iter().copied().max().expect("at least one ordinal");
            prop_assert_eq!(result, Ok(()), "the completion must answer Ok");
            prop_assert!(
                matches!(head.phase, LifecyclePhase::Deleted { .. }),
                "the completion must leave the head Deleted"
            );
            prop_assert_eq!(
                head.alloc_floor,
                floor_of(floor.max(greatest + 1)),
                "completion must put the floor one above the greatest ordinal of the deleted incarnation, never below the floor it had"
            );
            let in_scope = in_scope_alloc_rows(&head, &workload(), rows.iter());
            prop_assert!(in_scope.is_empty(), "no row of the deleted incarnation may stay in scope");
            Ok::<(), proptest::test_runner::TestCaseError>(())
        })?;
    }

    /// Outcome anchor: OUT-WD-COMPLETION-FLOOR
    /// CONTRACT_SHAPE: bounded-change.
    ///
    /// Given a Deleting workload with any number of allocation rows, none included
    /// When the completion is dispatched, then dispatched again
    /// Then the second dispatch changes no key of the store, and a completion over no
    ///      rows leaves the floor as it was.
    #[test]
    fn completing_again_changes_nothing_and_no_rows_leave_the_floor_as_it_was(
        floor in 0u32..30,
        ordinals in prop::collection::vec(1u32..40, 0..6),
    ) {
        runtime().block_on(async {
            let tmp = TempDir::new().expect("tempdir");
            let state = app_state(&tmp);
            seed_head_with_floor(&state, LifecyclePhase::Deleting, floor_of(floor), "again").await;
            for ordinal in &ordinals {
                write_row(&state, ended_row(&workload(), *ordinal)).await;
            }

            let first = complete(&state, "again").await;
            let after_first = every_entry(&state).await;
            let head = read_head(&state).await;
            let second = complete(&state, "again").await;

            prop_assert_eq!(first, Ok(()), "the first completion must answer Ok");
            prop_assert_eq!(second, Ok(()), "a repeated completion must answer Ok");
            prop_assert_eq!(
                every_entry(&state).await,
                after_first,
                "a repeated completion must change no key"
            );
            if ordinals.is_empty() {
                prop_assert_eq!(
                    head.alloc_floor,
                    floor_of(floor),
                    "a completion over no rows must leave the floor as it was"
                );
            }
            Ok::<(), proptest::test_runner::TestCaseError>(())
        })?;
    }
}

// ---------------------------------------------------------------------------
// The revision rows a completed deletion evicts
// ---------------------------------------------------------------------------

/// Seed one revision row of `generation` under its content-hash key; returns its hash.
async fn seed_revision(
    state: &AppState,
    generation: u64,
    body: WorkloadRevisionBody,
) -> ContentHash {
    let revision = WorkloadRevision { generation, body };
    let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadRevisionEnvelope::latest(revision))
        .expect("archive the revision");
    let hash = ContentHash::of(bytes.as_ref());
    state
        .store
        .put(IntentKey::for_workload_revision(&workload(), &hash).as_bytes(), &bytes)
        .await
        .expect("seed the revision");
    hash
}

async fn retained_generations(state: &AppState) -> Vec<u64> {
    let rows = state
        .store
        .scan_prefix(IntentKey::workload_revision_prefix(&workload()).as_bytes())
        .await
        .expect("scan the revision rows");
    let mut generations: Vec<u64> = rows
        .iter()
        .map(|(_key, value)| {
            rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(value)
                .expect("the revision decodes through its envelope")
                .into_latest()
                .expect("the revision projects")
                .generation
        })
        .collect();
    generations.sort_unstable();
    generations
}

/// Outcome anchor: OUT-WD-REVISION-RETENTION
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a Deleting workload holding two revision rows beyond the retention
///   bound, whose oldest row is the `Declared` revision its `DeletionRequested`
///   row withdraws
/// When the completion is dispatched
/// Then the two oldest rows that are not protected are evicted, leaving exactly
///      the bound, and the withdrawn `Declared` row and the row the head names
///      stay although one of them is the oldest.
#[tokio::test]
async fn completion_evicts_the_oldest_unprotected_generations_and_never_a_protected_row() {
    let tmp = TempDir::new().expect("tempdir");
    let state = app_state(&tmp);
    let declared = seed_revision(
        &state,
        1,
        WorkloadRevisionBody::Declared { intent: Bytes::from_static(&[1]) },
    )
    .await;
    let bound = WORKLOAD_REVISION_RETENTION as u64;
    for generation in 2..=bound + 1 {
        let intent = Bytes::copy_from_slice(&generation.to_le_bytes());
        seed_revision(&state, generation, WorkloadRevisionBody::Declared { intent }).await;
    }
    let deletion_generation = bound + 2;
    let named = seed_revision(
        &state,
        deletion_generation,
        WorkloadRevisionBody::DeletionRequested {
            declared,
            request: DeletionRequest {
                actor: DeletionActor::Unattributed,
                requested_at: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000)),
                volumes: false,
            },
        },
    )
    .await;
    let head = WorkloadHeadV1 {
        generation: deletion_generation,
        revision: named,
        phase: LifecyclePhase::Deleting,
        alloc_floor: AllocFloor::ZERO,
    };
    let head_bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadHeadEnvelope::latest(head))
        .expect("archive the head");
    state
        .store
        .put(IntentKey::for_workload_head(&workload()).as_bytes(), &head_bytes)
        .await
        .expect("seed the head");
    assert_eq!(
        retained_generations(&state).await.len(),
        WORKLOAD_REVISION_RETENTION + 2,
        "precondition: the workload holds two rows beyond the bound"
    );

    let result = complete(&state, "revision eviction").await;

    assert_eq!(result, Ok(()), "the completion must answer Ok");
    let mut expected = vec![1];
    expected.extend(4..=deletion_generation);
    assert_eq!(
        retained_generations(&state).await,
        expected,
        "completion must evict the oldest generations that are not protected, and keep the \
         withdrawn Declared revision and the row the head names"
    );
}
