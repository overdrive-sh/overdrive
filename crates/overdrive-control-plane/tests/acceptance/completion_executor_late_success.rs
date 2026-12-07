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
use overdrive_core::aggregate::IntentKey;
use overdrive_core::aggregate::lineage::{
    AllocFloor, LifecyclePhase, WorkloadHeadEnvelope, WorkloadHeadV1,
};
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::{ContentHash, CorrelationKey, NodeId, WorkloadId};
use overdrive_core::reconcilers::{Action, TickContext};
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::placement;
use tempfile::TempDir;

placement!(host_pure);

const WORKLOAD: &str = "nightly-report";
const NO_OP: &str = "completion executor on a non-Deleting head must be a no-op that answers Ok";

fn app_state(tmp: &TempDir) -> AppState {
    let runtime =
        ReconcilerRuntime::new_with_redb_view_store_for_test(tmp.path()).expect("runtime");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
    let obs: Arc<dyn ObservationStore> =
        Arc::new(SimObservationStore::single_peer(NodeId::from_str("node-a").expect("node id"), 0));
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
    let key = catch_unwind(AssertUnwindSafe(|| IntentKey::for_workload_head(&workload())))
        .unwrap_or_else(|_| {
            panic!("{NO_OP} ({case}): the head key `IntentKey::for_workload_head` must exist to seed it")
        });
    let head = WorkloadHeadV1 {
        generation: 4,
        revision: ContentHash::from_bytes([0x44; 32]),
        phase,
        alloc_floor: AllocFloor::ZERO,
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
#[should_panic(
    expected = "completion executor on a non-Deleting head must be a no-op that answers Ok (deleted head)"
)]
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
#[should_panic(
    expected = "completion executor on a non-Deleting head must be a no-op that answers Ok (redeployed head)"
)]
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
#[should_panic(
    expected = "completion executor on a non-Deleting head must be a no-op that answers Ok (head absent)"
)]
async fn a_completion_for_an_id_without_a_head_is_a_no_op() {
    let tmp = TempDir::new().expect("tempdir");
    let state = app_state(&tmp);
    let before = every_entry(&state).await;

    let result = complete(&state, "head absent").await;

    assert_eq!(result, Ok(()), "{NO_OP} (head absent)");
    assert_eq!(every_entry(&state).await, before, "{NO_OP} (head absent): no key changed");
}
