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
//! The second half of the guard, a stored allocation row whose ordinal is `u32::MAX`, needs the
//! ordinal field on the row and has no test here yet.
//!
//! CONTRACT_SHAPE: bounded-change.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use overdrive_core::aggregate::lineage::{AllocFloor, WorkloadHeadEnvelope};
use overdrive_core::aggregate::{
    DriverInput, IntentKey, Job, JobSpecInput, ResourcesInput, WorkloadIntent,
};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::codec::VersionedEnvelope as _;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{NodeId, WorkloadId};
use overdrive_core::reconcilers::{HydrateError, HydrationContext, TargetResource};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::driver::DriverRegistry;
use overdrive_core::traits::intent_store::IntentStore;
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
        observation_store: &obs,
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
