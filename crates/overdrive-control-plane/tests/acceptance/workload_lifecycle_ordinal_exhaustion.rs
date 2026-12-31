//! A workload whose allocation ordinals are used up has only its start withheld.
//!
//! Allocation ordinals are `u32`. A workload is ordinal-exhausted when a start would issue an
//! allocation and neither the head's incarnation floor nor the greatest stored ordinal leaves a
//! successor: either of them is `u32::MAX`. Hydration never refuses on an ordinal; the one
//! start decision withholds only the issue of a new allocation, and every other outcome of the
//! evaluation (stop, replacement stop, finalisation, deletion teardown) runs unchanged.
//!
//! Both causes are persisted through the production codec and ports (a stored row through the
//! observation store, a floor through the head the submit path writes) and each runs beside a
//! healthy control at `u32::MAX - 1`. The reconcile-level obligations live in
//! `overdrive-reconcilers` (`workload_lifecycle_ordinal_exhaustion`); the renderer line lives in
//! `overdrive-cli` (`workload_describe_exhausted_ordinals`).
//!
//! CONTRACT_SHAPE: bounded-change.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown, clippy::expect_fun_call)]

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use overdrive_control_plane::AppState;
use overdrive_control_plane::action_shim::dispatch_with_guest_network_provisioner_for_test;
use overdrive_control_plane::api::{AllocStatusResponse, DeleteWorkloadQuery};
use overdrive_control_plane::handlers::{AllocStatusQuery, alloc_status, delete_workload};
use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
use overdrive_core::TransitionReason;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::lineage::{
    AllocFloor, LifecyclePhase, WorkloadHeadEnvelope, WorkloadHeadV1,
};
use overdrive_core::aggregate::{
    DriverInput, IntentKey, ResourcesInput, Service, WorkloadIntent, WorkloadKind,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::codec::VersionedEnvelope as _;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{
    AllocationId, AllocationOrdinal, ContentHash, CorrelationKey, NodeId, WorkloadId,
};
use overdrive_core::reconcilers::{Action, HydrationContext, TargetResource, TickContext};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::{Driver, DriverRegistry, DriverType};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
};
use overdrive_reconcilers::{AnyReconciler, WorkloadLifecycle};
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::read_ports::{
    SimHeldSvidView, SimListenerFacts, SimServiceVipView, SimWorkflowLiveSet,
};
use overdrive_sim::adapters::vm_host_state::SimVmHostState;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::placement;
use tempfile::TempDir;

placement!(host_pure);

const WORKLOAD: &str = "payments-v2";

/// What leaves the workload without a successor ordinal, or the control that still has one.
#[derive(Clone, Copy, Debug)]
enum Cause {
    /// A stored allocation row numbered `u32::MAX`.
    StoredRow,
    /// A head whose incarnation floor is `u32::MAX`.
    HeadFloor,
    /// A stored row and a floor both at `u32::MAX - 1`: one ordinal remains.
    Control,
}

fn workload() -> WorkloadId {
    WorkloadId::new(WORKLOAD).expect("a valid workload id")
}

fn node() -> NodeId {
    NodeId::new("local").expect("node id")
}

fn ordinal(n: u32) -> AllocationOrdinal {
    n.to_string().parse().expect("an ordinal")
}

fn floor_of(n: u32) -> AllocFloor {
    AllocFloor::from_str(&n.to_string()).expect("a u32 floor")
}

/// A Service: a crashed row is restartable, so a start would issue an allocation. (A Job's only
/// terminal row is a natural exit, which issues nothing, so exhaustion would not apply to it.)
fn payments_service() -> Service {
    Service::from_submit(ServiceSpecInput {
        id: WORKLOAD.to_owned(),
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
        listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_owned() }],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    })
    .expect("a valid spec")
}

/// Re-persist the workload's head with `floor` as its incarnation floor, through the port.
async fn raise_floor<S: IntentStore + ?Sized>(store: &S, floor: u32) {
    let key = IntentKey::for_workload_head(&workload());
    let bytes = store.get(key.as_bytes()).await.expect("read head").expect("the head exists");
    let mut head = rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
        .expect("decode head")
        .into_latest()
        .expect("latest head");
    head.alloc_floor = floor_of(floor);
    let archived = rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadHeadEnvelope::latest(head))
        .expect("archive head");
    store.put(key.as_bytes(), &archived).await.expect("persist head");
}

async fn read_head<S: IntentStore + ?Sized>(store: &S) -> WorkloadHeadV1 {
    let key = IntentKey::for_workload_head(&workload());
    let bytes = store.get(key.as_bytes()).await.expect("head read").expect("a head");
    rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
        .expect("the head decodes through its envelope")
        .into_latest()
        .expect("latest head")
}

/// A crashed allocation row of the workload (a restart candidate), numbered `ordinal`, under an opaque id.
fn row(n: u32) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: AllocationId::new(&format!("alloc-{}", "a".repeat(32))).expect("opaque id"),
        workload_id: workload(),
        node_id: node(),
        state: AllocState::Failed,
        updated_at: LogicalTimestamp { counter: 1, writer: node() },
        reason: Some(TransitionReason::WorkloadCrashedImmediately {
            exit_code: Some(23),
            signal: None,
            stderr_tail: None,
        }),
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: ordinal(n),
    }
}

async fn write_row(obs: &dyn ObservationStore, n: u32) {
    obs.write_alloc_lifecycle(row(n), TransitionSource::Reconciler).await.expect("obs write");
}

/// Persist `cause` through the production ports: the head floor through the intent store, the
/// stored row through the observation store.
async fn persist<S: IntentStore + ?Sized>(store: &S, obs: &dyn ObservationStore, cause: Cause) {
    match cause {
        Cause::StoredRow => write_row(obs, u32::MAX).await,
        Cause::HeadFloor => raise_floor(store, u32::MAX).await,
        Cause::Control => {
            write_row(obs, u32::MAX - 1).await;
            raise_floor(store, u32::MAX - 1).await;
        }
    }
}

/// Hydrate `WorkloadLifecycle`'s actual projection for the workload; the error, if any, as text.
async fn hydrate(
    store: &LocalIntentStore,
    obs: &SimObservationStore,
    intent_redb_path: &std::path::Path,
) -> Result<(), String> {
    let drivers = DriverRegistry::new();
    let sim_host = SimVmHostState::new();
    let listener_facts = SimListenerFacts::new(BTreeMap::new());
    let service_vip_view = SimServiceVipView::new(BTreeMap::new());
    let workflow_live_set = SimWorkflowLiveSet::new(BTreeSet::new());
    let held_svid_view = SimHeldSvidView::new(BTreeMap::new());
    let node = node();
    let gateway = overdrive_control_plane::GatewayAppStateComposition::disabled();
    let ctx = HydrationContext {
        intent_store: store,
        observation_store: obs,
        drivers: &drivers,
        vm_host_state: &sim_host,
        listener_facts: &listener_facts,
        service_vip_view: &service_vip_view,
        workflow_live_set: &workflow_live_set,
        held_svid_view: &held_svid_view,
        guest_attachments: &overdrive_sim::adapters::SimGuestAttachmentView::new(
            overdrive_core::guest_network::GuestAttachmentOccupancy { held: 0, retiring: 0 },
            BTreeMap::new(),
        ),
        gateway_identity: gateway.identity_view(),
        programmed_services: &overdrive_sim::adapters::dataplane::SimDataplane::new(),
        volumes: &overdrive_core::traits::volume_backing::NoVolumePool,
        frontend_addrs: &overdrive_control_plane::dns_responder::frontend_addr_allocator::FrontendAddrAllocator::new(),
        node_id: &node,
        intent_redb_path,
    };
    let reconciler = AnyReconciler::WorkloadLifecycle(WorkloadLifecycle::canonical());
    let target = TargetResource::new(&format!("workload/{}", workload())).expect("valid target");
    reconciler.hydrate_actual(&ctx, &target).await.map(|_| ()).map_err(|error| format!("{error:?}"))
}

async fn hydrate_for(cause: Cause) -> Result<(), String> {
    let tmp = TempDir::new().expect("tmpdir");
    let intent_path = tmp.path().join("intent.redb");
    let store = LocalIntentStore::open(&intent_path).expect("intent store");
    declare_workload(&store, &WorkloadIntent::Service(payments_service())).await;
    let obs = SimObservationStore::single_peer(node());
    persist(&store, &obs, cause).await;
    hydrate(&store, &obs, &intent_path).await
}

const NEVER_REFUSES: &str = "hydrate_actual must never refuse on an ordinal";

/// Control: one ordinal below the ceiling still leaves a successor, so hydration succeeds.
#[tokio::test]
async fn hydration_succeeds_for_the_control_one_ordinal_below_the_last() {
    hydrate_for(Cause::Control).await.expect("a stored row and a floor at u32::MAX - 1 hydrate");
}

#[tokio::test]
async fn hydration_succeeds_for_a_stored_row_at_the_last_ordinal() {
    if let Err(refusal) = hydrate_for(Cause::StoredRow).await {
        panic!("{NEVER_REFUSES}: a stored row at u32::MAX was refused with {refusal}");
    }
}

#[tokio::test]
async fn hydration_succeeds_for_a_head_floor_at_the_last_ordinal() {
    if let Err(refusal) = hydrate_for(Cause::HeadFloor).await {
        panic!("{NEVER_REFUSES}: a head floor at u32::MAX was refused with {refusal}");
    }
}

// ---------------------------------------------------------------------------
// The wire field: GET /v1/allocs?job=<id>
// ---------------------------------------------------------------------------

async fn app_state(tmp: &TempDir) -> AppState {
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime");
    runtime.register(overdrive_control_plane::workload_lifecycle()).await.expect("register");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(node()));
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));
    let allocator =
        overdrive_control_plane::test_default_allocator(Arc::clone(&store) as Arc<dyn IntentStore>);
    AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        driver,
        Arc::new(SimClock::new()) as Arc<dyn overdrive_core::traits::clock::Clock>,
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
    )
}

async fn response_for(cause: Cause) -> AllocStatusResponse {
    let tmp = TempDir::new().expect("tmpdir");
    let state = app_state(&tmp).await;
    declare_workload(&*state.store, &WorkloadIntent::Service(payments_service())).await;
    persist(&*state.store, state.obs.as_ref(), cause).await;
    alloc_status(State(state.clone()), Query(AllocStatusQuery { job: Some(WORKLOAD.to_owned()) }))
        .await
        .expect("alloc_status")
        .0
}

/// Control: a workload with a successor ordinal does not report exhaustion.
#[tokio::test]
async fn the_control_does_not_report_ordinals_exhausted() {
    let response = response_for(Cause::Control).await;
    assert!(
        !response.ordinals_exhausted,
        "GET /v1/allocs must report ordinals_exhausted: false for a workload one ordinal below the last"
    );
}

#[tokio::test]
async fn a_stored_row_at_the_last_ordinal_is_reported_exhausted() {
    let response = response_for(Cause::StoredRow).await;
    assert!(
        response.ordinals_exhausted,
        "GET /v1/allocs must report ordinals_exhausted: true for a stored row at u32::MAX"
    );
}

#[tokio::test]
async fn a_head_floor_at_the_last_ordinal_is_reported_exhausted() {
    let response = response_for(Cause::HeadFloor).await;
    assert!(
        response.ordinals_exhausted,
        "GET /v1/allocs must report ordinals_exhausted: true for a head floor at u32::MAX"
    );
}

// ---------------------------------------------------------------------------
// Deletion teardown still completes, with the floor saturated at u32::MAX
// ---------------------------------------------------------------------------

/// Dispatch one `CompleteWorkloadDeletion` through the action shim, the production executor path.
async fn complete_deletion(state: &AppState) {
    let correlation = CorrelationKey::derive(
        "workload-lifecycle/payments-v2",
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
    dispatch_with_guest_network_provisioner_for_test(vec![action], state, &tick, owner.as_ref())
        .await
        .expect("the completion executor answers Ok");
}

/// Mark the head `Deleting`, as the delete route leaves it.
async fn begin_deletion<S: IntentStore + ?Sized>(store: &S) {
    let key = IntentKey::for_workload_head(&workload());
    let mut head = read_head(store).await;
    head.phase = LifecyclePhase::Deleting;
    let archived = rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadHeadEnvelope::latest(head))
        .expect("archive head");
    store.put(key.as_bytes(), &archived).await.expect("persist head");
}

async fn deletion_outcome(cause: Cause) -> WorkloadHeadV1 {
    let tmp = TempDir::new().expect("tmpdir");
    let state = app_state(&tmp).await;
    declare_workload(&*state.store, &WorkloadIntent::Service(payments_service())).await;
    persist(&*state.store, state.obs.as_ref(), cause).await;
    begin_deletion(&*state.store).await;
    complete_deletion(&state).await;
    read_head(&*state.store).await
}

#[tokio::test]
async fn deleting_the_control_completes_with_the_floor_at_the_last_ordinal() {
    let head = deletion_outcome(Cause::Control).await;
    assert!(
        matches!(head.phase, LifecyclePhase::Deleted { .. }),
        "the control's deletion completes"
    );
    assert_eq!(
        head.alloc_floor,
        floor_of(u32::MAX),
        "the floor rises one above the greatest ordinal"
    );
}

#[tokio::test]
async fn deleting_a_workload_whose_stored_row_holds_the_last_ordinal_completes_saturated() {
    let head = deletion_outcome(Cause::StoredRow).await;
    assert!(
        matches!(head.phase, LifecyclePhase::Deleted { .. }),
        "the deletion runs to completion"
    );
    assert_eq!(
        head.alloc_floor,
        floor_of(u32::MAX),
        "the floor saturates at u32::MAX, never wraps"
    );
}

#[tokio::test]
async fn deleting_a_workload_whose_head_floor_is_the_last_ordinal_completes_saturated() {
    let head = deletion_outcome(Cause::HeadFloor).await;
    assert!(
        matches!(head.phase, LifecyclePhase::Deleted { .. }),
        "the deletion runs to completion"
    );
    assert_eq!(
        head.alloc_floor,
        floor_of(u32::MAX),
        "the floor saturates at u32::MAX, never wraps"
    );
}

/// A redeclare of an id whose floor is `u32::MAX` carries the floor on its `Declared` head with
/// no in-scope row; it is declared, and it is deletable, running to completion saturated.
#[tokio::test]
async fn a_redeclared_id_whose_floor_is_the_last_ordinal_is_deletable() {
    let tmp = TempDir::new().expect("tmpdir");
    let state = app_state(&tmp).await;
    declare_workload(&*state.store, &WorkloadIntent::Service(payments_service())).await;
    raise_floor(&*state.store, u32::MAX).await;
    let declared = read_head(&*state.store).await;
    assert_eq!(declared.phase, LifecyclePhase::Declared, "the redeclared id is declared");
    assert_eq!(declared.alloc_floor, floor_of(u32::MAX), "the floor is carried by the new head");
    begin_deletion(&*state.store).await;
    complete_deletion(&state).await;
    let deleted = read_head(&*state.store).await;
    assert!(matches!(deleted.phase, LifecyclePhase::Deleted { .. }), "the redeclared id deletes");
    assert_eq!(deleted.alloc_floor, floor_of(u32::MAX), "the floor stays saturated");
}

// ---------------------------------------------------------------------------
// A withheld start is not announced as a restart; a deleting workload is not "exhausted"
// ---------------------------------------------------------------------------

/// The stream's `will_restart` is `restart_status_for_alloc(..).1`: the one decision the
/// reconciler also makes.
async fn will_restart_for(n: u32) -> bool {
    let tmp = TempDir::new().expect("tmpdir");
    let mut runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime");
    runtime.register(overdrive_control_plane::workload_lifecycle()).await.expect("register");
    let target = TargetResource::new(&format!("workload/{WORKLOAD}")).expect("target");
    let failed = row(n);
    runtime.restart_status_for_alloc(&target, WorkloadKind::Service, true, &[&failed], 0).1
}

#[tokio::test]
async fn the_control_failed_row_is_announced_as_restarting() {
    assert!(
        will_restart_for(u32::MAX - 1).await,
        "a Failed Service row one ordinal below the last restarts"
    );
}

#[tokio::test]
#[should_panic(expected = "will_restart must be false for an ordinal-exhausted workload")]
async fn a_failed_row_at_the_last_ordinal_is_not_announced_as_restarting() {
    assert!(
        !will_restart_for(u32::MAX).await,
        "will_restart must be false for an ordinal-exhausted workload: the reconciler withholds its restart"
    );
}

/// Delete `cause`'s workload through the production route and read `GET /v1/allocs` after.
async fn response_while_deleting(cause: Cause) -> (bool, AllocStatusResponse) {
    let tmp = TempDir::new().expect("tmpdir");
    let state = app_state(&tmp).await;
    declare_workload(&*state.store, &WorkloadIntent::Service(payments_service())).await;
    persist(&*state.store, state.obs.as_ref(), cause).await;
    let query = || Query(AllocStatusQuery { job: Some(WORKLOAD.to_owned()) });
    let before = alloc_status(State(state.clone()), query()).await.expect("alloc_status").0;
    delete_workload(
        State(state.clone()),
        HeaderMap::new(),
        Path(WORKLOAD.to_owned()),
        Query(DeleteWorkloadQuery { volumes: false }),
    )
    .await
    .expect("the delete is accepted");
    let after = alloc_status(State(state.clone()), query()).await.expect("alloc_status").0;
    (before.ordinals_exhausted, after)
}

/// Deletion withdraws the workload from placement, so no start is withheld: the flag is a fact
/// about a start that would happen, and none will.
#[tokio::test]
#[should_panic(expected = "ordinals_exhausted: false while the workload is Deleting")]
async fn a_deleting_workload_is_not_reported_ordinals_exhausted() {
    for cause in [Cause::StoredRow, Cause::HeadFloor] {
        let (before, after) = response_while_deleting(cause).await;
        assert!(before, "setup: the declared workload ({cause:?}) is exhausted");
        assert!(
            matches!(
                after.lifecycle,
                overdrive_control_plane::api::WorkloadLifecycleBody::Deleting { .. }
            ),
            "setup: the head is Deleting ({cause:?})"
        );
        assert!(
            !after.ordinals_exhausted,
            "GET /v1/allocs must report ordinals_exhausted: false while the workload is Deleting ({cause:?})"
        );
    }
}
