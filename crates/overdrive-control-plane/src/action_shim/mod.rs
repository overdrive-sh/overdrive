//! Action shim — the single async I/O boundary in the convergence
//! loop. Per ADR-0023.
//!
//! The shim consumes `Vec<Action>` emitted by the reconciler runtime
//! (after `reconcile` returns), dispatches allocation-management
//! actions to `&dyn Driver`, and writes resulting `AllocStatusRow`s
//! to `&dyn ObservationStore`. All `.await` points in the
//! post-reconcile pipeline live here — `reconcile` itself is
//! synchronous + pure per ADR-0013.
//!
//! # Module path
//!
//! Per ADR-0023 §1, the canonical module path is
//! `overdrive_control_plane::reconciler_runtime::action_shim`. The
//! existing `reconciler_runtime` is currently a single .rs file;
//! during DELIVER's first refactor pass, it becomes a directory and
//! this module is re-exported from inside it. For Phase 1 the shim
//! lives at the crate root as `action_shim` and is re-exported under
//! the canonical path via `pub mod` in lib.rs.

use std::sync::Arc;

use overdrive_core::TransitionReason;
use overdrive_core::eval_broker::Evaluation;
#[cfg(test)]
use overdrive_core::eval_broker::EvaluationBroker;
use overdrive_core::eval_broker::EvaluationEligibility;
use overdrive_core::id::{
    AllocationId, AllocationOrdinal, ContentHash, CorrelationKey, NodeId, SpiffeId, WorkloadId,
};
use overdrive_core::reconcilers::TargetResource;
use overdrive_core::reconcilers::{Action, TickContext};
use overdrive_core::traits::ca::Ca;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::dataplane::Dataplane;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, Driver, DriverError, DriverRegistry, DriverStartClass,
    DriverStartFailure, DriverType, EndObservation, ExitKind, LaunchSupersession, ObservedExit,
    VmStartFailure,
};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRow, AllocLifecyclePredecessor, AllocState, AllocStatusRow, CrashFacts,
    LogicalTimestamp, ObservationStore, ObservationStoreError,
};
use overdrive_core::traits::vm_host_state::VmHostState;
use overdrive_core::traits::vmm::VM_BOOT_DEADLINE;
use overdrive_core::traits::volume_backing::VolumeBacking;
use overdrive_core::transition_reason::TerminalCondition;
use overdrive_dataplane::allocators::{PersistentAllocatorError, PersistentServiceVipAllocator};
use tokio::sync::broadcast;

use crate::api::{AllocStateWire, TransitionSource};
use crate::gateway_composition::GatewayIdentityActionComposition;
use crate::guest_network::GuestNetworkProvisioner;
use crate::identity_mgr::IdentityMgr;
use crate::journal::WorkflowId;
use crate::reconciler_runtime::ReconcilerRuntime;
use crate::workflow_runtime::WorkflowEngine;
use overdrive_core::guest_transport::GuestTransportAssignment;
use overdrive_core::net::ListenPort;
// transparent-mtls-host-socket (D-MTLS-16/17, GH #26; step 06-03) — the
// (β) lifecycle component the shim fires alongside the driver hooks.
use overdrive_reconcilers::workload_lifecycle::{
    AllocationAttemptEvent, AllocationAttemptTransition, allocation_attempt_transition,
};
use overdrive_worker::mtls_intercept_worker::{
    MtlsInterceptInstallError, MtlsInterceptStopError, MtlsInterceptWorker,
};

/// The guest-flow owner's provisioning port, the address pool and the
/// owner's bound listener ports (PORTS-CONFIG; `None` until the owner
/// reported them after boot step 9).
type GuestNetworkProvisionerAndPool<'a> = Option<(
    &'a dyn GuestNetworkProvisioner,
    &'a crate::guest_network::GuestAddressPool,
    Option<overdrive_core::guest_transport::GuestFlowPorts>,
)>;

/// Submission route for action-shim dispatch. Production holds the runtime,
/// which is the only production path that can submit to its broker. The
/// standalone broker variant exists for the action-shim's isolated tests.
pub(super) enum EvaluationSubmission<'a> {
    Runtime(&'a ReconcilerRuntime),
    #[cfg(test)]
    Standalone(&'a parking_lot::Mutex<EvaluationBroker>),
}

impl EvaluationSubmission<'_> {
    pub(super) fn submit(
        &self,
        evaluation: Evaluation,
        now: std::time::Instant,
        eligibility: EvaluationEligibility,
    ) {
        match self {
            Self::Runtime(runtime) => {
                runtime.submit_evaluation(evaluation, now, eligibility);
            }
            #[cfg(test)]
            Self::Standalone(broker) => broker.lock().submit(evaluation, now, eligibility),
        }
    }

    /// The convergence lane's supersession signal for the workload `workload`
    /// (ADR-0334). The standalone broker has no lanes: an unraised signal.
    fn lane_supersession(&self, workload: &WorkloadId) -> Arc<dyn LaunchSupersession> {
        match self {
            Self::Runtime(runtime) => match TargetResource::new(&format!("workload/{workload}")) {
                Ok(target) => runtime.lane_supersession(&target),
                Err(_) => Arc::new(crate::reconciler_runtime::LaneSupersession::unraised()),
            },
            #[cfg(test)]
            Self::Standalone(_) => {
                Arc::new(crate::reconciler_runtime::LaneSupersession::unraised())
            }
        }
    }
}

/// Allocation-scoped lifecycle boundary for transparent mTLS interception.
///
/// The action shim owns this boundary: callers await it before proceeding to
/// the next lifecycle effect, while the concrete worker remains the sole
/// owner of listeners, rules, tasks, and accepted connections.
#[async_trait::async_trait]
pub trait MtlsInterceptLifecycle: Send + Sync {
    /// Start interception for one allocation after its driver reached Running.
    ///
    /// # Preconditions
    ///
    /// `spec` identifies an allocation whose driver start and durable Running
    /// observation have completed. Callers do not release a deferred VM EXEC
    /// gate before this method returns `Ok`.
    ///
    /// # Postconditions
    ///
    /// On `Ok`, this allocation has one complete, live interception owner. A
    /// repeated start converges the prior owner through its stop path before a
    /// replacement becomes live.
    ///
    /// # Edge cases
    ///
    /// A prior-owner teardown failure returns
    /// [`MtlsInterceptInstallError::PriorTeardown`]; no replacement owner is
    /// live in that outcome. Other install failures retain their existing
    /// typed [`MtlsInterceptInstallError`] shape.
    ///
    /// # Observable invariants
    ///
    /// A successful return proves the lifecycle owner is live; a failed return
    /// proves the caller must retain the existing fail-closed cleanup path.
    async fn start_alloc(&self, spec: &AllocationSpec) -> Result<(), MtlsInterceptInstallError>;

    /// Stop interception for one allocation before structural teardown.
    ///
    /// # Preconditions
    ///
    /// Callers invoke this after the owning driver has stopped or proved the
    /// allocation absent, and before releasing its network slot.
    ///
    /// # Postconditions
    ///
    /// On `Ok`, admission is closed and listener, rule, task, and accepted
    /// connection teardown are complete. Structural teardown or replacement
    /// may then proceed.
    ///
    /// # Edge cases
    ///
    /// An absent allocation returns `Ok(())`. A failed teardown remains a
    /// retryable, typed [`MtlsInterceptStopError`] and retains its owner for a
    /// later stop attempt.
    ///
    /// # Observable invariants
    ///
    /// This method never detaches cleanup: success is effect completion, not
    /// task submission, and repeated absent stops are idempotent.
    async fn stop_alloc(&self, alloc_id: &AllocationId) -> Result<(), MtlsInterceptStopError>;
}

#[async_trait::async_trait]
impl MtlsInterceptLifecycle for Arc<MtlsInterceptWorker> {
    async fn start_alloc(&self, spec: &AllocationSpec) -> Result<(), MtlsInterceptInstallError> {
        MtlsInterceptWorker::start_alloc(self, spec).await
    }

    async fn stop_alloc(&self, alloc_id: &AllocationId) -> Result<(), MtlsInterceptStopError> {
        MtlsInterceptWorker::stop_alloc(self, alloc_id).await
    }
}

const fn guest_command_release_permitted(
    running_committed: bool,
    intercept_required: bool,
    stable_exact_rule_baseline: bool,
) -> bool {
    running_committed && (!intercept_required || stable_exact_rule_baseline)
}

/// Record that a launch ended superseded: its `Pending` row ends abandoned.
fn emit_launch_superseded(alloc: &AllocationId, workload: &WorkloadId) {
    tracing::info!(
        name: "launch.superseded",
        alloc = %alloc,
        workload = %workload,
        "launch superseded before it started; its Pending row ends abandoned"
    );
}

/// Write the launch's `Pending` row (ADR-0353). `existing` is the row the
/// allocation's own key holds: a non-terminal row is the record of the launch
/// already (a duplicate dispatch), so none is written over it. `Ok(None)` means
/// no row was written (no guest lease, or a non-terminal row stands); a failed
/// write is the typed observation error and no VMM may be created.
#[allow(clippy::too_many_arguments)]
async fn record_pending_launch(
    obs: &dyn ObservationStore,
    tick: &TickContext,
    alloc_id: &AllocationId,
    workload_id: &WorkloadId,
    node_id: &NodeId,
    kind: overdrive_core::aggregate::WorkloadKind,
    address: Option<std::net::Ipv4Addr>,
    ordinal: AllocationOrdinal,
    existing: Option<&AllocStatusRow>,
) -> Result<Option<AllocStatusRow>, ShimError> {
    let Some(address) = address else {
        return Ok(None);
    };
    // A stale duplicate dispatch of one allocation (for a restart, the driver's
    // `AllocationAlreadyOwned`): the non-terminal row stands as the launch's
    // record and carries the same address, so none is written over it. No
    // path from the reconciler was found that dispatches one id twice (each
    // decision mints an id above every existing row), so this is the idempotent
    // no-op the design names, not a reachable steady-state case.
    if existing.is_some_and(|row| !row.state.is_terminal()) {
        return Ok(None);
    }
    // The launch record only has to dominate the allocation's own prior row; the
    // rows that end the launch dominate it in turn.
    let updated_at =
        LogicalTimestamp::dominating(tick.tick, node_id.clone(), existing.map(|r| &r.updated_at));
    // The launch record (ADR-0353): nothing but the address and the action's
    // kind is set.
    let row = build_alloc_status_row(
        alloc_id.clone(),
        workload_id.clone(),
        node_id.clone(),
        AllocState::Pending,
        updated_at,
        None,
        None,
        None,
        None,
        kind,
        None,
        Some(address),
        ordinal,
        existing,
    );
    obs.write_alloc_lifecycle(row.clone(), TransitionSource::Reconciler).await?;
    Ok(Some(row))
}

/// The row that ends a launch, with the `Pending` row's address, kind and crash
/// facts carried. `terminal` stays `None`: the reconciler owns the terminal
/// claim.
fn ended_launch_row(
    pending: &AllocStatusRow,
    state: AllocState,
    reason: TransitionReason,
    detail: Option<String>,
    updated_at: LogicalTimestamp,
) -> AllocStatusRow {
    build_alloc_status_row(
        pending.alloc_id.clone(),
        pending.workload_id.clone(),
        pending.node_id.clone(),
        state,
        updated_at,
        Some(reason),
        detail,
        None,
        None,
        pending.kind,
        None,
        pending.workload_addr,
        pending.ordinal,
        Some(pending),
    )
}

/// The row that ends a launch which never ran (ADR-0355): `Terminated`, no
/// terminal claim, never started, with the `Pending` row's address, kind and
/// crash facts carried.
pub(crate) fn abandoned_launch_row(
    pending: &AllocStatusRow,
    reason: TransitionReason,
    updated_at: LogicalTimestamp,
) -> AllocStatusRow {
    ended_launch_row(pending, AllocState::Terminated, reason, None, updated_at)
}

/// End a launch's `Pending` row in `state` and announce the transition. The
/// ending row dominates the `Pending` row it replaces.
async fn end_launch(
    obs: &dyn ObservationStore,
    bus: &broadcast::Sender<LifecycleEvent>,
    tick: &TickContext,
    pending: &AllocStatusRow,
    state: AllocState,
    reason: TransitionReason,
    detail: Option<String>,
) -> Result<(), ShimError> {
    let updated_at =
        LogicalTimestamp::dominating(tick.tick, pending.node_id.clone(), Some(&pending.updated_at));
    let row = ended_launch_row(pending, state, reason, detail, updated_at);
    let occurrence = obs.write_alloc_lifecycle(row, TransitionSource::Reconciler).await?;
    emit_lifecycle_occurrence(bus, occurrence.as_ref());
    Ok(())
}

/// End a launch whose identity could not be issued: it never reaches the
/// driver, so its `Pending` row ends `Failed` with `MtlsInterceptInstallFailed {
/// stage: "identity_issue" }` carrying the issuance cause. The row is charged as
/// any other failed launch.
async fn end_launch_identity_failed(
    obs: &dyn ObservationStore,
    bus: &broadcast::Sender<LifecycleEvent>,
    tick: &TickContext,
    pending: &AllocStatusRow,
    issue_error: &ShimError,
) -> Result<(), ShimError> {
    let detail = std::error::Error::source(issue_error)
        .map_or_else(|| issue_error.to_string(), ToString::to_string);
    let reason = TransitionReason::MtlsInterceptInstallFailed {
        stage: "identity_issue".to_owned(),
        detail: detail.clone(),
    };
    end_launch(obs, bus, tick, pending, AllocState::Failed, reason, Some(detail)).await
}

/// A failed `Pending` write creates no VMM: retire the lease and tear it down
/// for the dispatch. A failed teardown is logged beside the write error, which
/// stays the dispatch's outcome.
async fn abort_launch_after_failed_pending_write(
    alloc_id: &AllocationId,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
    host: &dyn VmHostState,
    write_error: &ShimError,
) {
    retire_guest_network_lease(alloc_id, guest_network);
    if let Err(cleanup_error) = teardown_for_dispatch(alloc_id, guest_network, host).await {
        tracing::error!(
            name: "launch.pending.abort.cleanup.failed",
            alloc = %alloc_id,
            primary = %write_error,
            cleanup = %cleanup_error,
            "the Pending write failed and the lease teardown also failed"
        );
    }
}

/// Release what the shim owns for a superseded launch: the driver's
/// supervision claim and the SVID, then record the outcome. Writes no row;
/// the caller ends the launch's `Pending` row.
fn release_superseded_launch(
    drivers: &DriverRegistry,
    driver_kind: DriverType,
    identity: &IdentityMgr,
    alloc: &AllocationId,
    workload: &WorkloadId,
) {
    if let Some(driver) = drivers.get(driver_kind) {
        driver.release_supervision(alloc);
    }
    identity.drop_svid(alloc);
    emit_launch_superseded(alloc, workload);
}

fn is_duplicate_vm_owner(failure: &DriverStartFailure, alloc: &AllocationId) -> bool {
    matches!(
        &failure.class,
        DriverStartClass::Vm(VmStartFailure::AllocationAlreadyOwned { alloc: owner })
            if owner == alloc
    )
}

pub(crate) async fn ensure_intercept_identity(
    alloc_id: &AllocationId,
    workload_id: &WorkloadId,
    node_id: &NodeId,
    ca: &dyn Ca,
    observation: &dyn ObservationStore,
    clock: &dyn Clock,
    identity: &IdentityMgr,
) -> Result<(), ShimError> {
    if identity.held_snapshot().contains_key(alloc_id) {
        return Ok(());
    }
    let spiffe_id = SpiffeId::for_workload(workload_id);
    let target = format!("svid-lifecycle/{alloc_id}");
    let spec_hash = ContentHash::of(spiffe_id.as_str().as_bytes());
    let action = Action::IssueSvid {
        alloc_id: alloc_id.clone(),
        spiffe_id,
        node_id: node_id.clone(),
        correlation: CorrelationKey::derive(&target, &spec_hash, "issue-svid"),
    };
    issue_svid::dispatch_issue(&action, ca, observation, clock, identity)
        .await
        .map_err(ShimError::from)
}

/// Per-arm dispatch for `Action::DataplaneUpdateService`. See
/// module docstring of [`dataplane_update_service`] for the
/// failure-surface contract per architecture.md § 7.
pub mod dataplane_update_service;

/// Per-arm dispatch for `Action::ReleaseServiceVip` per ADR-0049
/// (amended 2026-05-15). See module docstring of
/// [`release_service_vip`] for the lock discipline + idempotency
/// contract (service-vip-allocator step 03-02).
pub mod release_service_vip;

/// Per-arm dispatch for `Action::WriteServiceBackendRow`. The wrapper
/// writes the complete row to the ObservationStore; ServiceLifecycle's
/// next tick observes the write through its hydrated-row comparison.
pub mod write_service_backend_row;

/// Per-arm dispatch for `Action::EnqueueEvaluation` per UI-05 (the
/// `backend-discovery-bridge-service-reachability` step 02-04
/// architectural remediation). The wrapper submits an
/// `Evaluation { reconciler, target }` to the runtime's
/// [`EvaluationBroker`] so the named downstream reconciler ticks
/// against `target` on the next convergence cycle.
pub mod enqueue_evaluation;

/// Per-arm dispatch for `Action::IssueSvid` / `Action::DropSvid` per
/// ADR-0067 D3 — the ONE place workload-CA I/O happens. `IssueSvid`
/// mints the leaf + writes the `issued_certificates` audit row + holds
/// the material in `IdentityMgr` (audit-before-hold, K4 fail-closed);
/// `DropSvid` removes the held entry (O2/K2). See the module docstring
/// on [`issue_svid::dispatch_issue`] for the audit-before-hold contract.
pub mod issue_svid;

/// Executor for `Action::IssueGatewaySvid` (ADR-0225).
pub(crate) mod gateway_svid;

/// `VmReclamation` executor(s) (ADR-0083 §D7, brief.md §105a.5, GH #42).
/// See the module docstring on [`reclamation::execute_discard_stranded_artifacts`]
/// for the scope of what this step implements.
pub mod reclamation;

/// Executor for `Action::CompleteWorkloadDeletion` (feature
/// `workload-deletion`, ADR-0389): one guarded transaction moves a `Deleting`
/// head to `Deleted`; any other head is a no-op.
pub mod complete_workload_deletion;

/// Reconcile-output invariant validator — rejects post-`reconcile`
/// `Vec<Action>` returns that name one allocation in a
/// `ReclaimAllocationNetwork` and in another allocation action (see the
/// module docstring on [`validate`] for the fail-safe semantics).
pub mod validate;

/// SCAFFOLD marker.
pub const SCAFFOLD: bool = false;

// ---------------------------------------------------------------------------
// LifecycleEvent — broadcast-channel payload for slice 02 streaming
// ---------------------------------------------------------------------------

/// Internal broadcast-channel payload emitted by the action shim after
/// every successful `AllocStatusRow` write.
///
/// Per architecture.md §10 (cli-submit-vs-deploy-and-alloc-status DESIGN):
/// `LifecycleEvent` is a wire-shape projection of the row write event.
/// It does NOT carry the raw `AllocStatusRow` directly — a trybuild
/// compile-fail fixture (architecture.md §8) pins this invariant. The
/// fields are typed projections (`AllocStateWire` for from/to,
/// `TransitionReason` for the cause-class, `TransitionSource` for who
/// produced the row).
///
/// `LifecycleEvent` is the broadcast payload, NOT the wire type. The
/// per-kind streaming event (`JobSubmitEvent` / `ServiceSubmitEvent`)
/// is constructed FROM a `LifecycleEvent` by the streaming loop. For
/// that reason `LifecycleEvent` derives only `Debug + Clone` — NOT
/// `Serialize`/`Deserialize`/`ToSchema`. That property is what the
/// trybuild fixture defends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleEvent {
    /// Allocation this transition concerns.
    pub alloc_id: AllocationId,
    /// Job the allocation belongs to.
    pub workload_id: WorkloadId,
    /// Wire-shape state the alloc was in before this transition. The
    /// shim does not currently track this on every write (it's the
    /// downstream consumer's job to compute `from` from prior state);
    /// in step 02-01 this carries the row's *new* state in both `from`
    /// and `to` for the row-write events the shim emits without prior
    /// context. Step 02-03's streaming handler refines this against
    /// per-alloc prior-state tracking when it lands.
    pub from: AllocStateWire,
    /// Wire-shape state the alloc moved to.
    pub to: AllocStateWire,
    /// Structured cause-class for this transition.
    pub reason: TransitionReason,
    /// Verbatim driver text the cause-class payload does not capture
    /// (e.g. raw `errno`-decorated message). Audit trail per
    /// architecture.md §10.
    pub detail: Option<String>,
    /// Who/what produced the row write — `Reconciler` or
    /// `Driver(DriverType)` per ADR-0033 §1.
    pub source: TransitionSource,
    /// Logical-timestamp string (counter@writer) for this transition.
    pub at: String,
    /// Reconciler-decided terminal claim per ADR-0037 §4. Carries the
    /// SAME value the action shim wrote onto `AllocStatusRow.terminal`
    /// in the same dispatch call frame. Drift between the two surfaces
    /// is structurally impossible — both are populated from the
    /// originating `Action.terminal` field at one source site.
    /// `None` means "this transition is not terminal" (e.g. a
    /// Pending → Running success, a mid-budget Failed transition, an
    /// exit-observer-emitted exit event whose terminal classification
    /// is the reconciler's job to make on a subsequent tick).
    pub terminal: Option<TerminalCondition>,
}

// ---------------------------------------------------------------------------
// The driver-start text grammar is RETIRED (DWD-24 / ADR-0032 §4
// amendment 2026-08-16).
//
// `classify_driver_failure` and its `split_once_after_path` helper are
// DELETED, not retained behind a compatibility path: drivers now author a
// typed `DriverStartFailure`, and this layer applies the total, pure,
// core-owned `TransitionReason::from(&failure)` conversion. The shim
// performs no parsing, no prefix matching, no path extraction, and no
// `DriverType` dispatch to select a cause.
//
// The structural guard against regression is the `xtask::dst_lint` clause
// that rejects both a `reason: String` field on `StartRejected` and any
// function named `classify_driver_failure` in this crate.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// dispatch — single async I/O boundary, with broadcast emit
// ---------------------------------------------------------------------------

/// Build an `AllocStatusRow` for a state transition driven by the shim.
/// Used by every variant that writes observation: `StartAllocation`,
/// `RestartAllocation`, `StopAllocation`, and `FinalizeFailed` all funnel
/// through this helper so the row shape is constructed in exactly one
/// place. Pure over its inputs — does not touch the observation store.
///
/// Per ADR-0032 §3 (Amendment 2026-04-30) the row carries
/// `reason: Option<TransitionReason>` and `detail: Option<String>`
/// for cause-class attribution.
///
/// Per ADR-0037 §4 the row carries `terminal: Option<TerminalCondition>`
/// — the reconciler-emitted classification of *why* an allocation
/// reached a terminal lifecycle state. The dispatch arm passes the
/// `Action.terminal` value through here so the row's durable surface
/// and the broadcasted `LifecycleEvent.terminal` derived in
/// `build_lifecycle_event` BOTH come from the same Action-derived value
/// — drift between the two surfaces is structurally impossible.
//
// 9 row fields are intentional — the row is the durable wire shape and
// adding indirection would add noise without simplifying the call sites;
// ADR-0032 §3 + ADR-0037 §4 + slice 02-06 (stderr_tail propagation)
// each grew this list deliberately.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_alloc_status_row(
    alloc_id: AllocationId,
    workload_id: WorkloadId,
    node_id: NodeId,
    state: AllocState,
    // The row's LWW stamp, a REQUIRED parameter so every writer must decide
    // it explicitly: `LogicalTimestamp::dominating(tick.tick, node_id, prior)`
    // where `prior` is the `updated_at` of the row currently stored at this
    // alloc's key (`None` only when genuinely no row exists). Deriving it
    // from the tick ALONE is what let a superseding `Failed` row silently
    // inherit the counter of the `Running` row it had to dominate (GH #250),
    // and what made every write for a surviving alloc lose the LWW merge for
    // the whole post-restart window (ADR-0077) — the same required-parameter
    // discipline `workload_addr` got for GH #248.
    updated_at: LogicalTimestamp,
    reason: Option<TransitionReason>,
    detail: Option<String>,
    terminal: Option<TerminalCondition>,
    stderr_tail: Option<String>,
    kind: overdrive_core::aggregate::WorkloadKind,
    // Per the subsidiary fix to GAP-1: wall-clock at the
    // Pending → Running transition. Captured ONCE when this row
    // records a `state == AllocState::Running` for the first time;
    // preserved verbatim by every subsequent arm by reading the
    // prior row and forwarding the value. Typed `UnixInstant` —
    // unit + origin are encoded in the type. See the
    // `AllocStatusRowV1::started_at` docstring on the
    // input-vs-derived discipline.
    started_at: Option<overdrive_core::UnixInstant>,
    // The canonical per-instance workload address (GH #241 /
    // AllocStatusRowV2), a REQUIRED parameter so every writer must decide
    // it explicitly: `Some(addr)` for a Running mesh alloc that owns a
    // per-instance address, `None` for a host-netns alloc or any
    // non-Running (Failed / Terminated) row. Making it a parameter rather
    // than a defaulted `None` field kills the forgot-to-forward-carry bug
    // class — a successor / terminal writer can no longer silently drop the
    // prior row's address (the dial-by-name walking-skeleton backend-drop;
    // a Running row without its address is refused at Service hydration,
    // ADR-0276).
    workload_addr: Option<std::net::Ipv4Addr>,
    // ADR-0413. REQUIRED, never defaulted and never copied from `prior` by the
    // builder, so every writer decides it explicitly: the writer of an
    // allocation's first row stamps the ordinal of the action that created it;
    // every other writer passes the ordinal of the row it supersedes. An
    // allocation's ordinal never changes across its rows.
    ordinal: AllocationOrdinal,
    // ADR-0078 § D2. REQUIRED: the row this write supersedes at this alloc's
    // LWW key (`None` ONLY when genuinely no row exists). The builder derives
    // `last_terminated` and `restart_count` from it via
    // `CrashFacts::advance(prior, state)` — using the SAME `state` it writes
    // onto the row, so the two cannot be computed against different states.
    // Callers never construct a `CrashFacts`. Same required-parameter
    // discipline `updated_at` / `started_at` / `workload_addr` already carry:
    // the compiler enumerates every writer, and the forget-to-forward bug
    // class (which has bitten twice) cannot recur silently.
    prior: Option<&AllocStatusRow>,
) -> AllocStatusRow {
    // ADR-0078 § D1 / § D2: the two crash-observability fields are computed
    // together, here, from the SAME `state` this builder writes onto the row.
    // No call site names a `CrashFacts`, so "the facts were derived against a
    // different state than the row carries" is not expressible.
    let facts = CrashFacts::advance(prior, state);
    if let Some(superseded) = prior
        && facts.restart_count > superseded.restart_count
    {
        // The single increment site in the system — the only place a restart
        // is observed landing. Emitted here so a crash-and-recover is
        // *alertable*, not merely pollable (ADR-0078 § D2).
        tracing::info!(
            name: "alloc.restart.observed",
            alloc = %alloc_id,
            workload = %workload_id,
            restart_count = facts.restart_count,
            prior_state = %superseded.state,
            "allocation recovered from a terminal observation",
        );
    }
    AllocStatusRow {
        alloc_id,
        workload_id,
        node_id,
        state,
        updated_at,
        reason,
        detail,
        terminal,
        // Per ADR-0033 Amendment 2026-05-10 / slice 02-05 the
        // observation row's `stderr_tail` field carries the workload's
        // stderr verbatim (the `ExitObserver` boundary populates it
        // for crashed exits). Per slice 02-06 the action shim's
        // `FinalizeFailed` arm propagates this forward so the typed
        // terminal row inherits the prior attempt's stderr — without
        // this, the streaming layer's terminal `Failed` projection
        // sees `stderr_tail: None` even when the workload wrote to
        // stderr before exiting. Other arms still pass `None` (no
        // stderr was observed at those write sites).
        stderr_tail,
        kind,
        listeners: Vec::new(),
        started_at,
        // canonical-workload-address-inbound-tproxy (GH #241 /
        // AllocStatusRowV2): supplied by the REQUIRED `workload_addr`
        // parameter (above) — every writer decides it explicitly rather
        // than the builder defaulting `None` and relying on callers to
        // remember a post-build copy. StartAllocation / RestartAllocation
        // pass `spec.workload_addr` on the Running write; FinalizeFailed's
        // Stable (still-Running) arm forward-carries `prior_row.workload_addr`;
        // genuine-terminal / Failed / Terminated rows pass `None` (a
        // non-Running alloc is not a live backend). A Running row that
        // carries `None` is refused at Service hydration (ADR-0276).
        workload_addr,
        // ADR-0078 § D1 / § D2: both derived by `CrashFacts::advance` above
        // from the `prior` row and THIS row's `state`. Destructured onto the
        // two fields as a unit so they cannot drift.
        last_terminated: facts.last_terminated,
        restart_count: facts.restart_count,
        ordinal,
    }
}

/// Build a `LifecycleEvent` for the broadcast channel from a freshly
/// written `AllocStatusRow`. The wire-shape projection is mechanical —
/// `state → AllocStateWire`, `LogicalTimestamp → String`. `prior_state`
/// carries the actual allocation state before this transition; `from` is
/// set to `prior_state` so the event correctly reflects the transition
/// direction. Each call site reads the prior obs row and passes it here;
/// `StartAllocation` defaults to `Pending` for first-seen allocs.
///
/// Per ADR-0037 §4: the event's `terminal` field is byte-equal to the
/// row's `terminal` field — both are populated from the originating
/// `Action.terminal` value in the same dispatch call frame, so drift is
/// structurally impossible.
pub(crate) fn lifecycle_event_from_occurrence(
    occurrence: &AllocLifecycleOccurrenceRow,
) -> Option<LifecycleEvent> {
    let from = match &occurrence.from {
        AllocLifecyclePredecessor::Absent => AllocStateWire::Pending,
        AllocLifecyclePredecessor::State(state) => (*state).into(),
        AllocLifecyclePredecessor::Unreadable(unreadable) => {
            tracing::warn!(
                name: "observation.alloc_lifecycle.event_skipped",
                alloc_id = %occurrence.alloc_id,
                predecessor = ?unreadable,
                "skipping lifecycle event because the accepted transition's predecessor was unreadable",
            );
            return None;
        }
    };
    Some(LifecycleEvent {
        alloc_id: occurrence.alloc_id.clone(),
        workload_id: occurrence.workload_id.clone(),
        from,
        to: occurrence.to.into(),
        reason: occurrence
            .reason
            .clone()
            .unwrap_or(TransitionReason::DriverInternalError { detail: String::new() }),
        detail: occurrence.detail.clone(),
        source: occurrence.source,
        at: format_logical_timestamp(&occurrence.at),
        terminal: occurrence.terminal.clone(),
    })
}

fn emit_lifecycle_occurrence(
    bus: &broadcast::Sender<LifecycleEvent>,
    occurrence: Option<&AllocLifecycleOccurrenceRow>,
) {
    if let Some(event) = occurrence.and_then(lifecycle_event_from_occurrence) {
        emit_broadcast(bus, event);
    }
}

fn is_guest_network_admission_refusal(err: &ShimError) -> bool {
    matches!(
        err,
        ShimError::GuestNetwork(
            crate::guest_network::GuestNetworkError::AdmissionCapReached { .. }
                | crate::guest_network::GuestNetworkError::LeaseRetiring { .. }
                | crate::guest_network::GuestNetworkError::PoolExhausted { .. }
        )
    )
}

/// Classify a [`ShimError`] surfaced from the C3 PROVISION SEAM
/// ([`provision_and_inject_netns`]) into the
/// [`TransitionReason::WorkloadNetnsProvisionFailed`] cause-class, or `None`
/// when the error is NOT a provision-seam failure (a different `dispatch_single`
/// error that should propagate as `Err` unchanged).
///
/// The only provision-seam error is [`ShimError::GuestNetwork`]; `detail`
/// carries the verbatim `Display` of the underlying error so the operator sees
/// the remediation.
fn netns_provision_cause(err: &ShimError) -> Option<TransitionReason> {
    match err {
        ShimError::GuestNetwork(source) => Some(TransitionReason::WorkloadNetnsProvisionFailed {
            stage: "guest_network".to_owned(),
            detail: source.to_string(),
        }),
        _ => None,
    }
}

/// Fail-closed handling for a per-alloc netns/veth PROVISION failure at the C3
/// seam (transparent-mtls-enrollment D-TME-12 / AC14, step 04-01). Shared by the
/// `StartAllocation` and `RestartAllocation` arms.
///
/// This fires at the PRE-`Running` provision seam: provisioning and mTLS guard
/// installation both precede `Driver::start`, so nothing was spawned and there
/// is no `Running` row to supersede. It writes a FRESH `Failed`
/// `AllocStatusRow` carrying the
/// [`TransitionReason::WorkloadNetnsProvisionFailed`] cause-class (so a
/// persistent provision failure — slot exhaustion, EPERM creating the
/// netns/veth — reaches the `Failed` terminal instead of looping `Pending`
/// forever as the reconciler re-emits StartAllocation each tick) and emits the
/// lifecycle event for the transition.
///
/// `started_at` is `None`: the alloc never reached Running, mirroring the
/// `StartRejected → Failed` arm's `None`. `terminal: None`: a single provision
/// failure is not a terminal claim — the `WorkloadLifecycle` reconciler owns the
/// `BackoffExhausted` terminal across attempts (same rationale as the
/// `StartRejected → Failed` and mTLS-install fail-closed arms).
///
/// Returns `Ok(())`: like the `StartRejected → Failed` arm, the dispatch itself
/// succeeded (the alloc is durably recorded `Failed`); the obs-store write is
/// the one fallible step propagated as `ShimError`. Returning `Ok` (not the
/// provision `Err`) is the whole point — it stops the indefinite Pending retry
/// loop the bare `?` produced.
#[allow(clippy::too_many_arguments)]
async fn fail_closed_on_netns_provision(
    obs: &dyn ObservationStore,
    bus: &broadcast::Sender<LifecycleEvent>,
    tick: &TickContext,
    alloc_id: AllocationId,
    workload_id: WorkloadId,
    node_id: NodeId,
    kind: overdrive_core::aggregate::WorkloadKind,
    _prior_state: AllocStateWire,
    cause: TransitionReason,
    // The ordinal of the action that created this allocation: stamped on the
    // row when `prior` is `None`; a `prior` row's own ordinal is kept.
    ordinal: AllocationOrdinal,
    // The row currently stored at this alloc's key, or `None` iff none
    // exists. REQUIRED (no default, no builder) so the caller must decide it
    // explicitly — the same discipline `build_alloc_status_row`'s
    // `updated_at` / `workload_addr` / `prior` carry. A tick-derived stamp
    // here loses the LWW merge for the entire post-restart window (ADR-0077
    // § D2 site 1, correcting ADR-0076 § 7c's "any prior row is from an
    // EARLIER tick" premise).
    //
    // ADR-0078 § D2 site 2 REPLACES ADR-0077 § D2 site 1's
    // `prior_updated_at: Option<&LogicalTimestamp>` with the whole row —
    // strictly more informative, and the stamp is derived from it internally
    // below. Carrying BOTH would be two parameters derived from one row, with
    // a standing risk they disagree.
    prior: Option<&AllocStatusRow>,
) -> Result<(), ShimError> {
    let detail = cause.human_readable();
    let updated_at =
        LogicalTimestamp::dominating(tick.tick, node_id.clone(), prior.map(|r| &r.updated_at));
    let failed_row = build_alloc_status_row(
        alloc_id,
        workload_id,
        node_id,
        AllocState::Failed,
        updated_at,
        Some(cause),
        Some(detail),
        None,
        None,
        kind,
        None,
        // Pre-Running provision failure — the alloc never reached Running
        // and owns no per-instance address.
        None,
        prior.map_or(ordinal, |row| row.ordinal),
        // ADR-0078 § D2 site 2: `advance` FORWARDS both crash fields — the
        // prior is `Running` / `Pending` / absent, never terminal, so this
        // pre-Running failure neither snapshots nor increments.
        prior,
    );
    let occurrence = obs.write_alloc_lifecycle(failed_row, TransitionSource::Reconciler).await?;
    emit_lifecycle_occurrence(bus, occurrence.as_ref());
    Ok(())
}

/// Render a `LogicalTimestamp` as `counter@writer` for the wire/event
/// surface. Phase 1 keeps it stringly-typed because the CLI renders it
/// verbatim and never round-trips through arithmetic.
fn format_logical_timestamp(ts: &LogicalTimestamp) -> String {
    format!("{}@{}", ts.counter, ts.writer.as_str())
}

/// Fail closed when the production-named intercept cannot become live after
/// the driver has reached `Running`. The failed row dominates that transient
/// `Running` observation, and the deferred VM EXEC gate is never released.
#[allow(clippy::too_many_arguments)]
async fn fail_closed_on_mtls_install_with_guest(
    driver: &dyn Driver,
    mtls_lifecycle: &dyn MtlsInterceptLifecycle,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
    host: &dyn VmHostState,
    obs: &dyn ObservationStore,
    bus: &broadcast::Sender<LifecycleEvent>,
    tick: &TickContext,
    running_row: &AllocStatusRow,
    _prior_state: AllocStateWire,
    handle: Option<&AllocationHandle>,
    cause: &MtlsInterceptInstallError,
) -> Result<(), ShimError> {
    retire_guest_network_lease(&running_row.alloc_id, guest_network);
    if let Some(handle) = handle {
        match driver.stop(handle).await {
            Ok(()) | Err(DriverError::NotFound { .. }) => {}
            Err(error) => {
                tracing::error!(
                    name: "mtls.intercept.install.cleanup.driver_stop_failed",
                    alloc = %running_row.alloc_id,
                    primary = %cause,
                    cleanup = %error,
                    "retaining mTLS interception and structural network because driver quiescence was not proven"
                );
                return Err(error.into());
            }
        }
    }
    let mtls_cleanup = mtls_lifecycle.stop_alloc(&running_row.alloc_id).await.err();
    let network_cleanup =
        teardown_for_dispatch(&running_row.alloc_id, guest_network, host).await.err();

    let (reason, detail) = if mtls_cleanup.is_none() && network_cleanup.is_none() {
        let detail = cause.to_string();
        (
            TransitionReason::MtlsInterceptInstallFailed {
                stage: cause.stage().to_owned(),
                detail: detail.clone(),
            },
            detail,
        )
    } else {
        let mut detail = format!("primary rejection: {cause}");
        if let Some(error) = mtls_cleanup {
            detail.push_str("; mTLS partial teardown: ");
            detail.push_str(&error.to_string());
        }
        if let Some(error) = network_cleanup {
            detail.push_str("; structural network teardown: ");
            detail.push_str(&error.to_string());
        }
        let failure = DriverStartFailure {
            class: DriverStartClass::Unclassified { driver: driver.r#type() },
            detail,
        };
        (TransitionReason::from(&failure), failure.detail)
    };
    let failed_row = build_alloc_status_row(
        running_row.alloc_id.clone(),
        running_row.workload_id.clone(),
        running_row.node_id.clone(),
        AllocState::Failed,
        LogicalTimestamp::dominating(
            tick.tick,
            running_row.node_id.clone(),
            Some(&running_row.updated_at),
        ),
        Some(reason),
        Some(detail),
        None,
        None,
        running_row.kind,
        running_row.started_at,
        running_row.workload_addr,
        running_row.ordinal,
        Some(running_row),
    );
    let write = obs.write_alloc_lifecycle(failed_row, TransitionSource::Reconciler).await;
    driver.release_supervision(&running_row.alloc_id);
    let occurrence = write?;
    emit_lifecycle_occurrence(bus, occurrence.as_ref());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn fail_closed_on_guest_network_activation(
    driver: &dyn Driver,
    mtls_lifecycle: &dyn MtlsInterceptLifecycle,
    guest_network: (
        &dyn GuestNetworkProvisioner,
        &crate::guest_network::GuestAddressPool,
        Option<overdrive_core::guest_transport::GuestFlowPorts>,
    ),
    host: &dyn VmHostState,
    obs: &dyn ObservationStore,
    bus: &broadcast::Sender<LifecycleEvent>,
    tick: &TickContext,
    running_row: &AllocStatusRow,
    handle: Option<&AllocationHandle>,
    cause: &ShimError,
) -> Result<(), ShimError> {
    retire_guest_network_lease(&running_row.alloc_id, Some(guest_network));
    if let Some(handle) = handle {
        match driver.stop(handle).await {
            Ok(()) | Err(DriverError::NotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mtls_cleanup = mtls_lifecycle.stop_alloc(&running_row.alloc_id).await.err();
    let network_cleanup =
        teardown_for_dispatch(&running_row.alloc_id, Some(guest_network), host).await.err();
    let (reason, detail) = if mtls_cleanup.is_none() && network_cleanup.is_none() {
        (activation_failure_reason(cause), cause.to_string())
    } else {
        let mut detail = format!("primary activation refusal: {cause}");
        if let Some(error) = mtls_cleanup {
            detail.push_str("; mTLS partial teardown: ");
            detail.push_str(&error.to_string());
        }
        if let Some(error) = network_cleanup {
            detail.push_str("; structural network teardown: ");
            detail.push_str(&error.to_string());
        }
        let failure = DriverStartFailure {
            class: DriverStartClass::Unclassified { driver: driver.r#type() },
            detail,
        };
        (TransitionReason::from(&failure), failure.detail)
    };
    let failed_row = build_alloc_status_row(
        running_row.alloc_id.clone(),
        running_row.workload_id.clone(),
        running_row.node_id.clone(),
        AllocState::Failed,
        LogicalTimestamp::dominating(
            tick.tick,
            running_row.node_id.clone(),
            Some(&running_row.updated_at),
        ),
        Some(reason),
        Some(detail),
        None,
        None,
        running_row.kind,
        running_row.started_at,
        running_row.workload_addr,
        running_row.ordinal,
        Some(running_row),
    );
    let write = obs.write_alloc_lifecycle(failed_row, TransitionSource::Reconciler).await;
    driver.release_supervision(&running_row.alloc_id);
    let occurrence = write?;
    emit_lifecycle_occurrence(bus, occurrence.as_ref());
    Ok(())
}

/// The row's typed reason for a guest-network activation failure. A VMM end
/// takes the reason its observed exit facts state; every other cause keeps the
/// activation-stage reason.
fn activation_failure_reason(cause: &ShimError) -> TransitionReason {
    match cause {
        ShimError::GuestActivation(GuestActivationFailure::VmmExited { end, .. }) => {
            vmm_end_reason(end)
        }
        _ => TransitionReason::WorkloadNetnsProvisionFailed {
            stage: "guest_network_activate".to_owned(),
            detail: cause.to_string(),
        },
    }
}

fn vmm_end_reason(end: &EndObservation) -> TransitionReason {
    let unreported =
        |vmm_signal| TransitionReason::VmGuestExitUnreported { vmm_exit_code: None, vmm_signal };
    match end {
        EndObservation::NotObserved => unreported(None),
        EndObservation::Exited(ObservedExit { kind, oom }) => match (kind, oom) {
            (ExitKind::Crashed { .. }, Some(facts)) => TransitionReason::VmOutOfMemory {
                limit_bytes: facts.limit_bytes,
                oom_kill_count: facts.oom_kill_count,
            },
            (ExitKind::CleanExit, _) => {
                TransitionReason::VmGuestExitedBeforeCommand { guest_exit_code: 0 }
            }
            (ExitKind::Crashed { exit_code: Some(code), .. }, None) => {
                TransitionReason::VmGuestExitedBeforeCommand { guest_exit_code: *code }
            }
            (ExitKind::Crashed { exit_code: None, signal }, None) => {
                unreported(signal.map(|raw| u8::try_from(raw).unwrap_or(u8::MAX)))
            }
        },
    }
}

/// The exit facts a VMM end resolved with, rendered from the typed numeric
/// fields only.
fn describe_vmm_end(end: &EndObservation) -> String {
    let EndObservation::Exited(ObservedExit { kind, oom }) = end else {
        return "exit facts not observed".to_owned();
    };
    if let Some(facts) = oom {
        return format!(
            "out-of-memory kill ({} kills, limit {} bytes)",
            facts.oom_kill_count, facts.limit_bytes
        );
    }
    match kind {
        ExitKind::CleanExit => {
            "the guest reported exit 0 before its command was released".to_owned()
        }
        ExitKind::Crashed { exit_code: Some(code), .. } => {
            format!("the guest reported exit {code} before its command was released")
        }
        ExitKind::Crashed { exit_code: None, signal: Some(signal) } => format!(
            "the VMM ended on signal {signal} with no guest exit report; \
             no out-of-memory kill observed"
        ),
        ExitKind::Crashed { exit_code: None, signal: None } => {
            "the VMM ended with no guest exit report; no out-of-memory kill observed".to_owned()
        }
    }
}

fn emit_broadcast(bus: &broadcast::Sender<LifecycleEvent>, event: LifecycleEvent) {
    if let Err(err) = bus.send(event) {
        // No subscribers is the normal Phase 1 case (the streaming
        // handler in 02-03 may not be active yet); demote to debug so
        // the no-subscriber path does not spam the log.
        tracing::debug!(
            target: "overdrive::action_shim",
            err = %err,
            "lifecycle event broadcast send returned error (no subscribers?); ignored",
        );
    }
}

/// Alloc → driver-kind index (ADR-0083 §D2a(b), GH #42). `StopAllocation`
/// and `FinalizeFailed` carry no `spec` (and hence no `DriverPayload`), so
/// the shim cannot re-derive which driver started the allocation from the
/// action alone. Written on the `StartAllocation` / `RestartAllocation`
/// arms (where the payload IS in hand) and read on every stop/terminal
/// arm. `parking_lot::Mutex`, per `.claude/rules/development.md` §
/// "Concurrency & async": lock → clone the `DriverType` → drop the guard
/// → THEN `.await` the resolved driver call — the read sites all
/// immediately `.await` a driver method, the textbook "never hold a lock
/// across `.await`" trap.
pub type AllocDriverIndex =
    parking_lot::Mutex<std::collections::BTreeMap<AllocationId, DriverType>>;

/// Resolve the driver(s) a non-terminal lifecycle or best-effort stop arm
/// should act on for `alloc`.
///
/// The common case is an index hit: exactly the one driver that started
/// this allocation. When the index has NO entry — an allocation whose
/// `Running`/lifecycle state was established without a corresponding
/// `StartAllocation`/`RestartAllocation` dispatch (e.g. a still-Running
/// alloc surviving a `serve` restart with a freshly-empty per-boot index,
/// or a driver's lifecycle hook exercised directly in a test) — this
/// falls back to EVERY composed driver rather than silently no-op'ing.
/// `Driver::stop` and `on_alloc_stable` are documented best-effort /
/// idempotent for an alloc the driver does not track (`DriverError::NotFound`
/// is tolerated and the stable hook defaults to a no-op), so broadcasting is
/// safe for those operations. Terminal hooks deliberately do not use this
/// fallback: only a real active owner may claim and release process-local
/// supervision.
fn resolve_drivers_for_alloc<'a>(
    drivers: &'a DriverRegistry,
    alloc_drivers: &AllocDriverIndex,
    alloc: &AllocationId,
) -> Vec<&'a Arc<dyn Driver>> {
    let known_kind = alloc_drivers.lock().get(alloc).copied();
    known_kind.and_then(|kind| drivers.get(kind)).map_or_else(
        || drivers.kinds().filter_map(|kind| drivers.get(kind)).collect(),
        |driver| vec![driver],
    )
}

/// The node's in-memory address owners the frontend release executor removes
/// from: the one listener-fact store and the one frontend-address allocator
/// the composition root built (never a second instance).
#[derive(Clone, Copy)]
struct AddressOwners<'a> {
    listener_facts: &'a Arc<tokio::sync::Mutex<crate::listener_facts::ListenerFactStore>>,
    frontend_addrs: &'a crate::dns_responder::frontend_addr_allocator::FrontendAddrAllocator,
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_with_guest_network(
    actions: Vec<Action>,
    drivers: &DriverRegistry,
    alloc_drivers: &AllocDriverIndex,
    intent: &dyn IntentStore,
    obs: &dyn ObservationStore,
    dataplane: &dyn Dataplane,
    ca: &dyn Ca,
    clock: &dyn Clock,
    identity: &IdentityMgr,
    gateway_identity: &GatewayIdentityActionComposition,
    bus: &broadcast::Sender<LifecycleEvent>,
    tick: &TickContext,
    writer_node: &NodeId,
    allocator: Arc<tokio::sync::Mutex<PersistentServiceVipAllocator>>,
    broker: &EvaluationSubmission<'_>,
    workflow_engine: Option<&WorkflowEngine>,
    mtls_lifecycle: &dyn MtlsInterceptLifecycle,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
    guest_network_exec: Option<&overdrive_core::guest_network::GuestNetworkExecGate>,
    host: &dyn VmHostState,
    volume_backing: Option<&dyn VolumeBacking>,
    address_owners: AddressOwners<'_>,
) -> Result<(), ShimError> {
    let mut first_error: Option<ShimError> = None;

    for action in actions {
        // Boxed: the per-action state machine is the bulk of every dispatch
        // future; boxing it keeps each caller's future small.
        let result = Box::pin(dispatch_single(
            action,
            drivers,
            alloc_drivers,
            intent,
            obs,
            dataplane,
            ca,
            clock,
            identity,
            gateway_identity,
            bus,
            tick,
            writer_node,
            &allocator,
            broker,
            workflow_engine,
            mtls_lifecycle,
            guest_network,
            guest_network_exec,
            host,
            volume_backing,
            address_owners,
        ))
        .await;
        if let Err(err) = result {
            // Per-variant error isolation: record only the first error
            // and continue draining the rest of the actions.
            if first_error.is_none() {
                first_error = Some(err);
            }
        }
    }

    first_error.map_or(Ok(()), Err)
}

/// Pre-flight: persist workflow-instance desired-intent for every
/// `Action::StartWorkflow` in `actions`, with **per-action isolation**.
///
/// For each action:
/// - `StartWorkflow`: attempt
///   `put(IntentKey::for_workflow_instance(correlation), spec.name bytes)`.
///   - `Ok`  → the action is pushed into the returned `dispatchable` set;
///     its desired-intent is now durable, so it is safe to drive the
///     engine for it.
///   - `Err` → the failure is recorded into `first_error` (only if no
///     earlier error exists, mirroring [`dispatch`]'s first-error
///     aggregation), and this `StartWorkflow` is **DROPPED** from the
///     batch. RATIONALE (load-bearing, ADR-0064 §5): dispatching
///     `engine.start` for a `StartWorkflow` whose intent did NOT persist
///     would leave a running instance that is NOT re-emittable on restart
///     — the exact invariant the intent-persist-before-engine-start
///     ordering protects. So drop it; the level-triggered
///     `WorkflowLifecycle` reconciler re-emits it next tick.
/// - any other action: always pushed into `dispatchable` unchanged.
///
/// Returns `(dispatchable, first_error)`. A failed intent write for one
/// `StartWorkflow` therefore does NOT discard the rest of the tick's
/// batch — every surviving action (including already-persisted earlier
/// `StartWorkflow`s and all non-workflow actions) still reaches
/// [`dispatch`]. The first intent error is surfaced to the caller.
pub(crate) async fn persist_workflow_intents(
    store: &dyn overdrive_core::traits::intent_store::IntentStore,
    actions: Vec<Action>,
) -> (Vec<Action>, Option<ShimError>) {
    use overdrive_core::aggregate::IntentKey;

    let mut dispatchable: Vec<Action> = Vec::with_capacity(actions.len());
    let mut first_error: Option<ShimError> = None;

    for action in actions {
        match &action {
            Action::StartWorkflow { start, correlation } => {
                let key = IntentKey::for_workflow_instance(correlation);
                // Persist the FULL `WorkflowStart` spec (name + opaque CBOR
                // input) via the co-located rkyv-envelope codec — NOT the bare
                // name bytes (the #217 bug). Per `development.md` § "Persist
                // inputs, not derived state" the persisted intent is the inputs;
                // `from_store_bytes` rehydrates the whole spec on every tick so
                // a restart re-emits with the original input intact (ADR-0048
                // §4b, ADR-0065 §5).
                //
                // A serialiser failure is unreachable for a valid payload, but
                // it is handled the SAME way as a failed `put`: record the first
                // error and DROP this StartWorkflow — starting an instance whose
                // intent did not persist would leave it non-re-emittable, the
                // exact invariant the intent-persist-before-engine-start
                // ordering protects.
                let archived = match start.archive_for_store() {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        if first_error.is_none() {
                            first_error =
                                Some(ShimError::WorkflowIntent { message: err.to_string() });
                        }
                        continue;
                    }
                };
                match store.put(key.as_bytes(), archived.as_ref()).await {
                    // Intent durable — engine-start may proceed for this
                    // StartWorkflow.
                    Ok(()) => dispatchable.push(action),
                    // Intent write failed — DROP this StartWorkflow (it is
                    // not re-emittable if started without durable intent),
                    // record the first such error, and let the rest of the
                    // batch survive.
                    Err(err) => {
                        if first_error.is_none() {
                            first_error =
                                Some(ShimError::WorkflowIntent { message: err.to_string() });
                        }
                    }
                }
            }
            // Non-workflow actions carry no pre-flight intent; always
            // dispatch them.
            _ => dispatchable.push(action),
        }
    }

    (dispatchable, first_error)
}

/// AppState-aware dispatch that persists workflow-instance desired-intent
/// for every `Action::StartWorkflow` BEFORE handing the surviving actions
/// to [`dispatch`], threaded the real engine from `state.workflow_engine`
/// (ADR-0064 §5).
///
/// This is the production commit point for a reconciler-emitted
/// `StartWorkflow`: a committed action both (1) persists the instance's
/// desired-intent (`workflows/<correlation>` → the workflow spec inputs,
/// per `development.md` § "Persist inputs, not derived state") so the
/// `WorkflowLifecycle` reconciler's `hydrate_desired` can read it back on
/// every tick (and re-emit on restart), AND (2) drives the engine off the
/// shim. Intent persistence is FIRST so a crash between the two leaves the
/// instance re-emittable (the level-triggered reconciler re-drives it).
///
/// Per-action isolation holds **at the pre-flight stage too**: the
/// intent-persist loop ([`persist_workflow_intents`]) does NOT early-return
/// on the first failed `put`. A failed intent write drops only its own
/// `StartWorkflow` (which would not be re-emittable if started without
/// durable intent) and records the first such error; every other action in
/// the batch — already-persisted earlier `StartWorkflow`s and all
/// non-workflow actions — still flows into [`dispatch`], which applies its
/// own first-error aggregation over the survivors. The pre-flight error
/// (chronologically first) wins over the dispatch result on failure.
///
/// Mirrors the `StartAllocation → workload-intent → WorkloadLifecycle`
/// precedent for `StartWorkflow → workflow-intent → WorkflowLifecycle`.
///
/// # Errors
///
/// - [`ShimError::WorkflowIntent`] — persisting a workflow-instance intent
///   failed (the first such failure; the offending `StartWorkflow` is
///   dropped, the rest of the batch still dispatches).
/// - Any error [`dispatch`] surfaces (driver / observation / dataplane /
///   workflow-engine failure), with per-action isolation.
pub async fn dispatch_with_workflow_intent(
    actions: Vec<Action>,
    state: &crate::AppState,
    tick: &TickContext,
) -> Result<(), ShimError> {
    let (dispatchable, preflight_err) =
        persist_workflow_intents(state.store.as_ref(), actions).await;
    let mtls_lifecycle = &state.mtls_worker as &dyn MtlsInterceptLifecycle;

    let dispatch_result =
        dispatch_with_network_owner(dispatchable, state, tick, mtls_lifecycle).await;

    // Pre-flight error wins (it is chronologically first); otherwise the
    // dispatch result (which itself carries dispatch()'s own first_error
    // aggregation over the surviving actions).
    preflight_err.map_or(dispatch_result, Err)
}

/// Production action composition for the one shared guest-network owner.
/// The old netns adapter remains available only to bounded historical fixture
/// callers; ordinary handler/reconciler actions always take this path.
async fn dispatch_with_network_owner(
    actions: Vec<Action>,
    state: &crate::AppState,
    tick: &TickContext,
    mtls_lifecycle: &dyn MtlsInterceptLifecycle,
) -> Result<(), ShimError> {
    let broker = EvaluationSubmission::Runtime(&state.runtime);
    dispatch_with_guest_network(
        actions,
        state.drivers.as_ref(),
        &state.alloc_drivers,
        state.store.as_ref(),
        state.obs.as_ref(),
        state.dataplane.dataplane().as_ref(),
        state.ca.as_ref(),
        state.clock.as_ref(),
        state.identity.as_ref(),
        state.gateway.identity_actions(),
        state.lifecycle_events.as_ref(),
        tick,
        &state.node_id,
        Arc::clone(&state.allocator),
        &broker,
        Some(state.workflow_engine.as_ref()),
        mtls_lifecycle,
        Some((
            state.shared_guest_network.as_ref(),
            state.guest_pool.as_ref(),
            state.guest_flow_ports.get().copied(),
        )),
        Some(state.guest_network_exec.as_ref()),
        state.vm_host_state.as_ref(),
        state.volume_backing.as_deref(),
        AddressOwners {
            listener_facts: &state.listener_facts,
            frontend_addrs: &state.frontend_addr_allocator,
        },
    )
    .await
}

/// Post-#295 integration-test composition that preserves the complete
/// production action owner while replacing only its accepted guest-network
/// driven port.
///
/// # Errors
///
/// Returns the same typed [`ShimError`] values as production dispatch.
#[doc(hidden)]
pub async fn dispatch_with_guest_network_provisioner_for_test(
    actions: Vec<Action>,
    state: &crate::AppState,
    tick: &TickContext,
    provisioner: &dyn GuestNetworkProvisioner,
) -> Result<(), ShimError> {
    let (dispatchable, preflight_err) =
        persist_workflow_intents(state.store.as_ref(), actions).await;
    let mtls_lifecycle = &state.mtls_worker as &dyn MtlsInterceptLifecycle;
    let broker = EvaluationSubmission::Runtime(&state.runtime);
    let dispatch_result = dispatch_with_guest_network(
        dispatchable,
        state.drivers.as_ref(),
        &state.alloc_drivers,
        state.store.as_ref(),
        state.obs.as_ref(),
        state.dataplane.dataplane().as_ref(),
        state.ca.as_ref(),
        state.clock.as_ref(),
        state.identity.as_ref(),
        state.gateway.identity_actions(),
        state.lifecycle_events.as_ref(),
        tick,
        &state.node_id,
        Arc::clone(&state.allocator),
        &broker,
        Some(state.workflow_engine.as_ref()),
        mtls_lifecycle,
        Some((provisioner, state.guest_pool.as_ref(), state.guest_flow_ports.get().copied())),
        Some(state.guest_network_exec.as_ref()),
        state.vm_host_state.as_ref(),
        state.volume_backing.as_deref(),
        AddressOwners {
            listener_facts: &state.listener_facts,
            frontend_addrs: &state.frontend_addr_allocator,
        },
    )
    .await;
    preflight_err.map_or(dispatch_result, Err)
}

/// Compose guest-network registration before the `Start`/`RestartAllocation`
/// arm reaches `Driver::start`, and inject the owner's transport assignment
/// into the transient allocation spec.
///
/// Every admitted allocation is a VM allocation and receives the complete
/// current network plan independently of whether the optional mTLS
/// interception worker is composed.
///
/// # Errors
///
/// - [`ShimError::GuestNetwork`] — the guest-network owner refused or failed
///   the assignment, or no owner is composed (fail-closed: no allocation starts
///   without its network).
async fn provision_and_inject_netns(
    spec: &mut AllocationSpec,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
) -> Result<Option<crate::guest_network::GuestNetworkPlan>, ShimError> {
    if let Some((guest_provisioner, guest_pool, flow_ports)) = guest_network {
        let Some(flow_ports) = flow_ports else {
            unreachable!("a successfully booted shared owner has reported its bound flow ports")
        };
        let plan =
            guest_pool.assign(spec.alloc.clone(), &declared_tcp_listen_ports(spec), flow_ports)?;
        guest_provisioner.provision(&plan).await?;
        spec.transport = Some(plan.assignment().clone());
        return Ok(Some(plan));
    }
    Err(ShimError::GuestNetwork(crate::guest_network::GuestNetworkError::Io {
        operation: crate::guest_network::GuestNetworkOperation::PoolAssign,
        source: std::io::Error::other(
            "production dispatch requires the shared guest-network owner",
        ),
    }))
}

/// The allocation's declared TCP listener ports as the pool's `ListenPort`s:
/// `spec.tcp_service_ports()` is the declared TCP listener view, distinct
/// from the shared owner’s `ListenPort` capability type.
fn declared_tcp_listen_ports(spec: &AllocationSpec) -> Vec<ListenPort> {
    spec.tcp_service_ports()
        .into_iter()
        .map(|port| {
            ListenPort::new(port.get()).unwrap_or_else(|_| {
                unreachable!("a NonZeroU16 listener port is a valid ListenPort")
            })
        })
        .collect()
}

/// The one site that releases a guest-address lease (ADR-0156, amended). The lease
/// is released only once the allocation's cgroup scope is observed absent: a
/// present scope is the proof the VMM may still hold its vsock device, so the
/// lease stays held (Retiring, counted toward the cap) and the call returns
/// `Ok`; the network-reclaim retry releases it after `VmReclamation` removes the
/// scope. A reservation made at boot has no plan, so the provisioner teardown is
/// skipped for it and the same scope gate decides its release.
///
/// A failing scope observation is the typed [`ShimError::Reclamation`], returned
/// before any effect so the replay applies and nothing is torn down twice.
async fn teardown_guest_network(
    alloc_id: &AllocationId,
    guest_provisioner: &dyn GuestNetworkProvisioner,
    guest_pool: &crate::guest_network::GuestAddressPool,
    host: &dyn VmHostState,
) -> Result<(), ShimError> {
    if !guest_pool.observe(std::slice::from_ref(alloc_id)).leases.contains_key(alloc_id) {
        return Ok(());
    }
    let plan = guest_pool.snapshot().remove(alloc_id);
    let observation = host.observe().await.map_err(reclamation::ReclamationError::from)?;
    if let Some(plan) = plan {
        guest_provisioner.teardown(&plan).await?;
    }
    if observation.scopes.contains_key(alloc_id) {
        guest_pool.retire(alloc_id);
        tracing::info!(
            name: "guest_network.lease_held",
            alloc = %alloc_id,
            "guest network lease held while the VM's scope is present"
        );
        return Ok(());
    }
    guest_pool.release(alloc_id);
    tracing::info!(
        name: "guest_network.lease_released",
        alloc = %alloc_id,
        "guest network lease released"
    );
    Ok(())
}

async fn reclaim_guest_network(
    alloc_id: &AllocationId,
    drivers: &DriverRegistry,
    alloc_drivers: &AllocDriverIndex,
    mtls_lifecycle: &dyn MtlsInterceptLifecycle,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
    host: &dyn VmHostState,
) -> Result<(), ShimError> {
    let Some((guest_provisioner, guest_pool, flow_ports)) = guest_network else {
        return Ok(());
    };
    if !guest_pool.observe(std::slice::from_ref(alloc_id)).leases.contains_key(alloc_id) {
        return Ok(());
    }

    retire_guest_network_lease(alloc_id, Some((guest_provisioner, guest_pool, flow_ports)));

    let handle = AllocationHandle { alloc: alloc_id.clone(), pid: None };
    for driver in resolve_drivers_for_alloc(drivers, alloc_drivers, alloc_id) {
        if let Err(error) = driver.stop(&handle).await
            && !matches!(error, DriverError::NotFound { .. })
        {
            return Err(error.into());
        }
    }
    let terminal_driver =
        alloc_drivers.lock().get(alloc_id).copied().and_then(|kind| drivers.get(kind));
    if let Some(driver) = terminal_driver {
        driver.release_supervision(alloc_id);
    }

    mtls_lifecycle.stop_alloc(alloc_id).await?;
    teardown_for_dispatch(alloc_id, Some((guest_provisioner, guest_pool, flow_ports)), host)
        .await?;
    alloc_drivers.lock().remove(alloc_id);
    Ok(())
}

/// How one guest-network activation attempt ended without failing.
#[derive(Debug)]
enum ActivationOutcome {
    /// Forwarding is Active; the caller continues.
    Activated,
    /// The launch was superseded (a stop or restart) before forwarding
    /// activated; the attempt ends without failing and EXEC is not released.
    Withdrawn,
    /// The EXEC claim was refused at fail-stop; the node is ending.
    FailStopped,
}

/// A shim-side time or VM-state cause that ends a guest-network activation
/// attempt as a failure. Not an owner failure, so not a `GuestNetworkError`.
#[derive(Debug, thiserror::Error)]
pub enum GuestActivationFailure {
    /// The guest never opened its control session before the activation
    /// deadline; the launch is failed and EXEC is never released.
    #[error(
        "guest network activation of {alloc} timed out waiting for the guest's control session; \
         the launch failed and EXEC was not released"
    )]
    DeadlineWhilePending {
        /// The allocation whose activation attempt timed out.
        alloc: AllocationId,
    },
    /// Node forwarding quiescence was not lifted before the activation
    /// deadline; the launch is failed and EXEC is never released.
    #[error(
        "guest network activation of {alloc} timed out waiting for forwarding quiescence to lift; \
         the launch failed and EXEC was not released"
    )]
    DeadlineWhileQuiesced {
        /// The allocation whose activation attempt timed out.
        alloc: AllocationId,
    },
    /// The VMM ended while the activation attempt waited; the launch is
    /// failed and EXEC is never released.
    #[error(
        "guest network activation of {alloc} ended because its VMM ended ({facts}); \
         the launch failed and EXEC was not released",
        facts = describe_vmm_end(end)
    )]
    VmmExited {
        /// The allocation whose VMM ended.
        alloc: AllocationId,
        /// What the driver's end read resolved with.
        end: EndObservation,
    },
}

/// One activation attempt. The attempt's deadline is fixed once from the
/// injected clock; after each owner refusal the attempt parks until the
/// deadline, the VMM's end, or the owner reporting it would no longer refuse.
/// Precedence, one biased select: supersession withdraws the attempt, then the
/// end-observed arm, the deadline and readiness. The select is entered only
/// after an owner refusal, so the effect-running activate call is never raced
/// against the signal; a signal already raised resolves on the first poll. The
/// end-observed arm fails the attempt without stopping the driver, which the
/// fail-closed path owns.
async fn activate_guest_network(
    plan: &crate::guest_network::GuestNetworkPlan,
    guest_provisioner: &dyn GuestNetworkProvisioner,
    guest_network_exec: Option<&overdrive_core::guest_network::GuestNetworkExecGate>,
    supersession: &dyn LaunchSupersession,
    driver: &dyn Driver,
    handle: &AllocationHandle,
    clock: &dyn Clock,
) -> Result<ActivationOutcome, ShimError> {
    let Some(guest_network_exec) = guest_network_exec else {
        return Err(ShimError::GuestNetwork(crate::guest_network::GuestNetworkError::Io {
            operation: crate::guest_network::GuestNetworkOperation::ForwardingActivate,
            source: std::io::Error::other("guest network EXEC gate is not wired"),
        }));
    };
    let deadline_at = clock.now() + VM_BOOT_DEADLINE;
    let Some(claim) = guest_network_exec.claim_release().await else {
        return Ok(withhold_activation(plan, "fail_stop", ActivationOutcome::FailStopped));
    };
    let mut activation = guest_provisioner.activate(plan).await;
    drop(claim);
    loop {
        let refused = match activation.map_err(ShimError::from)? {
            crate::guest_network::ForwardingActivation::Activated => {
                return Ok(ActivationOutcome::Activated);
            }
            refused @ (crate::guest_network::ForwardingActivation::QuiescenceLatched
            | crate::guest_network::ForwardingActivation::ControlSessionPending) => refused,
        };
        let deadline = async {
            loop {
                let now = clock.now();
                if now >= deadline_at {
                    return;
                }
                clock.sleep(deadline_at - now).await;
            }
        };
        tokio::select! {
            biased;
            () = supersession.superseded() => {
                return Ok(withhold_activation(plan, "superseded", ActivationOutcome::Withdrawn));
            }
            end = driver.await_end_observed(handle) => {
                return Err(vmm_exited(plan, end));
            }
            () = deadline => {
                let alloc = plan.alloc().clone();
                return Err(ShimError::GuestActivation(
                    if matches!(
                        refused,
                        crate::guest_network::ForwardingActivation::QuiescenceLatched
                    ) {
                        GuestActivationFailure::DeadlineWhileQuiesced { alloc }
                    } else {
                        GuestActivationFailure::DeadlineWhilePending { alloc }
                    },
                ));
            }
            () = guest_provisioner.await_activation_ready(plan) => {}
        }
        let Some(claim) = guest_network_exec.claim_release().await else {
            return Ok(withhold_activation(plan, "fail_stop", ActivationOutcome::FailStopped));
        };
        activation = guest_provisioner.activate(plan).await;
        drop(claim);
    }
}

fn vmm_exited(plan: &crate::guest_network::GuestNetworkPlan, end: EndObservation) -> ShimError {
    ShimError::GuestActivation(GuestActivationFailure::VmmExited {
        alloc: plan.alloc().clone(),
        end,
    })
}

fn withhold_activation(
    plan: &crate::guest_network::GuestNetworkPlan,
    reason: &'static str,
    outcome: ActivationOutcome,
) -> ActivationOutcome {
    tracing::info!(
        name: "guest_network.activation_withheld",
        alloc = %plan.alloc(),
        reason,
        "guest network activation and EXEC are withheld"
    );
    outcome
}

async fn teardown_for_dispatch(
    alloc_id: &AllocationId,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
    host: &dyn VmHostState,
) -> Result<(), ShimError> {
    if let Some((guest_provisioner, guest_pool, _)) = guest_network {
        return teardown_guest_network(alloc_id, guest_provisioner, guest_pool, host).await;
    }
    Err(ShimError::GuestNetwork(crate::guest_network::GuestNetworkError::Io {
        operation: crate::guest_network::GuestNetworkOperation::PairAbort,
        source: std::io::Error::other(
            "production teardown requires the shared guest-network owner",
        ),
    }))
}

/// Retires the allocation's guest-network lease (C6 step 1, DD-11).
///
/// Every path that stops a driver calls this FIRST, so every guest event the
/// stop causes (a reset, an ended stream) arrives on a non-Active lease and is
/// attributed to the allocation ending rather than to a guest failure.
fn retire_guest_network_lease(
    alloc_id: &AllocationId,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
) {
    if let Some((_, guest_pool, _)) = guest_network
        && guest_pool.retire(alloc_id)
    {
        tracing::info!(
            name: "guest_network.lease_retired",
            alloc = %alloc_id,
            "guest network lease retired"
        );
    }
}

/// Abort cleanup for a successor that did not reach an accepted Running row.
/// Driver quiescence precedes mTLS and structural teardown, and every effect
/// is addressed by the successor's exact allocation identity.
async fn cleanup_restart_successor(
    driver: Option<(&dyn Driver, &AllocationHandle)>,
    mtls_lifecycle: &dyn MtlsInterceptLifecycle,
    alloc_id: &AllocationId,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
    host: &dyn VmHostState,
) -> Result<(), ShimError> {
    retire_guest_network_lease(alloc_id, guest_network);
    if let Some((driver, handle)) = driver {
        match driver.stop(handle).await {
            Ok(()) | Err(DriverError::NotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
        driver.release_supervision(&handle.alloc);
    }
    // Both effects are attempted; the first error is the outcome, so a failed
    // mTLS stop never leaves the structural teardown undone.
    let stopped = mtls_lifecycle.stop_alloc(alloc_id).await.map_err(ShimError::from);
    let torn_down = teardown_for_dispatch(alloc_id, guest_network, host).await;
    if let (Err(stop_error), Err(teardown_error)) = (&stopped, &torn_down) {
        tracing::error!(
            name: "restart.successor.unwind.failed",
            alloc = %alloc_id,
            primary = %stop_error,
            cleanup = %teardown_error,
            "the successor's mTLS stop failed and its structural teardown also failed"
        );
    }
    stopped.and(torn_down)
}

/// Complete one exact-old predecessor cleanup attempt after the successor
/// outcome. The predecessor driver capability is captured before successor
/// work so cleanup cannot be redirected through a newer allocation.
#[allow(clippy::too_many_arguments)]
async fn cleanup_restart_predecessor(
    prior_drivers: &[&Arc<dyn Driver>],
    handle: &AllocationHandle,
    alloc_drivers: &AllocDriverIndex,
    mtls_lifecycle: &dyn MtlsInterceptLifecycle,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
    host: &dyn VmHostState,
) -> Result<(), ShimError> {
    retire_guest_network_lease(&handle.alloc, guest_network);
    for driver in prior_drivers {
        if let Err(error) = driver.stop(handle).await
            && !matches!(error, DriverError::NotFound { .. })
        {
            return Err(error.into());
        }
    }
    mtls_lifecycle.stop_alloc(&handle.alloc).await?;
    teardown_for_dispatch(&handle.alloc, guest_network, host).await?;
    alloc_drivers.lock().remove(&handle.alloc);
    Ok(())
}

/// Apply the ratified restart result precedence after the successor outcome
/// and one exact-old predecessor cleanup attempt have both completed.
#[allow(
    clippy::too_many_arguments,
    reason = "the private helper threads the existing restart action ports and exact identities without adding a new boundary"
)]
async fn finish_restart(
    successor_outcome: Result<(), ShimError>,
    prior_drivers: &[&Arc<dyn Driver>],
    predecessor_handle: &AllocationHandle,
    alloc_drivers: &AllocDriverIndex,
    mtls_lifecycle: &dyn MtlsInterceptLifecycle,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
    host: &dyn VmHostState,
) -> Result<(), ShimError> {
    let cleanup_outcome = cleanup_restart_predecessor(
        prior_drivers,
        predecessor_handle,
        alloc_drivers,
        mtls_lifecycle,
        guest_network,
        host,
    )
    .await;
    match (successor_outcome, cleanup_outcome) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(cleanup_error)) => Err(cleanup_error),
        (Err(successor_error), Ok(())) => Err(successor_error),
        (Err(successor_error), Err(cleanup_error)) => {
            tracing::error!(
                name: "restart.cleanup.failed_after_successor_error",
                successor = ?successor_error,
                cleanup = ?cleanup_error,
                "successor error remains primary after exact-old cleanup failed"
            );
            Err(successor_error)
        }
    }
}

fn restart_abort_cleanup_detail(error: &ShimError) -> String {
    match error {
        ShimError::MtlsStop(source) => source.to_string(),
        other => other.to_string(),
    }
}

/// Dispatch a single action. Each variant is independent; the caller
/// loops over a `Vec<Action>` and aggregates errors.
#[allow(clippy::too_many_lines)]
#[allow(
    clippy::too_many_arguments,
    reason = "See dispatch() docstring — port-trait dependencies are required at call site, not optional via a builder."
)]
async fn dispatch_single(
    action: Action,
    drivers: &DriverRegistry,
    alloc_drivers: &AllocDriverIndex,
    intent: &dyn IntentStore,
    obs: &dyn ObservationStore,
    dataplane: &dyn Dataplane,
    ca: &dyn Ca,
    clock: &dyn Clock,
    identity: &IdentityMgr,
    gateway_identity: &GatewayIdentityActionComposition,
    bus: &broadcast::Sender<LifecycleEvent>,
    tick: &TickContext,
    writer_node: &NodeId,
    allocator: &Arc<tokio::sync::Mutex<PersistentServiceVipAllocator>>,
    broker: &EvaluationSubmission<'_>,
    workflow_engine: Option<&WorkflowEngine>,
    mtls_lifecycle: &dyn MtlsInterceptLifecycle,
    guest_network: GuestNetworkProvisionerAndPool<'_>,
    guest_network_exec: Option<&overdrive_core::guest_network::GuestNetworkExecGate>,
    host: &dyn VmHostState,
    volume_backing: Option<&dyn VolumeBacking>,
    address_owners: AddressOwners<'_>,
) -> Result<(), ShimError> {
    match action {
        // No-op (Action::Noop) and the Phase 3 HttpCall placeholder are
        // "no dispatch needed" — observation-only or deferred. (Per
        // ADR-0064 §5 `StartWorkflow` is NO LONGER in this no-op group —
        // it has its own arm below that hands the instance to the
        // WorkflowEngine off the shim.)
        Action::Noop | Action::HttpCall { .. } => Ok(()),
        // StartWorkflow: hand the instance to the WorkflowEngine off the
        // shim — exactly as Action::StartAllocation -> Driver::start
        // (ADR-0064 §5, DDD-5, the RATIFY-flagged engine↔reconciler
        // boundary). The engine spawns the author's `async fn run` as a
        // tracked async task and journals its terminal; it is NOT run as
        // a per-tick reconcile loop. The emitting workflow-lifecycle
        // reconciler stays pure-sync.
        //
        // When no engine is wired (the production reconciler-runtime path
        // until 01-06's full boot composition lands), the start is a
        // no-op for this tick — the level-triggered reconciler re-emits
        // it once the engine is composed. This mirrors the
        // StartAllocation arm's tolerance of a level-triggered re-enqueue.
        Action::StartWorkflow { start, correlation } => {
            let Some(engine) = workflow_engine else {
                return Ok(());
            };
            // Derive the per-instance journal id deterministically from the
            // action's correlation (ADR-0064 §5): the SAME instance always
            // resolves to the SAME `WorkflowId`, so a crash-resume
            // re-emit re-targets the same journal (the engine's
            // `load_journal` then RESUMES rather than cold-starts).
            let workflow_id = WorkflowId::for_correlation(&correlation);
            engine
                .start(&start, &correlation, &workflow_id)
                .await
                .map_err(|err| ShimError::WorkflowEngine { message: err.to_string() })
        }
        // FinalizeFailed: the reconciler has decided this allocation
        // has reached a terminal lifecycle moment. Per ADR-0037 §4 the
        // shim threads the `Action.terminal` value onto BOTH
        // `AllocStatusRow.terminal` (durable surface, written via
        // `obs.write`) AND `LifecycleEvent.terminal` (broadcast surface,
        // emitted via `bus.send`) in the same call frame — both
        // surfaces come from the same source value, so drift is
        // structurally impossible.
        //
        // The reconciler emits `FinalizeFailed` for several distinct
        // typed terminal claims, all flowing through the same arm
        // here unchanged:
        // - `BackoffExhausted { attempts }` — restart budget exceeded
        //   for a Service-shape workload (per existing ADR-0037 §4).
        // - `Completed { exit_code: 0 }` — Job-kind workload exited
        //   cleanly (per ADR-0037 Amendment 2026-05-10 / ADR-0047 §1,
        //   landed in slice 02-04).
        // - `Failed { exit_code: N }` — Job-kind workload exited with
        //   non-zero status (per ADR-0037 Amendment 2026-05-10).
        //
        // The row is written with `state: Failed` (per ADR-0032 §5
        // distinguishes "operator stopped" → Terminated from
        // "driver could not start / budget exhausted / Job exit" →
        // Failed). The `reason` field propagates the prior row's typed
        // leaf cause unchanged (e.g. `ExecBinaryNotFound { path }`);
        // the typed terminal claim lives on the orthogonal `terminal`
        // field per ADR-0037 §4. Synthesising a derived `reason` here
        // (e.g. `RestartBudgetExhausted { attempts, last_cause_summary }`)
        // would duplicate `attempts` (already on `terminal`) and
        // stringify the typed leaf cause into `last_cause_summary` —
        // both violations of `.claude/rules/development.md`
        // § "Persist inputs, not derived state". Wire consumers wanting
        // the "we gave up after N" / "exited cleanly" / "exited with N"
        // framing render it from `terminal` directly. The streaming
        // dispatcher's `workload_event_from_terminal` projection maps
        // each `TerminalCondition` to its `JobSubmitEvent`
        // (`Completed → Succeeded`, `Failed → Failed`,
        // `BackoffExhausted → Failed`, `Stopped → Stopped`).
        Action::FinalizeFailed { alloc_id, terminal } => {
            let Some(prior_row) = find_prior_alloc_row(obs, &alloc_id).await? else {
                // No prior row — nothing to finalize against. This is
                // structurally rare (the WorkloadLifecycle only emits
                // FinalizeFailed against a known-failed alloc) but
                // we tolerate it as a no-op so a level-triggered
                // re-enqueue against a torn-down alloc does not
                // surface as a ShimError.
                return Ok(());
            };
            if terminal.is_some() && prior_row.terminal == terminal {
                return Ok(());
            }
            if allocation_attempt_transition(&prior_row, AllocationAttemptEvent::Finalize)
                == AllocationAttemptTransition::NoChange
            {
                return Ok(());
            }
            // C-GTI-FINALIZE-TWICE: the exact terminal claim is the commit
            // fence. Genuine-terminal cleanup is ordered before this row is
            // written below, so observing the fence proves every fallible
            // cleanup effect completed. A failed teardown leaves the old row
            // and held slot intact; replay resumes only that missing effect.
            // Per slice 02-06: propagate the prior row's `stderr_tail`
            // forward onto the typed terminal row so the streaming
            // layer's `JobSubmitEvent::Failed` projection can render
            // the workload's stderr verbatim. The exit observer (per
            // slice 02-05 / ADR-0033 Amendment 2026-05-10) populates
            // `stderr_tail` on the per-attempt failure row; without
            // this propagation, the FinalizeFailed write would
            // overwrite that row with `stderr_tail: None`, breaking
            // S-02-02's stderr-tail rendering assertion.
            let prior_stderr_tail = prior_row.stderr_tail.clone();
            // FinalizeFailed is a terminal claim — preserve the prior
            // row's `started_at` verbatim. If the prior row never
            // reached Running (Pending only), `started_at` is `None`
            // and stays `None` here. Same forward-carry pattern as
            // `stderr_tail` / `detail` / `kind`.
            let prior_started_at = prior_row.started_at;
            // Forward-carry the prior row's canonical workload address. The
            // `Stable` (still-Running) arm below keeps the alloc Running, so it
            // MUST keep its per-instance backend address too — dropping it to
            // `None` here is the walking-skeleton backend-drop the GAP-9 guard
            // only HALF-closed (it preserved the Running *state* but not the
            // address, so the Service backend projection lost the allocation's
            // address and the dial-by-name egress translation
            // targeted an unreachable addr). A genuine terminal (`Failed`)
            // passes `None` below — a dead alloc is not a live backend. A Running
            // row without its address is refused at Service hydration (ADR-0276).
            let prior_workload_addr = prior_row.workload_addr;
            // GAP-9 — a `Stable` terminal is a SUCCESS claim, not a
            // failure: the Service alloc has passed its startup probes
            // and is healthily serving. It MUST remain `Running` so the
            // ServiceLifecycle (which renders backends from the `state == Running`
            // set) keeps the backend registered.
            // Every other `TerminalCondition` (ServiceFailed /
            // BackoffExhausted / Completed / Stopped …) is a genuine
            // terminal and lands `Failed`.
            //
            // Pre-GAP-9 the `service-lifecycle` reconciler never ran in
            // production, so `FinalizeFailed { Stable }` was never
            // emitted and this arm only ever saw real failures — the
            // unconditional `AllocState::Failed` was latently wrong but
            // unreachable. GAP-9 makes the Stable path live, surfacing
            // the bug as a walking-skeleton backend-drop; this guard
            // closes it. The terminal CLAIM (`terminal`) is still
            // written verbatim onto the row + lifecycle event, so the
            // streaming layer's `ServiceSubmitEvent::Stable` projection
            // (which reads `event.terminal`, not the state) is unchanged.
            //
            // The SAME `Stable` discriminator gates the destructive
            // infrastructure teardowns below (canonical-address inbound
            // RCA §9, GH #241): a `Stable` FinalizeFailed is a SUCCESS
            // claim that keeps the alloc Running and still serving on its
            // netns/leg-C, so it MUST NOT tear down the per-workload
            // netns/veth/nft or detach the mTLS intercept. Only a
            // genuine terminal (the `finalized_state == Failed` set) reaps
            // the alloc. Hoisted once here and reused at both teardown
            // sites so the row-state and teardown decisions cannot drift.
            let is_stable = matches!(terminal, Some(TerminalCondition::Stable { .. }));
            // The `terminal` claim's own variant identity IS the success/failure
            // classification (per `TerminalCondition::Completed`'s and `::Failed`'s
            // own docs: "downstream consumers must not redo the comparison ...
            // branch on the variant, never on exit_code != 0"). `Stable` keeps the
            // row `Running` (handled above, and unaffected by this addition — every
            // OTHER `is_stable`-gated decision in this function, e.g. `workload_addr`
            // forward-carry and the driver/teardown hooks below, still keys off
            // `is_stable` alone; only the STATE computation gains a second case).
            // Of the remaining terminal claims, `Completed` is ALSO a success (a
            // Job-kind clean exit) and MUST land `Terminated`, matching
            // `exit_observer::classify()`'s own `ExitKind::CleanExit ->
            // AllocState::Terminated` mapping (the observer's own row, written on
            // the prior tick, already carries `Terminated`). Forcing it to `Failed`
            // here silently overwrote that success with a failure while still
            // forward-carrying the observer's `reason: Stopped { by: Process }`
            // verbatim (a few lines below) -- landing a `Failed` + `Stopped { by:
            // Process }` row that `classify()` itself never constructs (the
            // microvm-driver-cloud-hypervisor S-VM-01 walking-skeleton finding: a
            // VM guest that exited 0 was reported Failed to the operator). Every
            // OTHER terminal claim (`Failed` / `BackoffExhausted` / `ServiceFailed`
            // / `Stopped` / `Custom`) is a genuine failure and lands `Failed`.
            let is_completed = matches!(terminal, Some(TerminalCondition::Completed { .. }));
            let finalized_state = if is_stable {
                prior_row.state
            } else if is_completed {
                AllocState::Terminated
            } else {
                AllocState::Failed
            };
            let updated_at = LogicalTimestamp::dominating(
                tick.tick,
                prior_row.node_id.clone(),
                Some(&prior_row.updated_at),
            );
            // ADR-0078 § D2 borrow-ordering constraint: `prior` is supplied as
            // a borrow of the SAME row whose `workload_id` / `node_id` feed
            // the builder's earlier parameters. Rust resolves argument
            // expressions left-to-right, so those two identity fields are
            // cloned out FIRST and the row itself stays alive to be borrowed
            // in the final position.
            let workload_id = prior_row.workload_id.clone();
            let node_id = prior_row.node_id.clone();
            let row = build_alloc_status_row(
                alloc_id,
                workload_id,
                node_id,
                finalized_state,
                updated_at,
                prior_row.reason.clone(),
                // Propagate the prior row's verbatim driver text. The
                // last failed Start/RestartAllocation populates `detail`
                // with the `DriverError::StartRejected.reason_text`
                // (per the StartAllocation arm above); the streaming
                // surface's failed-terminal rendering reads this
                // through `event.detail`. Hardcoding `None` here would
                // drop the operator-visible cause text on the
                // budget-exhausted terminal, even though the prior
                // attempt rows carry it.
                prior_row.detail.clone(),
                terminal,
                prior_stderr_tail,
                prior_row.kind,
                prior_started_at,
                // Every later row of the allocation carries the address
                // (ADR-0353): boot reserves a stuck VM's offset from the
                // newest row, and a terminal row is not a live backend.
                prior_workload_addr,
                prior_row.ordinal,
                // ADR-0078 § D2 site 3: FORWARDS, it does NOT snapshot. The
                // dominant case is `terminal → terminal` — an already-`Failed`
                // row re-stamped with a terminal claim while forward-carrying
                // that same row's `reason` / `detail` / `stderr_tail` /
                // `started_at`. Snapshotting here would put those five facts
                // on one row TWICE (once as row fields, once inside
                // `last_terminated`), the two-sources-of-truth duplication
                // § D1 rejects. The `Stable` arm forwards too — the prior is
                // `Running`.
                Some(&prior_row),
            );
            // Service-health-check-probes step 01-03d / ADR-0054 § 2 +
            // ADR-0080 § D4: fire the probe lifecycle hook matching what
            // this FinalizeFailed actually claims.
            //
            // `Stable` is NON-TERMINAL (ADR-0055): the alloc stays Running
            // and keeps serving, and readiness / liveness are continuous
            // post-Stable per `ProbeRole`'s contract. Routing it through
            // `on_alloc_terminal` tore the whole supervisor down and
            // cancelled every role — which made readiness and liveness
            // structurally unreachable for their entire intended lifetime
            // and left `Backend.healthy` a constant. `on_alloc_stable`
            // retires the startup role only; the supervisor survives.
            //
            // A genuine terminal (BackoffExhausted / Completed / Failed)
            // still tears the whole supervisor down. Both hooks default to
            // no-op when no ProbeRunner is wired.
            //
            // ADR-0083 §D2a(b) (GH #42): `FinalizeFailed` carries no spec,
            // so the driver is read from the alloc→driver-kind index written
            // at Start/Restart. Stable may use the best-effort composed-driver
            // fallback, but a genuine terminal hook targets only the active
            // per-process owner; a fresh replacement process must not replay
            // the dead owner's hook. The index entry is removed ONLY on a
            // genuine terminal — a `Stable` claim keeps the alloc Running, so
            // a later stop/terminal arm still needs the entry.
            if is_stable {
                // Stable is a non-destructive success transition. Commit its
                // row first, then retire startup and start liveness
                // supervision through the driver's Stable hook.
                let occurrence =
                    obs.write_alloc_lifecycle(row.clone(), TransitionSource::Reconciler).await?;
                for driver in resolve_drivers_for_alloc(drivers, alloc_drivers, &row.alloc_id) {
                    driver.on_alloc_stable(&row.alloc_id);
                }
                emit_lifecycle_occurrence(bus, occurrence.as_ref());
                return Ok(());
            }

            // Genuine terminal: converge each owned effect before publishing
            // the durable terminal fence. The alloc→driver index, worker map,
            // and slot map are the per-effect completion records. If a later
            // effect fails, replay sees completed effects absent and drives
            // only the still-owned one. On a process loss those process-local
            // owners die; boot reclamation makes an unsupervised VM terminal
            // before ordinary netns adoption/GC observes its structural residue.
            retire_guest_network_lease(&row.alloc_id, guest_network);
            mtls_lifecycle.stop_alloc(&row.alloc_id).await?;
            teardown_for_dispatch(&row.alloc_id, guest_network, host).await?;
            let terminal_driver =
                alloc_drivers.lock().get(&row.alloc_id).copied().and_then(|kind| drivers.get(kind));
            if let Some(driver) = terminal_driver {
                driver.on_alloc_terminal(&row.alloc_id);
            }

            // COMMIT LAST with respect to every destructive cleanup effect.
            // The exact lifecycle projection below is backed by the durable
            // context prepared immediately before this write and remains
            // replayable if its delivery claim cannot advance. VM supervision
            // remains held through the awaited compound write so reclamation
            // and same-id starts cannot acquire a competing owner. Both the
            // accepted and failed write partitions then cross the existing
            // ADR-0083 authorship-abandonment boundary before returning.
            let write = obs.write_alloc_lifecycle(row.clone(), TransitionSource::Reconciler).await;
            if let Some(driver) = terminal_driver {
                driver.release_supervision(&row.alloc_id);
            }
            let occurrence = write?;
            alloc_drivers.lock().remove(&row.alloc_id);
            emit_lifecycle_occurrence(bus, occurrence.as_ref());
            Ok(())
        }
        // Start: spawn the allocation via the driver and write a
        // Running AllocStatusRow on success. On StartRejected, write
        // a `Failed` row recording the typed cause-class
        // (ADR-0032 §5 + §4 Amendment).
        Action::StartAllocation { alloc_id, workload_id, node_id, mut spec, kind, ordinal } => {
            // Read prior obs row before the driver call so we capture
            // the allocation's state before this transition. For first-
            // seen allocs (no prior row) default to Pending — consistent
            // with how existing tests model the initial transition.
            //
            // The row's `updated_at` is bound alongside `state` (ADR-0077
            // § D2 site 3): this lookup already happens, so prior-derived
            // stamping on the alloc-start path costs ZERO extra store
            // reads — the value was simply being discarded.
            //
            // ADR-0078 § D2 site 4: `prior_row` must STAY ALIVE through the
            // `driver.start` call below, because the final `state` (and hence
            // the crash facts derived from it) is not known until the driver
            // has answered. Neither binding below consumes it —
            // `prior_updated_at` clones the stamp rather than moving it.
            let prior_row = find_prior_alloc_row(obs, &alloc_id).await?;
            if prior_row.as_ref().is_some_and(|row| {
                allocation_attempt_transition(row, AllocationAttemptEvent::Dispatch)
                    == AllocationAttemptTransition::NoChange
            }) {
                return Ok(());
            }
            let prior_state: AllocStateWire =
                prior_row.as_ref().map_or(AllocStateWire::Pending, |r| r.state.into());
            let prior_updated_at: Option<LogicalTimestamp> =
                prior_row.as_ref().map(|r| r.updated_at.clone());

            // C3 PROVISION SEAM (D-TME-12 G1/G2/G3 + JOIN-2/6 + AC14, step
            // 04-01): assign the slot, provision the per-workload netns + veth,
            // and inject `spec.netns` + `spec.host_veth` — all BEFORE
            // `driver.start` so the workload is spawned INTO its netns. Fail-
            // closed: a provision failure (or slot exhaustion) aborts the start.
            // The current VM path owns the complete network plan regardless of
            // whether the optional mTLS worker is composed.
            //
            // AC14 sub-claim 4: a PERSISTENT provision failure (slot exhaustion,
            // EPERM creating the netns/veth) must drive the alloc to a `Failed`
            // terminal — NOT bubble `Err` and loop `Pending` forever as the
            // reconciler re-emits StartAllocation each tick. Mirror the
            // `StartRejected → Failed` + mTLS-install fail-closed precedents: on
            // a provision-seam error, write a fresh `Failed` row carrying the
            // `WorkloadNetnsProvisionFailed` cause-class and return `Ok(())`. The
            // provision precedes `driver.start`, so nothing was spawned and the
            // "never Running-with-no-netns" safety invariant is preserved (the
            // alloc is Pending → Failed, never Running). A non-provision
            // `ShimError` (unreachable here, but kept exhaustive) propagates
            // unchanged.
            let guest_plan = match provision_and_inject_netns(&mut spec, guest_network).await {
                Ok(plan) => plan,
                Err(err) => {
                    if is_guest_network_admission_refusal(&err) {
                        return Err(err);
                    }
                    // Assignment succeeded before the provision error, so unwind
                    // its structural ownership BEFORE making the Failed
                    // disposition durable. `raw` deliberately keeps the typed
                    // teardown error separate until the row write has had its
                    // existing precedence; it releases the slot only on teardown
                    // success.
                    retire_guest_network_lease(&alloc_id, guest_network);
                    let network_cleanup =
                        teardown_for_dispatch(&alloc_id, guest_network, host).await.err();
                    let Some(cause) = netns_provision_cause(&err) else {
                        if let Some(cleanup_error) = &network_cleanup {
                            tracing::error!(
                                name: "start.provision.abort.cleanup.failed",
                                alloc = %alloc_id,
                                primary = %err,
                                cleanup = %cleanup_error,
                                "post-assignment provision failure could not complete structural cleanup"
                            );
                        }
                        return Err(err);
                    };
                    let failure_record = fail_closed_on_netns_provision(
                        obs,
                        bus,
                        tick,
                        alloc_id.clone(),
                        workload_id,
                        node_id,
                        kind,
                        prior_state,
                        cause,
                        ordinal,
                        prior_row.as_ref(),
                    )
                    .await;
                    return match (failure_record, network_cleanup) {
                        (Err(record_error), Some(cleanup_error)) => {
                            tracing::error!(
                                name: "start.provision.abort.cleanup.failed",
                                alloc = %alloc_id,
                                primary = %err,
                                cleanup = %cleanup_error,
                                "post-assignment provision failure could not record its disposition and structural cleanup also failed"
                            );
                            Err(record_error)
                        }
                        (Err(record_error), None) => Err(record_error),
                        (Ok(()), Some(cleanup_error)) => Err(cleanup_error),
                        (Ok(()), None) => Ok(()),
                    };
                }
            };

            // Registry lookup (ADR-0083 §D1/§D2a, GH #42): the routing
            // key is the payload's own driver kind — the driver names
            // itself, no second source of truth to drift. A missing
            // registry entry (no such driver composed on this node)
            // synthesizes the identical `StartRejected` shape a real
            // driver's own rejection would produce, so the SAME
            // Failed-row construction path below handles both —
            // SD-5's admission-time capability gate (step 01-09) is a
            // separate, earlier check; this is the dispatch-time
            // fallback for whatever reaches here regardless.
            let driver_kind = spec.driver.driver_type();
            // ADR-0353: the lease's address is on record as soon as the pool
            // has handed it out, before any identity is issued and before the
            // VMM can exist. A failed write creates no VMM: the lease is
            // retired and torn down and the typed error is returned.
            let lease_address =
                spec.transport.as_ref().map(GuestTransportAssignment::workload_addr);
            let pending_row = match record_pending_launch(
                obs,
                tick,
                &alloc_id,
                &workload_id,
                &node_id,
                kind,
                lease_address,
                ordinal,
                prior_row.as_ref(),
            )
            .await
            {
                Ok(pending_row) => pending_row,
                Err(write_error) => {
                    abort_launch_after_failed_pending_write(
                        &alloc_id,
                        guest_network,
                        host,
                        &write_error,
                    )
                    .await;
                    return Err(write_error);
                }
            };
            if let Err(issue_error) = ensure_intercept_identity(
                &alloc_id,
                &workload_id,
                &node_id,
                ca,
                obs,
                clock,
                identity,
            )
            .await
            {
                // ADR-0337, ADR-0355 W3: the failure is a recorded, charged
                // launch outcome. The lease is released first; a teardown
                // failure never suppresses the row and is returned after it.
                retire_guest_network_lease(&alloc_id, guest_network);
                let teardown = teardown_for_dispatch(&alloc_id, guest_network, host).await;
                let Some(pending) = &pending_row else {
                    // No `Pending` row exists to end (no guest lease, or a
                    // non-terminal row stands as the launch record): no row is
                    // written over it, and the issuance error is the outcome.
                    if let Err(cleanup_error) = &teardown {
                        tracing::error!(
                            name: "launch.identity_issue.cleanup.failed",
                            alloc = %alloc_id,
                            primary = %issue_error,
                            cleanup = %cleanup_error,
                            "identity issuance failed and the lease teardown also failed"
                        );
                    }
                    return teardown.and(Err(issue_error));
                };
                let record =
                    end_launch_identity_failed(obs, bus, tick, pending, &issue_error).await;
                if let Err(record_error) = &record {
                    tracing::error!(
                        name: "launch.identity_issue.record.failed",
                        alloc = %alloc_id,
                        issue = %issue_error,
                        primary = %record_error,
                        cleanup = ?teardown.as_ref().err(),
                        "the identity failure row write failed; the identity issuance error is not otherwise returned"
                    );
                }
                return record.and(teardown);
            }
            // The newest stamp this launch wrote: later rows dominate it.
            let launch_updated_at: Option<LogicalTimestamp> =
                pending_row.as_ref().map(|row| row.updated_at.clone()).or(prior_updated_at);

            let supersession = broker.lane_supersession(&workload_id);
            let start_outcome: Result<AllocationHandle, DriverError> =
                match drivers.get(driver_kind) {
                    Some(driver) => driver.start(&spec, &*supersession).await,
                    None => Err(DriverError::StartRejected {
                        failure: DriverStartFailure {
                            class: DriverStartClass::Unclassified { driver: driver_kind },
                            // ADR-0083 §D3d / DWD-25: name the absent
                            // capability and point at the executed boot
                            // reason, rather than reading as an internal
                            // defect. Driver-kind-generic (the same shape
                            // serves a future `wasm` miss), so no per-driver
                            // branch or parser is introduced; free-form
                            // verbatim `detail` per DWD-24, never a
                            // classification input, so no contract or
                            // conversion moves. The `driver.{kind}.not_composed`
                            // pointer names the startup-log event the driver's
                            // own composition emits (§D3c) where the specific
                            // probe reason was recorded.
                            detail: format!(
                                "no {driver_kind} driver composed on this node: the node's \
                                 {driver_kind} capability probe did not pass; see the startup \
                                 log's `driver.{driver_kind}.not_composed` reason for the \
                                 specific cause"
                            ),
                        },
                    }),
                };
            // Per ADR-0032 §4 Amendment 2026-04-30: classify the
            // driver's `StartRejected.reason` text into a typed
            // cause-class `TransitionReason` variant. State on
            // failure is `Failed` (not `Terminated`) — distinguishes
            // operator-stop from driver-could-not-start.
            if matches!(
                &start_outcome,
                Err(DriverError::StartRejected { failure })
                    if is_duplicate_vm_owner(failure, &alloc_id)
            ) {
                return Ok(());
            }
            // ADR-0334, ADR-0355 W1: a superseded launch is a clean outcome.
            // The driver already tore down what it created; the shim releases
            // what it owns (supervision claim, SVID, guest lease and network),
            // then ends the launch's `Pending` row as abandoned. A teardown
            // failure never suppresses the row and is returned after it.
            if matches!(&start_outcome, Err(DriverError::StartSuperseded)) {
                release_superseded_launch(drivers, driver_kind, identity, &alloc_id, &workload_id);
                retire_guest_network_lease(&alloc_id, guest_network);
                let teardown = teardown_for_dispatch(&alloc_id, guest_network, host).await;
                if let Some(pending) = &pending_row
                    && let Err(row_error) = end_launch(
                        obs,
                        bus,
                        tick,
                        pending,
                        AllocState::Terminated,
                        TransitionReason::LaunchSuperseded,
                        None,
                    )
                    .await
                {
                    if let Err(cleanup_error) = &teardown {
                        tracing::error!(
                            name: "launch.superseded.cleanup.failed",
                            alloc = %alloc_id,
                            primary = %row_error,
                            cleanup = %cleanup_error,
                            "the abandoned row write failed and the lease teardown also failed"
                        );
                    }
                    return Err(row_error);
                }
                return teardown;
            }
            let (start_outcome, rejected_network_cleanup) = match start_outcome {
                Ok(handle) => (Ok(handle), None),
                Err(error) => {
                    retire_guest_network_lease(&alloc_id, guest_network);
                    (Err(error), teardown_for_dispatch(&alloc_id, guest_network, host).await.err())
                }
            };
            // ADR-0355 W3: a non-start driver error is returned after its
            // `Failed` row is written.
            let mut deferred_driver_error: Option<ShimError> = None;
            let (handle_opt, state, reason, detail, source): (
                Option<AllocationHandle>,
                AllocState,
                Option<TransitionReason>,
                Option<String>,
                TransitionSource,
            ) = match start_outcome {
                Ok(handle) => (
                    Some(handle),
                    AllocState::Running,
                    Some(TransitionReason::Started),
                    None,
                    TransitionSource::Driver(driver_kind),
                ),
                // DWD-24: apply the total, core-owned conversion and
                // preserve the driver's verbatim diagnostic separately.
                // No parsing, no prefix table, no `DriverType` dispatch —
                // the family comes from the typed class itself.
                Err(DriverError::StartRejected { failure })
                    if is_duplicate_vm_owner(&failure, &alloc_id) =>
                {
                    return Ok(());
                }
                Err(DriverError::StartRejected { failure }) => (
                    None,
                    AllocState::Failed,
                    Some(TransitionReason::from(&failure)),
                    Some(failure.detail.clone()),
                    TransitionSource::Driver(failure.class.driver_type()),
                ),
                Err(other) => {
                    let detail = other.to_string();
                    deferred_driver_error = Some(ShimError::Driver(other));
                    (
                        None,
                        AllocState::Failed,
                        Some(TransitionReason::DriverInternalError { detail: detail.clone() }),
                        Some(detail),
                        TransitionSource::Driver(driver_kind),
                    )
                }
            };
            // Per ADR-0037 §4: StartAllocation is never a terminal
            // claim — WorkloadLifecycle emits FinalizeFailed on a separate
            // tick when restart budget is exhausted, and the row that
            // gets the BackoffExhausted terminal is written by that
            // arm. A successful start or a single mid-budget failed
            // start carries `terminal: None`.
            //
            // Subsidiary GAP-1 fix: capture the wall-clock at the
            // Pending → Running transition. On a successful start
            // (`state == AllocState::Running`) the row carries
            // `Some(tick.now_unix)` — the same `Clock` port DST
            // already controls. On a failed start
            // (`state == AllocState::Failed`) the alloc never
            // reached Running and there is no "started at"
            // wall-clock; the row carries `None`. The reconciler's
            // EarlyExit / StartupProbeFailed / Stable gates branch
            // on `None` explicitly (no silent-zero collapse).
            let started_at = if state == AllocState::Running { Some(tick.now_unix) } else { None };
            // canonical-workload-address-inbound-tproxy (D-A1 / D-BLOCKER2, GH
            // #241): the StartAllocation Running write is the INITIAL
            // population of the canonical workload address — `spec.workload_addr`
            // (injected at the C3 provision seam off `plan.workload_addr`), an
            // OBSERVED INPUT (the materialised slot×base-at-provision snapshot
            // the node provisioned this alloc into; no recompute, no derivation).
            // Successor / terminal writers (exit observer, FinalizeFailed)
            // forward-carry `prior.workload_addr`.
            //
            // ADR-0353: a failed start carries the `Pending` row's address (the
            // lease's), so boot can reserve the offset of a VMM that may still
            // hold its CID.
            let workload_addr = lease_address;
            let updated_at = LogicalTimestamp::dominating(
                tick.tick,
                node_id.clone(),
                launch_updated_at.as_ref(),
            );
            let row = build_alloc_status_row(
                alloc_id,
                workload_id,
                node_id,
                state,
                updated_at,
                reason,
                detail,
                None,
                None,
                kind,
                started_at,
                workload_addr,
                prior_row.as_ref().map_or(ordinal, |row| row.ordinal),
                // ADR-0078 § D2 site 4: `(None, 0)` on a genuinely fresh key.
                // On a re-dispatch against a surviving row it forwards, and on
                // a `terminal → Running` re-dispatch it snapshots + increments
                // exactly as the RestartAllocation arm does.
                prior_row.as_ref(),
            );
            // Fires the Running-confirmed gate exposed by Driver::start.
            // Required for liveness — the watcher parks on this gate
            // before emitting ExitEvent. The two firing sites
            // (post-Running-Ok and post-degraded-escalation) are jointly
            // load-bearing; missing either leaks the watcher. Per RCA
            // `docs/feature/fix-exit-observer-running-gate/deliver/rca.md`
            // (Solution 1'). Standard convention: fire the gate
            // IMMEDIATELY after `obs.write` resolves Ok, BEFORE the
            // lifecycle-event emit.
            //
            // Failed-row branch (state == Failed, handle_opt == None) does
            // NOT fire the gate per AC2 — the alloc never reached Running
            // and no watcher exists for a never-spawned alloc. The
            // driver's `release_for_exit_emission` is idempotent for
            // unknown allocs anyway; the explicit None-check here makes
            // the AC contract structurally readable at the call site.
            // The Running write is this alloc's INITIAL durable record. If
            // it fails AFTER a workload was actually started (Ok(handle) →
            // state == Running), the just-spawned driver process is left
            // running with its exit watcher parked on the Running-confirmed
            // gate: the gate fires only AFTER this write commits (below), so
            // a failed write both STRANDS the watcher (no ExitEvent ever
            // emitted) and LEAKS the workload — no terminal row, and
            // `VmReclamation` cannot reclaim it because `live_allocations()`
            // still reports the alloc as held, so `reclamation_authorised`
            // is false by design (reclamation must never race a live
            // driver). Tear the workload down before propagating:
            // `driver.stop` drops the stashed gate sender — releasing the
            // watcher via the `Driver::start` § "Sender drop (orphan path)"
            // — and reclaims the host footprint, turning an orphaned-live
            // workload into a clean failed start the reconciler re-dispatches.
            // No intercept has been installed yet: the accepted guard gate
            // sits after this Running write. The obs store that just rejected
            // the write cannot durably record anything, so recovery is
            // teardown-now + re-dispatch-later. Symmetric across every
            // `ExitEvent`-emitting VM driver honours the gate
            // contract and both strand identically without this.
            // `@mandatory:mutation_target` — a mutant that drops the
            // `driver.stop` leaves the started workload orphaned;
            // `running_write_failure_stops_the_started_alloc` catches it.
            let occurrence = match obs.write_alloc_lifecycle(row.clone(), source).await {
                Ok(occurrence) => occurrence,
                Err(write_err) => {
                    if state == AllocState::Failed
                        && let Some(driver) = drivers.get(driver_kind)
                    {
                        // A rejected start has finished its total driver-owned
                        // cleanup attempt. A failed disposition write is the
                        // existing authorship-abandonment boundary.
                        driver.release_supervision(&row.alloc_id);
                    }
                    if state == AllocState::Running {
                        retire_guest_network_lease(&row.alloc_id, guest_network);
                    }
                    if state == AllocState::Running
                        && let Some(handle) = &handle_opt
                        && let Some(driver) = drivers.get(driver_kind)
                    {
                        let _ = driver.stop(handle).await;
                        // `stop` alone does NOT clear a phased driver's claim:
                        // `VmDriver::stop` leaves the entry `EndingInFlight`
                        // (never a full remove — its own double-authorship
                        // guard), and the watcher it unparks finds that
                        // already-ending entry, so `try_begin_ending` returns
                        // false and NO `ExitEvent` is emitted. With no exit
                        // event the exit observer never fires the
                        // `release_supervision` that would clear the entry, and
                        // this arm returns `Err` below before its own release —
                        // so the torn-down alloc is reported by
                        // `live_allocations()` forever and `VmReclamation` is
                        // pinned `!reclamation_authorised` for a dead id
                        // (greptile PR #268 P1 "Ending claim survives
                        // teardown"). Release it here, mirroring the terminal
                        // StopAllocation arm's `stop()` → `release_supervision()`
                        // pairing. Safe: `stop` has fully awaited teardown, so
                        // there is no live process for reclamation to race;
                        // idempotent and a no-op for drivers on the trait
                        // default implementation keeps the phase-less `stop`.
                        // `@mandatory:mutation_target` — dropping this leaks the
                        // `EndingInFlight` supervision entry the greptile P1
                        // flagged.
                        driver.release_supervision(&handle.alloc);
                    }
                    if state == AllocState::Running {
                        mtls_lifecycle.stop_alloc(&row.alloc_id).await?;
                    }
                    if state == AllocState::Running {
                        // The C3 network seam runs before Driver::start, so a
                        // rejected initial Running write must unwind its
                        // structural owner after the driver and any partial
                        // interception are gone. `teardown` precedes slot
                        // release inside this helper, preserving the existing
                        // retryable ownership boundary on teardown failure.
                        teardown_for_dispatch(&row.alloc_id, guest_network, host).await?;
                    }
                    return Err(write_err.into());
                }
            };
            if state == AllocState::Failed
                && let Some(driver) = drivers.get(driver_kind)
            {
                // Keep the driver's start claim through the ordinary Failed
                // write, then release it after that disposition is durable.
                driver.release_supervision(&row.alloc_id);
            }
            if state == AllocState::Running {
                let stable_exact_rule_baseline;
                // ADR-0083 §D2a(b) (GH #42): record the alloc→driver-kind
                // routing entry now, while the payload is in hand — the
                // stop/terminal Actions (StopAllocation, FinalizeFailed)
                // carry no spec and read this back.
                alloc_drivers.lock().insert(row.alloc_id.clone(), driver_kind);
                // `state == Running` was reached only via `Ok(handle)` from
                // `drivers.get(driver_kind)` above, so the registry entry
                // is guaranteed present here.
                let driver = drivers.get(driver_kind).unwrap_or_else(|| {
                    unreachable!(
                        "state == Running implies driver.start() succeeded via a registry \
                         entry for driver_kind"
                    )
                });
                {
                    if let Err(cause) = mtls_lifecycle.start_alloc(&spec).await {
                        return fail_closed_on_mtls_install_with_guest(
                            driver.as_ref(),
                            mtls_lifecycle,
                            guest_network,
                            host,
                            obs,
                            bus,
                            tick,
                            &row,
                            prior_state,
                            handle_opt.as_ref(),
                            &cause,
                        )
                        .await;
                    }
                    stable_exact_rule_baseline = true;
                    tracing::info!(
                        name: "mtls.intercept.install.success",
                        alloc = %spec.alloc,
                        driver = ?driver_kind,
                        "installed allocation mTLS intercept"
                    );
                }
                if let (Some(plan), Some((guest_provisioner, guest_pool, flow_ports))) =
                    (guest_plan.as_ref(), guest_network)
                {
                    let handle = handle_opt
                        .as_ref()
                        .unwrap_or_else(|| unreachable!("Running start has a driver handle"));
                    match activate_guest_network(
                        plan,
                        guest_provisioner,
                        guest_network_exec,
                        &*supersession,
                        driver.as_ref(),
                        handle,
                        clock,
                    )
                    .await
                    {
                        Ok(ActivationOutcome::Activated) => {}
                        Ok(ActivationOutcome::Withdrawn) => {
                            emit_lifecycle_occurrence(bus, occurrence.as_ref());
                            return Ok(());
                        }
                        Ok(ActivationOutcome::FailStopped) => return Ok(()),
                        Err(activation_error) => {
                            return fail_closed_on_guest_network_activation(
                                driver.as_ref(),
                                mtls_lifecycle,
                                (guest_provisioner, guest_pool, flow_ports),
                                host,
                                obs,
                                bus,
                                tick,
                                &row,
                                handle_opt.as_ref(),
                                &activation_error,
                            )
                            .await;
                        }
                    }
                }
                // Register probe supervision before releasing the exit-event
                // gate so the observer cannot end an allocation before its
                // supervisor exists (D3, ADR-0256).
                driver.on_alloc_running(&spec);
                if guest_command_release_permitted(true, true, stable_exact_rule_baseline)
                    && let Some(handle) = &handle_opt
                {
                    // For VmDriver this existing hook first releases the
                    // deferred BeaconMessage::Exec reply, then the exit-event
                    // gate. Its placement strictly after start_alloc Ok is the
                    // born-captured ordering invariant (ADR-0089 §1/Q9).
                    driver.release_for_exit_emission(handle).await;
                }
                // Service-health-check-probes step 01-03d / ADR-0054
                // § 2: fire the lifecycle hook so the driver can
                // dispatch to its configured `ProbeRunner`. Default
                // no-op for SimDriver and any driver wired without
                // a probe runner.
            }
            emit_lifecycle_occurrence(bus, occurrence.as_ref());
            if let Some(error) = deferred_driver_error {
                return Err(error);
            }
            if let Some(error) = rejected_network_cleanup {
                return Err(error);
            }
            Ok(())
        }
        // Restart: complete the fresh successor first, then attempt cleanup
        // of the exact predecessor identity once. Per ADR-0105 the action's
        // alloc_id is the predecessor and spec.alloc is the successor. The
        // existing action and port surfaces remain unchanged.
        Action::RestartAllocation { alloc_id, mut spec, kind, ordinal } => {
            // Re-read and fence the selected predecessor before any effect.
            let Some(prior_row) = find_prior_alloc_row(obs, &alloc_id).await? else {
                return Err(ShimError::HandleMissing { alloc_id });
            };
            if allocation_attempt_transition(&prior_row, AllocationAttemptEvent::Ready)
                == AllocationAttemptTransition::NoChange
            {
                return Ok(());
            }
            if !matches!(prior_row.state, AllocState::Failed | AllocState::Terminated) {
                return Ok(());
            }

            // Capture the predecessor capability and immutable facts before
            // successor work. Cleanup is later pinned to these exact values.
            let predecessor_handle = AllocationHandle { alloc: alloc_id.clone(), pid: None };
            let prior_drivers = resolve_drivers_for_alloc(drivers, alloc_drivers, &alloc_id);
            let successor_alloc_id = spec.alloc.clone();
            let prior_state: AllocStateWire = prior_row.state.into();
            let driver_kind = spec.driver.driver_type();

            // The successor path is complete before the predecessor cleanup
            // attempt. A failed provision is represented at the successor key
            // and its structural ownership is unwound before old cleanup.
            let provision_result = provision_and_inject_netns(&mut spec, guest_network).await;
            let successor_outcome = match provision_result {
                Err(error) => {
                    if is_guest_network_admission_refusal(&error) {
                        return finish_restart(
                            Err(error),
                            &prior_drivers,
                            &predecessor_handle,
                            alloc_drivers,
                            mtls_lifecycle,
                            guest_network,
                            host,
                        )
                        .await;
                    }
                    retire_guest_network_lease(&successor_alloc_id, guest_network);
                    let successor_network_cleanup =
                        teardown_for_dispatch(&successor_alloc_id, guest_network, host).await.err();
                    let Some(cause) = netns_provision_cause(&error) else {
                        if let Some(cleanup_error) = &successor_network_cleanup {
                            tracing::error!(
                                name: "restart.provision.abort.cleanup.failed",
                                alloc = %successor_alloc_id,
                                primary = %error,
                                cleanup = %cleanup_error,
                                "successor provision failure could not complete structural cleanup"
                            );
                        }
                        return finish_restart(
                            Err(error),
                            &prior_drivers,
                            &predecessor_handle,
                            alloc_drivers,
                            mtls_lifecycle,
                            guest_network,
                            host,
                        )
                        .await;
                    };
                    let successor_record = fail_closed_on_netns_provision(
                        obs,
                        bus,
                        tick,
                        successor_alloc_id.clone(),
                        prior_row.workload_id.clone(),
                        prior_row.node_id.clone(),
                        kind,
                        prior_state,
                        cause,
                        ordinal,
                        None,
                    )
                    .await;
                    match (successor_record, successor_network_cleanup) {
                        (Err(record_error), Some(cleanup_error)) => {
                            tracing::error!(
                                name: "restart.provision.abort.cleanup.failed",
                                alloc = %successor_alloc_id,
                                primary = %error,
                                cleanup = %cleanup_error,
                                "successor provision failure and successor unwind both failed"
                            );
                            Err(record_error)
                        }
                        (Err(record_error), None) => Err(record_error),
                        (Ok(()), Some(cleanup_error)) => Err(cleanup_error),
                        (Ok(()), None) => Ok(()),
                    }
                }
                Ok(plan) => {
                    // ADR-0353: the successor's lease address is on record as
                    // soon as the pool has handed it out, before any identity
                    // is issued and before its VMM can exist. A failed read or write
                    // creates no VMM: the lease is retired and torn down, the
                    // typed error is the successor outcome, and the exact-old
                    // predecessor cleanup still runs.
                    let lease_address =
                        spec.transport.as_ref().map(GuestTransportAssignment::workload_addr);
                    let pending_result = match find_prior_alloc_row(obs, &successor_alloc_id).await
                    {
                        Ok(existing) => {
                            record_pending_launch(
                                obs,
                                tick,
                                &successor_alloc_id,
                                &prior_row.workload_id,
                                &prior_row.node_id,
                                kind,
                                lease_address,
                                ordinal,
                                existing.as_ref(),
                            )
                            .await
                        }
                        Err(read_error) => Err(read_error),
                    };
                    let pending_row = match pending_result {
                        Ok(pending_row) => pending_row,
                        Err(write_error) => {
                            abort_launch_after_failed_pending_write(
                                &successor_alloc_id,
                                guest_network,
                                host,
                                &write_error,
                            )
                            .await;
                            return finish_restart(
                                Err(write_error),
                                &prior_drivers,
                                &predecessor_handle,
                                alloc_drivers,
                                mtls_lifecycle,
                                guest_network,
                                host,
                            )
                            .await;
                        }
                    };

                    if let Err(issue_error) = ensure_intercept_identity(
                        &successor_alloc_id,
                        &prior_row.workload_id,
                        &prior_row.node_id,
                        ca,
                        obs,
                        clock,
                        identity,
                    )
                    .await
                    {
                        // ADR-0337, ADR-0355 W3: the successor's identity failure is
                        // a recorded, charged outcome. A cleanup failure never
                        // suppresses the row and is returned after it; the exact-old
                        // predecessor cleanup still runs.
                        let unwind = cleanup_restart_successor(
                            None,
                            mtls_lifecycle,
                            &successor_alloc_id,
                            guest_network,
                            host,
                        )
                        .await;
                        let Some(pending) = &pending_row else {
                            // No `Pending` row exists to end: no row is written
                            // and the issuance error is the successor outcome.
                            if let Err(cleanup_error) = &unwind {
                                tracing::error!(
                                    name: "restart.identity_issue.cleanup.failed",
                                    alloc = %successor_alloc_id,
                                    primary = %issue_error,
                                    cleanup = %cleanup_error,
                                    "identity issuance failed and the successor unwind also failed"
                                );
                            }
                            return finish_restart(
                                unwind.and(Err(issue_error)),
                                &prior_drivers,
                                &predecessor_handle,
                                alloc_drivers,
                                mtls_lifecycle,
                                guest_network,
                                host,
                            )
                            .await;
                        };
                        let record =
                            end_launch_identity_failed(obs, bus, tick, pending, &issue_error).await;
                        if let Err(record_error) = &record {
                            tracing::error!(
                                name: "restart.identity_issue.record.failed",
                                alloc = %successor_alloc_id,
                                issue = %issue_error,
                                primary = %record_error,
                                cleanup = ?unwind.as_ref().err(),
                                "the identity failure row write failed; the identity issuance error is not otherwise returned"
                            );
                        }
                        return finish_restart(
                            record.and(unwind),
                            &prior_drivers,
                            &predecessor_handle,
                            alloc_drivers,
                            mtls_lifecycle,
                            guest_network,
                            host,
                        )
                        .await;
                    }

                    let launch_updated_at: Option<LogicalTimestamp> =
                        pending_row.as_ref().map(|row| row.updated_at.clone());

                    // Route the supplied successor payload to its composed driver.
                    let supersession = broker.lane_supersession(&prior_row.workload_id);
                    let start_outcome = match drivers.get(driver_kind) {
                        Some(driver) => driver.start(&spec, &*supersession).await,
                        None => Err(DriverError::StartRejected {
                            failure: DriverStartFailure {
                                class: DriverStartClass::Unclassified { driver: driver_kind },
                                detail: format!(
                                    "no {driver_kind} driver composed on this node: the node's \
                                 {driver_kind} capability probe did not pass; see the startup \
                                 log's driver.{driver_kind}.not_composed reason for the specific cause"
                                ),
                            },
                        }),
                    };

                    // A duplicate owner is an idempotent stale dispatch. Preserve
                    // the existing no-op semantics, then still perform the one
                    // exact-old cleanup attempt required by this action.
                    if matches!(
                        &start_outcome,
                        Err(DriverError::StartRejected { failure })
                            if is_duplicate_vm_owner(failure, &successor_alloc_id)
                    ) {
                        return finish_restart(
                            Ok(()),
                            &prior_drivers,
                            &predecessor_handle,
                            alloc_drivers,
                            mtls_lifecycle,
                            guest_network,
                            host,
                        )
                        .await;
                    }

                    // A rejected/failed launch has no successor driver handle;
                    // unwind its mTLS/network ownership before old cleanup.
                    let (start_outcome, successor_abort_cleanup) = match start_outcome {
                        Ok(handle) => (Ok(handle), None),
                        Err(error) => {
                            let cleanup = cleanup_restart_successor(
                                None,
                                mtls_lifecycle,
                                &successor_alloc_id,
                                guest_network,
                                host,
                            )
                            .await
                            .err();
                            (Err(error), cleanup)
                        }
                    };

                    // ADR-0355 W3: a non-start driver error is the successor
                    // outcome after its `Failed` row is written.
                    let mut deferred_driver_error: Option<ShimError> = None;
                    let (handle_opt, state, reason, detail, source): (
                        Option<AllocationHandle>,
                        AllocState,
                        Option<TransitionReason>,
                        Option<String>,
                        TransitionSource,
                    ) = match start_outcome {
                        Ok(handle) => (
                            Some(handle),
                            AllocState::Running,
                            Some(TransitionReason::Started),
                            None,
                            TransitionSource::Driver(driver_kind),
                        ),
                        Err(DriverError::StartRejected { failure }) => {
                            let failure = if let Some(cleanup) = &successor_abort_cleanup {
                                DriverStartFailure {
                                    class: DriverStartClass::Unclassified {
                                        driver: failure.class.driver_type(),
                                    },
                                    detail: format!(
                                        "primary rejection: {}; restart cleanup: {}",
                                        failure.detail,
                                        restart_abort_cleanup_detail(cleanup),
                                    ),
                                }
                            } else {
                                failure
                            };
                            (
                                None,
                                AllocState::Failed,
                                Some(TransitionReason::from(&failure)),
                                Some(failure.detail.clone()),
                                TransitionSource::Driver(failure.class.driver_type()),
                            )
                        }
                        Err(DriverError::StartSuperseded) => {
                            // ADR-0334, ADR-0355 W2: the successor's lease,
                            // network and mTLS ownership are already unwound
                            // above; its `Pending` row ends abandoned. A
                            // failed row write is the successor outcome, ahead
                            // of a cleanup failure.
                            release_superseded_launch(
                                drivers,
                                driver_kind,
                                identity,
                                &successor_alloc_id,
                                &prior_row.workload_id,
                            );
                            let row_outcome = match &pending_row {
                                Some(pending) => {
                                    end_launch(
                                        obs,
                                        bus,
                                        tick,
                                        pending,
                                        AllocState::Terminated,
                                        TransitionReason::LaunchSuperseded,
                                        None,
                                    )
                                    .await
                                }
                                None => Ok(()),
                            };
                            if let (Err(row_error), Some(cleanup_error)) =
                                (&row_outcome, &successor_abort_cleanup)
                            {
                                tracing::error!(
                                    name: "restart.superseded.cleanup.failed",
                                    alloc = %successor_alloc_id,
                                    primary = %row_error,
                                    cleanup = %cleanup_error,
                                    "the abandoned row write failed and the successor unwind also failed"
                                );
                            }
                            return finish_restart(
                                row_outcome.and(successor_abort_cleanup.map_or(Ok(()), Err)),
                                &prior_drivers,
                                &predecessor_handle,
                                alloc_drivers,
                                mtls_lifecycle,
                                guest_network,
                                host,
                            )
                            .await;
                        }
                        Err(other) => {
                            if let Some(cleanup_error) = &successor_abort_cleanup {
                                tracing::error!(
                                    name: "restart.abort.cleanup.failed",
                                    alloc = %successor_alloc_id,
                                    primary = %other,
                                    cleanup = %cleanup_error,
                                    "successor start failure retained as primary after successor unwind failed"
                                );
                            }
                            let detail = other.to_string();
                            deferred_driver_error = Some(ShimError::Driver(other));
                            (
                                None,
                                AllocState::Failed,
                                Some(TransitionReason::DriverInternalError {
                                    detail: detail.clone(),
                                }),
                                Some(detail),
                                TransitionSource::Driver(driver_kind),
                            )
                        }
                    };

                    // A fresh successor starts with zero/None per-allocation
                    // history. A failed launch never reached Running.
                    let started_at = (state == AllocState::Running).then_some(tick.now_unix);
                    // ADR-0353: a failed successor carries the `Pending` row's
                    // address, as the Running row does.
                    let workload_addr = lease_address;
                    let row = build_alloc_status_row(
                        successor_alloc_id.clone(),
                        prior_row.workload_id.clone(),
                        prior_row.node_id.clone(),
                        state,
                        LogicalTimestamp::dominating(
                            tick.tick,
                            prior_row.node_id.clone(),
                            launch_updated_at.as_ref(),
                        ),
                        reason,
                        detail,
                        None,
                        None,
                        kind,
                        started_at,
                        workload_addr,
                        ordinal,
                        None,
                    );

                    let occurrence = match obs.write_alloc_lifecycle(row.clone(), source).await {
                        Ok(occurrence) => occurrence,
                        Err(write_error) => {
                            if state == AllocState::Failed {
                                if let Some(driver) = drivers.get(driver_kind) {
                                    driver.release_supervision(&successor_alloc_id);
                                }
                                if let Some(cleanup_error) = &successor_abort_cleanup {
                                    tracing::error!(
                                        name: "restart.successor.cleanup.failed",
                                        alloc = %successor_alloc_id,
                                        primary = %write_error,
                                        cleanup = %cleanup_error,
                                        "successor publication failed after successor unwind failed"
                                    );
                                }
                                return finish_restart(
                                    Err(write_error.into()),
                                    &prior_drivers,
                                    &predecessor_handle,
                                    alloc_drivers,
                                    mtls_lifecycle,
                                    guest_network,
                                    host,
                                )
                                .await;
                            }

                            let driver = drivers.get(driver_kind).unwrap_or_else(|| {
                            unreachable!(
                                "Running successor has a composed driver after a successful start"
                            )
                        });
                            let handle = handle_opt.as_ref().unwrap_or_else(|| {
                                unreachable!("Running successor has a driver handle")
                            });
                            let successor_cleanup = cleanup_restart_successor(
                                Some((driver.as_ref(), handle)),
                                mtls_lifecycle,
                                &successor_alloc_id,
                                guest_network,
                                host,
                            )
                            .await;
                            if let Err(cleanup_error) = &successor_cleanup {
                                tracing::error!(
                                    name: "restart.successor.cleanup.failed",
                                    alloc = %successor_alloc_id,
                                    primary = %write_error,
                                    cleanup = %cleanup_error,
                                    "successor publication failed and successor cleanup was incomplete"
                                );
                            }
                            return finish_restart(
                                Err(write_error.into()),
                                &prior_drivers,
                                &predecessor_handle,
                                alloc_drivers,
                                mtls_lifecycle,
                                guest_network,
                                host,
                            )
                            .await;
                        }
                    };

                    if state == AllocState::Failed {
                        if let Some(driver) = drivers.get(driver_kind) {
                            driver.release_supervision(&successor_alloc_id);
                        }
                        emit_lifecycle_occurrence(bus, occurrence.as_ref());
                        let successor_outcome = deferred_driver_error
                            .map_or_else(|| successor_abort_cleanup.map_or(Ok(()), Err), Err);
                        return finish_restart(
                            successor_outcome,
                            &prior_drivers,
                            &predecessor_handle,
                            alloc_drivers,
                            mtls_lifecycle,
                            guest_network,
                            host,
                        )
                        .await;
                    }

                    let driver = drivers.get(driver_kind).unwrap_or_else(|| {
                        unreachable!(
                            "Running successor has a composed driver after a successful start"
                        )
                    });
                    let handle = handle_opt
                        .as_ref()
                        .unwrap_or_else(|| unreachable!("Running successor has a driver handle"));

                    // Ok(None) is a rejected fresh-key publication. It is not
                    // retried inside this shim: unwind the successor completely,
                    // then let the outer runtime re-drive from its durable View.
                    if occurrence.is_none() {
                        let successor_cleanup = cleanup_restart_successor(
                            Some((driver.as_ref(), handle)),
                            mtls_lifecycle,
                            &successor_alloc_id,
                            guest_network,
                            host,
                        )
                        .await;
                        return finish_restart(
                            successor_cleanup,
                            &prior_drivers,
                            &predecessor_handle,
                            alloc_drivers,
                            mtls_lifecycle,
                            guest_network,
                            host,
                        )
                        .await;
                    }

                    // Running-confirmed index and hooks are released only after
                    // the fresh Running row is accepted.
                    alloc_drivers.lock().insert(successor_alloc_id.clone(), driver_kind);
                    if let Err(cause) = mtls_lifecycle.start_alloc(&spec).await {
                        let successor_outcome = fail_closed_on_mtls_install_with_guest(
                            driver.as_ref(),
                            mtls_lifecycle,
                            guest_network,
                            host,
                            obs,
                            bus,
                            tick,
                            &row,
                            prior_state,
                            Some(handle),
                            &cause,
                        )
                        .await;
                        return finish_restart(
                            successor_outcome,
                            &prior_drivers,
                            &predecessor_handle,
                            alloc_drivers,
                            mtls_lifecycle,
                            guest_network,
                            host,
                        )
                        .await;
                    }
                    tracing::info!(
                        name: "mtls.intercept.install.success",
                        alloc = %successor_alloc_id,
                        driver = ?driver_kind,
                        "installed allocation mTLS intercept"
                    );
                    if let (Some(plan), Some((guest_provisioner, guest_pool, flow_ports))) =
                        (plan.as_ref(), guest_network)
                    {
                        match activate_guest_network(
                            plan,
                            guest_provisioner,
                            guest_network_exec,
                            &*supersession,
                            driver.as_ref(),
                            handle,
                            clock,
                        )
                        .await
                        {
                            Ok(ActivationOutcome::Activated) => {}
                            Ok(ActivationOutcome::Withdrawn) => {
                                emit_lifecycle_occurrence(bus, occurrence.as_ref());
                                return finish_restart(
                                    Ok(()),
                                    &prior_drivers,
                                    &predecessor_handle,
                                    alloc_drivers,
                                    mtls_lifecycle,
                                    guest_network,
                                    host,
                                )
                                .await;
                            }
                            Ok(ActivationOutcome::FailStopped) => return Ok(()),
                            Err(activation_error) => {
                                let successor_outcome = fail_closed_on_guest_network_activation(
                                    driver.as_ref(),
                                    mtls_lifecycle,
                                    (guest_provisioner, guest_pool, flow_ports),
                                    host,
                                    obs,
                                    bus,
                                    tick,
                                    &row,
                                    Some(handle),
                                    &activation_error,
                                )
                                .await;
                                return finish_restart(
                                    successor_outcome,
                                    &prior_drivers,
                                    &predecessor_handle,
                                    alloc_drivers,
                                    mtls_lifecycle,
                                    guest_network,
                                    host,
                                )
                                .await;
                            }
                        }
                    }
                    driver.on_alloc_running(&spec);
                    driver.release_for_exit_emission(handle).await;
                    emit_lifecycle_occurrence(bus, occurrence.as_ref());
                    Ok(())
                }
            };

            finish_restart(
                successor_outcome,
                &prior_drivers,
                &predecessor_handle,
                alloc_drivers,
                mtls_lifecycle,
                guest_network,
                host,
            )
            .await
        }
        // Stop: best-effort driver stop, then write a Terminated row
        // for the alloc. Per ADR-0023 §2 the stop path is best-effort
        // — if the driver no longer tracks the alloc (NotFound), the
        // shim still records Terminated so the next tick's hydrate
        // sees the alloc gone. Per-variant error isolation: a Stop
        // failure does NOT abort dispatch of subsequent actions.
        // Per ADR-0037 §4: the `terminal` field on the action carries
        // the reconciler's typed terminal claim. The shim threads it
        // onto BOTH `AllocStatusRow.terminal` (durable surface) AND
        // `LifecycleEvent.terminal` (broadcast surface) from the SAME
        // dispatch call frame — drift between the two is structurally
        // impossible because both are populated from the same
        // `terminal` value at the same source site.
        Action::StopAllocation { alloc_id, terminal } => {
            // Look up the prior observation row before cleanup. If the alloc has no
            // obs row at all (e.g. the reconciler emitted Stop
            // without ever having seen the alloc Running) there is
            // nothing to write — return Ok.
            if find_prior_alloc_row(obs, &alloc_id).await?.is_none() {
                return Ok(());
            }
            let handle = AllocationHandle { alloc: alloc_id.clone(), pid: None };
            // ADR-0083 §D2a(b) (GH #42): `StopAllocation` carries no spec,
            // so the driver that owns this alloc is read from the index
            // written at Start/Restart. The best-effort `Driver::stop` call
            // falls back to every composed driver on an index miss (see
            // `resolve_drivers_for_alloc`).
            retire_guest_network_lease(&alloc_id, guest_network);
            for driver in resolve_drivers_for_alloc(drivers, alloc_drivers, &alloc_id) {
                if let Err(error) = driver.stop(&handle).await
                    && !matches!(error, DriverError::NotFound { .. })
                {
                    return Err(ShimError::Driver(error));
                }
            }
            // Cleanup-first terminal protocol. Every process-local effect is
            // guarded by its real ownership token and network teardown is
            // guarded by the retained slot. The durable terminal row is
            // written only after all of them have converged.
            mtls_lifecycle.stop_alloc(&alloc_id).await?;
            teardown_for_dispatch(&alloc_id, guest_network, host).await?;
            let terminal_driver =
                alloc_drivers.lock().get(&alloc_id).copied().and_then(|kind| drivers.get(kind));

            // `Driver::stop` returns when the VMM is reaped, or killed and still
            // unreaped at the bound (ADR-0348); the exit observer may fire before or
            // after this arm's cleanup, so it can contend with an
            // intentional-stop observation while this arm is inside the cleanup
            // protocol. Re-read the LWW winner
            // after cleanup and once more after a rejected compound write. A
            // second rejection leaves the competing terminal row authoritative:
            // cleanup has completed, so release the local ownership without
            // fabricating an occurrence. Each proposal derives from the fresh
            // winner and therefore carries a strictly newer timestamp. This
            // closes both partitions: exit observation before the read, and
            // equal-timestamp exit observation between the read and write.
            let mut occurrence = None;
            let mut terminal_row_durable = false;
            for _ in 0..2 {
                let prior_row = match find_prior_alloc_row(obs, &alloc_id).await {
                    Ok(Some(prior_row)) => prior_row,
                    Ok(None) => unreachable!(
                        "StopAllocation observed an allocation current row before cleanup, and \
                         ObservationStore exposes no allocation-current delete operation"
                    ),
                    Err(error) => {
                        if let Some(driver) = terminal_driver {
                            driver.release_supervision(&alloc_id);
                        }
                        return Err(error);
                    }
                };
                if prior_row.state == AllocState::Terminated && prior_row.terminal == terminal {
                    terminal_row_durable = true;
                    break;
                }

                // The `reason` field carries the cause-class summary on
                // the row; the `terminal` field is the reconciler's
                // typed terminal claim and is the source of truth for
                // *who* initiated the stop (Operator vs Reconciler).
                // Phase 1 surfaces the legacy `Stopped { by: Reconciler }`
                // reason here for backwards compatibility on the wire-side
                // `last_transition.reason`; the operator-attribution lands
                // exclusively on `terminal`.
                // Subsidiary GAP-1 fix: StopAllocation is a terminal
                // operator-initiated stop — preserve the authoritative prior
                // row's `started_at` verbatim so downstream consumers
                // (e.g. settled-in / uptime renderers) still see when
                // the alloc reached Running. If it never reached Running
                // (Pending → Stopped), the prior value is `None` and
                // stays `None`.
                let prior_started_at = prior_row.started_at;
                let updated_at = LogicalTimestamp::dominating(
                    tick.tick,
                    prior_row.node_id.clone(),
                    Some(&prior_row.updated_at),
                );
                // ADR-0078 § D2 borrow-ordering constraint — see the
                // FinalizeFailed arm above. Clone the two identity fields
                // first so `prior_row` survives to be borrowed in the final
                // position.
                let workload_id = prior_row.workload_id.clone();
                let node_id = prior_row.node_id.clone();
                let row = build_alloc_status_row(
                    alloc_id.clone(),
                    workload_id,
                    node_id,
                    AllocState::Terminated,
                    updated_at,
                    Some(TransitionReason::Stopped {
                        by: overdrive_core::transition_reason::StoppedBy::Reconciler,
                    }),
                    None,
                    terminal.clone(),
                    None,
                    prior_row.kind,
                    prior_started_at,
                    // Every later row carries the allocation's address
                    // (ADR-0353): boot reserves a stopped-but-unreaped VM's
                    // offset from the newest row. The backend projection
                    // renders only `state == Running`, so it is not a backend.
                    prior_row.workload_addr,
                    prior_row.ordinal,
                    // ADR-0078 § D2 site 6: FORWARDS — the stop terminal
                    // derives from the current LWW winner observed after
                    // cleanup. This is normally Running, but can be the exit
                    // observer's intentional-stop Terminated row; either way
                    // the monotone crash facts ride through unchanged.
                    Some(&prior_row),
                );
                match obs.write_alloc_lifecycle(row, TransitionSource::Reconciler).await {
                    Ok(Some(event)) => {
                        occurrence = Some(event);
                        terminal_row_durable = true;
                        break;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        if let Some(driver) = terminal_driver {
                            driver.release_supervision(&alloc_id);
                        }
                        return Err(error.into());
                    }
                }
            }
            if terminal_row_durable && let Some(driver) = terminal_driver {
                driver.on_alloc_terminal(&alloc_id);
            }
            if let Some(driver) = terminal_driver {
                driver.release_supervision(&alloc_id);
            }
            // ADR-0083 §D2a(b) (GH #42) — this IS the operator-stop
            // terminal-row authoring the shim's stop arm owns (brief
            // §105a.3 transition 3b / ADR-0082 §D4 reconciliation). A late
            // exit observation cannot reopen an accepted terminal Job fence.
            // Remove the alloc_drivers ROUTING INDEX after cleanup reaches an
            // accepted terminal, an already-exact terminal, or the fixed
            // two-proposal contention bound. Distinct from
            // `release_supervision` immediately above: this index is the
            // shim's own alloc-to-driver-kind lookup table, not the driver's
            // supervision claim.
            alloc_drivers.lock().remove(&alloc_id);
            if occurrence.is_some() {
                emit_lifecycle_occurrence(bus, occurrence.as_ref());
            }
            Ok(())
        }
        // phase-2-xdp-service-map Slice 08 (US-08; ASR-2.2-04) —
        // The shim invokes `Dataplane::update_service(...)` via the
        // canonical per-arm dispatch fn at
        // `dataplane_update_service::dispatch`. A failed update is
        // logged there as `dataplane.update_service.failed`; it does
        // NOT surface as `ShimError`. The hydrator re-derives retry
        // from the programmed service map.
        action @ Action::DataplaneUpdateService { .. } => {
            dataplane_update_service::dispatch(&action, dataplane).await;
            Ok(())
        }
        // service-vip-allocator step 03-02 — real dispatch arm per
        // ADR-0049 (amended 2026-05-15). Threads the digest +
        // correlation into the per-arm `release_service_vip::dispatch`
        // which owns the `tokio::sync::Mutex` guard + the
        // `PersistentServiceVipAllocator::release` call (memo +
        // IntentStore allocator_entries row removal in
        // fsync-then-memory order). On Ok, the released VIP returns to
        // the pool for reallocation on the next `allocate(&fresh)`. On
        // Err, the typed `PersistentAllocatorError` surfaces via
        // `ShimError::AllocatorRelease { #[from] source }` so callers
        // can `matches!` on the structured cause without re-parsing
        // `Display` (per `.claude/rules/development.md` § "Never
        // flatten a typed error to `Internal(String)`").
        Action::ReleaseServiceVip { spec_digest, correlation } => {
            release_service_vip::dispatch(&spec_digest, &correlation, allocator).await
        }
        // Evict the workload's listener facts and release its frontend address
        // `F`: both in-memory removes, idempotent. The fact store lock is
        // released before returning (no lock across an await).
        Action::ReleaseServiceFrontend { workload_id, .. } => {
            address_owners.listener_facts.lock().await.remove_workload(&workload_id);
            // A workload id that is not a single mesh label never acquired an `F`
            // (the acquirer derives the name the same way), so there is none to release.
            if let Ok(name) = overdrive_core::id::MeshServiceName::new(&format!(
                "{workload_id}.{}",
                overdrive_core::id::MeshServiceName::SUFFIX
            )) {
                address_owners.frontend_addrs.release(&name);
            }
            Ok(())
        }
        // Erase and remove the workload's volume through the node's one composed
        // pool (`VolumeBacking::reclaim`, idempotent). A node with no pool never
        // receives this action from the planner, so `None` fails the action.
        Action::ReclaimWorkloadVolume { workload_id, .. } => {
            let Some(pool) = volume_backing else {
                return Err(ShimError::VolumePoolAbsent { workload_id });
            };
            pool.reclaim(&workload_id).await.map_err(ShimError::from)
        }
        Action::CompleteWorkloadDeletion { workload_id, .. } => {
            complete_workload_deletion::dispatch(&workload_id, intent, obs, clock)
                .await
                .map_err(ShimError::from)
        }
        // The per-arm dispatch wrapper in
        // `crates/overdrive-control-plane/src/action_shim/
        // write_service_backend_row.rs` writes the row via
        // `ObservationStore::write(ObservationWrite::ServiceBackend(row))`.
        // No correlation-driven follow-up at the shim level —
        // ServiceLifecycle's next tick reads the row stream (transitively
        // through the runtime's hydrate path) and observes its own
        // write through the hydrated-row comparison. An
        // `ObservationStore::write` failure surfaces as
        // `ShimError::Observation` via the typed `#[from]` variant
        // per `.claude/rules/development.md` § Errors / pass-through.
        action @ Action::WriteServiceBackendRow { .. } => {
            write_service_backend_row::dispatch(&action, obs).await.map_err(ShimError::from)
        }
        // backend-discovery-bridge-service-reachability UI-05 —
        // cross-reconciler handoff at the action boundary. Production
        // dispatch uses the runtime's sole submit entry and signals after
        // releasing the broker lock.
        action @ Action::EnqueueEvaluation { .. } => {
            enqueue_evaluation::dispatch_for_submission(&action, broker, clock.now());
            Ok(())
        }
        // workload-identity-manager step 01-06 (ADR-0067 D3) — the
        // `issue_svid` executor is the ONE place workload-CA I/O happens.
        // `IssueSvid` mints the leaf + writes the `issued_certificates` audit
        // row + binds the two via `ca_issuance::issue_and_audit` (reused
        // wholesale), then holds the returned `SvidMaterial` in `IdentityMgr`
        // and refreshes the trust bundle (D6). On an audit-write failure the
        // executor returns `Err` and holds NOTHING — no unaudited SVID escapes
        // (K4 fail-closed). `DropSvid` removes the held entry so the node-held
        // leaf key is no longer reachable (O2/K2). The validity window is
        // `issue_and_audit`'s sole concern (single clock read); the executor
        // never reads a clock to build one.
        action @ Action::IssueSvid { .. } => {
            issue_svid::dispatch_issue(&action, ca, obs, clock, identity)
                .await
                .map_err(ShimError::from)?;
            Ok(())
        }
        action @ Action::DropSvid { .. } => {
            issue_svid::dispatch_drop(&action, identity);
            Ok(())
        }
        // public-ingress gateway (ADR-0225): `IssueGatewaySvid` mints the leaf
        // through `issue_and_audit` and holds it in the dedicated gateway slot
        // only if the action's epoch is still the desired epoch. A stale epoch
        // is a successful no-op; a disabled composition is a typed refusal.
        action @ Action::IssueGatewaySvid { .. } => {
            let target = gateway_identity.target()?;
            gateway_svid::dispatch_issue(&action, ca, obs, clock, target).await?;
            Ok(())
        }
        // microvm-driver-cloud-hypervisor step 02-03 (ADR-0083 §D7,
        // brief.md §105a.5/§105a.6, GH #42). `ReclaimAllocation` authors a
        // Platform Reclamation ending (execution-time supervision lease ->
        // write-time terminality guard -> kill -> discard -> write -> four
        // evaluations); a refused race
        // returns `Ok(())` by design, never a `ShimError`.
        // D-295-R11: reclaim a leased, unowned, finished allocation's guest
        // network without changing its row or lifecycle event stream.
        Action::ReclaimAllocationNetwork { alloc_id } => {
            reclaim_guest_network(
                &alloc_id,
                drivers,
                alloc_drivers,
                mtls_lifecycle,
                guest_network,
                host,
            )
            .await
        }
        Action::ReclaimAllocation { alloc_id } => {
            reclamation::execute_reclaim_allocation_with_submission(
                &alloc_id,
                drivers,
                host,
                obs,
                clock,
                writer_node,
                broker,
                reclamation::ScopeBusy::LeavesRowUnwritten,
            )
            .await
            .map_err(ShimError::from)
        }
        // `DiscardStrandedArtifacts` authors NO ending: kill -> discard,
        // nothing else (no row write, no evaluation — DD-5's "declared
        // delta empty over the observation universe" is structural, per
        // the executor's own signature carrying no `ObservationStore`
        // and no broker parameter).
        Action::DiscardStrandedArtifacts { alloc_id } => {
            reclamation::execute_discard_stranded_artifacts(&alloc_id, drivers, host)
                .await
                .map_err(ShimError::from)
        }
    }
}

/// Look up the LWW-winner observation row for `alloc_id`, used by the
/// Restart and Stop variants to recover `(workload_id, node_id)` for the
/// Terminated row they write. Returns `Ok(None)` when no row exists —
/// callers decide whether that is an error (Restart) or a no-op (Stop).
async fn find_prior_alloc_row(
    obs: &dyn ObservationStore,
    alloc_id: &AllocationId,
) -> Result<Option<AllocStatusRow>, ShimError> {
    Ok(obs.alloc_status_row(alloc_id).await?)
}

/// Errors from [`dispatch`] that cannot be resolved into an
/// observation row. Per ADR-0023 §3.
#[derive(Debug, thiserror::Error)]
pub enum ShimError {
    /// Awaited shared guest-network provision/teardown failed with its exact
    /// operation and lower source intact.
    #[error(transparent)]
    GuestNetwork(#[from] crate::guest_network::GuestNetworkError),
    /// A guest-network activation attempt ended in a shim-side time cause
    /// (the activation deadline), not an owner failure.
    #[error(transparent)]
    GuestActivation(#[from] GuestActivationFailure),
    /// A driver failure that did not fit the `SpawnFailed` shape (i.e.
    /// the shim cannot record it as `state: Failed`).
    #[error("driver failure")]
    Driver(#[from] DriverError),
    /// Authoritative per-allocation mTLS teardown did not complete. The
    /// terminal row remains absent so replay retries the cleanup boundary.
    #[error("mTLS allocation teardown failed")]
    MtlsStop(#[from] MtlsInterceptStopError),
    /// The observation store itself rejected the write.
    #[error("observation write failure")]
    Observation(#[from] ObservationStoreError),
    /// The shim could not look up an `AllocationHandle` for the
    /// requested `alloc_id` — typically when a Stop / Restart action
    /// arrives for an alloc the driver no longer tracks.
    #[error("alloc handle missing for {alloc_id}")]
    HandleMissing {
        /// The allocation whose handle is missing.
        alloc_id: overdrive_core::id::AllocationId,
    },
    /// The [`PersistentServiceVipAllocator::release`] call failed —
    /// typically a byte-level `IntentStore::delete` rejection (disk
    /// full, file corruption, redb internal error). Pass-through
    /// `#[from]` per `.claude/rules/development.md` § Errors so the
    /// typed cause is preserved end-to-end. Service-vip-allocator
    /// step 03-02 / ADR-0049.
    #[error("release_service_vip failed: {source}")]
    AllocatorRelease {
        /// The underlying typed error from the allocator.
        #[from]
        source: PersistentAllocatorError,
    },
    /// `issue_svid` executor dispatch failed (ADR-0067 D3) — CA signing OR an
    /// audit-write failure. Pass-through `#[from]` preserves the typed
    /// `IssueSvidDispatchError` (which itself embeds the typed
    /// `CaIssuanceError`), so callers can `matches!` on `Audit` vs `Ca`
    /// without `Display`-grepping. On either, the held map is left untouched
    /// (K4 fail-closed — no unaudited SVID held).
    #[error("issue_svid dispatch failed")]
    IssueSvid(#[from] issue_svid::IssueSvidDispatchError),
    /// `IssueGatewaySvid` issuance or its audit write failed (ADR-0225). The
    /// slot is left untouched: no unaudited gateway SVID is held. The typed
    /// source is retained for matching; no SVID or key bytes render.
    #[error("gateway SVID issuance or audit failed")]
    GatewaySvidIssue(#[source] crate::ca_issuance::CaIssuanceError),
    /// An `IssueGatewaySvid` action was dispatched while the gateway is
    /// disabled.
    #[error(transparent)]
    GatewayIdentityDisabled(#[from] crate::gateway_composition::GatewayIdentityDisabled),
    /// The `WorkflowEngine::start` dispatch failed (ADR-0064 §5) — the
    /// engine could not resolve the workflow kind or load its journal.
    /// The shim surfaces this as a typed `ShimError` rather than swallow
    /// it, mirroring the StartAllocation driver-failure surface.
    #[error("workflow engine start failed: {message}")]
    WorkflowEngine {
        /// Cause string from the engine's typed `WorkflowEngineError`.
        message: String,
    },

    /// Persisting a workflow-instance desired-intent on
    /// `Action::StartWorkflow` commit failed (ADR-0064 §5). The intent
    /// write is the `hydrate_desired` SSOT the workflow-lifecycle
    /// reconciler reads back; a failure here means the instance would not
    /// be re-emittable on restart, so it is surfaced rather than dropped.
    #[error("workflow intent persistence failed: {message}")]
    WorkflowIntent {
        /// Cause string from the `IntentStore` error.
        message: String,
    },

    /// A `VmReclamation` executor failed (`Action::ReclaimAllocation` /
    /// `Action::DiscardStrandedArtifacts`, ADR-0083 §D7, brief.md
    /// §105a.5). Pass-through `#[from]` preserves the typed
    /// `reclamation::ReclamationError` (itself a `VmHostState` or
    /// `ObservationStore` substrate failure) — never emitted for a
    /// refused race, which returns `Ok(())` by design.
    #[error("VmReclamation executor failed")]
    Reclamation(#[from] reclamation::ReclamationError),

    /// The `CompleteWorkloadDeletion` executor failed on a store read or on a
    /// persisted lineage row; nothing was written.
    #[error("workload deletion completion failed")]
    CompleteWorkloadDeletion(#[from] complete_workload_deletion::CompleteWorkloadDeletionError),

    /// The volume pool refused a `ReclaimWorkloadVolume` (a held claim or a
    /// failed pool command); the volume is left as the pool reports it and the
    /// next planning tick re-decides.
    #[error("workload volume reclaim failed")]
    VolumeReclaim(#[from] overdrive_core::traits::volume_backing::VolumeBackingError),

    /// A `ReclaimWorkloadVolume` reached a node with no composed volume pool.
    /// The planner never emits it for `PoolUnavailable`, so this is a planner
    /// defect; the action fails and nothing is erased.
    #[error("reclaim of the volume of workload {workload_id} reached a node with no volume pool")]
    VolumePoolAbsent {
        /// The workload whose volume the action named.
        workload_id: overdrive_core::id::WorkloadId,
    },
}

#[cfg(test)]
mod tests {
    //! Pre-flight per-action isolation regression (ADR-0064 §5).
    //!
    //! Drives the pure-async helper [`persist_workflow_intents`] directly
    //! — it IS the driving port for the intent-persist pre-flight stage.
    //! The observable universe is `(dispatchable, first_error)` plus the
    //! intent store's persisted bytes (read back via `get`). No real
    //! redb / FS — a fault-injecting in-memory `IntentStore` keeps this in
    //! the default lane.

    // Test-double constructors + `.expect()` on infallible test reads are
    // idiomatic in test code; the const-fn / expect-used lints add ceremony
    // with no test value (mirrors the file-level allow on the sibling
    // `tests/acceptance/workflow_emit_action_lands_in_raft_channel.rs`).
    #![allow(clippy::expect_used, clippy::missing_const_for_fn)]

    use std::collections::BTreeMap;

    use async_trait::async_trait;
    use bytes::Bytes;
    use futures::Stream;
    use overdrive_core::aggregate::IntentKey;
    use overdrive_core::id::{ContentHash, CorrelationKey};
    use overdrive_core::traits::intent_store::{
        IntentStore, IntentStoreError, IntentSubscriptionEvent, PutOutcome, StateSnapshot, TxnOp,
        TxnOutcome,
    };
    use overdrive_core::workflow::{WorkflowName, WorkflowStart};

    use super::{Action, ShimError, persist_workflow_intents};
    use overdrive_testing::placement;

    placement!(host_pure);

    /// In-memory `IntentStore` that fails `put` for one configured
    /// "poison" key and otherwise stores the bytes. `get` reflects what
    /// actually persisted so the test can assert which intents landed.
    /// Ordered map per `.claude/rules/development.md` § "Ordered-collection
    /// choice".
    struct FaultInjectingIntentStore {
        stored: parking_lot::Mutex<BTreeMap<Vec<u8>, Vec<u8>>>,
        poison_key: Vec<u8>,
    }

    impl FaultInjectingIntentStore {
        fn with_poison(poison_key: Vec<u8>) -> Self {
            Self { stored: parking_lot::Mutex::new(BTreeMap::new()), poison_key }
        }
    }

    #[async_trait]
    impl IntentStore for FaultInjectingIntentStore {
        async fn get(&self, key: &[u8]) -> Result<Option<Bytes>, IntentStoreError> {
            Ok(self.stored.lock().get(key).map(|v| Bytes::copy_from_slice(v)))
        }

        async fn put(&self, key: &[u8], value: &[u8]) -> Result<(), IntentStoreError> {
            if key == self.poison_key.as_slice() {
                return Err(IntentStoreError::Busy);
            }
            self.stored.lock().insert(key.to_vec(), value.to_vec());
            Ok(())
        }

        async fn put_if_absent(
            &self,
            _key: &[u8],
            _value: &[u8],
        ) -> Result<PutOutcome, IntentStoreError> {
            Ok(PutOutcome::Inserted)
        }

        async fn delete(&self, key: &[u8]) -> Result<(), IntentStoreError> {
            self.stored.lock().remove(key);
            Ok(())
        }

        async fn txn(&self, ops: Vec<TxnOp>) -> Result<TxnOutcome, IntentStoreError> {
            // Faithful in-memory apply, mirroring the production
            // `LocalIntentStore::txn` arm (`redb_backend.rs`). The match is
            // exhaustive (no `_` catch-all) so a future `TxnOp` variant forces
            // a compile decision here rather than being silently ignored. The
            // poison-key fault is a `put`-level fault for the
            // `persist_workflow_intents` tests and deliberately does NOT apply
            // to the txn path — `txn` always commits, matching the production
            // contract.
            {
                let mut stored = self.stored.lock();
                // Guards are evaluated against the pre-batch state, before any
                // write; one failure applies nothing.
                let guards_hold = ops.iter().all(|op| match op {
                    TxnOp::Require { key, expected } => {
                        stored.get(key.as_ref()).map(Vec::as_slice) == expected.as_deref()
                    }
                    _ => true,
                });
                if !guards_hold {
                    return Ok(TxnOutcome::Conflict);
                }
                for op in ops {
                    match op {
                        TxnOp::Put { key, value } => {
                            stored.insert(key.to_vec(), value.to_vec());
                        }
                        TxnOp::Delete { key } => {
                            stored.remove(key.as_ref());
                        }
                        // Already evaluated before the first write.
                        TxnOp::Require { .. } => {}
                        TxnOp::IncrementU64 { key } => {
                            // Length-guarded BE-u64 decode per development.md §
                            // "Safe byte-slice access": absent or non-8-byte
                            // row decodes as 0 (never `bytes[0..8]`, never a
                            // panic); write `current + 1` saturating at
                            // `u64::MAX`.
                            let current = stored
                                .get(key.as_ref())
                                .and_then(|v| <[u8; 8]>::try_from(v.as_slice()).ok())
                                .map_or(0u64, u64::from_be_bytes);
                            let next = current.saturating_add(1);
                            stored.insert(key.to_vec(), next.to_be_bytes().to_vec());
                        }
                    }
                }
            }
            Ok(TxnOutcome::Committed)
        }

        async fn watch(
            &self,
            _prefix: &[u8],
        ) -> Result<Box<dyn Stream<Item = IntentSubscriptionEvent> + Send + Unpin>, IntentStoreError>
        {
            Ok(Box::new(futures::stream::empty()))
        }

        async fn scan_prefix(
            &self,
            prefix: &[u8],
        ) -> Result<Vec<(Bytes, Bytes)>, IntentStoreError> {
            Ok(self
                .stored
                .lock()
                .iter()
                .filter(|(k, _)| k.starts_with(prefix))
                .map(|(k, v)| (Bytes::copy_from_slice(k), Bytes::copy_from_slice(v)))
                .collect())
        }

        async fn export_snapshot(&self) -> Result<StateSnapshot, IntentStoreError> {
            Ok(StateSnapshot::from_parts(0, Vec::new(), Vec::new()))
        }

        async fn bootstrap_from(&self, _snapshot: StateSnapshot) -> Result<(), IntentStoreError> {
            Ok(())
        }
    }

    fn start_workflow(slug: &str) -> (Action, CorrelationKey, WorkflowStart) {
        let spec = WorkflowStart {
            name: WorkflowName::new("provision-record").expect("valid kebab name"),
            input: Vec::new(),
        };
        // Correlation is derived from the workflow-KIND identity (the spec
        // name) — unrelated to the persisted intent VALUE, which is now the
        // full `archive_for_store` envelope (the #217 fix above), never the
        // name bytes.
        let kind_name = spec.name.as_str();
        let kind_digest = ContentHash::of(kind_name.as_bytes());
        let correlation = CorrelationKey::derive(slug, &kind_digest, "start-workflow");
        let action =
            Action::StartWorkflow { start: spec.clone(), correlation: correlation.clone() };
        (action, correlation, spec)
    }

    /// One failed intent write (for B) must NOT discard the rest of the
    /// batch: A, C, and the interleaved non-workflow action survive into
    /// `dispatchable`; B is dropped; the first error surfaces; and exactly
    /// A's and C's intents persist — never B's. This is the per-action
    /// isolation the pre-flight `?` early-return previously bypassed.
    #[tokio::test]
    async fn preflight_isolation_one_failed_intent_does_not_drop_the_batch() {
        let (action_a, corr_a, _) = start_workflow("wf-a-0001");
        let (action_b, corr_b, _) = start_workflow("wf-b-0002");
        let (action_c, corr_c, _) = start_workflow("wf-c-0003");

        let key_a = IntentKey::for_workflow_instance(&corr_a).as_bytes().to_vec();
        let key_b = IntentKey::for_workflow_instance(&corr_b).as_bytes().to_vec();
        let key_c = IntentKey::for_workflow_instance(&corr_c).as_bytes().to_vec();

        // Fail ONLY B's intent write.
        let store = FaultInjectingIntentStore::with_poison(key_b.clone());

        // Interleave a non-workflow action so the test also pins that
        // non-StartWorkflow actions always survive.
        let actions = vec![action_a.clone(), action_b, Action::Noop, action_c.clone()];

        let (dispatchable, first_error) = persist_workflow_intents(&store, actions).await;

        // 1. The first error is a WorkflowIntent failure.
        assert!(
            matches!(first_error, Some(ShimError::WorkflowIntent { .. })),
            "B's failed intent write must surface as ShimError::WorkflowIntent; \
             got {first_error:?}"
        );

        // 2. dispatchable contains A, C, and the Noop — and NOT B.
        assert!(
            dispatchable.contains(&action_a),
            "A (intent persisted) must survive into dispatchable; got {dispatchable:?}"
        );
        assert!(
            dispatchable.contains(&action_c),
            "C (intent persisted) must survive into dispatchable; got {dispatchable:?}"
        );
        assert!(
            dispatchable.contains(&Action::Noop),
            "the non-workflow action must always survive into dispatchable; \
             got {dispatchable:?}"
        );
        assert!(
            !dispatchable.iter().any(|a| matches!(
                a,
                Action::StartWorkflow { correlation, .. } if *correlation == corr_b
            )),
            "B (intent write failed) must be DROPPED from dispatchable — starting it \
             would leave a non-re-emittable instance; got {dispatchable:?}"
        );

        // 3. The store persisted A's and C's intents, and NOT B's.
        assert!(store.get(&key_a).await.expect("get a").is_some(), "A's intent must be persisted");
        assert!(store.get(&key_c).await.expect("get c").is_some(), "C's intent must be persisted");
        assert!(
            store.get(&key_b).await.expect("get b").is_none(),
            "B's intent must NOT be persisted (its put failed)"
        );
    }
}

/// GH #295 — EXEC only after Active (P6-S12), VMM death and the pre-READY
/// exit (P6-S10), feature disabled (P6-S12b): the shim over the production
/// guest-flow owner on `SimGuestFlowIo`.
#[cfg(test)]
mod guest_activation_acceptance;

/// GH #284 replacement ordering through the post-#295 guest-network owner.
/// Kept source-local so the fixtures can compose the existing private
/// guest-aware dispatch core with their recording lifecycle port.
#[cfg(all(test, feature = "integration-tests"))]
mod replacement_acceptance;

/// Launch outcomes that precede the driver (ADR-0334, ADR-0337, ADR-0338).
/// Source-local: the cap is reached through the pool's crate-private `assign`.
#[cfg(test)]
mod prelaunch_outcome_acceptance;

/// Quint conformance of the activation attempt (`flows_att_a_conf`, ADR-0380).
#[cfg(all(test, feature = "integration-tests"))]
mod quint_activation_attempt;

#[cfg(test)]
mod guest_command_release_tests {
    #![allow(clippy::doc_markdown)]

    use super::guest_command_release_permitted;
    use overdrive_testing::placement;

    placement!(host_pure);

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn guest_command_release_requires_a_stable_exact_rule_baseline() {
        for running in [false, true] {
            for required in [false, true] {
                for stable_exact in [false, true] {
                    let permitted =
                        guest_command_release_permitted(running, required, stable_exact);
                    assert_eq!(
                        permitted,
                        running && (!required || stable_exact),
                        "release matrix drifted for running={running}, required={required}, stable_exact={stable_exact}",
                    );
                }
            }
        }
        assert!(!guest_command_release_permitted(true, true, false));
        assert!(guest_command_release_permitted(true, true, true));
    }
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test fixtures may panic on programmer error per project precedent in tests/"
)]
mod fail_closed_mtls_tests {
    //! Contract of the transparent-mTLS intercept-install fail-closed handler
    //! [`fail_closed_on_mtls_install_with_guest`] (GH #250 / ADR-0076).
    //!
    //! The helper is module-private and every argument is
    //! default-lane constructible with no I/O, so this module drives it
    //! DIRECTLY — no socket, no netns, no subprocess, no tempdir. That is a
    //! deliberate, bounded departure from the driving-port rule: the
    //! call-site ordering property (the arms `return` BEFORE
    //! `driver.release_for_exit_emission`) is NOT observable here and is
    //! defended separately by the integration-lane test that drives
    //! [`dispatch`].
    //!
    //! # SUT state machine
    //!
    //! ```text
    //!   Pending --driver.start Ok--> Running(row written, watcher parked)
    //!       |                            |
    //!       |                            +-- start_alloc Ok --> release gate, on_alloc_running
    //!       |                            |
    //!       |                            +-- start_alloc Err --> [fail_closed_on_mtls_install_with_guest]
    //!       |                                                       stop driver
    //!       |                                                       stop partial mTLS owner
    //!       |                                                       tear down structural network
    //!       |                                                       write superseding Failed row
    //!       |                                                       emit LifecycleEvent
    //!       |                                                       return WITHOUT releasing gate
    //!       +-- driver.start StartRejected --> Failed (handle None, gate never armed;
    //!                                          the mTLS guard is unreachable — it sits
    //!                                          inside `if state == AllocState::Running`)
    //! ```
    //!
    //! `Failed` is terminal within this helper: the guard fires at most once
    //! per dispatch, so a second install failure for an already-`Failed`
    //! alloc is structurally unreachable.
    //!
    //! # Universe
    //!
    //! Port-exposed observables only: the returned `Result<(), ShimError>`;
    //! every `AllocStatusRow` readable from the `ObservationStore` for the
    //! alloc; [`RecordingDriver`]'s `stops` / `releases` /
    //! `on_alloc_running_calls` records; every [`LifecycleEvent`] received on
    //! the broadcast bus. Nothing private is read.

    use std::collections::BTreeMap;
    use std::net::{Ipv4Addr, SocketAddrV4};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use overdrive_core::UnixInstant;
    use overdrive_core::aggregate::WorkloadKind;
    use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
    use overdrive_core::reconcilers::TickContext;
    use overdrive_core::traits::IdentityRead;
    use overdrive_core::traits::clock::Clock;
    use overdrive_core::traits::driver::LaunchSupersession;
    use overdrive_core::traits::driver::{
        AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverStartClass,
        DriverStartFailure, DriverType, EndObservation, Resources,
    };
    use overdrive_core::traits::mtls_enforcement::{MtlsEnforcement, MtlsLimits};
    use overdrive_core::traits::mtls_resolve::{MtlsResolution, MtlsResolve};
    use overdrive_core::traits::observation_store::{
        AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, ObservationStoreError,
    };
    use overdrive_sim::adapters::observation_store::SimObservationStore;
    use overdrive_worker::mtls_intercept::{InterceptError, NetlinkError};
    use overdrive_worker::mtls_intercept_worker::{MtlsInterceptInstallError, MtlsInterceptWorker};
    use tokio::sync::broadcast;

    use super::{
        AllocStateWire, LifecycleEvent, ShimError, TransitionReason, TransitionSource,
        fail_closed_on_mtls_install_with_guest,
    };
    use overdrive_testing::placement;

    placement!(host_pure);

    /// What [`RecordingDriver::stop`] reports back. Absence is benign; a real
    /// cleanup failure prevents any protected resource teardown.
    #[derive(Debug, Clone, Copy)]
    enum StopOutcome {
        /// The workload was still there and stopped cleanly.
        Ok,
        /// The workload already exited between `driver.start` returning and
        /// the intercept install completing — the production-reachable
        /// `DriverError::NotFound` shape the helper's own comment names.
        NotFound,
        /// A non-benign stop failure that leaves driver absence unproven.
        Error,
    }

    /// Recording [`Driver`] double (the `InertDriver` precedent at
    /// `tests/acceptance/finalize_failed_forward_carries_workload_addr.rs`).
    ///
    /// Records `stop`, and overrides the two DEFAULTED no-op lifecycle hooks
    /// — `release_for_exit_emission` and `on_alloc_running` — so their
    /// non-invocation is observable rather than assumed.
    struct RecordingDriver {
        stops: parking_lot::Mutex<Vec<AllocationId>>,
        releases: parking_lot::Mutex<Vec<AllocationId>>,
        supervision_releases: parking_lot::Mutex<Vec<AllocationId>>,
        on_alloc_running_calls: parking_lot::Mutex<Vec<AllocationId>>,
        stop_outcome: StopOutcome,
    }

    impl RecordingDriver {
        fn new(stop_outcome: StopOutcome) -> Self {
            Self {
                stops: parking_lot::Mutex::new(Vec::new()),
                releases: parking_lot::Mutex::new(Vec::new()),
                supervision_releases: parking_lot::Mutex::new(Vec::new()),
                on_alloc_running_calls: parking_lot::Mutex::new(Vec::new()),
                stop_outcome,
            }
        }
    }

    #[async_trait::async_trait]
    impl Driver for RecordingDriver {
        async fn await_end_observed(&self, _handle: &AllocationHandle) -> EndObservation {
            std::future::pending::<EndObservation>().await
        }

        fn r#type(&self) -> DriverType {
            DriverType::Vm
        }

        async fn start(
            &self,
            _spec: &AllocationSpec,
            _supersession: &dyn LaunchSupersession,
        ) -> Result<AllocationHandle, DriverError> {
            Err(DriverError::StartRejected {
                failure: DriverStartFailure {
                    class: DriverStartClass::Unclassified { driver: DriverType::Vm },
                    detail: "RecordingDriver: start() is not on the fail-closed path".to_owned(),
                },
            })
        }

        async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
            self.stops.lock().push(handle.alloc.clone());
            match self.stop_outcome {
                StopOutcome::Ok => Ok(()),
                StopOutcome::NotFound => Err(DriverError::NotFound { alloc: handle.alloc.clone() }),
                StopOutcome::Error => Err(DriverError::Io(std::io::Error::other(
                    "injected driver-stop cleanup failure",
                ))),
            }
        }

        async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
            Err(DriverError::NotFound { alloc: handle.alloc.clone() })
        }

        async fn resize(
            &self,
            _handle: &AllocationHandle,
            _resources: Resources,
        ) -> Result<(), DriverError> {
            Ok(())
        }

        async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
            self.releases.lock().push(handle.alloc.clone());
        }

        fn release_supervision(&self, alloc: &AllocationId) {
            self.supervision_releases.lock().push(alloc.clone());
        }

        fn on_alloc_running(&self, spec: &AllocationSpec) {
            self.on_alloc_running_calls.lock().push(spec.alloc.clone());
        }
    }

    fn build_worker() -> Arc<MtlsInterceptWorker> {
        let identity: Arc<dyn IdentityRead> =
            Arc::new(overdrive_sim::adapters::SimIdentityRead::new(BTreeMap::new(), None));
        let enforcement: Arc<dyn MtlsEnforcement> =
            Arc::new(overdrive_sim::adapters::SimMtlsEnforcement::new(
                identity,
                MtlsLimits::default(),
                Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
            ));
        let resolve: Arc<dyn MtlsResolve> = Arc::new(overdrive_sim::adapters::SimMtlsResolve::new(
            BTreeMap::new(),
            MtlsResolution::NonMesh,
        ));
        let clock: Arc<dyn Clock> = Arc::new(overdrive_sim::adapters::clock::SimClock::new());
        Arc::new(MtlsInterceptWorker::new(
            enforcement,
            resolve,
            clock,
            Arc::new(overdrive_sim::adapters::SimMtlsIntercept::new()),
        ))
    }

    /// The `updated_at.counter` the seeded `Running` row carries — deliberately
    /// `TICK + 1`, i.e. EXACTLY the tick floor a row written during [`TICK`]
    /// resolves to. This models the REAL production shape: the `Running` row
    /// and the superseding `Failed` row are written in the SAME tick by the SAME
    /// node, so a tick-derived counter on the successor would TIE and the
    /// `Failed` row would be silently dropped by LWW (GH #250 / ADR-0076
    /// § Decision 7).
    ///
    /// The prior value (`0`, against `TICK = 7`) let a tick-derived counter
    /// clear the seed ARTIFICIALLY — a different-counter shape production never
    /// produces — which is precisely what masked the defect through steps
    /// 01-01, 02-01 and 03-01. The successor now dominates only because
    /// [`LogicalTimestamp::dominating`] derives its counter from the row being
    /// superseded, with the tick as a mere floor (ADR-0077 § D1).
    const SEEDED_RUNNING_COUNTER: u64 = TICK + 1;
    /// The tick the helper reads its `LogicalTimestamp` from.
    const TICK: u64 = 7;
    /// Wall-clock the alloc reached Running at — forward-carried verbatim
    /// onto the `Failed` row (assertion A-9, the #248 drop shape).
    const STARTED_AT_SECS: u64 = 1_700_000_000;
    /// The per-instance address the seeded `Running` row owns. The `Failed`
    /// row carries it unchanged (assertion A-4) — the address is the
    /// allocation's record, not a claim that it is a live backend.
    const RUNNING_WORKLOAD_ADDR: Ipv4Addr = Ipv4Addr::new(10, 42, 0, 2);

    /// The alloc identity triple every case shares.
    fn ids() -> (AllocationId, WorkloadId, NodeId) {
        (
            AllocationId::new("mif-alloc-0").expect("valid alloc id"),
            WorkloadId::new("mif-workload").expect("valid workload id"),
            NodeId::new("mif-node").expect("valid node id"),
        )
    }

    /// The `Running` `AllocStatusRow` the helper supersedes. Carries a
    /// `Some(..)` `started_at` and a `Some(..)` `workload_addr` so the
    /// forward-carries (A-9 and A-4) are both
    /// falsifiable.
    fn seeded_running_row(
        alloc: &AllocationId,
        workload: &WorkloadId,
        node: &NodeId,
    ) -> AllocStatusRow {
        AllocStatusRow {
            alloc_id: alloc.clone(),
            workload_id: workload.clone(),
            node_id: node.clone(),
            state: AllocState::Running,
            updated_at: LogicalTimestamp { counter: SEEDED_RUNNING_COUNTER, writer: node.clone() },
            reason: Some(TransitionReason::Started),
            detail: None,
            terminal: None,
            stderr_tail: None,
            kind: WorkloadKind::Service,
            listeners: Vec::new(),
            started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(STARTED_AT_SECS))),
            workload_addr: Some(RUNNING_WORKLOAD_ADDR),
            last_terminated: None,
            restart_count: 0,
            // Distinctive, so a fail-closed row that fabricates or defaults its ordinal is caught.
            ordinal: "5".parse().expect("an ordinal"),
        }
    }

    fn tick_context() -> TickContext {
        let now = Instant::now();
        TickContext {
            now,
            now_unix: UnixInstant::from_unix_duration(Duration::from_secs(STARTED_AT_SECS + 5)),
            tick: TICK,
            deadline: now + Duration::from_millis(100),
            nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
        }
    }

    /// `InterceptError::TransparentListener` carrying the `errno` the real
    /// syscall would have returned (`EPERM` = missing `CAP_NET_ADMIN`).
    fn transparent_listener(errno: i32) -> InterceptError {
        InterceptError::TransparentListener {
            addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            source: std::io::Error::from_raw_os_error(errno),
        }
    }

    /// `InterceptError::NftRuleInstallFailed` carrying the failing nft `op` and
    /// the real errno-carrying [`NetlinkError::Nft`] source the hand-rolled
    /// `nft::append_rule` path produces (ADR-0085 D3) — the typed, op-keyed
    /// replacement for the removed nft-stderr string catch-all.
    fn nft_install_failed(op: &'static str, errno: i32) -> InterceptError {
        InterceptError::NftRuleInstallFailed {
            op,
            source: NetlinkError::nft(op, std::io::Error::from_raw_os_error(errno)),
        }
    }

    /// The constructible `MtlsInterceptInstallError` shapes paired with
    /// the `stage()` string each must map onto. The final alias cases pin
    /// `LegFLocalAddr` and
    /// `LegCLocalAddr` fold onto their bind siblings' stage strings, and
    /// without them a future edit splitting the alias arms goes unnoticed.
    ///
    /// Every shape is built from an EXISTING public variant with public field
    /// types: enum-level `#[non_exhaustive]` blocks exhaustive MATCHING, not
    /// CONSTRUCTION. No new constructor, no `#[doc(hidden)]`, no new variant.
    fn install_error_cases() -> Vec<(&'static str, MtlsInterceptInstallError, &'static str)> {
        vec![
            (
                "generation exhaustion",
                MtlsInterceptInstallError::GenerationExhausted { next: u64::MAX },
                "generation_exhausted",
            ),
            (
                "registration conflict",
                MtlsInterceptInstallError::RegistrationConflict {
                    address: Ipv4Addr::new(100, 95, 0, 2),
                },
                "registration_conflict",
            ),
            (
                "registration retired before activation",
                MtlsInterceptInstallError::RegistrationRetired {
                    alloc_id: AllocationId::new("mif-alloc-0").expect("valid alloc id"),
                },
                "registration_retired",
            ),
            (
                "leg-F transparent bind",
                MtlsInterceptInstallError::LegFBind(transparent_listener(libc::EPERM)),
                "leg_f_bind",
            ),
            (
                "leg-C transparent bind",
                MtlsInterceptInstallError::Inbound(transparent_listener(libc::ENOPROTOOPT)),
                "leg_c_transparent_listener",
            ),
            (
                "inbound nft-TPROXY install",
                MtlsInterceptInstallError::Inbound(nft_install_failed(
                    "append-inbound",
                    libc::ENOENT,
                )),
                "inbound_tproxy",
            ),
            (
                "leg-F getsockname capture (alias arm)",
                MtlsInterceptInstallError::LegFLocalAddr {
                    source: std::io::Error::from_raw_os_error(libc::ENOTSOCK),
                },
                "leg_f_bind",
            ),
            (
                "leg-C getsockname capture (alias arm)",
                MtlsInterceptInstallError::LegCLocalAddr {
                    source: std::io::Error::from_raw_os_error(libc::ENOTSOCK),
                },
                "leg_c_transparent_listener",
            ),
        ]
    }

    /// The complete port-exposed universe one drive of the helper produces.
    /// Captured as owned data so each assertion helper reads a snapshot
    /// rather than re-locking the double mid-assertion.
    struct Observed {
        outcome: Result<(), ShimError>,
        row: Option<AllocStatusRow>,
        stops: Vec<AllocationId>,
        releases: Vec<AllocationId>,
        supervision_releases: Vec<AllocationId>,
        on_alloc_running_calls: Vec<AllocationId>,
        events: Vec<LifecycleEvent>,
    }

    /// Seed a `Running` row, drive [`fail_closed_on_mtls_install_with_guest`] once, and
    /// capture the whole universe. Returns the seeded row alongside the
    /// observation so supersession is asserted against a real predecessor.
    ///
    /// `reject_write` arms `SimObservationStore::inject_write_failure` AFTER
    /// the seed — the queue is FIFO-consumed, so the helper's own write is
    /// the one refused.
    async fn drive(
        cause: &MtlsInterceptInstallError,
        stop_outcome: StopOutcome,
        reject_write: bool,
    ) -> (AllocStatusRow, Observed) {
        let (alloc, workload, node) = ids();
        let store = SimObservationStore::single_peer(node.clone());
        let running_row = seeded_running_row(&alloc, &workload, &node);
        store
            .write_alloc_lifecycle(
                running_row.clone(),
                overdrive_core::traits::observation_store::TransitionSource::Reconciler,
            )
            .await
            .expect("seeding the Running row must succeed");
        if reject_write {
            store.inject_write_failure(ObservationStoreError::Unreachable {
                peer: "mif-peer".to_owned(),
            });
        }

        let driver = RecordingDriver::new(stop_outcome);
        let worker = build_worker();
        let owner = crate::shared_network_test_ports::TestSharedOwner::new();
        let pool = crate::shared_network_test_ports::guest_pool();
        let host = overdrive_sim::adapters::vm_host_state::SimVmHostState::new();
        let (bus, mut events) = broadcast::channel::<LifecycleEvent>(16);
        let tick = tick_context();
        let handle = AllocationHandle { alloc: alloc.clone(), pid: Some(4242) };

        let outcome = fail_closed_on_mtls_install_with_guest(
            &driver,
            &worker,
            Some((
                &owner,
                pool.as_ref(),
                Some(crate::shared_network_test_ports::test_owner_flow_ports()),
            )),
            &host,
            &store,
            &bus,
            &tick,
            &running_row,
            AllocStateWire::Running,
            Some(&handle),
            cause,
        )
        .await;

        let mut drained = Vec::new();
        while let Ok(event) = events.try_recv() {
            drained.push(event);
        }
        let observed = Observed {
            outcome,
            row: store.alloc_status_row(&alloc).await.expect("reading the alloc row must succeed"),
            stops: driver.stops.lock().clone(),
            releases: driver.releases.lock().clone(),
            supervision_releases: driver.supervision_releases.lock().clone(),
            on_alloc_running_calls: driver.on_alloc_running_calls.lock().clone(),
            events: drained,
        };
        (running_row, observed)
    }

    /// Assertions A-2, A-3, A-4, A-8, A-9 — the superseding `Failed` row's
    /// full field contract, including the forward-carried identity, kind and
    /// per-instance address.
    fn assert_superseding_failed_row(
        label: &str,
        seeded: &AllocStatusRow,
        observed: &Observed,
        expected_stage: &str,
        expected_detail: &str,
    ) {
        let row = observed.row.as_ref().unwrap_or_else(|| {
            panic!("[{label}] the store must hold a row for the alloc after fail-closed")
        });

        // A-2 — Failed, strictly dominating the seeded Running row under LWW.
        assert_eq!(
            row.state,
            AllocState::Failed,
            "[{label}] the fail-closed handler must supersede Running with Failed"
        );
        assert_eq!(
            row.updated_at.counter,
            SEEDED_RUNNING_COUNTER + 1,
            "[{label}] the Failed row must carry the seeded Running row's counter PLUS ONE so it \
             strictly dominates under LWW — the two rows are written in the SAME tick by the SAME \
             node, so a tick-derived counter would tie and the Failed row would be silently \
             dropped; got {} vs seeded {}",
            row.updated_at.counter,
            seeded.updated_at.counter
        );

        // A-3 — the typed cause-class, its per-case `stage`, the verbatim detail.
        match row.reason.as_ref() {
            Some(TransitionReason::MtlsInterceptInstallFailed { stage, detail }) => {
                assert_eq!(
                    stage, expected_stage,
                    "[{label}] the Failed row must name the refusing install stage against \
                     the closed vocabulary"
                );
                assert_eq!(
                    detail, expected_detail,
                    "[{label}] the reason detail must be the verbatim cause Display"
                );
            }
            other => panic!(
                "[{label}] the Failed row must carry \
                 TransitionReason::MtlsInterceptInstallFailed; got {other:?}"
            ),
        }
        assert_eq!(
            row.detail.as_deref(),
            Some(expected_detail),
            "[{label}] the detail column must carry the verbatim cause Display"
        );

        // The allocation's ordinal never changes: the Failed row carries the Running row's.
        assert_eq!(
            row.ordinal, seeded.ordinal,
            "[{label}] the superseding Failed row must carry the Running row's ordinal"
        );

        // A-4 — the Failed row carries the Running row's per-instance address
        // (boot reserves a stuck VM's offset from the allocation's last row;
        // ADR-0353) and makes no terminal claim.
        assert_eq!(
            row.workload_addr, seeded.workload_addr,
            "[{label}] the superseding Failed row must carry the Running row's \
             workload_addr: the address is the allocation's record, not a claim that it is a live backend"
        );
        assert_eq!(
            row.terminal, None,
            "[{label}] a single mid-budget install failure is not a terminal claim — \
             WorkloadLifecycle owns BackoffExhausted"
        );

        // A-8 — identity + kind forward-carried byte-equal.
        assert_eq!(
            row.alloc_id, seeded.alloc_id,
            "[{label}] alloc_id must be forward-carried verbatim"
        );
        assert_eq!(
            row.workload_id, seeded.workload_id,
            "[{label}] workload_id must be forward-carried verbatim"
        );
        assert_eq!(
            row.node_id, seeded.node_id,
            "[{label}] node_id must be forward-carried verbatim"
        );
        assert_eq!(row.kind, seeded.kind, "[{label}] kind must be forward-carried verbatim");

        // A-9 — `started_at` forward-carried as `Some(..)`, never dropped to
        // `None` (the GH #248 forward-carry drop shape).
        assert_eq!(
            row.started_at, seeded.started_at,
            "[{label}] started_at must be forward-carried verbatim, never dropped to None"
        );
        assert!(
            row.started_at.is_some(),
            "[{label}] the fixture's Running row carries Some(started_at), so a None here \
             is the forward-carry drop, not an honest absence"
        );
    }

    /// Assertions A-5 and A-6 — the workload is stopped exactly once, and the
    /// exit-emission gate is NEVER released for a now-`Failed` alloc.
    fn assert_stopped_once_and_gate_never_released(
        label: &str,
        alloc: &AllocationId,
        observed: &Observed,
    ) {
        assert_eq!(
            observed.stops.as_slice(),
            std::slice::from_ref(alloc),
            "[{label}] the fail-closed handler must stop the spawned workload exactly once"
        );
        assert!(
            observed.releases.is_empty(),
            "[{label}] the exit-emission gate must NEVER be released by the fail-closed \
             handler; got {:?}",
            observed.releases
        );
        assert!(
            observed.on_alloc_running_calls.is_empty(),
            "[{label}] a now-Failed alloc must never be announced Running to its driver; \
             got {:?}",
            observed.on_alloc_running_calls
        );
        assert_eq!(
            observed.supervision_releases.as_slice(),
            std::slice::from_ref(alloc),
            "[{label}] the Failed write resolves before the one supervision release",
        );
    }

    /// Assertions A-7 and A-10 — exactly ONE lifecycle transition, from the
    /// prior state to `Failed`, attributed to the reconciler.
    fn assert_single_reconciler_failed_event(label: &str, observed: &Observed) {
        assert_eq!(
            observed.events.len(),
            1,
            "[{label}] exactly ONE LifecycleEvent must be emitted; got {:?}",
            observed.events
        );
        let event = &observed.events[0];
        assert_eq!(
            event.to,
            AllocStateWire::Failed,
            "[{label}] the announced transition must land on Failed"
        );
        assert_eq!(
            event.from,
            AllocStateWire::Running,
            "[{label}] the announced transition must originate at the prior state"
        );
        assert_eq!(
            event.source,
            TransitionSource::Reconciler,
            "[{label}] the fail-closed transition is reconciler-attributed"
        );
    }

    /// S-MIF-01 — an intercept-install failure drives the allocation `Failed`,
    /// stops the driver, and never releases the exit gate.
    ///
    /// Table-driven over the constructible cause shapes (the module
    /// idiom; the argument space is finite, so a generator
    /// would be parametrisation theatre). Assertions A-1 … A-10 are
    /// case-invariant except A-3's `stage`, pinned per case.
    ///
    /// PENDING (ADR-0353 terminal-row carry): A-4 asserts the `Failed` row
    /// carries the `Running` row's `workload_addr`; today the fail-closed
    /// handler drops it.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test]
    async fn install_failure_supersedes_running_with_failed_and_never_releases_the_gate() {
        for (label, cause, expected_stage) in install_error_cases() {
            let expected_detail = cause.to_string();
            let (seeded, observed) = drive(&cause, StopOutcome::Ok, false).await;

            // A-1 — the dispatch itself succeeded; the alloc is durably Failed.
            assert!(
                observed.outcome.is_ok(),
                "[{label}] the handler must return Ok(()) — the failure is RECORDED, not \
                 surfaced as ShimError; got {:?}",
                observed.outcome
            );

            assert_superseding_failed_row(
                label,
                &seeded,
                &observed,
                expected_stage,
                &expected_detail,
            );
            assert_stopped_once_and_gate_never_released(label, &seeded.alloc_id, &observed);
            assert_single_reconciler_failed_event(label, &observed);
        }
    }

    /// S-MIF-02 — a driver stop that errors does not prevent the Failed row.
    ///
    /// A workload that exits between `driver.start` returning and the
    /// intercept install completing yields `DriverError::NotFound` from
    /// `driver.stop`. The helper's stop is deliberately best-effort; turning
    /// it into a `?` would abort BEFORE the Failed row is written, leaving the
    /// alloc recorded `Running` with no interception installed — the
    /// un-alarmed exclusion-mechanism failure.
    #[tokio::test]
    async fn a_vanished_workload_still_yields_the_superseding_failed_row() {
        let cause = MtlsInterceptInstallError::LegFBind(transparent_listener(libc::EPERM));
        let (seeded, observed) = drive(&cause, StopOutcome::NotFound, false).await;

        assert!(
            observed.outcome.is_ok(),
            "a NotFound stop is tolerated — the handler must still report Ok(()); got {:?}",
            observed.outcome
        );
        let row = observed.row.as_ref().expect("the store must hold a row for the alloc");
        assert_eq!(
            row.state,
            AllocState::Failed,
            "a vanished workload must NOT prevent the superseding Failed row — otherwise the \
             alloc stays recorded Running with no mTLS interception installed"
        );
        assert!(
            matches!(row.reason, Some(TransitionReason::MtlsInterceptInstallFailed { .. })),
            "the Failed row must still carry the install-failure cause-class; got {:?}",
            row.reason
        );
        assert_stopped_once_and_gate_never_released(
            "vanished workload",
            &seeded.alloc_id,
            &observed,
        );
    }

    /// A non-benign driver-stop error returns before the mTLS guard, network,
    /// or durable Running row is removed. Without proven process quiescence,
    /// tearing down interception would create the cleartext interval R4
    /// forbids.
    /// CONTRACT_SHAPE: bounded-change.
    #[allow(
        clippy::doc_markdown,
        reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
    )]
    #[tokio::test]
    async fn driver_stop_failure_retains_the_running_protection_boundary() {
        let cause = MtlsInterceptInstallError::LegFBind(transparent_listener(libc::EPERM));
        let (seeded, observed) = drive(&cause, StopOutcome::Error, false).await;

        assert!(matches!(observed.outcome, Err(ShimError::Driver(_))));
        assert_eq!(
            observed.row.as_ref(),
            Some(&seeded),
            "driver quiescence is not proven, so no superseding Failed row may claim the protected Running owner is gone",
        );
        assert!(observed.events.is_empty(), "no cleanup-backed transition was committed");
        assert!(
            observed.supervision_releases.is_empty(),
            "the unresolved driver still owns supervision",
        );
        assert_eq!(
            observed.stops.as_slice(),
            std::slice::from_ref(&seeded.alloc_id),
            "driver stop is attempted exactly once",
        );
        assert!(observed.releases.is_empty(), "the exit gate remains closed");
        assert!(observed.on_alloc_running_calls.is_empty());
    }

    /// S-MIF-03 — an observation-store write rejection surfaces as an error
    /// and emits no lifecycle event.
    ///
    /// Pins the write-then-emit ORDERING: an edit that emitted the transition
    /// before (or regardless of) the write would announce a `Failed`
    /// transition no durable row backs.
    #[tokio::test]
    async fn a_rejected_observation_write_surfaces_and_announces_nothing() {
        let cause = MtlsInterceptInstallError::LegFBind(transparent_listener(libc::EPERM));
        let (_seeded, observed) = drive(&cause, StopOutcome::Ok, true).await;

        assert!(
            matches!(observed.outcome, Err(ShimError::Observation(_))),
            "a rejected observation write must be REPORTED as ShimError::Observation, never \
             swallowed; got {:?}",
            observed.outcome
        );
        assert!(
            observed.events.is_empty(),
            "no lifecycle transition may be announced without a durable row behind it; \
             got {:?}",
            observed.events
        );
        assert!(
            observed.releases.is_empty(),
            "the exit-emission gate must still never be released; got {:?}",
            observed.releases
        );
        assert_eq!(
            observed.supervision_releases.len(),
            1,
            "the rejected write is the existing authorship-abandonment boundary",
        );
    }
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::doc_markdown,
    reason = "source-local acceptance fixtures fail immediately on a broken precondition"
)]
mod admission_refusal_acceptance {
    //! S-ND295-05E — a refused admission writes nothing and says how full the
    //! node is (FD § "Gate G-V0 — node attachment admission (restates G-295-0)" (the admission refusal projection)).
    //!
    //! Source-local because the cap is reached through the pool's own
    //! crate-private `assign` and `retire` (FD § "Gate G-V0 — node attachment admission (restates G-295-0)" (the crate-private pool operations)), and the one owner
    //! instance is the crate-private `TestSharedOwner` (the `overdrive-sim`
    //! owner implements a second compiled copy of this crate's traits here).
    //! The seam fixture holds the one owner, the kept EXEC wiring, the pool,
    //! and an unstarted worker over sim ports; DELIVER 05-01 passes them to
    //! `AppState`'s pinned constructor, and the seam reads the gate and pool
    //! from `state` (FD § "Gate G-V3 — allocation forwarding activation (replaces G-295-3)" (how the gate reaches the shim, and the `AppState` constructors); FD § "C-295-B — network provisioner boundary" (the B-1 pin that both test helpers read the gate and the pool from `state`)). The refusal precedes every
    //! intercept install, so the worker stays unstarted and binds nothing.
    //!
    //! # Universe
    //!
    //! The returned `ShimError`; the owner's journal; `SimDriver::started_specs`;
    //! the allocation rows and lifecycle occurrences; the lifecycle event bus;
    //! the pinned events `guest_network.{admission_refused, lease_retired,
    //! lease_released}` (FD § "Gate G-V0 — node attachment admission (restates G-295-0)" (the admission refusal projection and the lease events)), each stamped with the owner journal
    //! length as emitted; and the pool's own `observe` and `snapshot`.

    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use std::collections::{BTreeMap, BTreeSet};
    use std::net::Ipv4Addr;
    use std::num::NonZeroU16;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use overdrive_core::UnixInstant;
    use overdrive_core::aggregate::WorkloadKind;
    use overdrive_core::guest_network::{
        GuestAttachmentOccupancy, GuestNetworkExecWiring, MAX_GUEST_NETWORK_ATTACHMENTS,
    };
    use overdrive_core::id::{AllocationId, NodeId, SpiffeId, WorkloadId};
    use overdrive_core::reconcilers::{Action, TickContext};
    use overdrive_core::traits::IdentityRead;
    use overdrive_core::traits::clock::Clock;
    use overdrive_core::traits::driver::{
        AllocationSpec, Driver, DriverPayload, DriverType, Resources, VmPayload,
    };
    use overdrive_core::traits::intent_store::IntentStore;
    use overdrive_core::traits::mtls_enforcement::{MtlsEnforcement, MtlsLimits};
    use overdrive_core::traits::mtls_resolve::{MtlsResolution, MtlsResolve};
    use overdrive_core::traits::observation_store::{
        AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
    };
    use overdrive_core::transition_reason::TransitionReason;
    use overdrive_sim::adapters::ca::SimCa;
    use overdrive_sim::adapters::clock::SimClock;
    use overdrive_sim::adapters::dataplane::SimDataplane;
    use overdrive_sim::adapters::driver::SimDriver;
    use overdrive_sim::adapters::entropy::SimEntropy;
    use overdrive_sim::adapters::mtls_enforcement::SimMtlsEnforcement;
    use overdrive_sim::adapters::mtls_intercept::SimMtlsIntercept;
    use overdrive_sim::adapters::observation_store::SimObservationStore;
    use overdrive_sim::adapters::{SimIdentityRead, SimMtlsResolve};
    use overdrive_store_local::LocalIntentStore;
    use overdrive_worker::mtls_intercept_port::MtlsIntercept;
    use overdrive_worker::mtls_intercept_worker::MtlsInterceptWorker;
    use parking_lot::Mutex;
    use tempfile::TempDir;
    use tokio::sync::broadcast::{Receiver, error::TryRecvError};
    use tracing::field::{Field, Visit};
    use tracing::{Event, Subscriber};
    use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

    use super::{LifecycleEvent, ShimError, dispatch_with_guest_network_provisioner_for_test};
    use crate::guest_network::{GuestAddressPool, GuestNetworkError, SharedGuestNetworkOwner};
    use crate::shared_network_test_ports::{TestCallOutcome, TestOwnerCall, TestSharedOwner};
    use overdrive_testing::placement;

    placement!(host_pure);

    const SUCCESSOR: &str = "nd295-refused-successor";
    const PREDECESSOR: &str = "nd295-held-00001";
    const RETIRING: &str = "nd295-held-00000";

    /// One pinned guest-network event, stamped with the owner journal length
    /// as it was emitted.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct LeaseEvent {
        name: &'static str,
        fields: BTreeMap<String, String>,
        owner_calls: usize,
    }

    #[derive(Default)]
    struct FieldCapture(BTreeMap<String, String>);

    impl Visit for FieldCapture {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0.insert(field.name().to_owned(), format!("{value:?}"));
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            self.0.insert(field.name().to_owned(), value.to_owned());
        }

        fn record_u64(&mut self, field: &Field, value: u64) {
            self.0.insert(field.name().to_owned(), value.to_string());
        }

        fn record_i64(&mut self, field: &Field, value: i64) {
            self.0.insert(field.name().to_owned(), value.to_string());
        }
    }

    struct LeaseEventLayer {
        owner: Arc<TestSharedOwner>,
        owner_call_baseline: usize,
        events: Arc<Mutex<Vec<LeaseEvent>>>,
    }

    impl<S: Subscriber> Layer<S> for LeaseEventLayer {
        fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
            let name = event.metadata().name();
            if !matches!(
                name,
                "guest_network.admission_refused"
                    | "guest_network.lease_retired"
                    | "guest_network.lease_released"
            ) {
                return;
            }
            let mut fields = FieldCapture::default();
            event.record(&mut fields);
            let owner_calls = self
                .owner
                .journal()
                .len()
                .checked_sub(self.owner_call_baseline)
                .unwrap_or_else(|| unreachable!("the owner journal never shrinks"));
            self.events.lock().push(LeaseEvent { name, fields: fields.0, owner_calls });
        }
    }

    /// The source-local seam fixture (TS § *Seam fixture*).
    struct AdmissionFixture {
        state: crate::AppState,
        driver: Arc<SimDriver>,
        /// The one owner instance: `AppState`'s owner from DELIVER 05-01 and
        /// the seam's `provisioner`.
        owner: Arc<TestSharedOwner>,
        /// Owner calls made by the fixture's boot convergence, excluded from
        /// allocation-effect assertions below.
        owner_call_baseline: usize,
        #[allow(
            dead_code,
            reason = "its gate reaches AppState through the pinned constructor from DELIVER 05-01"
        )]
        wiring: GuestNetworkExecWiring,
        pool: Arc<GuestAddressPool>,
        #[allow(
            dead_code,
            reason = "retained with AppState for this fixture's worker-owner lifecycle"
        )]
        worker: Arc<MtlsInterceptWorker>,
        events: Arc<Mutex<Vec<LeaseEvent>>>,
        _events_guard: tracing::subscriber::DefaultGuard,
        _tmp: TempDir,
    }

    impl AdmissionFixture {
        async fn build() -> Self {
            let tmp = TempDir::new().expect("tempdir");
            let clock = Arc::new(SimClock::new());
            let owner = Arc::new(TestSharedOwner::new());
            let wiring = GuestNetworkExecWiring::new(Arc::clone(&clock) as Arc<dyn Clock>);
            let pool = crate::shared_network_test_ports::guest_pool();
            let identity: Arc<dyn IdentityRead> =
                Arc::new(SimIdentityRead::new(BTreeMap::new(), None));
            let enforcement: Arc<dyn MtlsEnforcement> = Arc::new(SimMtlsEnforcement::new(
                identity,
                MtlsLimits::default(),
                Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
            ));
            let resolve: Arc<dyn MtlsResolve> =
                Arc::new(SimMtlsResolve::new(BTreeMap::new(), MtlsResolution::NonMesh));
            let worker = Arc::new(MtlsInterceptWorker::new(
                enforcement,
                resolve,
                Arc::clone(&clock) as Arc<dyn Clock>,
                Arc::new(SimMtlsIntercept::new()) as Arc<dyn MtlsIntercept>,
            ));
            worker.start_shared_owner().await.expect("sim shared mTLS owner starts");
            owner.converge_shared().await.expect("the fixture owner converges before AppState");
            let owner_call_baseline = owner.journal().len();
            let driver = Arc::new(SimDriver::new(DriverType::Vm));

            let mut runtime =
                crate::reconciler_runtime::ReconcilerRuntime::new_with_redb_view_store_for_test(
                    tmp.path(),
                    std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
                )
                .expect("runtime");
            runtime.register(crate::noop_heartbeat()).await.expect("register reconciler");
            let store_path = tmp.path().join("intent.redb");
            let store = Arc::new(LocalIntentStore::open(&store_path).expect("intent store"));
            let obs: Arc<dyn ObservationStore> =
                Arc::new(SimObservationStore::single_peer(node_id()));
            let allocator =
                crate::test_default_allocator(Arc::clone(&store) as Arc<dyn IntentStore>);
            // The fixture and provisioner share their one owner instance.
            let state = crate::AppState::new(
                store,
                store_path,
                obs,
                Arc::new(runtime),
                Arc::clone(&driver) as Arc<dyn Driver>,
                clock,
                Arc::new(SimDataplane::new()),
                Arc::new(SimCa::new(Arc::new(SimEntropy::new(295)))),
                Arc::new(crate::identity_mgr::IdentityMgr::new(None)),
                node_id(),
                allocator,
                crate::test_empty_listener_facts(),
                Ipv4Addr::LOCALHOST,
                Arc::clone(&worker),
                Arc::clone(&owner) as Arc<dyn crate::guest_network::SharedGuestNetworkOwner>,
                wiring.gate(),
                Arc::clone(&pool),
                false,
            );
            let events = Arc::new(Mutex::new(Vec::new()));
            let events_guard = tracing::subscriber::set_default(
                tracing_subscriber::registry().with(LeaseEventLayer {
                    owner: Arc::clone(&owner),
                    owner_call_baseline,
                    events: Arc::clone(&events),
                }),
            );
            Self {
                state,
                driver,
                owner,
                owner_call_baseline,
                wiring,
                pool,
                worker,
                events,
                _events_guard: events_guard,
                _tmp: tmp,
            }
        }

        /// Fill the pool to the cap through its own `assign`, then move one
        /// lease to Retiring through its own `retire`.
        fn fill_to_the_cap_with_one_retiring(&self) {
            for index in 0..MAX_GUEST_NETWORK_ATTACHMENTS {
                self.pool
                    .assign(
                        alloc_id(&format!("nd295-held-{index:05}")),
                        &[],
                        crate::shared_network_test_ports::test_owner_flow_ports(),
                    )
                    .expect("below the cap every assignment succeeds");
            }
            assert!(self.pool.retire(&alloc_id(RETIRING)), "an Admitted lease moves to Retiring");
            assert_eq!(
                self.pool.observe(&[]).occupancy,
                GuestAttachmentOccupancy { held: MAX_GUEST_NETWORK_ATTACHMENTS, retiring: 1 },
                "the precondition: the node holds the cap, one lease Retiring"
            );
        }

        async fn dispatch(&self, action: Action) -> Result<(), ShimError> {
            let now = Instant::now();
            let tick = TickContext {
                now,
                now_unix: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_100)),
                tick: 1,
                deadline: now + Duration::from_secs(1),
                nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
            };
            Box::pin(dispatch_with_guest_network_provisioner_for_test(
                vec![action],
                &self.state,
                &tick,
                self.owner.as_ref(),
            ))
            .await
        }

        fn events_named(&self, name: &str) -> Vec<LeaseEvent> {
            self.events.lock().iter().filter(|event| event.name == name).cloned().collect()
        }

        /// Seed the restart arm's prior-row precondition for `alloc`
        /// (precedent `mtls_install_fail_closed.rs:676-713`).
        async fn seed_failed_predecessor(&self, alloc: &str) {
            let row = AllocStatusRow {
                alloc_id: alloc_id(alloc),
                workload_id: workload_id(),
                node_id: node_id(),
                state: AllocState::Failed,
                updated_at: LogicalTimestamp { counter: 0, writer: node_id() },
                reason: Some(TransitionReason::WorkloadCrashedImmediately {
                    exit_code: Some(17),
                    signal: None,
                    stderr_tail: None,
                }),
                detail: None,
                terminal: None,
                stderr_tail: None,
                kind: WorkloadKind::Service,
                listeners: Vec::new(),
                started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(
                    1_700_000_000,
                ))),
                workload_addr: None,
                last_terminated: None,
                restart_count: 0,
                ordinal: overdrive_core::id::AllocationOrdinal::first(),
            };
            self.state
                .obs
                .write_alloc_lifecycle(row, TransitionSource::Reconciler)
                .await
                .expect("seed the Failed predecessor row");
        }
    }

    fn node_id() -> NodeId {
        NodeId::new("nd295-node").expect("node id")
    }

    fn workload_id() -> WorkloadId {
        WorkloadId::new("nd295-service").expect("workload id")
    }

    fn alloc_id(name: &str) -> AllocationId {
        AllocationId::new(name).expect("allocation id")
    }

    fn spec(name: &str) -> AllocationSpec {
        AllocationSpec {
            alloc: alloc_id(name),
            identity: SpiffeId::new("spiffe://overdrive.local/workload/nd295").expect("SPIFFE ID"),
            driver: DriverPayload::Vm(VmPayload {
                volume: None,
                command: "/bin/true".to_owned(),
                args: Vec::new(),
                kernel: PathBuf::from("/nd295/kernel"),
                rootfs: PathBuf::from("/nd295/rootfs.ext4"),
                nested_virtualization: false,
            }),
            resources: Resources {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(64 * 1024 * 1024),
            },
            probe_descriptors: Vec::new(),
            transport: None,
            declared_listeners: vec![overdrive_core::aggregate::Listener {
                protocol: overdrive_core::dataplane::Proto::Tcp,
                port: NonZeroU16::new(8080).expect("non-zero listener port"),
            }],
        }
    }

    fn cap_refusal() -> GuestNetworkError {
        GuestNetworkError::AdmissionCapReached {
            held: MAX_GUEST_NETWORK_ATTACHMENTS,
            retiring: 1,
            cap: MAX_GUEST_NETWORK_ATTACHMENTS,
        }
    }

    fn assert_cap_refusal(result: Result<(), ShimError>) {
        match result {
            Err(ShimError::GuestNetwork(refusal)) => assert!(
                matches!(
                    refusal,
                    GuestNetworkError::AdmissionCapReached { held, retiring, cap }
                        if held == MAX_GUEST_NETWORK_ATTACHMENTS
                            && retiring == 1
                            && cap == MAX_GUEST_NETWORK_ATTACHMENTS
                ),
                "the refusal names held, retiring, and the cap ({}): {refusal:?}",
                cap_refusal()
            ),
            other => panic!("expected ShimError::GuestNetwork(AdmissionCapReached), got {other:?}"),
        }
    }

    fn assert_one_refusal_event(fixture: &AdmissionFixture) {
        let refused = fixture.events_named("guest_network.admission_refused");
        let expected = BTreeMap::from([
            ("alloc".to_owned(), SUCCESSOR.to_owned()),
            ("held".to_owned(), MAX_GUEST_NETWORK_ATTACHMENTS.to_string()),
            ("retiring".to_owned(), "1".to_owned()),
            ("cap".to_owned(), MAX_GUEST_NETWORK_ATTACHMENTS.to_string()),
        ]);
        assert_eq!(refused.len(), 1, "one operator-visible refusal: {refused:?}");
        for (field, value) in &expected {
            assert_eq!(
                refused[0].fields.get(field),
                Some(value),
                "admission_refused carries {field}: {refused:?}"
            );
        }
    }

    fn drain_lifecycle_allocations(lifecycle: &mut Receiver<LifecycleEvent>) -> Vec<AllocationId> {
        let mut published = Vec::new();
        loop {
            match lifecycle.try_recv() {
                Ok(event) => published.push(event.alloc_id),
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                Err(TryRecvError::Lagged(missed)) => {
                    panic!("the lifecycle bus lagged by {missed}: its events cannot be checked")
                }
            }
        }
        published
    }

    /// Outcome anchor: OUT-ND295-SHARED-SWITCH
    /// S-ND295-05E — A refused admission writes nothing and says how full the node is
    /// CONTRACT_SHAPE: bounded-change.
    ///
    /// At 16,384 held leases, one of them Retiring, a start is refused before
    /// any network, VMM, or protection effect: `AdmissionCapReached { held:
    /// 16_384, retiring: 1, cap: 16_384 }`, no owner call, no driver start, no
    /// row, no lifecycle occurrence or event, the pool unchanged, and one
    /// `guest_network.admission_refused` event naming the allocation, held,
    /// retiring, and the cap.
    #[tokio::test]
    async fn admission_refusal_writes_nothing_and_reports_held_and_retiring() {
        let fixture = AdmissionFixture::build().await;
        fixture.fill_to_the_cap_with_one_retiring();
        let pool_before = fixture.pool.snapshot();
        let rows_before = fixture.state.obs.alloc_status_rows().await.expect("rows readable");
        let mut lifecycle = fixture.state.lifecycle_events.subscribe();

        let result = fixture
            .dispatch(Action::StartAllocation {
                alloc_id: alloc_id(SUCCESSOR),
                workload_id: workload_id(),
                node_id: node_id(),
                spec: spec(SUCCESSOR),
                kind: WorkloadKind::Service,
                ordinal: overdrive_core::id::AllocationOrdinal::first(),
            })
            .await;

        assert_cap_refusal(result);
        assert_eq!(
            fixture.owner.journal().len(),
            fixture.owner_call_baseline,
            "no allocation network effect precedes the refusal"
        );
        assert!(fixture.driver.started_specs().is_empty(), "no VMM is started");
        assert_eq!(
            fixture.state.obs.alloc_status_rows().await.expect("rows readable"),
            rows_before,
            "no allocation row is written"
        );
        assert!(
            fixture
                .state
                .obs
                .alloc_lifecycle_occurrences(&alloc_id(SUCCESSOR))
                .await
                .expect("occurrences readable")
                .is_empty(),
            "no lifecycle occurrence is recorded"
        );
        assert!(matches!(lifecycle.try_recv(), Err(TryRecvError::Empty)), "no lifecycle event");
        assert_eq!(fixture.pool.snapshot(), pool_before, "the refusal changes no lease");
        let observed = fixture.pool.observe(&[alloc_id(SUCCESSOR)]);
        assert_eq!(
            observed.occupancy,
            GuestAttachmentOccupancy { held: MAX_GUEST_NETWORK_ATTACHMENTS, retiring: 1 }
        );
        assert!(observed.leases.is_empty(), "the refused allocation holds no lease");
        assert_one_refusal_event(&fixture);
        assert!(
            fixture.events_named("guest_network.lease_retired").is_empty()
                && fixture.events_named("guest_network.lease_released").is_empty(),
            "a refusal retires and releases nothing"
        );
    }

    /// Outcome anchor: OUT-ND295-SHARED-SWITCH
    /// S-ND295-05E — A refused admission writes nothing and says how full the node is
    /// CONTRACT_SHAPE: bounded-change.
    ///
    /// A restart whose successor is refused at the cap still runs the
    /// predecessor's one cleanup attempt (ADR-0106): the predecessor's
    /// `lease_retired`, its one `Teardown`, then its `lease_released`, exactly
    /// once each, while the successor gets no owner call, no driver start, no
    /// row, no lifecycle occurrence, and no lifecycle event, and the one
    /// refusal event names it.
    #[tokio::test]
    async fn a_refused_restart_successor_still_cleans_up_its_predecessor_once() {
        let fixture = AdmissionFixture::build().await;
        fixture.fill_to_the_cap_with_one_retiring();
        fixture.seed_failed_predecessor(PREDECESSOR).await;
        assert!(
            fixture.pool.snapshot().contains_key(&alloc_id(PREDECESSOR)),
            "the predecessor holds an Admitted lease"
        );
        let mut lifecycle = fixture.state.lifecycle_events.subscribe();
        let result = fixture
            .dispatch(Action::RestartAllocation {
                alloc_id: alloc_id(PREDECESSOR),
                spec: spec(SUCCESSOR),
                kind: WorkloadKind::Service,
                ordinal: overdrive_core::id::AllocationOrdinal::first(),
            })
            .await;

        assert_cap_refusal(result);
        let journal: Vec<_> = fixture
            .owner
            .journal()
            .into_iter()
            .skip(fixture.owner_call_baseline)
            .map(|entry| entry.call)
            .collect();
        assert_eq!(
            journal,
            [TestOwnerCall::Teardown {
                alloc: alloc_id(PREDECESSOR),
                outcome: TestCallOutcome::Ok
            }],
            "the only owner call is the predecessor's one teardown"
        );
        let lease_events: Vec<_> = fixture
            .events
            .lock()
            .iter()
            .filter(|event| event.name != "guest_network.admission_refused")
            .map(|event| (event.name, event.fields.get("alloc").cloned(), event.owner_calls))
            .collect();
        assert_eq!(
            lease_events,
            [
                ("guest_network.lease_retired", Some(PREDECESSOR.to_owned()), 0),
                ("guest_network.lease_released", Some(PREDECESSOR.to_owned()), 1),
            ],
            "retire, then the one teardown, then release — once each"
        );
        assert_one_refusal_event(&fixture);
        assert!(
            fixture
                .driver
                .started_specs()
                .iter()
                .all(|started| started.alloc != alloc_id(SUCCESSOR)),
            "the refused successor is never started"
        );
        assert!(
            fixture
                .state
                .obs
                .alloc_status_row(&alloc_id(SUCCESSOR))
                .await
                .expect("row readable")
                .is_none(),
            "the refused successor has no row"
        );
        assert!(
            fixture
                .state
                .obs
                .alloc_lifecycle_occurrences(&alloc_id(SUCCESSOR))
                .await
                .expect("occurrences readable")
                .is_empty(),
            "the refused successor has no lifecycle occurrence"
        );
        let published = drain_lifecycle_allocations(&mut lifecycle);
        assert!(
            !published.contains(&alloc_id(SUCCESSOR)),
            "no lifecycle event names the refused successor: {published:?}"
        );
        let observed = fixture.pool.observe(&[alloc_id(PREDECESSOR), alloc_id(SUCCESSOR)]);
        assert_eq!(
            observed.occupancy,
            GuestAttachmentOccupancy { held: MAX_GUEST_NETWORK_ATTACHMENTS - 1, retiring: 1 },
            "the predecessor's lease is released"
        );
        assert!(
            observed.leases.is_empty(),
            "neither the predecessor nor the successor holds a lease"
        );
        let held: BTreeSet<_> = fixture.pool.snapshot().into_keys().collect();
        assert!(!held.contains(&alloc_id(SUCCESSOR)) && !held.contains(&alloc_id(PREDECESSOR)));
    }
}
