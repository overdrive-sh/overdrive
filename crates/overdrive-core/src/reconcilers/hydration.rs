//! [`HydrationContext`] and [`HydrateError`] — the hydration boundary types
//! (ADR-0086 D1/D3/D5).
//!
//! ADR-0086 reverses the ADR-0036 "runtime owns all hydration" ruling for the
//! intent + observation half: reconcilers own their hydration as the async
//! `Reconciler::hydrate_desired` / `hydrate_actual` trait methods. Those methods
//! read every fact they need through [`HydrationContext`] — a borrow-bundle of
//! the injected read-ports + already-core stores/registry + plain data — instead
//! of reaching concrete `AppState` fields. The control-plane composition root
//! builds one `HydrationContext` per tick and passes it to
//! `AnyReconciler::hydrate_*` (wired in step 03; at 02-01 nothing calls the
//! hydrate methods yet — they are `todo!` scaffolds).
//!
//! **S1 acceptance invariant (ADR-0086 D5):** `HydrationContext` carries a
//! handle for EVERY surface any `hydrate_*` body reads, and NO more — post
//! ADR-0087 there is NO restart-budget surface (the cross-read was removed at
//! its root). The "read every `hydrate_*` body" audit is the evidence; the
//! S-ROH-B-09 structural test enumerates the field set against the ADR-0086 D5
//! read-surface list.

use std::path::Path;

use crate::gateway_identity::GatewayIdentityView;
use crate::id::{AllocationId, NodeId, WorkloadId};
use crate::traits::driver::DriverRegistry;
use crate::traits::intent_store::IntentStore;
use crate::traits::observation_store::ObservationStore;
use crate::traits::vm_host_state::VmHostState;
use crate::traits::volume_backing::VolumeFacts;
use crate::traits::{
    GuestAttachmentView, HeldSvidView, ListenerFacts, ProgrammedServiceView, ServiceVipView,
    WorkflowLiveSet,
};

/// Read-only view of the stable per-workload frontend address `F`
/// (workload-deletion hydration port).
///
/// Implemented by the one `FrontendAddrAllocator` the node composes; lent to
/// hydration as [`HydrationContext::frontend_addrs`].
pub trait FrontendAddrView: Send + Sync {
    /// The frontend address currently held for `name`, or `None` when none is
    /// held. Read-only; never assigns.
    fn frontend_of(&self, name: &crate::id::MeshServiceName) -> Option<std::net::Ipv4Addr>;
}

/// The borrow-bundle a reconciler's `hydrate_desired` / `hydrate_actual` reads
/// its facts through (ADR-0086 D5).
///
/// Every field is a surface some moved `hydrate_*` body reads:
///
/// * [`IntentStore`] / [`ObservationStore`] — already-core stores (`get` /
///   `scan_prefix` / the `*_rows` observation reads).
/// * [`DriverRegistry`] — already-core; `Driver::live_allocations` for VM
///   supervision (`state.drivers.get(Vm).live_allocations()`).
/// * [`VmHostState`] — already-core; the vm-reclamation host observation
///   (`state.vm_host_state.observe()`).
/// * [`ListenerFacts`] / [`ServiceVipView`] / [`WorkflowLiveSet`] /
///   [`HeldSvidView`] — the four NEW narrow read-ports (ADR-0086 D5) that make
///   the previously-concrete hydration surfaces DST-injectable.
/// * [`GuestAttachmentView`] — the fifth read-port (D-295-R8, ADR-0134): node
///   guest-attachment occupancy and per-allocation leases.
/// * `node_id` / `intent_redb_path` — plain data threaded in (not
///   traits).
///
/// It is a **borrow bundle**: no owned allocation, no clone of the underlying
/// state — the composition root lends each handle for the duration of one tick.
/// There is deliberately NO restart-budget surface — ADR-0087 (single restart
/// authority) eliminated the cross-reconciler restart-budget read at its root,
/// so no `RestartBudgetView` port exists.
pub struct HydrationContext<'a> {
    /// Intent SSOT reads (`get` / `scan_prefix`).
    pub intent_store: &'a dyn IntentStore,
    /// Observation reads (the `*_rows` surfaces).
    pub observation_store: &'a dyn ObservationStore,
    /// Driver registry — `Driver::live_allocations` for VM supervision.
    pub drivers: &'a DriverRegistry,
    /// Host observation for vm-reclamation (`observe()`).
    pub vm_host_state: &'a dyn VmHostState,
    /// Per-`ServiceId` listener-fact read port (ADR-0086 D5).
    pub listener_facts: &'a dyn ListenerFacts,
    /// Assigned-VIP read port over the allocator memo (ADR-0086 D5).
    pub service_vip_view: &'a dyn ServiceVipView,
    /// Live-workflow-instance snapshot read port (ADR-0086 D5).
    pub workflow_live_set: &'a dyn WorkflowLiveSet,
    /// Global node-held SVID snapshot read port (ADR-0086 D5).
    pub held_svid_view: &'a dyn HeldSvidView,
    /// Node guest-attachment occupancy read port (D-295-R8, ADR-0134).
    // RED scaffold (D-295-R8): consumed in DELIVER step 07-03.
    pub guest_attachments: &'a dyn GuestAttachmentView,
    /// The one gateway-identity read port (non-secret desired epoch and
    /// current facts). Only `GatewaySvidLifecycle` reads it; a disabled
    /// serve supplies the canonical empty view (epoch one, no subject, no
    /// current facts).
    pub gateway_identity: &'a dyn GatewayIdentityView,
    /// The programmed service map read port (D-20, ADR-0324).
    pub programmed_services: &'a dyn ProgrammedServiceView,
    /// The node's volume pool presence read port: the composed backing when a
    /// pool exists, [`NoVolumePool`](crate::traits::volume_backing::NoVolumePool)
    /// when none is composed.
    pub volumes: &'a dyn VolumeFacts,
    /// The stable per-workload frontend address `F` read port: the one
    /// `FrontendAddrAllocator` the node composes, read independently of the
    /// listener facts so a boot that rebuilds `F` with no facts still sees it.
    pub frontend_addrs: &'a dyn FrontendAddrView,
    /// The local node id (plain data).
    pub node_id: &'a NodeId,
    /// Path to the intent redb file (plain data — some hydrate bodies need the
    /// on-disk path, not just the store handle).
    pub intent_redb_path: &'a Path,
}

/// The hydration-boundary error (ADR-0086 D3), returned by
/// `Reconciler::hydrate_desired` / `hydrate_actual` and forwarded by
/// `AnyReconciler::hydrate_*`.
///
/// Variants mirror the failure modes the current central hydrate bodies already
/// produce (`ConvergenceError::{IntentRead, ObservationRead, IntentDecode}` in
/// `reconciler_runtime.rs`). The runtime converts at the call site via a
/// `ConvergenceError: From<HydrateError>` `#[from]` variant — added in step 03
/// where the runtime call site is wired, so the tick loop keeps consuming
/// `ConvergenceError`. (At 02-01 nothing calls hydrate, so no `From` impl is
/// wired yet.)
///
/// **Name note:** ADR-0036 §Consequences retired an *older* `HydrateError` (the
/// per-reconciler libSQL read error). This is a **new, distinct** type reusing
/// the name — the hydration-boundary error, not the libSQL read error; the two
/// never coexist.
#[derive(Debug, thiserror::Error)]
pub enum HydrateError {
    /// An `IntentStore` read failed during hydration.
    #[error("intent read failed: {0}")]
    IntentRead(String),
    /// An `ObservationStore` read failed during hydration.
    #[error("observation read failed: {0}")]
    ObservationRead(String),
    /// A persisted intent failed to decode through its rkyv-envelope codec.
    /// Intent is the load-bearing SSOT (ADR-0048 §3 asymmetry): an undecodable
    /// intent REFUSES — it is NOT log-and-skipped like an observation row.
    #[error("intent decode failed: {0}")]
    IntentDecode(String),
    /// The [`TargetResource`](crate::reconcilers::TargetResource) a hydrate body
    /// was asked to project did not carry a well-formed id for that reconciler's
    /// shape (e.g. `workload/<invalid>` / `service/<invalid>`). This mirrors the
    /// pre-move central `ConvergenceError::TargetShape` the free-fn hydrate
    /// bodies produced from `workload_id_from_target` / `service_id_from_target`;
    /// it is a distinct failure mode from a store read, so it carries its own
    /// variant (per `.claude/rules/development.md` § "Errors").
    #[error("invalid target resource: {0}")]
    TargetShape(String),
    /// A read of the programmed service map failed (D-20, ADR-0324): the
    /// `Display` of the `DataplaneError` the read returned.
    #[error("programmed service map read failed: {0}")]
    DataplaneRead(String),
    /// A read of the volume pool's presence report failed
    /// (`VolumeFacts::presence`): the `Display` of the `VolumeBackingError`
    /// the read returned. The evaluation ends; a failed report is never read
    /// as a volume that is absent.
    #[error("volume pool presence read failed: {0}")]
    VolumeRead(String),
    /// An observation row violates the Running => workload address contract:
    /// a Running Service allocation carries no workload address, so no backend
    /// address can be derived for it (ADR-0276). The tick for that Service
    /// target fails with this error and no `ServiceBackendRow` is written until
    /// the row is corrected.
    #[error(
        "Running Service allocation {alloc_id} carries no workload address; \
         a Running Service allocation must carry its workload address"
    )]
    RunningAllocationWithoutWorkloadAddr {
        /// The Running allocation whose row carries no workload address.
        alloc_id: AllocationId,
    },
    /// The workload's allocation ordinals are exhausted: the greater of its
    /// incarnation floor and its greatest in-scope ordinal is `u32::MAX`, so
    /// no successor can be numbered. The evaluation ends with no View write
    /// and no dispatch; the workload keeps its allocations (ADR-0413,
    /// feature `random-allocation-identity` § 3.1).
    #[error("workload {workload_id} has exhausted its allocation ordinals")]
    OrdinalExhausted {
        /// The workload whose ordinal space is exhausted.
        workload_id: WorkloadId,
    },
}
