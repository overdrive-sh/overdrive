//! A workload whose allocation ordinals are used up is refused at hydration, not numbered past
//! the end.
//!
//! Allocation ordinals are `u32`. A workload head persisted through the intent store carries the
//! incarnation floor the next allocation is numbered above. A floor at `u32::MAX` leaves no
//! successor to issue, so `WorkloadLifecycle::hydrate_actual` ends the evaluation with
//! `HydrateError::OrdinalExhausted { workload_id }`; the runtime's existing hydrate-error
//! contract then writes no View and dispatches nothing.
//!
//! The head is the one the submit path writes, read back and re-persisted with a raised floor
//! through the intent-store port. A floor below the ceiling hydrates, so the refusal is the
//! ceiling's and not an unconditional one.
//!
//! The second half of the guard is a stored allocation row whose ordinal is `u32::MAX`: the
//! observation store is node-local, so such a row can only come from a corrupted or hand-edited
//! file that still decodes, and hydration refuses it the same way.
//!
//! CONTRACT_SHAPE: bounded-change.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use overdrive_core::TransitionReason;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::aggregate::lineage::{AllocFloor, WorkloadHeadEnvelope};
use overdrive_core::aggregate::{
    DriverInput, IntentKey, Job, JobSpecInput, ResourcesInput, WorkloadIntent,
};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::codec::VersionedEnvelope as _;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{AllocationId, AllocationOrdinal, NodeId, WorkloadId};
use overdrive_core::reconcilers::{HydrateError, HydrationContext, TargetResource};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::DriverRegistry;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
};
use overdrive_reconcilers::{AnyReconciler, WorkloadLifecycle};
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

/// Re-persist the workload's head with `floor` as its incarnation floor.
async fn raise_floor(store: &LocalIntentStore, workload: &WorkloadId, floor: u32) {
    let key = IntentKey::for_workload_head(workload);
    let bytes = store.get(key.as_bytes()).await.expect("read head").expect("the head exists");
    let mut head = rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
        .expect("decode head")
        .into_latest()
        .expect("latest head");
    head.alloc_floor = AllocFloor::from_str(&floor.to_string()).expect("a u32 floor");
    let archived = rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadHeadEnvelope::latest(head))
        .expect("archive head");
    store.put(key.as_bytes(), &archived).await.expect("persist head");
}

/// Hydrate `WorkloadLifecycle`'s actual projection for `workload` over `store`.
async fn hydrate(
    store: &LocalIntentStore,
    intent_redb_path: &std::path::Path,
    workload: &WorkloadId,
) -> Result<(), HydrateError> {
    let obs = SimObservationStore::single_peer(NodeId::new("local").expect("node id"));
    hydrate_over(store, &obs, intent_redb_path, workload).await
}

/// Hydrate `WorkloadLifecycle`'s actual projection for `workload` over `store` and `obs`.
async fn hydrate_over(
    store: &LocalIntentStore,
    obs: &SimObservationStore,
    intent_redb_path: &std::path::Path,
    workload: &WorkloadId,
) -> Result<(), HydrateError> {
    let drivers = DriverRegistry::new();
    let sim_host = SimVmHostState::new();
    let listener_facts = SimListenerFacts::new(BTreeMap::new());
    let service_vip_view = SimServiceVipView::new(BTreeMap::new());
    let workflow_live_set = SimWorkflowLiveSet::new(BTreeSet::new());
    let held_svid_view = SimHeldSvidView::new(BTreeMap::new());
    let node = NodeId::new("local").expect("node id");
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
    let target = TargetResource::new(&format!("workload/{workload}")).expect("valid target");
    reconciler.hydrate_actual(&ctx, &target).await.map(|_| ())
}

fn payments_job() -> Job {
    Job::from_submit(JobSpecInput {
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
    })
    .expect("a valid spec")
}

/// Persist a terminated allocation row of `workload` numbered `ordinal`.
async fn write_row(obs: &SimObservationStore, workload: &WorkloadId, ordinal: &str) {
    let node = NodeId::new("local").expect("node id");
    let row = AllocStatusRow {
        alloc_id: AllocationId::new(&format!("alloc-{}", "a".repeat(32))).expect("opaque id"),
        workload_id: workload.clone(),
        node_id: node.clone(),
        state: AllocState::Terminated,
        updated_at: LogicalTimestamp { counter: 1, writer: node },
        reason: Some(TransitionReason::Started),
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: None,
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: AllocationOrdinal::from_str(ordinal).expect("an ordinal"),
    };
    obs.write_alloc_lifecycle(row, TransitionSource::Reconciler).await.expect("obs write");
}

/// A stored allocation whose ordinal is the last one leaves no successor to number, so
/// hydration refuses the workload; one ordinal below the ceiling it still hydrates.
#[tokio::test]
#[should_panic(
    expected = "must refuse a workload whose greatest stored allocation ordinal is u32::MAX"
)]
async fn hydration_refuses_a_workload_whose_stored_allocation_holds_the_last_ordinal() {
    let tmp = TempDir::new().expect("tmpdir");
    let intent_path = tmp.path().join("intent.redb");
    let store = LocalIntentStore::open(&intent_path).expect("intent store");
    let workload = declare_workload(&store, &WorkloadIntent::Job(payments_job())).await;

    // Healthy baseline: a stored ordinal one below the ceiling still hydrates.
    let below = SimObservationStore::single_peer(NodeId::new("local").expect("node id"));
    write_row(&below, &workload, &(u32::MAX - 1).to_string()).await;
    hydrate_over(&store, &below, &intent_path, &workload)
        .await
        .expect("a stored ordinal below u32::MAX leaves a successor to number");

    // The fault: the stored row holds the last ordinal.
    let at_ceiling = SimObservationStore::single_peer(NodeId::new("local").expect("node id"));
    write_row(&at_ceiling, &workload, &u32::MAX.to_string()).await;
    let refused = hydrate_over(&store, &at_ceiling, &intent_path, &workload).await;

    match refused {
        Err(HydrateError::OrdinalExhausted { workload_id }) => {
            assert_eq!(workload_id, workload, "the refusal names the exhausted workload");
        }
        other => panic!(
            "hydrate_actual must refuse a workload whose greatest stored allocation ordinal is \
             u32::MAX with OrdinalExhausted, got {other:?}",
        ),
    }
}

#[tokio::test]
#[should_panic(expected = "must refuse a workload whose incarnation floor is u32::MAX")]
async fn hydration_refuses_a_workload_whose_incarnation_floor_is_the_last_ordinal() {
    let tmp = TempDir::new().expect("tmpdir");
    let intent_path = tmp.path().join("intent.redb");
    let store = LocalIntentStore::open(&intent_path).expect("intent store");
    let job = Job::from_submit(JobSpecInput {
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
    })
    .expect("a valid spec");
    let workload = declare_workload(&store, &WorkloadIntent::Job(job)).await;

    // Healthy baseline: a floor below the ceiling still hydrates.
    raise_floor(&store, &workload, u32::MAX - 1).await;
    hydrate(&store, &intent_path, &workload)
        .await
        .expect("a floor below u32::MAX leaves a successor to number, so hydration succeeds");

    // The fault: the floor reaches the last ordinal.
    raise_floor(&store, &workload, u32::MAX).await;
    let refused = hydrate(&store, &intent_path, &workload).await;

    match refused {
        Err(HydrateError::OrdinalExhausted { workload_id }) => {
            assert_eq!(workload_id, workload, "the refusal names the exhausted workload");
        }
        other => panic!(
            "hydrate_actual must refuse a workload whose incarnation floor is u32::MAX with \
             OrdinalExhausted, got {other:?}",
        ),
    }
}
