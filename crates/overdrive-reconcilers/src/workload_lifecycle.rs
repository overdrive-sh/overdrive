//! `WorkloadLifecycle` reconciler — first real reconciler (US-03).

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use overdrive_core::SpiffeId;
use overdrive_core::aggregate::lineage::{
    DeletionRequest, LifecyclePhase, TeardownStage, WorkloadHead, WorkloadHeadEnvelope,
    WorkloadRevisionBody, WorkloadRevisionEnvelope, in_scope_alloc_rows,
};
use overdrive_core::aggregate::{
    IntentKey, Job, Listener, Node, NodeSpecInput, ProbeDescriptor, WorkloadDriver, WorkloadIntent,
    WorkloadKind,
};
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::dataplane::ServiceFrontend;
use overdrive_core::guest_network::GuestAttachmentOccupancy;
use overdrive_core::id::{
    AllocationId, ContentHash, CorrelationKey, MeshServiceName, NodeId, ServiceId, WorkloadId,
};
use overdrive_core::observation::{ProbeIdx, ProbeRole, ProbeStatus};
use overdrive_core::reconcilers::{HydrateError, HydrationContext};
use overdrive_core::traits::GuestAttachmentObservation;
use overdrive_core::traits::driver::{AllocationSpec, DriverPayload};
use overdrive_core::traits::intent_store::TxnOp;
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, ObservationRowKind};
use overdrive_core::traits::volume_backing::VolumePresence;
use overdrive_core::transition_reason::{
    ServiceFailureReason, StoppedBy, TerminalCondition, TransitionReason, is_launch_abandoned,
    is_platform_reclaimed,
};
use overdrive_core::wall_clock::UnixInstant;

use super::{Action, Reconciler, ReconcilerName, TargetResource, TickContext};

/// Maximum restart attempts before `WorkloadLifecycle` gives up on an alloc.
///
/// Past this count the reconciler stops emitting `RestartAllocation`
/// for a persistently failing alloc. Per US-03 step 02-03 — the
/// ceiling exists to keep a repeatedly-crashing workload from
/// consuming infinite driver resources.
pub const RESTART_BACKOFF_CEILING: u32 = 5;

/// Whether `WorkloadLifecycle` places a successor for a failed allocation.
///
/// Returns `attempts < RESTART_BACKOFF_CEILING || platform_reclaimed ||
/// generation_replacement` (RESTART-SSOT, GH #324). `attempts` is
/// `view.restart_counts[failed.alloc_id]` (0 when absent); `platform_reclaimed`
/// is [`is_platform_reclaimed`] of the failed row; `generation_replacement` is
/// [`generation_replacement_pending`]. `true`: the reconciler
/// places a successor (backoff and the guest-attachment cap may delay it, never
/// change it). `false`: the restart budget is spent and the reconciler
/// finalizes the allocation. This is the only place the ceiling is compared.
#[must_use]
pub const fn restart_decision(
    attempts: u32,
    platform_reclaimed: bool,
    generation_replacement: bool,
) -> bool {
    attempts < RESTART_BACKOFF_CEILING || platform_reclaimed || generation_replacement
}

/// The restart count of the count basis (`last_ran_alloc`), 0 when no row ran.
fn basis_attempts(view: &WorkloadLifecycleView, basis: Option<&AllocStatusRow>) -> u32 {
    basis.and_then(|row| view.restart_counts.get(&row.alloc_id)).copied().unwrap_or(0)
}

/// Backoff window between successive `RestartAllocation` emissions
/// for the same alloc.
///
/// Per US-03 Domain Example 2 (user-stories.md:421-424) the deadline
/// is `tick.now + initial_backoff` — singular, no progression. One
/// second balances transient-hiccup tolerance (slow startup,
/// dependency flap) against operator visibility within Phase 1's
/// wall-clock to "Failed (backoff exhausted)".
pub const RESTART_BACKOFF_DURATION: Duration = Duration::from_secs(1);

/// Per-attempt restart backoff policy lookup.
///
/// **Today this is degenerate-constant**: every `attempt` value
/// yields the same [`RESTART_BACKOFF_DURATION`]. The function exists
/// as a stability anchor so call sites stay unchanged when
/// operator-configurable per-job policy lands — TODO(#137), deferred
/// from #141's 'Out' section. The leading underscore on `_attempt`
/// is deliberate: the parameter is currently unused (degenerate
/// policy ignores attempt count) but lives in the signature so a
/// future progressive-backoff schedule (e.g.
/// `RESTART_BACKOFF_DURATION * 2_u32.pow(attempt)`) does not require
/// a breaking API change.
///
/// TODO(#137): operator-configurable per-job policy will thread a
/// `&RestartPolicy` through this signature rather than relying on
/// the workspace-global constant.
///
/// Persist-inputs discipline: callers MUST persist the *attempt
/// count* (and a `last_failure_seen_at` timestamp), not the deadline
/// this function computes from them — see
/// `.claude/rules/development.md` § "Persist inputs, not derived
/// state". Recomputing on every read picks up future policy changes
/// without a schema migration.
#[must_use]
pub const fn backoff_for_attempt(_attempt: u32) -> Duration {
    RESTART_BACKOFF_DURATION
}

/// Recompute a restart boundary from persisted retry inputs and the live
/// backoff policy; the derived deadline is never stored in the View.
#[must_use]
fn restart_retry_deadline(seen_at: UnixInstant, attempts: u32) -> UnixInstant {
    seen_at + backoff_for_attempt(attempts)
}

/// A same-allocation event that could otherwise reopen a completed Job attempt.
///
/// This is deliberately smaller than [`Action`]: the action shim uses it as
/// the canonical preflight for the three event classes that can race a VM
/// guest's terminal result. Keeping the decision here makes the production
/// mutation boundary and the pure transition property exercise one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocationAttemptEvent {
    /// A late guest readiness report.
    Ready,
    /// A late start/restart dispatch request.
    Dispatch,
    /// A duplicate or competing finalization request.
    Finalize,
}

/// Whether a same-allocation event may mutate the current attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocationAttemptTransition {
    /// The current row does not carry an immutable terminal Job result.
    Apply,
    /// The Job attempt is terminal; the event has an exact zero state delta.
    NoChange,
}

/// Decide whether an event may mutate an existing allocation attempt.
///
/// A finished Job row (`is_finished_job`) is immutable. Late READY,
/// dispatch, and finalization events therefore all become exact no-ops. A
/// platform-reclaimed row intentionally has no terminal claim, so it remains
/// eligible for the ordinary policy-driven replacement path.
#[must_use]
pub fn allocation_attempt_transition(
    prior: &AllocStatusRow,
    _event: AllocationAttemptEvent,
) -> AllocationAttemptTransition {
    if is_finished_job(prior) {
        AllocationAttemptTransition::NoChange
    } else {
        AllocationAttemptTransition::Apply
    }
}

/// The Phase 1 first real reconciler. Converges declared replica
/// count for a `Job` against the running `AllocStatusRow` set.
///
/// Trait shape pinned by ADR-0021; convergence + backoff logic per
/// US-03 (phase-1-first-workload, slice 3).
///
/// The reconciler reads `desired.job` (the target job) and
/// `actual.allocations` (running set), calls
/// `overdrive_core::scheduler::schedule(...)` on `desired.nodes` +
/// `desired.job`'s resource envelope, and emits `Action::StartAllocation` /
/// `Action::StopAllocation` to converge. Fresh allocation identities are
/// recorded in `view.restart_counts`; Workload Failure backoff is gated by
/// recomputing the deadline as
/// `view.last_failure_seen_at + backoff_for_attempt(...)` against
/// `tick.now_unix` (NEVER `Instant::now()` / `SystemTime::now()`). Per
/// `.claude/rules/development.md` § "Persist inputs, not derived state".
pub struct WorkloadLifecycle {
    name: ReconcilerName,
}

impl WorkloadLifecycle {
    /// Construct the canonical `workload-lifecycle` instance.
    ///
    /// # Panics
    ///
    /// Never — `Self::NAME` is a compile-time string literal
    /// satisfying every `ReconcilerName` validation rule.
    #[must_use]
    pub fn canonical() -> Self {
        #[allow(clippy::expect_used)]
        let name = ReconcilerName::new(<Self as Reconciler>::NAME)
            .expect("'workload-lifecycle' is a valid ReconcilerName by construction");
        Self { name }
    }
}

#[async_trait::async_trait]
impl Reconciler for WorkloadLifecycle {
    /// Canonical kebab-case name; single compile-time anchor.
    const NAME: &'static str = "workload-lifecycle";

    type State = WorkloadLifecycleState;
    type View = WorkloadLifecycleView;

    fn name(&self) -> &ReconcilerName {
        &self.name
    }

    /// Row-backed: `workload-lifecycle` converges the declared replica count
    /// against the running `AllocStatusRow` set, so an accepted `alloc_status`
    /// change must wake it (ADR-0084 §5 single-cut migration — the declarative
    /// replacement for the deleted `exit_observer` producer-push). It authors
    /// no `alloc_status` rows (the action-shim / exit-observer / driver path
    /// does), and it converges by reading them back, so declaring interest is
    /// loop-free (ADR-0079 no-busy-loop rule).
    fn interests(&self) -> &'static [ObservationRowKind] {
        &[ObservationRowKind::AllocStatus]
    }

    /// Every workload with a canonical intent, unioned with every workload an
    /// `alloc_status` row names (D-1a): the two halves `hydrate_desired` and
    /// `hydrate_actual` project. A read failure of either half is the whole
    /// call's failure, never the other half alone.
    async fn managed_targets(
        &self,
        ctx: &HydrationContext<'_>,
    ) -> Result<BTreeSet<TargetResource>, HydrateError> {
        let mut targets: BTreeSet<TargetResource> = crate::workload_intents(ctx)
            .await?
            .iter()
            .map(|(id, _intent)| crate::workload_target(id))
            .collect();
        let rows = ctx
            .observation_store
            .alloc_status_rows()
            .await
            .map_err(|e| HydrateError::ObservationRead(e.to_string()))?;
        // The rows-derived half drops a workload whose head is `Deleted`: its
        // observation rows are never deleted, and nothing remains to converge.
        let named_by_rows: BTreeSet<&WorkloadId> =
            rows.iter().map(|row| &row.workload_id).collect();
        for id in named_by_rows {
            let completed = matches!(
                read_head(ctx, id).await?.map(|head| head.phase),
                Some(LifecyclePhase::Deleted { .. })
            );
            if !completed {
                targets.insert(crate::workload_target(id));
            }
        }
        Ok(targets)
    }

    // Per ADR-0023 + ADR-0037 §4 the reconcile body is the single
    // dispatch surface for every WorkloadLifecycle decision branch (Stop,
    // Absent, Run → {Running, Operator-stopped, Job-natural-exit,
    // Restart-with-budget, NoCapacity-fresh-schedule}). Splitting it
    // into N helper fns would require threading every read of
    // `desired` / `actual` / `view` / `tick` through arguments;
    // each branch is short and self-contained, and the line count is
    // dominated by the inline-comment audit trail per the project's
    // documentation discipline (`.claude/rules/development.md`).
    #[allow(clippy::too_many_lines)]
    fn reconcile(
        &self,
        desired: &Self::State,
        actual: &Self::State,
        view: &Self::View,
        tick: &TickContext,
    ) -> (Vec<Action>, Self::View) {
        // service-vip-allocator step 03-01 — Service-arm VIP release
        // per ADR-0049 (amendment 2026-06-28 — withhold-not-release).
        //
        // When the workload is a Service AND we have a spec_digest in
        // scope AND the workload's intent is WITHDRAWN
        // (`desired.job.is_none()` — logical-workload deletion) AND the
        // digest has NOT already been recorded in
        // `view.released_for_deletion`, emit `Action::ReleaseServiceVip`
        // exactly once and stamp the digest onto
        // `next_view.released_for_deletion` so the next tick's gate
        // short-circuits. Per `.claude/rules/development.md` § "Persist
        // inputs, not derived state": the recorded set is the input "we
        // already emitted release for this digest" — never a derived
        // "needs release now" boolean.
        //
        // A stopped-or-crashed-but-STILL-DECLARED Service
        // (`desired.job.is_some()`) RETAINS its VIP — the VIP is an
        // identity bound to the declared workload, symmetric with the
        // dial-by-name frontend `F` (ADR-0072). The release decision is
        // independent of (and additive to) the Stop / Absent / Run
        // branches below, and now COINCIDES with the Absent/GC branch's
        // own `desired.job.is_none()` trigger: on intent withdrawal the
        // reconciler GCs the running allocs AND releases the VIP.
        //
        // A Deleting workload hydrates `desired.job = None` like a withdrawn
        // one, but its addresses are released by the teardown planner's own
        // stage, never by this gate.
        let release_pair = if desired.deletion.is_some() {
            None
        } else {
            service_vip_release_emission(desired, view)
        };

        let (mut actions, mut next_view) = Self::reconcile_inner(desired, actual, view, tick);
        if desired.deletion.is_none() {
            // The deletion is over (or never was): its pacing inputs mean nothing now.
            next_view.paced_emissions.clear();
        }
        append_reclaim_actions(&mut actions, &mut next_view, desired, actual, view, tick);
        if let Some((release_action, released_digest)) = release_pair {
            actions.push(release_action);
            next_view.released_for_deletion.insert(released_digest);
        }

        // ADR-0101 — ServiceLifecycle is the sole complete backend-row
        // publisher. Wake it once for every allocation-mutating action on a
        // Service workload so additions, removals, and terminal withdrawals
        // all rehydrate current membership and observed rows. The broker is
        // LWW at `(ReconcilerName, TargetResource)`, so one enqueue per tick
        // is sufficient for a vector containing multiple mutations.
        if actions.iter().any(is_alloc_mutating_action) {
            if desired.workload_kind == WorkloadKind::Service {
                #[allow(clippy::expect_used)]
                {
                    let service_name = ReconcilerName::new(SERVICE_LIFECYCLE_NAME)
                        .expect("'service-lifecycle' is a valid ReconcilerName by construction");
                    let service_target =
                        TargetResource::new(&format!("workload/{}", desired.workload_id)).expect(
                            "'workload/<workload_id>' is a valid TargetResource by construction \
                             (WorkloadId is constructor-validated, prefix is canonical)",
                        );
                    actions.push(Action::EnqueueEvaluation {
                        reconciler: service_name,
                        target: service_target,
                    });
                }
            }

            // ADR-0067 D5b (producer 1) — enqueue `svid-lifecycle` for the
            // same workload-scoped target so the SVID reconciler re-converges
            // its held set against the running set. UNGATED by workload kind:
            // identity is needed by EVERY running allocation, not only Service
            // (unlike the service-lifecycle dual-emit above). Every one of the
            // four alloc-mutating variants ADDs or REMOVEs a Running alloc —
            // exactly when the held set must re-converge (Start/Restart →
            // `running ∧ ¬held → IssueSvid`; Stop/Finalize →
            // `¬running ∧ held → DropSvid`).
            //
            // Single emission per tick (not per action): the broker is LWW at
            // `(ReconcilerName, TargetResource)`, so a duplicate enqueue across
            // this site and the exit observer's `workload/<workload_id>` submit
            // collapses to one dispatch per drain cycle.
            #[allow(clippy::expect_used)]
            {
                let svid_name = ReconcilerName::new(SVID_LIFECYCLE_NAME)
                    .expect("'svid-lifecycle' is a valid ReconcilerName by construction");
                let svid_target = TargetResource::new(&format!("workload/{}", desired.workload_id))
                    .expect(
                        "'workload/<workload_id>' is a valid TargetResource by construction \
                         (WorkloadId is constructor-validated, prefix is canonical)",
                    );
                actions
                    .push(Action::EnqueueEvaluation { reconciler: svid_name, target: svid_target });
            }
        }

        (actions, next_view)
    }

    /// Hydrate the `desired` projection from the `IntentStore` (ADR-0086 D1;
    /// moved off the central `reconciler_runtime::hydrate_workload_lifecycle_desired`
    /// free fn, S3). Reads job / stop-intent / generation / kind through the
    /// injected `HydrationContext`; `desired.allocations` stays empty (the
    /// reconciler inspects `actual.allocations`).
    async fn hydrate_desired(
        &self,
        ctx: &HydrationContext<'_>,
        target: &TargetResource,
    ) -> Result<Self::State, HydrateError> {
        let workload_id = super::workload_id_from_target(target)?;
        hydrate_workload_lifecycle_desired(ctx, &workload_id).await
    }

    /// Hydrate the `actual` projection from the `ObservationStore` (ADR-0086 D1;
    /// moved off `reconciler_runtime::hydrate_workload_lifecycle_actual`, S3).
    async fn hydrate_actual(
        &self,
        ctx: &HydrationContext<'_>,
        target: &TargetResource,
    ) -> Result<Self::State, HydrateError> {
        let workload_id = super::workload_id_from_target(target)?;
        hydrate_workload_lifecycle_actual(ctx, &workload_id).await
    }

    /// Return the earliest future restart or reclaim retry boundary.
    fn next_evaluation_at(
        &self,
        desired: &Self::State,
        actual: &Self::State,
        view: &Self::View,
        tick: &TickContext,
    ) -> Option<UnixInstant> {
        let restart_boundary = (|| {
            let run_desired = desired.job.is_some() && !desired.desired_to_stop;
            let allocs: Vec<&AllocStatusRow> = actual.allocations.values().collect();
            let Ok(Launch::Restart(restart)) =
                start_rules(desired.workload_kind, run_desired, &allocs, view, desired.generation)
            else {
                return None;
            };
            let deadline = restart.backoff_deadline(view)?;
            (tick.now_unix < deadline).then_some(deadline)
        })();

        let (actions, _) = Self::reconcile_inner(desired, actual, view, tick);
        let reclaim_boundary = next_reclaim_evaluation_at(desired, actual, view, tick, &actions);
        let teardown_boundary = next_teardown_evaluation_at(desired, actual, view, tick);
        [restart_boundary, reclaim_boundary, teardown_boundary].into_iter().flatten().min()
    }
}

/// Allocations named by a non-reclaim action whose cleanup it owns.
fn reclaim_action_owners(actions: &[Action]) -> BTreeSet<AllocationId> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::StartAllocation { alloc_id, .. }
            | Action::RestartAllocation { alloc_id, .. }
            | Action::StopAllocation { alloc_id, .. }
            | Action::FinalizeFailed { alloc_id, .. } => Some(alloc_id.clone()),
            _ => None,
        })
        .collect()
}

/// Return the current allocation whose pending restart still owns its one-shot
/// predecessor cleanup, unless it is due at the attachment cap.
fn pending_restart_owner<'a>(
    desired: &WorkloadLifecycleState,
    actual: &'a WorkloadLifecycleState,
    view: &WorkloadLifecycleView,
    tick: &TickContext,
) -> Option<&'a AllocationId> {
    let run_desired = desired.job.is_some() && !desired.desired_to_stop;
    let allocations: Vec<&AllocStatusRow> = actual.allocations.values().collect();
    let Ok(Launch::Restart(restart)) =
        start_rules(desired.workload_kind, run_desired, &allocations, view, desired.generation)
    else {
        return None;
    };
    let restart_not_due =
        restart.backoff_deadline(view).is_some_and(|deadline| tick.now_unix < deadline);
    if restart_not_due || !actual.guest_attachments.occupancy.at_cap() {
        return Some(&restart.failed.alloc_id);
    }
    None
}

/// Finished rows with a lease and no other cleanup owner, in allocation-id
/// order. A due restart predecessor is reclaimable only at the node cap.
fn reclaimable_allocations(
    desired: &WorkloadLifecycleState,
    actual: &WorkloadLifecycleState,
    view: &WorkloadLifecycleView,
    tick: &TickContext,
    actions: &[Action],
) -> Vec<AllocationId> {
    let owned = reclaim_action_owners(actions);
    let already_reclaimed: BTreeSet<AllocationId> = actions
        .iter()
        .filter_map(|action| match action {
            Action::ReclaimAllocationNetwork { alloc_id } => Some(alloc_id.clone()),
            _ => None,
        })
        .collect();
    let pending_restart = pending_restart_owner(desired, actual, view, tick);

    actual
        .allocations
        .iter()
        .filter_map(|(alloc_id, row)| {
            if !matches!(row.state, AllocState::Failed | AllocState::Terminated)
                || !actual.guest_attachments.leases.contains_key(alloc_id)
                || owned.contains(alloc_id)
                || already_reclaimed.contains(alloc_id)
                || pending_restart == Some(alloc_id)
            {
                return None;
            }
            Some(alloc_id.clone())
        })
        .collect()
}

/// Append due row-neutral reclaims and persist only their retry inputs.
fn append_reclaim_actions(
    actions: &mut Vec<Action>,
    next_view: &mut WorkloadLifecycleView,
    desired: &WorkloadLifecycleState,
    actual: &WorkloadLifecycleState,
    view: &WorkloadLifecycleView,
    tick: &TickContext,
) {
    let candidates = reclaimable_allocations(desired, actual, view, tick, actions);
    let mut reclaim_attempts = next_view.reclaim_attempts.clone();
    let mut reclaim_emitted_at = next_view.reclaim_emitted_at.clone();
    reclaim_attempts.retain(|alloc_id, _| actual.guest_attachments.leases.contains_key(alloc_id));
    reclaim_emitted_at.retain(|alloc_id, _| actual.guest_attachments.leases.contains_key(alloc_id));

    for alloc_id in candidates {
        let prior_attempts = view.reclaim_attempts.get(&alloc_id).copied().unwrap_or(0);
        if view.reclaim_emitted_at.get(&alloc_id).is_some_and(|last_emitted| {
            tick.now_unix < *last_emitted + backoff_for_attempt(prior_attempts)
        }) {
            continue;
        }

        actions.push(Action::ReclaimAllocationNetwork { alloc_id: alloc_id.clone() });
        reclaim_attempts.insert(alloc_id.clone(), prior_attempts.saturating_add(1));
        reclaim_emitted_at.insert(alloc_id, tick.now_unix);
    }

    next_view.reclaim_attempts = reclaim_attempts;
    next_view.reclaim_emitted_at = reclaim_emitted_at;
}

/// Earliest future retry deadline for an otherwise-unowned reclaim candidate.
fn next_reclaim_evaluation_at(
    desired: &WorkloadLifecycleState,
    actual: &WorkloadLifecycleState,
    view: &WorkloadLifecycleView,
    tick: &TickContext,
    actions: &[Action],
) -> Option<UnixInstant> {
    reclaimable_allocations(desired, actual, view, tick, actions)
        .into_iter()
        .filter_map(|alloc_id| {
            let last_emitted = view.reclaim_emitted_at.get(&alloc_id)?;
            let attempts = view.reclaim_attempts.get(&alloc_id).copied().unwrap_or(0);
            let deadline = *last_emitted + backoff_for_attempt(attempts);
            (tick.now_unix < deadline).then_some(deadline)
        })
        .min()
}

// ---------------------------------------------------------------------------
// Hydration bodies — moved off the central `reconciler_runtime` free fns
// (ADR-0086 S3). Read through `HydrationContext`, never a concrete `AppState`.
// ---------------------------------------------------------------------------

/// Phase 1 single-node baseline. Returns the one node this process serves
/// (the resolved node id from `HydrationContext`) with abundant capacity.
/// Phase 2+ replaces this with a real node-registration handler.
fn baseline_nodes_phase1(node_id: &NodeId) -> BTreeMap<NodeId, Node> {
    let mut nodes = BTreeMap::new();
    #[allow(clippy::expect_used)]
    let node = Node::new(NodeSpecInput {
        id: node_id.to_string(),
        region: "local".to_string(),
        cpu: CpuQuantity::from_millis(4_000),
        memory: ByteSize::new(8 * 1024 * 1024 * 1024),
    })
    .expect("baseline node spec is valid");
    nodes.insert(node.id.clone(), node);
    nodes
}

/// Read a workload from the `IntentStore` and project it onto a kind-agnostic
/// [`Job`] shape (+ the Service spec digest, probe descriptors, and declared
/// listeners). Returns `Ok((None, None, empty, empty))` when the key is
/// absent.
async fn read_job(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<(Option<Job>, Option<ContentHash>, Vec<ProbeDescriptor>, Vec<Listener>), HydrateError> {
    let key = IntentKey::for_workload(workload_id);
    let bytes = ctx
        .intent_store
        .get(key.as_bytes())
        .await
        .map_err(|e| HydrateError::IntentRead(e.to_string()))?;
    let Some(b) = bytes else { return Ok((None, None, Vec::new(), Vec::new())) };
    let intent =
        WorkloadIntent::from_store_bytes(b.as_ref(), ctx.intent_redb_path, Some(key.as_str()))
            .map_err(|e| HydrateError::IntentRead(e.to_string()))?;
    // Project the live intent's probe descriptors (GAP-8) + declared Service
    // listeners (D14) at the hydrate-desired seam.
    let probe_descriptors = super::project_probe_descriptors(&intent);
    let declared_listeners = project_declared_listeners(&intent);
    match &intent {
        WorkloadIntent::Job(job) => {
            Ok((Some(job.clone()), None, probe_descriptors, declared_listeners))
        }
        WorkloadIntent::Service(svc) => {
            // Project Service onto a kind-agnostic Job shape — field-for-field
            // equivalent over (id, replicas, resources, driver).
            let job = Job {
                id: svc.id.clone(),
                replicas: svc.replicas,
                resources: svc.resources,
                driver: svc.driver.clone(),
            };
            let digest =
                intent.spec_digest().map_err(|e| HydrateError::IntentRead(e.to_string()))?;
            Ok((Some(job), Some(digest), probe_descriptors, declared_listeners))
        }
        WorkloadIntent::Schedule(_) => Ok((None, None, probe_descriptors, declared_listeners)),
    }
}

/// Read the persisted workload-kind discriminator at
/// `IntentKey::for_workload_kind`. Absent / unparseable bytes default to
/// `WorkloadKind::default()` (Service) per ADR-0047 §1 forward-compat.
async fn read_workload_kind(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<WorkloadKind, HydrateError> {
    let key = IntentKey::for_workload_kind(workload_id);
    let bytes = ctx
        .intent_store
        .get(key.as_bytes())
        .await
        .map_err(|e| HydrateError::IntentRead(e.to_string()))?;
    Ok(bytes
        .as_ref()
        .and_then(|b| b.first().copied())
        .map_or_else(WorkloadKind::default, WorkloadKind::from_discriminator_byte))
}

/// Read and decode the head of `workload_id`; `None` when the id was never
/// declared. An undecodable head REFUSES (intent is the SSOT, ADR-0048 §3).
pub(crate) async fn read_head(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<Option<WorkloadHead>, HydrateError> {
    let key = IntentKey::for_workload_head(workload_id);
    let Some(bytes) = ctx
        .intent_store
        .get(key.as_bytes())
        .await
        .map_err(|e| HydrateError::IntentRead(e.to_string()))?
    else {
        return Ok(None);
    };
    let head = rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
        .map_err(|e| HydrateError::IntentDecode(e.to_string()))?
        .into_latest()
        .map_err(|e| HydrateError::IntentDecode(e.to_string()))?;
    Ok(Some(head))
}

/// The deletion a `Deleting` head records: the request its deletion revision
/// carries and that revision's key hash. `None` for every other phase.
async fn read_deletion(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<Option<Deletion>, HydrateError> {
    let Some(head) = read_head(ctx, workload_id).await? else { return Ok(None) };
    read_deletion_of(ctx, workload_id, &head).await
}

/// [`read_deletion`] for a head the caller already read.
async fn read_deletion_of(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
    head: &WorkloadHead,
) -> Result<Option<Deletion>, HydrateError> {
    if !matches!(head.phase, LifecyclePhase::Deleting) {
        return Ok(None);
    }
    let key = IntentKey::for_workload_revision(workload_id, &head.revision);
    let bytes = ctx
        .intent_store
        .get(key.as_bytes())
        .await
        .map_err(|e| HydrateError::IntentRead(e.to_string()))?
        .ok_or_else(|| {
            HydrateError::IntentDecode(format!(
                "the deleting head names a missing row {}",
                key.as_str()
            ))
        })?;
    let revision = rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(&bytes)
        .map_err(|e| HydrateError::IntentDecode(e.to_string()))?
        .into_latest()
        .map_err(|e| HydrateError::IntentDecode(e.to_string()))?;
    let WorkloadRevisionBody::DeletionRequested { request, .. } = revision.body else {
        return Err(HydrateError::IntentDecode(format!(
            "the deleting head names a revision that is not a deletion request: {}",
            key.as_str()
        )));
    };
    Ok(Some(Deletion {
        request,
        revision: head.revision,
        volume: None,
        purge: DataplanePurge::Unread,
        addresses: AddressReport::Unread,
    }))
}

/// The deletion the `actual` projection carries: the request and revision
/// of [`read_deletion`] plus the pool's report of the volume the deletion
/// erases. The desired side leaves that report unread. `head` and `declared`
/// are the head and body the caller already read.
async fn read_deletion_with_volume(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
    head: Option<&WorkloadHead>,
    declared: Option<&Job>,
    service: &DeclaredService<'_>,
    allocations: &BTreeMap<AllocationId, AllocStatusRow>,
) -> Result<Option<Deletion>, HydrateError> {
    let Some(head) = head else { return Ok(None) };
    let Some(deletion) = read_deletion_of(ctx, workload_id, head).await? else {
        return Ok(None);
    };
    let volume =
        erased_volume_presence(ctx, workload_id, &deletion.request, declared, allocations).await?;
    let purge = dataplane_purge(ctx, service).await?;
    let addresses = held_addresses(ctx, workload_id, service).await?;
    Ok(Some(Deletion { volume, purge, addresses, ..deletion }))
}

/// Which of the workload's addresses are still held, read through the three
/// address read-ports. The frontend address `F` is read through its own port,
/// independently of the listener facts, so a boot that rebuilds `F` with no
/// facts still reads it held. Listener facts are keyed by a `ServiceId` derived
/// from the VIP, so they are read only while the VIP is assigned: the release
/// order frees the facts before the VIP.
async fn held_addresses(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
    service: &DeclaredService<'_>,
) -> Result<AddressReport, HydrateError> {
    let Some(digest) = service.digest else {
        return Ok(AddressReport::Read(HeldAddresses::default()));
    };
    let vip = ctx.service_vip_view.assigned_vip(digest).await;
    let mut listener_facts = false;
    if let Some(vip) = vip {
        for listener in service.listeners {
            let service_id =
                ServiceId::derive(&vip, listener.port, listener.protocol, "service-map");
            listener_facts |= ctx.listener_facts.fact_for(service_id).await.is_some();
        }
    }
    let frontend = MeshServiceName::new(&format!("{workload_id}.{}", MeshServiceName::SUFFIX))
        .is_ok_and(|name| ctx.frontend_addrs.frontend_of(&name).is_some());
    Ok(AddressReport::Read(HeldAddresses { listener_facts, frontend, vip: vip.is_some() }))
}

/// The declared Service the deletion purges: its spec digest (the VIP's key)
/// and listeners. A workload that is not a Service carries neither.
struct DeclaredService<'a> {
    digest: Option<&'a ContentHash>,
    listeners: &'a [Listener],
}

/// Whether the dataplane purge of the declared listeners landed: for each
/// listener, its `service_backends` row is absent or has no backends and
/// nothing is programmed for its frontend. A VIP that is no longer assigned
/// leaves no `ServiceId` to derive, so nothing remains to purge.
async fn dataplane_purge(
    ctx: &HydrationContext<'_>,
    service: &DeclaredService<'_>,
) -> Result<DataplanePurge, HydrateError> {
    let Some(digest) = service.digest else { return Ok(DataplanePurge::Landed) };
    let Some(vip) = ctx.service_vip_view.assigned_vip(digest).await else {
        return Ok(DataplanePurge::Landed);
    };
    for listener in service.listeners {
        let service_id = ServiceId::derive(&vip, listener.port, listener.protocol, "service-map");
        let rows = ctx
            .observation_store
            .service_backends_rows(&service_id)
            .await
            .map_err(|e| HydrateError::ObservationRead(e.to_string()))?;
        if rows.iter().any(|row| !row.backends.is_empty()) {
            return Ok(DataplanePurge::Held);
        }
        // A frontend that cannot be formed (a non-IPv4 VIP) is never programmed.
        let Ok(frontend) = ServiceFrontend::new(vip, listener.port, listener.protocol) else {
            continue;
        };
        let programmed = ctx
            .programmed_services
            .programmed_fingerprint(&frontend)
            .await
            .map_err(|e| HydrateError::DataplaneRead(e.to_string()))?;
        if programmed.is_some() {
            return Ok(DataplanePurge::Held);
        }
    }
    Ok(DataplanePurge::Landed)
}

/// The pool's report of the volume this deletion erases: `None` unless the
/// request erases volumes and the declared spec (the body, which stays through
/// `Deleting`) declares one, so the pool is asked only when it matters.
///
/// While any allocation is live the planner cannot act on the report, so the
/// pool is not consulted and the report stays `PoolUnavailable`: an unread
/// report never satisfies the stage.
async fn erased_volume_presence(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
    request: &DeletionRequest,
    declared: Option<&Job>,
    allocations: &BTreeMap<AllocationId, AllocStatusRow>,
) -> Result<Option<VolumePresence>, HydrateError> {
    if !request.volumes || !declared.is_some_and(declares_volume) {
        return Ok(None);
    }
    if allocations.values().any(|row| allocation_is_live(row.state)) {
        return Ok(Some(VolumePresence::PoolUnavailable));
    }
    let presence = ctx
        .volumes
        .presence(workload_id)
        .await
        .map_err(|e| HydrateError::VolumeRead(e.to_string()))?;
    Ok(Some(presence))
}

/// Whether the declared spec carries a `[vm.volume]`.
const fn declares_volume(job: &Job) -> bool {
    match &job.driver {
        WorkloadDriver::Vm(vm) => vm.volume.is_some(),
    }
}

/// Probe the canonical `workloads/<id>/stop` key; presence is the signal.
async fn stop_intent_present(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<bool, HydrateError> {
    let stop_key = IntentKey::for_workload_stop(workload_id);
    let stop_bytes = ctx
        .intent_store
        .get(stop_key.as_bytes())
        .await
        .map_err(|e| HydrateError::IntentRead(e.to_string()))?;
    Ok(stop_bytes.is_some())
}

/// Read the desired-run generation at `workloads/<id>/generation` (ADR-0073 §5).
/// Absent / corrupt / short rows decode to `0` per `TxnOp::decode_counter`.
async fn generation_value(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<u64, HydrateError> {
    let gen_key = IntentKey::for_workload_generation(workload_id);
    let gen_bytes = ctx
        .intent_store
        .get(gen_key.as_bytes())
        .await
        .map_err(|e| HydrateError::IntentRead(e.to_string()))?;
    Ok(TxnOp::decode_counter(gen_bytes.as_deref()))
}

/// Build the `desired` projection from the `IntentStore`.
async fn hydrate_workload_lifecycle_desired(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<WorkloadLifecycleState, HydrateError> {
    let (job, intent_digest, probe_descriptors, declared_listeners) =
        read_job(ctx, workload_id).await?;
    let deletion = read_deletion(ctx, workload_id).await?;
    // A Deleting workload is withdrawn for placement: nothing is placed or
    // restarted, whatever the body still holds.
    let job = if deletion.is_some() { None } else { job };
    let desired_to_stop = stop_intent_present(ctx, workload_id).await?;
    let generation = generation_value(ctx, workload_id).await?;
    let nodes = baseline_nodes_phase1(ctx.node_id);
    let workload_kind = read_workload_kind(ctx, workload_id).await?;
    let service_spec_digest =
        if workload_kind == WorkloadKind::Service { intent_digest } else { None };
    Ok(WorkloadLifecycleState {
        current_startup_probe: None,
        workload_id: workload_id.clone(),
        job,
        desired_to_stop,
        generation,
        nodes,
        allocations: BTreeMap::new(),
        workload_kind,
        service_spec_digest,
        probe_descriptors,
        declared_listeners,
        guest_attachments: unobserved_guest_attachments(),
        deletion,
    })
}

/// Build the `actual` projection from the `ObservationStore`. `job` /
/// `desired_to_stop` are unused on the actual side; `probe_descriptors` /
/// `declared_listeners` are empty (the desired side drives both action arms).
async fn hydrate_workload_lifecycle_actual(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<WorkloadLifecycleState, HydrateError> {
    let rows = ctx
        .observation_store
        .alloc_status_rows()
        .await
        .map_err(|e| HydrateError::ObservationRead(e.to_string()))?;
    // The head is read once and scopes the rows: rows below its allocation floor
    // belong to an earlier incarnation of the id. A workload with no head has no
    // incarnation, so it has no in-scope rows.
    let head = read_head(ctx, workload_id).await?;
    let in_scope: Vec<&AllocStatusRow> =
        head.as_ref().map_or_else(Vec::new, |head| in_scope_alloc_rows(head, workload_id, &rows));
    let allocations: BTreeMap<AllocationId, AllocStatusRow> =
        in_scope.into_iter().map(|row| (row.alloc_id.clone(), row.clone())).collect();
    let current_attempt = current_alloc(&allocations.values().collect::<Vec<_>>());
    let current_startup_probe = if let Some(row) = current_attempt
        .filter(|row| matches!(row.state, AllocState::Failed | AllocState::Terminated))
    {
        ctx.observation_store
            .list_probe_results_for_alloc(&row.alloc_id)
            .await
            .map_err(|e| HydrateError::ObservationRead(e.to_string()))?
            .into_iter()
            .filter(|probe| probe.role == ProbeRole::Startup && probe.probe_idx == ProbeIdx::new(0))
            .max_by_key(|probe| probe.run_seq)
            .map(|probe| probe.status)
    } else {
        None
    };
    let allocation_ids = allocations.keys().cloned().collect::<Vec<_>>();
    let guest_attachments = ctx.guest_attachments.observe(&allocation_ids);
    let nodes = baseline_nodes_phase1(ctx.node_id);
    let workload_kind = read_workload_kind(ctx, workload_id).await?;
    let (declared, intent_digest, _, declared_listeners) = read_job(ctx, workload_id).await?;
    let service_spec_digest =
        if workload_kind == WorkloadKind::Service { intent_digest } else { None };
    let service =
        DeclaredService { digest: service_spec_digest.as_ref(), listeners: &declared_listeners };
    let deletion = read_deletion_with_volume(
        ctx,
        workload_id,
        head.as_ref(),
        declared.as_ref(),
        &service,
        &allocations,
    )
    .await?;
    Ok(WorkloadLifecycleState {
        current_startup_probe,
        workload_id: workload_id.clone(),
        job: None,
        desired_to_stop: false,
        generation: 0,
        nodes,
        allocations,
        workload_kind,
        service_spec_digest,
        probe_descriptors: Vec::new(),
        declared_listeners: Vec::new(),
        guest_attachments,
        deletion,
    })
}

/// The desired projection has no allocation rows to request from the
/// guest-attachment read-port.
const fn unobserved_guest_attachments() -> GuestAttachmentObservation {
    GuestAttachmentObservation {
        occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
        leases: BTreeMap::new(),
    }
}

/// GAP-9 — name of the `ServiceLifecycleReconciler`.
///
/// Compile-time alias to
/// `<ServiceLifecycleReconciler as Reconciler>::NAME` — same anti-drift
/// renaming the reconciler's `NAME` const without updating this reference is
/// a compile error, not a silent handoff failure.
const SERVICE_LIFECYCLE_NAME: &str =
    <crate::service_lifecycle::ServiceLifecycleReconciler as Reconciler>::NAME;

/// ADR-0067 D5b — name of the `SvidLifecycle` reconciler.
///
/// Compile-time alias to `<SvidLifecycle as Reconciler>::NAME` — same
/// anti-drift discipline as [`SERVICE_LIFECYCLE_NAME`]: renaming the
/// reconciler's `NAME` const
/// without updating this reference is a compile error, not a silent
/// dead handoff (the failure mode D5b exists to prevent).
const SVID_LIFECYCLE_NAME: &str = <super::svid_lifecycle::SvidLifecycle as Reconciler>::NAME;

/// Predicate for the four allocation-mutating action variants.
///
/// These transitions add or remove a Running allocation or finalize an
/// allocation as failed, and therefore wake the ServiceLifecycle owner.
/// The wildcard arm covers `Noop`, `HttpCall`, `WriteServiceBackendRow`,
/// `DataplaneUpdateService`, `ReleaseServiceVip`, `EnqueueEvaluation` —
/// none of which change the alloc set.
const fn is_alloc_mutating_action(action: &Action) -> bool {
    matches!(
        action,
        Action::StartAllocation { .. }
            | Action::RestartAllocation { .. }
            | Action::StopAllocation { .. }
            | Action::FinalizeFailed { .. }
    )
}

impl WorkloadLifecycle {
    // The original reconcile body, factored out so the Service-VIP
    // release branch can wrap it without duplicating every branch's
    // return tuple. The inner method's contract is unchanged from the
    // pre-step-03-01 shape; the wrapper above is the only Service-arm
    // augmentation. Associated function (no `&self`) because the
    // reconcile logic is purely a function of `(desired, actual, view,
    // tick)` — the reconciler instance carries only the name newtype.
    #[allow(clippy::too_many_lines)]
    fn reconcile_inner(
        desired: &WorkloadLifecycleState,
        actual: &WorkloadLifecycleState,
        view: &WorkloadLifecycleView,
        tick: &TickContext,
    ) -> (Vec<Action>, WorkloadLifecycleView) {
        // Deleting: the pure teardown planner owns the workload; nothing is
        // placed, restarted or finalised, and the restart budget is untouched.
        if let Some(deletion) = desired.deletion.as_ref() {
            let facts = DeletionFacts::observe(actual);
            let planned = plan_teardown(&desired.workload_id, deletion, &facts);
            return pace_teardown(planned, view, tick);
        }
        // Per ADR-0021 + US-03 AC: handle Stop / Absent / Run branches.
        //
        // Stop: when a stop intent is recorded (`desired.desired_to_stop`)
        // AND a job spec exists, emit `Action::StopAllocation` for every
        // Running alloc. Allocs in any other state (Pending, Draining,
        // Terminated) require no action; the next tick's hydrate re-evaluates.
        // A stop intent against an absent job is a no-op (the second
        // `desired.job.is_some()` clause).
        //
        // Transitional-view-state contract (whitepaper §18 *Level-triggered
        // inside the reconciler* + `fix-stop-branch-backoff-pending` RCA):
        // when `stop_actions.is_empty()` the stop is complete — there is
        // nothing left for the runtime to do. Clearing
        // `last_failure_seen_at` is what tells this reconciler's
        // `next_evaluation_at` hook to stop returning a boundary;
        // without it, a Failed-mid-backoff alloc keeps a retry deadline
        // and the broker retains the key until the ceiling. `restart_counts`
        // is intentionally left intact: the hook only checks counts for entries that
        // exist in `last_failure_seen_at`, so clearing the
        // observation-timestamp map is sufficient — and the historical
        // record is preserved.
        if desired.desired_to_stop && desired.job.is_some() {
            // Per ADR-0037 §4: an operator-initiated stop is a
            // terminal moment. The reconciler stamps the
            // by-source onto every emitted StopAllocation — the
            // action shim writes the same value onto
            // AllocStatusRow.terminal AND echoes onto
            // LifecycleEvent.terminal in step 02-02.
            let operator_stop_terminal =
                Some(TerminalCondition::Stopped { by: StoppedBy::Operator });
            let stop_actions: Vec<Action> = actual
                .allocations
                .values()
                .filter(|row| row.state == AllocState::Running)
                .map(|row| Action::StopAllocation {
                    alloc_id: row.alloc_id.clone(),
                    terminal: operator_stop_terminal.clone(),
                })
                .collect();
            let mut next_view = view.clone();
            if stop_actions.is_empty() {
                next_view.last_failure_seen_at.clear();
            }
            return (stop_actions, next_view);
        }
        let Some(job) = desired.job.as_ref() else {
            // Absent: no desired job. The Stop branch above handles
            // explicit stops via `desired_to_stop`; the GC branch
            // here handles the case where the workload's intent has
            // been *withdrawn* entirely (hard-delete, multi-node
            // drain, crash-recovery surgery).
            //
            // GC branch (closes #148 per ADR-0037 Amendment
            // 2026-05-14): withdraw any non-terminal allocations by
            // stamping a system-GC terminal claim. Structural mirror
            // of the operator-Stop branch above (filter Running rows,
            // emit one StopAllocation per row, clear
            // `last_failure_seen_at` when no work remains).
            // `StoppedBy::SystemGc` is the load-bearing
            // discriminator: it lets the action shim, lifecycle
            // event consumers, and operator-facing surfaces
            // distinguish "the operator stopped this" from "the
            // system reaped this because no intent referenced it".
            //
            // Filter shape (architecture.md § 8 Open Q3): only Running rows
            // are stopped. A Pending row has no driver-side runtime to stop;
            // a Draining row is already being torn down by the worker. Same
            // shape as the operator-Stop branch above.
            //
            // Kind-agnostic: branches on `desired.job.is_none()`,
            // not on `desired.workload_kind`. An orphan-row scenario
            // can occur for any workload kind (architecture.md § 8
            // Open Q2).
            let gc_terminal = Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc });
            let stop_actions: Vec<Action> = actual
                .allocations
                .values()
                .filter(|row| row.state == AllocState::Running)
                .map(|row| Action::StopAllocation {
                    alloc_id: row.alloc_id.clone(),
                    terminal: gc_terminal.clone(),
                })
                .collect();
            let mut next_view = view.clone();
            if stop_actions.is_empty() {
                next_view.last_failure_seen_at.clear();
            }
            return (stop_actions, next_view);
        };
        // Run: a job is desired. The one start decision answers; the arms below
        // map its answer to actions (ADR-0336 H4).
        let allocs_vec: Vec<&AllocStatusRow> = actual.allocations.values().collect();
        match start_decision(
            desired.workload_kind,
            true,
            &allocs_vec,
            view,
            desired.generation,
            &actual.guest_attachments,
        ) {
            StartDecision::NoStart(withheld) => {
                Self::withheld_outcome(withheld, desired, actual, view)
            }
            // Capacity is the only thing in the way: emit nothing. A leased
            // predecessor's row-neutral reclaim is appended by the wrapper.
            StartDecision::BlockedOnlyByCapacity => (Vec::new(), view.clone()),
            StartDecision::Start(Launch::Restart(restart)) => {
                Self::restart_outcome(job, desired, &allocs_vec, view, tick, &restart)
            }
            StartDecision::Start(Launch::Fresh { .. }) => {
                Self::fresh_outcome(job, desired, actual, &allocs_vec, view)
            }
        }
    }

    /// Map a withheld start (the decision's `NoStart` answer) to the actions and View
    /// the reconciler owes it: a stop for a replaced instance, a Job's finalisation,
    /// a spent budget's terminal claim, or nothing.
    fn withheld_outcome(
        withheld: Withheld<'_>,
        desired: &WorkloadLifecycleState,
        actual: &WorkloadLifecycleState,
        view: &WorkloadLifecycleView,
    ) -> (Vec<Action>, WorkloadLifecycleView) {
        match withheld {
            Withheld::NothingOwed => (Vec::new(), view.clone()),
            // R1 (no replacement pending): converged, emit nothing. R2 (a replacement
            // pending, ADR-0073 § 5): end the current Running instance before the fresh
            // placement so the new instance is a genuine replacement. The R2 stop tick
            // never stamps `issued_generation`: stamping here would re-arm the veto
            // before the fresh instance exists.
            Withheld::Running { running, replacement_pending } => {
                let mut next_view = view.clone();
                next_view.last_failure_seen_at.remove(&running.alloc_id);
                if replacement_pending {
                    let action = Action::StopAllocation {
                        alloc_id: running.alloc_id.clone(),
                        terminal: Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
                    };
                    return (vec![action], next_view);
                }
                (Vec::new(), next_view)
            }

            // Job natural-exit handler (ADR-0037 Amendment 2026-05-10 / ADR-0047 §1):
            // a run-to-completion workload terminates on the first observed exit and
            // the reconciler emits `FinalizeFailed` with the typed terminal claim.
            // Idempotency guard: a row already carrying a Completed/Failed claim was
            // finalised on a prior tick; do not re-emit.
            Withheld::NaturalExit(terminal_alloc) => {
                let mut next_view = view.clone();
                next_view.last_failure_seen_at.remove(&terminal_alloc.alloc_id);
                if matches!(
                    terminal_alloc.terminal,
                    Some(TerminalCondition::Completed { .. } | TerminalCondition::Failed { .. })
                ) {
                    return (Vec::new(), next_view);
                }
                let action = Action::FinalizeFailed {
                    alloc_id: terminal_alloc.alloc_id.clone(),
                    terminal: Some(classify_natural_exit_terminal(terminal_alloc)),
                };
                (vec![action], next_view)
            }
            // The restart budget is spent. The spent budget is the count basis's: the
            // finalisation names it, never an abandoned row (RB-13).
            Withheld::BudgetSpent { basis: failed, attempts } => {
                // Idempotency guard: if the row already carries a
                // finalised terminal claim the reconciler has
                // already finalised this alloc on a prior tick —
                // do not re-emit. Without this guard the action
                // shim's level-triggered re-enqueue would emit
                // FinalizeFailed every tick forever once the alloc
                // reached ceiling. Per ADR-0087 D4 the guard
                // covers BOTH exhaustion terminals — the
                // crash-loop `BackoffExhausted` AND the
                // liveness-loop `ServiceFailed { LivenessProbeFailed }`.
                if matches!(
                    failed.terminal,
                    Some(
                        TerminalCondition::BackoffExhausted { .. }
                            | TerminalCondition::ServiceFailed {
                                reason: ServiceFailureReason::LivenessProbeFailed { .. }
                                    | ServiceFailureReason::EarlyExit { .. }
                                    | ServiceFailureReason::StartupProbeFailed { .. }
                            }
                    )
                ) {
                    return (Vec::new(), view.clone());
                }
                // Backoff exhausted — emit the synthetic
                // FinalizeFailed action carrying the typed
                // terminal claim per ADR-0037 §4. The action
                // shim consumes this in step 02-02 to write
                // AllocStatusRow.terminal AND echo onto
                // LifecycleEvent.terminal — both surfaces
                // populated from the same value at the same
                // dispatch site (drift is structurally
                // impossible). The reconciler is the single
                // source of every terminal claim.
                //
                // Per ADR-0087 D4 (Hard Constraint 1) the terminal
                // is CAUSE-AWARE: a liveness-killed alloc (its prior
                // observed row carries `Stopped { by: LivenessProbe }`)
                // finalises `ServiceFailed { LivenessProbeFailed }`
                // so an operator can distinguish it from a crash
                // loop, which finalises `BackoffExhausted`. Both
                // carry `attempts = restart_counts` (the restart
                // budget consumed, = CEILING here) — the liveness
                // terminal's `attempts` parallels
                // `BackoffExhausted`'s, never the liveness streak
                // (that would require reading ServiceLifecycle's
                // private View, the cross-read this ADR eliminates).
                let pre_startup_crash_exit_code = if desired.workload_kind == WorkloadKind::Service
                    && desired
                        .probe_descriptors
                        .iter()
                        .any(|descriptor| descriptor.role == ProbeRole::Startup)
                    && failed.state == AllocState::Failed
                    && !matches!(actual.current_startup_probe.as_ref(), Some(ProbeStatus::Pass))
                {
                    match failed.reason.as_ref() {
                        Some(TransitionReason::WorkloadCrashedImmediately {
                            exit_code, ..
                        }) => Some(*exit_code),
                        Some(TransitionReason::VmOutOfMemory { .. }) => Some(None),
                        _ => None,
                    }
                } else {
                    None
                };
                // D7's startup-probe give-up case is inserted between the
                // existing liveness case and this D6 crash classification.
                let terminal = if is_liveness_killed(failed) {
                    TerminalCondition::ServiceFailed {
                        reason: ServiceFailureReason::LivenessProbeFailed {
                            probe_idx: 0,
                            attempts,
                        },
                    }
                } else if is_startup_killed(failed) {
                    let last_fail = match actual.current_startup_probe.as_ref() {
                        Some(ProbeStatus::Fail { last_fail_reason }) => last_fail_reason.clone(),
                        _ => String::new(),
                    };
                    TerminalCondition::ServiceFailed {
                        reason: ServiceFailureReason::StartupProbeFailed {
                            probe_idx: 0,
                            last_fail,
                            attempts,
                        },
                    }
                } else if let Some(exit_code) = pre_startup_crash_exit_code {
                    TerminalCondition::ServiceFailed {
                        reason: ServiceFailureReason::EarlyExit { exit_code },
                    }
                } else {
                    TerminalCondition::BackoffExhausted { attempts }
                };
                let action = Action::FinalizeFailed {
                    alloc_id: failed.alloc_id.clone(),
                    terminal: Some(terminal),
                };
                (vec![action], view.clone())
            }
        }
    }

    /// The restart a `Start(Launch::Restart)` answer owes: backoff first, then the
    /// successor allocation and the View's count and generation bookkeeping.
    fn restart_outcome(
        job: &Job,
        desired: &WorkloadLifecycleState,
        allocs_vec: &[&AllocStatusRow],
        view: &WorkloadLifecycleView,
        tick: &TickContext,
        restart: &Restart<'_>,
    ) -> (Vec<Action>, WorkloadLifecycleView) {
        let Restart { failed, basis, attempts, replacement_pending: restart_pending } = *restart;
        let platform_reclaimed = basis.is_some_and(is_platform_reclaimed);

        // Persist-inputs read site (issue #141): recompute
        // the backoff deadline on every tick from the
        // persisted *inputs* (`last_failure_seen_at`,
        // `restart_counts`) against the current policy
        // (`backoff_for_attempt`). Mirrors the precedent at
        // `crates/overdrive-control-plane/src/worker/exit_observer.rs:291`
        // (`RETRY_BACKOFFS.get((attempts - 1) as usize)`).
        // A future operator-configurable per-job
        // `backoff_for_attempt` policy lands without a
        // schema migration — every persisted row picks up
        // the new policy on the next reconcile tick.
        if restart.backoff_deadline(view).is_some_and(|deadline| tick.now_unix < deadline) {
            // Backoff window not yet elapsed.
            return (Vec::new(), view.clone());
        }
        let Some(attempt) = next_allocation_attempt(allocs_vec, view) else {
            return (Vec::new(), view.clone());
        };
        let successor_alloc_id = mint_alloc_id(&job.id, attempt);
        let action = restart_allocation_action(job, desired, failed, successor_alloc_id.clone());
        let mut next_view = view.clone();
        next_view.issued_generation.insert(successor_alloc_id.clone(), desired.generation);
        // RB-13: no row ran → a fresh placement carrying 0 and no seen-at;
        // otherwise the basis row's count, plus one for a crash restart.
        match basis {
            None => {
                next_view.restart_counts.insert(successor_alloc_id, 0);
            }
            Some(basis_row) if restart_pending || platform_reclaimed => {
                next_view.restart_counts.insert(successor_alloc_id.clone(), attempts);
                if let Some(seen_at) = view.last_failure_seen_at.get(&basis_row.alloc_id) {
                    next_view.last_failure_seen_at.insert(successor_alloc_id, *seen_at);
                }
            }
            Some(_) => {
                next_view
                    .restart_counts
                    .insert(successor_alloc_id.clone(), attempts.saturating_add(1));
                // Persist-inputs write site (issue #141): record
                // the wall-clock observation timestamp of this
                // failure (`tick.now_unix`) — NOT the precomputed
                // deadline `tick.now + RESTART_BACKOFF_DURATION`,
                // which would lock in the policy-at-write-time and
                // break the "policy evolution is a no-op for the
                // schema" guarantee. The deadline is recomputed at
                // the read site on every tick from this seen_at +
                // `backoff_for_attempt(restart_count)`.
                next_view.last_failure_seen_at.insert(successor_alloc_id, tick.now_unix);
            }
        }
        (vec![action], next_view)
    }

    /// The fresh placement a `Start(Launch::Fresh)` answer owes, through the SSOT
    /// scheduler.
    fn fresh_outcome(
        job: &Job,
        desired: &WorkloadLifecycleState,
        actual: &WorkloadLifecycleState,
        allocs_vec: &[&AllocStatusRow],
        view: &WorkloadLifecycleView,
    ) -> (Vec<Action>, WorkloadLifecycleView) {
        // No Running, no failed-needs-restart → schedule a
        // fresh allocation via the SSOT scheduler (ADR-0074).
        // `schedule` takes an owned `&[AllocStatusRow]`; the
        // reconciler holds `allocs_vec: Vec<&AllocStatusRow>`, so
        // materialise a small owned slice (Phase-1 clone; the
        // running-alloc count is ≤1). The kind-agnostic `needed`
        // envelope is projected from the workload as
        // `&job.resources`.
        let owned_allocs: Vec<AllocStatusRow> = allocs_vec.iter().map(|r| (*r).clone()).collect();
        let placement = overdrive_core::scheduler::schedule(
            &desired.nodes,
            &job.resources,
            &owned_allocs,
            actual.guest_attachments.occupancy,
        );
        placement.map_or_else(
            |_placement_error| {
                // Placement miss — behaviour-preserving per
                // ADR-0074 §3: both `PlacementError::NoCapacity`
                // and `NoHealthyNode` map to the prior
                // no-action-on-miss branch. Emit no action; the
                // Pending row remains in obs (the renderer
                // surfaces the reason at render time). Backoff is
                // irrelevant here (nothing to back off from). The
                // richer `NoCapacity{needed, max_free}`
                // diagnostics are available at the SSOT but are
                // deliberately NOT surfaced into the reconciler's
                // action output by this ADR (out of scope).
                (Vec::new(), view.clone())
            },
            |node_id| {
                let Some(attempt) = next_allocation_attempt(allocs_vec, view) else {
                    return (Vec::new(), view.clone());
                };
                let alloc_id = mint_alloc_id(&job.id, attempt);
                let identity = SpiffeId::for_workload(&job.id);
                // Per ADR-0031 §5 + Amendment 1 + ADR-0083 § D3
                // (GH #42, step 01-08): the Start action carries
                // the operator-declared driver payload projected
                // from the tagged-enum `WorkloadDriver` field on
                // `Job`, preserving the driver kind. No more
                // literal `/bin/sleep` / `["60"]`.
                let driver = match &job.driver {
                    WorkloadDriver::Vm(vm) => DriverPayload::Vm(vm.to_payload(&job.id)),
                };
                let action = Action::StartAllocation {
                    alloc_id: alloc_id.clone(),
                    workload_id: job.id.clone(),
                    node_id,
                    spec: AllocationSpec {
                        alloc: alloc_id.clone(),
                        identity,
                        driver,
                        resources: job.resources,
                        // Per ADR-0054 §3 + GAP-8 close-out:
                        // projected from the live intent at
                        // hydrate-desired time. Job-kind = empty
                        // vec; Service-kind = startup → readiness
                        // → liveness in canonical order. See
                        // `WorkloadLifecycleState::probe_descriptors`.
                        probe_descriptors: desired.probe_descriptors.clone(),
                        // D14: declared Service listeners, projected at hydrate-desired
                        // time — same clone-from-desired shape as
                        // `probe_descriptors`. See the RestartAllocation
                        // spec above.
                        declared_listeners: desired.declared_listeners.clone(),
                        // Netns/veth/addr-agnostic reconciler (JOIN-2 +
                        // D-A1) — see the RestartAllocation spec above.
                        transport: None,
                    },
                    kind: desired.workload_kind,
                };
                // backend-instance-replacement step 01-02
                // (ADR-0073 § 5, R3/R4): a placement tick stamps (the
                // restart arm stamps its successor the same way; the
                // R2 stop tick never stamps). When `restart_pending`
                // (this fresh placement is satisfying a pending
                // generation), record `issued_generation[fresh] =
                // desired.generation` — NOT `observed + 1`. The
                // `= desired` stamp is what makes N pre-placement
                // restarts coalesce into ONE placement
                // (S-BIR-COALESCE-PLACE): two bumps to
                // `desired = 2` over `observed = 0` place once and
                // stamp `observed = 2`, so the next tick sees
                // `observed == desired` and does not re-place
                // (S-BIR-COALESCE-NO-REPLAY). When NOT
                // `restart_pending` (an ordinary first placement /
                // resubmit-after-GC), `issued_generation` is left
                // unchanged.
                let mut next_view = view.clone();
                next_view.restart_counts.insert(alloc_id.clone(), 0);
                next_view.issued_generation.insert(alloc_id, desired.generation);
                (vec![action], next_view)
            },
        )
    }
}

/// Mint a deterministic [`AllocationId`] for a workload and checked attempt
/// suffix. The caller selects `attempt` above every parseable accepted-row and
/// issued-View suffix; this helper only projects that selected number into the
/// existing allocation-id grammar.
fn mint_alloc_id(workload_id: &WorkloadId, attempt: u32) -> AllocationId {
    let raw = format!("alloc-{}-{}", workload_id.as_str(), attempt);
    #[allow(clippy::expect_used)]
    AllocationId::new(&raw).expect("derived alloc id format is valid")
}

/// Select the checked successor attempt above every accepted allocation row
/// and every durably reserved allocation key in the workload View.
fn next_allocation_attempt(
    allocs: &[&AllocStatusRow],
    view: &WorkloadLifecycleView,
) -> Option<u32> {
    let greatest = allocs
        .iter()
        .filter_map(|row| row.alloc_id.attempt_index())
        .chain(view.restart_counts.keys().filter_map(AllocationId::attempt_index))
        .max();
    greatest.map_or(Some(0), |attempt| attempt.checked_add(1))
}

/// The workload's **current** instance — the row with the
/// numerically-highest [`mint_alloc_id`] attempt suffix
/// (`alloc-<workload>-<N>`). This is the most-recently-placed instance;
/// every superseded prior generation has a strictly lower suffix.
/// Returns `None` for an empty alloc set.
///
/// **Determination is the NUMERIC max of the parsed `<N>` suffix — NOT
/// the `BTreeMap`/`.values()` iteration order, which is LEXICAL on the
/// raw `AllocationId` string** (`alloc-payments-10` sorts BEFORE
/// `alloc-payments-2`), so "last in iteration" is WRONG once the attempt
/// index reaches double digits (backend-instance-replacement step 01-02,
/// ADR-0073 § 5 / DDD-13). A row whose suffix fails to parse
/// ([`AllocationId::attempt_index`] → `None`) is excluded (never the current instance
/// when a parseable row exists).
///
/// Needs no new per-row field (no `generation` on `AllocStatusRow` ⇒ no
/// ADR-0048 envelope bump).
///
/// Public (RESTART-SSOT) so a caller of `restart_status_for_alloc` selects the
/// failed allocation with the reconciler's own rule; one definition, no copy.
pub fn current_alloc<'a>(allocs: &[&'a AllocStatusRow]) -> Option<&'a AllocStatusRow> {
    allocs
        .iter()
        .filter_map(|row| row.alloc_id.attempt_index().map(|attempt| (attempt, *row)))
        .max_by_key(|(attempt, _)| *attempt)
        .map(|(_, row)| row)
}

/// The count basis (ADR-0355, RB-13): the newest row that ran, i.e.
/// [`current_alloc`] over the rows for which
/// [`overdrive_core::transition_reason::is_launch_abandoned`] is false.
///
/// `None` when no row ran (no rows, or every row is an abandoned launch).
/// It names no reason itself; `current_alloc` is unchanged and still returns
/// the newest row, abandoned or not.
pub fn last_ran_alloc<'a>(allocs: &[&'a AllocStatusRow]) -> Option<&'a AllocStatusRow> {
    let ran: Vec<&'a AllocStatusRow> =
        allocs.iter().copied().filter(|row| !is_launch_abandoned(row)).collect();
    current_alloc(&ran)
}

/// service-vip-allocator step 03-01 — pure helper for the Service-arm
/// release-emission gate.
///
/// Returns `Some((action, digest))` when:
///
/// 1. `desired.workload_kind == WorkloadKind::Service`, AND
/// 2. `desired.service_spec_digest` is `Some(digest)`, AND
/// 3. `digest` is NOT already present in `view.released_for_deletion`,
///    AND
/// 4. the workload's intent is **withdrawn** — `desired.job.is_none()`
///    (logical-workload deletion).
///
/// Returns `None` otherwise — i.e. for non-Service kinds, when the
/// digest is absent (the runtime hydrator has not populated it), when
/// the workload's intent is still declared (`desired.job.is_some()` —
/// a stopped-or-crashed-but-still-declared Service RETAINS its VIP), or
/// when the digest is already recorded as released.
///
/// **Withhold-not-release** per ADR-0049 (amendment 2026-06-28, D1):
/// the VIP is an identity bound to the DECLARED workload and is released
/// only on intent withdrawal, symmetric with the dial-by-name frontend
/// `F` (ADR-0072 `FrontendAddrAllocator::release` = deletion-only). The
/// gate keys on `desired.job.is_none()` — the same signal the Absent/GC
/// branch in `reconcile_inner` uses — NOT on a terminal alloc,
/// `desired_to_stop`, or any GC/terminal stamp. (Superseded the original
/// release-on-terminal gate; § 6 / amendment 2026-05-15.)
///
/// The caller (the `WorkloadLifecycle::reconcile` wrapper) appends the
/// returned action to the inner reconcile's action list and stamps the
/// returned digest onto `next_view.released_for_deletion` so the next
/// tick short-circuits. Per `.claude/rules/development.md` § "Persist
/// inputs, not derived state".
fn service_vip_release_emission(
    desired: &WorkloadLifecycleState,
    view: &WorkloadLifecycleView,
) -> Option<(Action, overdrive_core::id::ContentHash)> {
    if desired.workload_kind != WorkloadKind::Service {
        return None;
    }
    let digest = desired.service_spec_digest?;
    if view.released_for_deletion.contains(&digest) {
        return None;
    }
    // ADR-0049 (amendment 2026-06-28, D1) — withhold-not-release. The
    // VIP is an identity bound to the DECLARED workload; release it only
    // when the workload's intent is withdrawn (logical-workload
    // deletion), detected as `desired.job.is_none()` — the same signal
    // the reconciler's Absent/GC branch (`reconcile_inner`,
    // `match desired.job.as_ref() { None => … }`) keys on. A
    // stopped-or-crashed-but-still-declared Service (`desired.job.is_some()`)
    // RETAINS its VIP, symmetric with the dial-by-name frontend `F`
    // (ADR-0072: `FrontendAddrAllocator::release` = deletion-only).
    //
    // MUST NOT key on `desired_to_stop`, `is_operator_stopped`,
    // `row.terminal`, or the GC terminal stamp — those all fire on
    // stop-while-declared, the exact case that must now retain the VIP.
    // A stop intent (`POST /v1/workloads/{id}/stop`) retains the spec key, so
    // under a stop `desired.job` stays `Some(_)`.
    if desired.job.is_some() {
        return None;
    }
    let target = format!("workload-lifecycle/{}", desired.workload_id.as_str());
    let correlation = CorrelationKey::derive(&target, &digest, "release-service-vip");
    Some((Action::ReleaseServiceVip { spec_digest: digest, correlation }, digest))
}

/// True iff the alloc row carries a terminal Operator-stop record.
///
/// Two writers produce operator-stop rows with different field shapes:
///
/// - **Exit observer** (direct observation): writes
///   `reason: Stopped { by: Operator }`, `terminal: None`.
/// - **Action shim** (ADR-0037 §4 SSOT): writes
///   `reason: Stopped { by: Reconciler }`,
///   `terminal: Stopped { by: Operator }`.
///
/// The function checks BOTH `terminal` (the ADR-0037 §4 SSOT) and
/// `reason` (the exit-observer path) so that operator-stop rows from
/// either writer are recognised. See GH #149 for the regression that
/// motivated the dual check.
///
/// **Narrow semantics — load-bearing.** This predicate matches
/// `StoppedBy::Operator` only and is used by the Run-branch's
/// short-circuit: an Operator-stopped row preserves a stronger
/// contract than the broader intentional-stop class. Operator stop
/// overrides re-submit (the operator's intent outranks the new
/// submit), so the Run branch returns no actions even when desired
/// intent is present. Use [`is_intentionally_stopped`] for restart /
/// natural-exit / placement-candidacy decisions where `Operator` and
/// `SystemGc` share the "don't restart, don't finalize" semantics.
fn is_operator_stopped(row: &AllocStatusRow) -> bool {
    row.state == AllocState::Terminated
        && (matches!(
            row.terminal,
            Some(overdrive_core::transition_reason::TerminalCondition::Stopped {
                by: overdrive_core::transition_reason::StoppedBy::Operator
            })
        ) || matches!(
            row.reason,
            Some(overdrive_core::transition_reason::TransitionReason::Stopped {
                by: overdrive_core::transition_reason::StoppedBy::Operator
            })
        ))
}

/// True iff the row is a finished Job row (ADR-0335 item 3, H1, H3): kind
/// `Job` and either a terminal claim or an operator stop, whichever writer
/// recorded it (the stop path writes `terminal`, the exit observer only the
/// `reason`). The one definition shared by [`allocation_attempt_transition`]
/// and [`generation_replacement_pending`], so the shim's fence and the
/// restart rule agree on every row.
fn is_finished_job(row: &AllocStatusRow) -> bool {
    row.kind == WorkloadKind::Job && (row.terminal.is_some() || is_operator_stopped(row))
}

/// True iff the alloc row carries a terminal *intentional-stop class*
/// record — `state == Terminated` AND its `terminal` OR `reason`
/// carries `Stopped { by: ∈ {Operator, SystemGc} }`.
///
/// **Asymmetry vs [`is_operator_stopped`] — load-bearing.** This
/// predicate is the broader query covering both intentional-stop
/// sources; [`is_operator_stopped`] is the narrower Operator-only
/// query.
fn is_intentionally_stopped(row: &AllocStatusRow) -> bool {
    row.state == AllocState::Terminated
        && (matches!(
            row.terminal,
            Some(overdrive_core::transition_reason::TerminalCondition::Stopped {
                by: overdrive_core::transition_reason::StoppedBy::Operator
                    | overdrive_core::transition_reason::StoppedBy::SystemGc
            })
        ) || matches!(
            row.reason,
            Some(overdrive_core::transition_reason::TransitionReason::Stopped {
                by: overdrive_core::transition_reason::StoppedBy::Operator
                    | overdrive_core::transition_reason::StoppedBy::SystemGc
            })
        ))
}

/// True iff this terminal row was ended by a liveness probe (ADR-0087
/// D3/D4): the `ServiceLifecycle` reconciler detected a liveness
/// threshold breach and emitted `StopAllocation { terminal: Stopped {
/// by: LivenessProbe } }`. `WorkloadLifecycle` reads this to make the
/// ceiling-exhaustion terminal cause-aware — a liveness loop finalises
/// `ServiceFailed { LivenessProbeFailed }`, a crash loop
/// `BackoffExhausted`.
///
/// Dual-field by construction — mirrors [`is_platform_reclaimed`]
/// exactly (reads BOTH `terminal` and `reason`). Under the current
/// `StopAllocation` shim path the cause fires via the `terminal` branch
/// (the shim hardcodes `reason = Reconciler`, ADR-0087 D3 step 2); the
/// `reason` branch is DEFENSIVE (matches `is_platform_reclaimed`'s shape
/// and would catch a future direct-observer writer), not a live path
/// today.
fn is_liveness_killed(row: &AllocStatusRow) -> bool {
    row.state == AllocState::Terminated
        && (matches!(
            row.terminal,
            Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe })
        ) || matches!(
            row.reason,
            Some(TransitionReason::Stopped { by: StoppedBy::LivenessProbe })
        ))
}

/// True iff the final attempt's terminal disposition records a startup-probe
/// stop. The restart authority reads this durable cause when the budget is
/// spent.
fn is_startup_killed(row: &AllocStatusRow) -> bool {
    row.state == AllocState::Terminated
        && matches!(row.terminal, Some(TerminalCondition::Stopped { by: StoppedBy::StartupProbe }))
}

/// Build a predecessor-to-fresh-successor restart action. Keeping action
/// construction in one place prevents the replacement path from drifting on
/// driver payload, probes, ports, or runtime-injected network fields.
fn restart_allocation_action(
    job: &Job,
    desired: &WorkloadLifecycleState,
    predecessor: &AllocStatusRow,
    successor_alloc_id: AllocationId,
) -> Action {
    let identity = SpiffeId::for_workload(&job.id);
    let driver = match &job.driver {
        WorkloadDriver::Vm(vm) => DriverPayload::Vm(vm.to_payload(&job.id)),
    };
    Action::RestartAllocation {
        alloc_id: predecessor.alloc_id.clone(),
        spec: AllocationSpec {
            alloc: successor_alloc_id,
            identity,
            driver,
            resources: job.resources,
            probe_descriptors: desired.probe_descriptors.clone(),
            declared_listeners: desired.declared_listeners.clone(),
            transport: None,
        },
        kind: desired.workload_kind,
    }
}

/// Whether the committed generation still has no observed successor (ADR-0335).
///
/// True iff `ran` is `Some(row)`, `row` is not a finished Job row
/// (`is_finished_job`, H1, H3), and
/// `view.issued_generation[row.alloc_id]` (absent reads `0`) is less than
/// `desired_generation`. With no row it is false. It is the only definition of
/// `restart_pending`. Callers pass `ran`, the count basis ([`last_ran_alloc`]):
/// an abandoned row ran nothing and handles no generation.
#[must_use]
pub fn generation_replacement_pending(
    view: &WorkloadLifecycleView,
    desired_generation: u64,
    ran: Option<&AllocStatusRow>,
) -> bool {
    ran.is_some_and(|row| {
        let issued = view.issued_generation.get(&row.alloc_id).copied().unwrap_or(0);
        !is_finished_job(row) && issued < desired_generation
    })
}

/// Whether this workload's start is blocked only by guest-network capacity
/// (ADR-0336): the one predicate `overdrive workload describe` reads.
///
/// True iff [`start_decision`], the one decision `WorkloadLifecycle::reconcile`
/// also maps to its actions, answers [`StartDecision::BlockedOnlyByCapacity`].
/// The arms are in `feature-delta.md` § "Operator surface: a workload waiting
/// for capacity".
#[must_use]
pub fn start_blocked_only_by_capacity(
    kind: WorkloadKind,
    run_desired: bool,
    rows: &[&AllocStatusRow],
    view: &WorkloadLifecycleView,
    desired_generation: u64,
    observation: &GuestAttachmentObservation,
) -> bool {
    matches!(
        start_decision(kind, run_desired, rows, view, desired_generation, observation),
        StartDecision::BlockedOnlyByCapacity
    )
}

/// Why a workload is not started, and what the reconciler owes it instead.
#[derive(Clone, Copy)]
enum Withheld<'a> {
    /// The reconciler owes nothing: the workload is not to run, a Job's durable
    /// terminal claim fences its attempt, the current row is being torn down, an
    /// operator stop stands, or the node is at the cap but this is not a wait (the
    /// kind never starts, the current row holds a lease the row-neutral reclaim pass
    /// owns, or its launch is in flight).
    NothingOwed,
    /// An active row is `Running`; with a replacement pending it is stopped first.
    Running { running: &'a AllocStatusRow, replacement_pending: bool },
    /// A Job's active row exited on its own: finalise it, never start.
    NaturalExit(&'a AllocStatusRow),
    /// The restart budget of the count basis is spent: finalise it.
    BudgetSpent { basis: &'a AllocStatusRow, attempts: u32 },
}

/// A successor for the current row after a failure.
struct Restart<'a> {
    failed: &'a AllocStatusRow,
    /// The count basis ([`last_ran_alloc`]).
    basis: Option<&'a AllocStatusRow>,
    attempts: u32,
    replacement_pending: bool,
}

impl Restart<'_> {
    /// The instant the restart backoff elapses, recomputed from the persisted inputs
    /// (`last_failure_seen_at`, the attempt count) against the live policy. `None`
    /// when no backoff stands: a pending generation lifts it at once, and a basis
    /// with no recorded failure has nothing to wait out.
    fn backoff_deadline(&self, view: &WorkloadLifecycleView) -> Option<UnixInstant> {
        if self.replacement_pending {
            return None;
        }
        let seen_at = view.last_failure_seen_at.get(&self.basis?.alloc_id)?;
        Some(restart_retry_deadline(*seen_at, self.attempts))
    }
}

/// What a start places.
enum Launch<'a> {
    Restart(Restart<'a>),
    /// A fresh placement; `current` is the newest row, if any.
    Fresh {
        current: Option<&'a AllocStatusRow>,
    },
}

/// The one pure start decision (ADR-0336, H4).
enum StartDecision<'a> {
    NoStart(Withheld<'a>),
    Start(Launch<'a>),
    BlockedOnlyByCapacity,
}

/// The reconciler's start rules, in its order, over one workload's rows. The
/// pending read, the restart count and the operator-stop veto read the count
/// basis `ran` ([`last_ran_alloc`]); the class dispatch reads `current`, the
/// newest row, abandoned or not. Capacity is not considered here.
fn start_rules<'a>(
    kind: WorkloadKind,
    run_desired: bool,
    rows: &[&'a AllocStatusRow],
    view: &WorkloadLifecycleView,
    desired_generation: u64,
) -> Result<Launch<'a>, Withheld<'a>> {
    if !run_desired {
        return Err(Withheld::NothingOwed);
    }
    let ran = last_ran_alloc(rows);
    let replacement_pending = generation_replacement_pending(view, desired_generation, ran);
    if job_attempt_fenced(kind, ran) {
        return Err(Withheld::NothingOwed);
    }
    // Intentional-stop rows (Operator or SystemGc) are not active: a re-submit after GC
    // places afresh rather than restarting or finalising the GC'd row.
    let active: Vec<&'a AllocStatusRow> =
        rows.iter().copied().filter(|row| !is_intentionally_stopped(row)).collect();
    if let Some(running) = active.iter().copied().find(|row| row.state == AllocState::Running) {
        return Err(Withheld::Running { running, replacement_pending });
    }
    let current = current_alloc(rows);
    if current.is_some_and(|row| row.state == AllocState::Draining) {
        return Err(Withheld::NothingOwed);
    }
    // Operator stop outranks a re-submit unless a newer generation is pending. Read on
    // the count basis: a stop from a superseded generation is history, not intent.
    if operator_stop_vetoes(ran, replacement_pending) {
        return Err(Withheld::NothingOwed);
    }
    if kind == WorkloadKind::Job
        && let Some(exited) = active.iter().copied().find(|row| is_natural_exit(row))
    {
        return Err(Withheld::NaturalExit(exited));
    }
    let Some(failed) = current.filter(|row| is_restart_candidate(row, replacement_pending)) else {
        return Ok(Launch::Fresh { current });
    };
    let attempts = basis_attempts(view, ran);
    if restart_decision(attempts, ran.is_some_and(is_platform_reclaimed), replacement_pending) {
        return Ok(Launch::Restart(Restart { failed, basis: ran, attempts, replacement_pending }));
    }
    let basis = ran.unwrap_or_else(|| unreachable!("a spent restart budget implies a count basis"));
    Err(Withheld::BudgetSpent { basis, attempts })
}

/// The one pure start decision: [`start_rules`] with the node's guest-network
/// capacity applied to a start. `WorkloadLifecycle::reconcile` maps the answer to
/// actions and [`start_blocked_only_by_capacity`] is the answer
/// [`StartDecision::BlockedOnlyByCapacity`], so the two cannot disagree.
fn start_decision<'a>(
    kind: WorkloadKind,
    run_desired: bool,
    rows: &[&'a AllocStatusRow],
    view: &WorkloadLifecycleView,
    desired_generation: u64,
    observation: &GuestAttachmentObservation,
) -> StartDecision<'a> {
    let launch = match start_rules(kind, run_desired, rows, view, desired_generation) {
        Err(withheld) => return StartDecision::NoStart(withheld),
        Ok(launch) => launch,
    };
    if !observation.occupancy.at_cap() {
        return StartDecision::Start(launch);
    }
    let kind_starts = match kind {
        WorkloadKind::Service | WorkloadKind::Job => true,
        WorkloadKind::Schedule => false,
    };
    let (current, launch_in_flight) = match &launch {
        Launch::Restart(restart) => (Some(restart.failed), false),
        // A fresh placement over a live row that is not an intentional stop (any
        // non-stopped row) is not restarted, so it is no wait.
        Launch::Fresh { current } => {
            (*current, current.is_some_and(|row| !is_intentionally_stopped(row)))
        }
    };
    let holds_lease = current.is_some_and(|row| observation.leases.contains_key(&row.alloc_id));
    if kind_starts && !holds_lease && !launch_in_flight {
        return StartDecision::BlockedOnlyByCapacity;
    }
    StartDecision::NoStart(Withheld::NothingOwed)
}

/// True iff a Job's attempt is fenced by a durable `Completed` or `Failed` claim on
/// its count basis `ran`: a late row cannot reopen it, and only a generation
/// advance authorises a fresh attempt. Platform reclamation carries no terminal
/// claim, so it is never fenced.
fn job_attempt_fenced(kind: WorkloadKind, ran: Option<&AllocStatusRow>) -> bool {
    kind == WorkloadKind::Job
        && ran.is_some_and(|row| {
            matches!(
                row.terminal,
                Some(TerminalCondition::Completed { .. } | TerminalCondition::Failed { .. })
            )
        })
}

/// True iff the operator-stop veto stands: the newest row that ran ([`last_ran_alloc`])
/// is an operator stop and no newer generation is pending. The one definition read by
/// [`start_rules`] and [`restart_after_failure`], so the two agree.
fn operator_stop_vetoes(ran: Option<&AllocStatusRow>, replacement_pending: bool) -> bool {
    !replacement_pending && ran.is_some_and(is_operator_stopped)
}

/// True iff `row`, the current allocation, is a candidate for a successor: restartable,
/// or an operator stop a pending generation lifts.
fn is_restart_candidate(row: &AllocStatusRow, replacement_pending: bool) -> bool {
    is_restartable(row) || replacement_pending && is_operator_stopped(row)
}

/// Whether `WorkloadLifecycle` places a successor (`RestartAllocation`) for
/// the current allocation of a workload of kind `kind` (RESTART-SSOT, GH #324;
/// RB-14, H4).
///
/// `true` exactly when [`start_rules`], the start decision before capacity is
/// applied, answers a restart over `rows`, `view` and `desired_generation`:
/// one `WorkloadLifecycle::reconcile` over the same inputs, past the backoff
/// deadline and with a free guest-network slot, emits
/// `RestartAllocation { alloc_id: current_alloc(rows).alloc_id, .. }`. `false`
/// for every other answer: no row, a workload not to run (`run_desired` is
/// `desired.job.is_some() && !desired.desired_to_stop`), a fenced or
/// natural-exit Job, a `Running` or `Draining` row, a standing operator-stop
/// veto, a spent budget, and a fresh placement. Capacity is not consulted: the
/// answer is the restart intent, whether or not the pool is at its cap.
///
/// The count basis, the restart count, the pending generation and the
/// operator-stop veto are all derived inside the shared decision from `rows` and
/// `view`, so no caller can pass a basis that disagrees with `reconcile`.
#[must_use]
pub fn restart_after_failure(
    kind: WorkloadKind,
    run_desired: bool,
    rows: &[&AllocStatusRow],
    view: &WorkloadLifecycleView,
    desired_generation: u64,
) -> bool {
    matches!(start_rules(kind, run_desired, rows, view, desired_generation), Ok(Launch::Restart(_)))
}

/// True iff the alloc row is a candidate for a `RestartAllocation`
/// action — i.e. it sits in a restartable terminal state AND is NOT
/// part of the intentional-stop class (Operator OR SystemGc).
fn is_restartable(row: &AllocStatusRow) -> bool {
    let restartable_state =
        matches!(row.state, AllocState::Terminated | AllocState::Draining | AllocState::Failed);
    restartable_state && !is_intentionally_stopped(row)
}

/// True iff the alloc row represents a *natural exit* the Job-kind
/// reconciler should finalize on.
fn is_natural_exit(row: &AllocStatusRow) -> bool {
    // Collapsed onto `AllocState::is_terminal` per ADR-0078 § D1: the
    // terminal-bucket predicate lives on the enum that owns it, so this
    // site and `CrashFacts::advance` cannot drift. `is_restartable`'s
    // predicate is deliberately NOT collapsed — it is a different,
    // wider set (`Terminated | Draining | Failed`).
    //
    // `&& !is_platform_reclaimed(row)` (brief.md §104/§105a.10, S-VM-26)
    // — the ONLY predicate this design's binding-sites table changes.
    // Without this clause a reclaimed Job-kind row (the workload's intent
    // still stands; the platform owes a replacement, DD-1) matched this
    // predicate and the Job finalise branch fabricated
    // `TerminalCondition::Failed { exit_code: Some(0) }` on a workload
    // that never exited. Excluding it here leaves the row to the restart
    // path (`is_restartable` matches a platform-reclaimed row: its
    // `state == Terminated` and it is not `is_intentionally_stopped`), so
    // the allocation is genuinely re-driven rather than finalised.
    //
    // A launch that ended before it ran did not exit, so a Job whose launch
    // never ran is relaunched, not finalised `Failed { exit_code: Some(0) }`
    // (ADR-0355).
    row.state.is_terminal()
        && !is_intentionally_stopped(row)
        && !is_platform_reclaimed(row)
        && !is_launch_abandoned(row)
}

/// Classify a natural-exit alloc row into the typed
/// `TerminalCondition::Completed` / `TerminalCondition::Failed`
/// variant per ADR-0037 Amendment 2026-05-10.
fn classify_natural_exit_terminal(row: &AllocStatusRow) -> TerminalCondition {
    if let Some(TransitionReason::VmGuestExitUnreported { vmm_exit_code, .. }) = row.reason {
        return TerminalCondition::Failed { exit_code: vmm_exit_code };
    }
    // No workload outcome exists for these two: the guest's chosen status and
    // the cgroup kill are not a Job's exit code, and neither falls through to
    // the fabricated `Some(0)`.
    if matches!(
        row.reason,
        Some(
            TransitionReason::VmGuestExitedBeforeCommand { .. }
                | TransitionReason::VmOutOfMemory { .. }
        )
    ) {
        return TerminalCondition::Failed { exit_code: None };
    }
    if row.state == AllocState::Terminated
        && matches!(row.reason, Some(TransitionReason::Stopped { by: StoppedBy::Process }))
    {
        return TerminalCondition::Completed { exit_code: 0 };
    }
    if let Some(TransitionReason::WorkloadCrashedImmediately { exit_code, .. }) = row.reason {
        return TerminalCondition::Failed { exit_code };
    }
    TerminalCondition::Failed { exit_code: Some(0) }
}

#[cfg(test)]
mod guest_exit_unreported_tests {
    #![allow(clippy::doc_markdown)]

    use proptest::prelude::*;

    use overdrive_core::aggregate::WorkloadKind;
    use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
    use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
    use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};

    use super::{
        AllocationAttemptEvent, AllocationAttemptTransition, allocation_attempt_transition,
        classify_natural_exit_terminal, is_natural_exit,
    };

    fn row(state: AllocState, reason: TransitionReason) -> AllocStatusRow {
        AllocStatusRow {
            alloc_id: AllocationId::new("alloc-guest-pre-ready-0").expect("valid allocation"),
            workload_id: WorkloadId::new("guest-pre-ready").expect("valid workload"),
            node_id: NodeId::new("local").expect("valid node"),
            state,
            updated_at: LogicalTimestamp {
                counter: 1,
                writer: NodeId::new("local").expect("valid node"),
            },
            reason: Some(reason),
            detail: None,
            terminal: None,
            stderr_tail: None,
            kind: WorkloadKind::Job,
            listeners: Vec::new(),
            started_at: None,
            workload_addr: None,
            last_terminated: None,
            restart_count: 0,
        }
    }

    proptest! {
        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn every_unreported_pre_ready_vmm_exit_maps_to_failed_without_restart(
            exit_code in proptest::option::of(any::<i32>()),
            signal in proptest::option::of(any::<u8>()),
        ) {
            let alloc = row(
                AllocState::Failed,
                TransitionReason::VmGuestExitUnreported {
                    vmm_exit_code: exit_code,
                    vmm_signal: signal,
                },
            );
            prop_assert_eq!(
                classify_natural_exit_terminal(&alloc),
                TerminalCondition::Failed { exit_code },
            );
            prop_assert!(is_natural_exit(&alloc));
        }

        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn running_job_exit_can_never_be_classified_as_guest_setup_failure(
            exit_code in proptest::option::of(any::<i32>()),
            signal in proptest::option::of(any::<u8>()),
        ) {
            let alloc = row(
                AllocState::Running,
                TransitionReason::VmGuestExitUnreported {
                    vmm_exit_code: exit_code,
                    vmm_signal: signal,
                },
            );
            prop_assert!(!is_natural_exit(&alloc));
        }

        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn terminal_vm_job_rejects_every_reopening_event(
            terminal_case in 0_u8..3,
            reopening_event in 0_u8..3,
        ) {
            let (reason, terminal) = match terminal_case {
                0 => (
                    TransitionReason::Stopped { by: StoppedBy::Process },
                    TerminalCondition::Completed { exit_code: 0 },
                ),
                1 => (
                    TransitionReason::WorkloadCrashedImmediately {
                        exit_code: Some(1),
                        signal: None,
                        stderr_tail: None,
                    },
                    TerminalCondition::Failed { exit_code: Some(1) },
                ),
                _ => (
                    TransitionReason::VmGuestExitUnreported {
                        vmm_exit_code: None,
                        vmm_signal: Some(9),
                    },
                    TerminalCondition::Failed { exit_code: None },
                ),
            };
            let mut pre_state = row(AllocState::Terminated, reason);
            pre_state.terminal = Some(terminal);
            let event = match reopening_event {
                0 => AllocationAttemptEvent::Ready,
                1 => AllocationAttemptEvent::Dispatch,
                _ => AllocationAttemptEvent::Finalize,
            };

            let disposition = allocation_attempt_transition(&pre_state, event);
            let post_state = match disposition {
                AllocationAttemptTransition::Apply => {
                    prop_assert!(false, "terminal case {terminal_case} accepted {event:?}");
                    pre_state.clone()
                }
                AllocationAttemptTransition::NoChange => pre_state.clone(),
            };

            prop_assert_eq!(post_state, pre_state, "terminal event produced a non-zero delta");

            // Platform reclamation deliberately carries no terminal Job
            // result. It remains eligible for the production restart path;
            // it is not confused with a late event for a completed attempt.
            let reclaimed = row(
                AllocState::Terminated,
                TransitionReason::Stopped {
                    by: StoppedBy::PlatformReclaimed,
                },
            );
            prop_assert_eq!(
                allocation_attempt_transition(&reclaimed, AllocationAttemptEvent::Dispatch),
                AllocationAttemptTransition::Apply,
            );
        }
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn ready_observed_exit_78_is_an_ordinary_job_result() {
        let alloc = row(
            AllocState::Terminated,
            TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(78),
                signal: None,
                stderr_tail: None,
            },
        );
        assert_eq!(
            classify_natural_exit_terminal(&alloc),
            TerminalCondition::Failed { exit_code: Some(78) }
        );
    }
}

/// Desired/actual projection consumed by `WorkloadLifecycle::reconcile`.
/// Hydrated by the runtime from `IntentStore` (job + nodes) and
/// `ObservationStore` (allocations) per ADR-0021.
///
/// The same struct serves both `desired` and `actual` — the
/// reconciler interprets `desired.job` as "what should exist" and
/// `actual.allocations` as "what is currently running." Field shapes
/// are pinned by ADR-0021 §1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkloadLifecycleState {
    /// Kind-agnostic workload identity, always available from the
    /// `TargetResource` at hydration time.
    pub workload_id: WorkloadId,
    /// The target job. `None` when the desired-state read returned
    /// no row (job was deleted) or the actual-state read found no
    /// surviving row to project against.
    pub job: Option<Job>,
    /// Whether a stop intent has been recorded for this job.
    pub desired_to_stop: bool,
    /// Desired-run generation, hydrated from `workloads/<id>/generation`
    /// (absent ⇒ 0). Bumped by `overdrive workload restart` (the
    /// atomic `TxnOp::IncrementU64` bump-and-clear). Per ADR-0073
    /// § "The six pinned signatures" item 5: the reconciler places a
    /// fresh instance when the count basis's `issued_generation` entry is below
    /// `desired.generation` (`restart_pending`) and, on the placement tick, stamps
    /// `issued_generation[fresh] = desired.generation` so subsequent ticks
    /// see `observed == desired` and the current-instance-scoped veto
    /// re-arms for the fresh instance.
    pub generation: u64,
    /// Registered nodes with their declared capacity.
    pub nodes: BTreeMap<NodeId, Node>,
    /// Current allocations belonging to this job, keyed by alloc id.
    pub allocations: BTreeMap<AllocationId, AllocStatusRow>,
    /// Workload kind discriminator per ADR-0047 §1 / ADR-0037 Amendment
    /// 2026-05-10.
    pub workload_kind: WorkloadKind,
    /// Content-addressed `spec_digest` for the workload.
    pub service_spec_digest: Option<overdrive_core::id::ContentHash>,
    /// Probe descriptors projected from the live intent at
    /// hydrate-desired time. Per ADR-0054 §3 + closes GAP-8 from the
    /// Phase 01 structural audit: for Service-kind workloads this
    /// carries the concatenation of `startup_probes`, `readiness_probes`,
    /// and `liveness_probes` in canonical role order (startup →
    /// readiness → liveness) so `ProbeRunner::start_alloc`'s
    /// `iter().enumerate()` assigns deterministic `probe_idx` values.
    /// For Job-kind workloads this is always empty — Job-kind has no
    /// probe surface (`ProbeRunner` is a Service-kind concern).
    ///
    /// The reconciler clones this vec into every emitted
    /// `Action::StartAllocation { spec, .. }` and
    /// `Action::RestartAllocation { spec, .. }` so the runtime's
    /// per-descriptor probe-task spawn loop (GAP-7) receives the live
    /// descriptor set the operator declared. Pre-GAP-8 the reconciler
    /// hardcoded `probe_descriptors: Vec::new()` at both sites,
    /// silently dropping Service-kind probes even after GAP-6 admission
    /// + GAP-7 spawn-loop wiring landed.
    pub probe_descriptors: Vec<ProbeDescriptor>,
    /// Full declared Service listener set projected from the live intent at
    /// hydrate-desired time. Empty for Job-kind / Schedule-kind / absent
    /// intent; a Service carries `listeners` in declaration order. The
    /// reconciler clones this into each emitted allocation specification.
    pub declared_listeners: Vec<Listener>,
    /// Node guest-attachment occupancy plus the leases of this workload's row
    /// allocations, read as one snapshot through the hydration read-port
    /// (D-295-R8, ADR-0134). Placement passes its `occupancy` to the
    /// scheduler.
    pub guest_attachments: GuestAttachmentObservation,
    /// Status of the latest result row for role `Startup`, probe index 0, of the
    /// workload's current attempt only, read only when that row's state is
    /// `Failed` or `Terminated`; `None` when there is no such row or result row.
    pub current_startup_probe: Option<overdrive_core::observation::ProbeStatus>,
    /// The deletion a `Deleting` head records; `None` for every other phase.
    /// Hydrated by `hydrate_desired` only; while it is `Some`, `desired.job` is
    /// `None` so nothing is placed or restarted.
    pub deletion: Option<Deletion>,
}

/// The deletion a `Deleting` head records, carried from `hydrate_desired` into
/// `reconcile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deletion {
    /// The request the deleting head's revision records.
    pub request: DeletionRequest,
    /// Key hash of the deletion revision the head names. Every action of this
    /// deletion derives its correlation from it, so a re-emitted action is the
    /// same effect.
    pub revision: ContentHash,
    /// The pool's report of the volume this deletion erases: `None` when the
    /// stage does not apply (the request keeps volumes, or the declared spec
    /// declares none); `PoolUnavailable` while it is unread. Hydrated into
    /// `actual` only; the planner reads it there, and a `desired` deletion with
    /// no `actual` counterpart reads as unread.
    pub volume: Option<VolumePresence>,
    /// Whether the dataplane purge of the declared listeners has landed.
    /// Hydrated into `actual` only; unread on the desired side.
    purge: DataplanePurge,
    /// Which addresses the workload still holds. Hydrated into `actual` only;
    /// unread on the desired side.
    addresses: AddressReport,
}

/// The addresses a deleting workload may still hold, as read from the address
/// read-ports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddressReport {
    /// Not read (the `desired` side, or an `actual` that carries no deletion):
    /// the stage fails closed.
    Unread,
    /// The read-ports' report.
    Read(HeldAddresses),
}

/// The addresses a deleting workload still holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct HeldAddresses {
    /// A listener fact is still held for some declared listener.
    listener_facts: bool,
    /// The frontend address `F` is still held.
    frontend: bool,
    /// The VIP allocator entry is still held.
    vip: bool,
}

impl HeldAddresses {
    /// Whether the frontend half (listener facts or `F`) is still held.
    const fn frontend_half(self) -> bool {
        self.listener_facts || self.frontend
    }

    /// Whether any address is still held.
    const fn any(self) -> bool {
        self.frontend_half() || self.vip
    }
}

/// The observed state of the dataplane purge of a deleted Service's listeners.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DataplanePurge {
    /// Not read (the `desired` side, or an `actual` that carries no deletion):
    /// the stage fails closed.
    Unread,
    /// Some declared listener still has a backend row with backends or a
    /// programmed dataplane entry.
    Held,
    /// Every declared listener's backend row is absent or empty and nothing is
    /// programmed for it; also the state of a workload with no listener.
    Landed,
}

/// Whether an allocation in `state` still holds the workload up.
const fn allocation_is_live(state: AllocState) -> bool {
    matches!(state, AllocState::Pending | AllocState::Running | AllocState::Draining)
}

/// Whether `facts` show `stage` done. A stage is satisfied from observed state
/// alone.
fn stage_satisfied(stage: TeardownStage, facts: &DeletionFacts<'_>) -> bool {
    match stage {
        TeardownStage::EndingAllocations => {
            facts.allocations.iter().all(|row| !allocation_is_live(row.state))
        }
        // The volume is gone only when the pool reports it absent: a node that
        // cannot see its pool never satisfies the stage.
        TeardownStage::ErasingVolume => {
            matches!(facts.volume, None | Some(VolumePresence::Absent))
        }
        // The purge is done only when the dataplane reports it landed: an unread
        // report never satisfies the stage.
        TeardownStage::PurgingService => facts.purge == DataplanePurge::Landed,
        // Every address is gone only when the read-ports report so: an unread
        // report never satisfies the stage.
        TeardownStage::ReleasingAddresses => {
            matches!(facts.addresses, AddressReport::Read(held) if !held.any())
        }
    }
}

/// Every stage this planner decides, in declaration order.
const DECIDED_STAGES: [TeardownStage; 4] = [
    TeardownStage::EndingAllocations,
    TeardownStage::PurgingService,
    TeardownStage::ReleasingAddresses,
    TeardownStage::ErasingVolume,
];

/// What the teardown planner observes of the workload being deleted.
struct DeletionFacts<'a> {
    /// The workload's in-scope allocation rows.
    allocations: Vec<&'a AllocStatusRow>,
    /// The pool's report of the volume the deletion erases; `None` when the
    /// stage does not apply.
    volume: Option<VolumePresence>,
    /// Whether the dataplane purge of the declared listeners landed.
    purge: DataplanePurge,
    /// Which addresses the workload still holds.
    addresses: AddressReport,
}

impl<'a> DeletionFacts<'a> {
    /// Project the observed facts out of the hydrated `actual` state.
    fn observe(actual: &'a WorkloadLifecycleState) -> Self {
        Self {
            allocations: actual.allocations.values().collect(),
            // `desired` records a deletion that `actual` has not read (the two are
            // separate reads): no report was hydrated, so the stage fails closed.
            volume: actual
                .deletion
                .as_ref()
                .map_or(Some(VolumePresence::PoolUnavailable), |deletion| deletion.volume),
            purge: actual
                .deletion
                .as_ref()
                .map_or(DataplanePurge::Unread, |deletion| deletion.purge),
            addresses: actual
                .deletion
                .as_ref()
                .map_or(AddressReport::Unread, |deletion| deletion.addresses),
        }
    }
}

/// The stages not yet satisfied, in declaration order: the single decider of
/// what is left, for the planner and for any surface that reports progress.
fn remaining_stages(facts: &DeletionFacts<'_>, _request: &DeletionRequest) -> Vec<TeardownStage> {
    DECIDED_STAGES.into_iter().filter(|stage| !stage_satisfied(*stage, facts)).collect()
}

/// What is left of the teardown `desired` records, decided from `actual`: the
/// one public way to ask. `None` when `desired` carries no deletion (the head
/// is not `Deleting`); `Some(empty)` when only completion is left.
#[must_use]
pub fn remaining_teardown_stages(
    desired: &WorkloadLifecycleState,
    actual: &WorkloadLifecycleState,
) -> Option<Vec<TeardownStage>> {
    let deletion = desired.deletion.as_ref()?;
    Some(remaining_stages(&DeletionFacts::observe(actual), &deletion.request))
}

/// Plan one tick of a teardown from observed facts. Pure; every emission is
/// re-decided each tick and nothing records that a stage is done.
///
/// Running rows are stopped; `Pending` rows end through lane supersession or
/// boot reclamation and `Draining` rows through the worker, so neither is
/// stopped here. The volume is reclaimed only once no allocation stage remains
/// (nothing live), and only while the pool reports it present. Once no stage
/// remains the deletion completes.
fn plan_teardown(
    workload_id: &WorkloadId,
    deletion: &Deletion,
    facts: &DeletionFacts<'_>,
) -> Vec<Action> {
    let correlation = |purpose: &str| {
        CorrelationKey::derive(&format!("workload/{workload_id}"), &deletion.revision, purpose)
    };
    let remaining = remaining_stages(facts, &deletion.request);
    if remaining.is_empty() {
        return vec![Action::CompleteWorkloadDeletion {
            workload_id: workload_id.clone(),
            correlation: correlation("complete-workload-deletion"),
        }];
    }
    if remaining.contains(&TeardownStage::EndingAllocations) {
        let terminal = Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc });
        return facts
            .allocations
            .iter()
            .filter(|row| row.state == AllocState::Running)
            .map(|row| Action::StopAllocation {
                alloc_id: row.alloc_id.clone(),
                terminal: terminal.clone(),
            })
            .collect();
    }
    // The purge emits nothing: `ServiceLifecycle` and `ServiceMapHydrator`
    // converge it. The frontend half of the addresses (listener facts and `F`)
    // is released only once the purge landed, because the purge derives its
    // `ServiceId` from the facts. The volume is erased independently of both.
    let mut actions = Vec::new();
    let frontend_held = matches!(
        facts.addresses,
        AddressReport::Read(held) if held.frontend_half()
    );
    if frontend_held && !remaining.contains(&TeardownStage::PurgingService) {
        actions.push(Action::ReleaseServiceFrontend {
            workload_id: workload_id.clone(),
            correlation: correlation("release-service-frontend"),
        });
    }
    if remaining.contains(&TeardownStage::ErasingVolume)
        && facts.volume == Some(VolumePresence::Present)
    {
        actions.push(Action::ReclaimWorkloadVolume {
            workload_id: workload_id.clone(),
            correlation: correlation("reclaim-workload-volume"),
        });
    }
    actions
}

/// The correlation of a teardown action that is retried with pacing: the
/// actions whose failure leaves the planner re-emitting them every tick.
const fn paced_correlation(action: &Action) -> Option<&CorrelationKey> {
    match action {
        Action::ReclaimWorkloadVolume { correlation, .. } => Some(correlation),
        _ => None,
    }
}

/// The teardown retry schedule: the wait before the next emission of a paced
/// teardown action, indexed by the emissions so far. Attempts beyond the last
/// entry hold the last entry. Policy only: nothing here is persisted.
const TEARDOWN_BACKOFF_SCHEDULE: [Duration; 6] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
    Duration::from_secs(60),
];

/// The wait before the next emission of a paced teardown action after
/// `attempts` emissions. `attempts` 0 maps to the first entry.
fn teardown_backoff(attempts: u32) -> Duration {
    let index = usize::try_from(attempts.saturating_sub(1)).unwrap_or(usize::MAX);
    TEARDOWN_BACKOFF_SCHEDULE[index.min(TEARDOWN_BACKOFF_SCHEDULE.len() - 1)]
}

/// The instant a paced action may next be emitted, recomputed from the persisted
/// inputs and the live teardown schedule; `None` when it was never emitted.
fn paced_retry_deadline(view: &WorkloadLifecycleView, key: &CorrelationKey) -> Option<UnixInstant> {
    let emission = view.paced_emissions.get(key)?;
    Some(emission.last_attempt_at + teardown_backoff(emission.attempts))
}

/// Hold back each paced action whose retry deadline has not passed and record
/// the emission of those that go out. Entries for actions the planner no longer
/// plans are dropped, so the memory stays bounded by the actions in play.
fn pace_teardown(
    planned: Vec<Action>,
    view: &WorkloadLifecycleView,
    tick: &TickContext,
) -> (Vec<Action>, WorkloadLifecycleView) {
    let mut next_view = view.clone();
    let planned_keys: BTreeSet<&CorrelationKey> =
        planned.iter().filter_map(paced_correlation).collect();
    next_view.paced_emissions.retain(|key, _| planned_keys.contains(key));

    let mut emitted = Vec::with_capacity(planned.len());
    for action in planned {
        let Some(key) = paced_correlation(&action).cloned() else {
            emitted.push(action);
            continue;
        };
        if paced_retry_deadline(view, &key).is_some_and(|deadline| tick.now_unix < deadline) {
            continue;
        }
        let attempts = view.paced_emissions.get(&key).map_or(0, |emission| emission.attempts);
        next_view.paced_emissions.insert(
            key,
            PacedEmission { attempts: attempts.saturating_add(1), last_attempt_at: tick.now_unix },
        );
        emitted.push(action);
    }
    (emitted, next_view)
}

/// Earliest future retry deadline of a paced teardown action the planner still
/// plans, so a tick that held it back is re-evaluated when it falls due.
fn next_teardown_evaluation_at(
    desired: &WorkloadLifecycleState,
    actual: &WorkloadLifecycleState,
    view: &WorkloadLifecycleView,
    tick: &TickContext,
) -> Option<UnixInstant> {
    let deletion = desired.deletion.as_ref()?;
    let facts = DeletionFacts::observe(actual);
    plan_teardown(&desired.workload_id, deletion, &facts)
        .iter()
        .filter_map(paced_correlation)
        .filter_map(|key| paced_retry_deadline(view, key))
        .filter(|deadline| tick.now_unix < *deadline)
        .min()
}

/// Project the operator-declared probe descriptors of a
/// [`overdrive_core::aggregate::WorkloadIntent`] into the flat vector consumed
/// by `Action::StartAllocation { spec, .. }` /
/// `Action::RestartAllocation { spec, .. }` (via
/// [`WorkloadLifecycleState::probe_descriptors`]) and downstream by
/// `ProbeRunner::start_alloc`'s per-descriptor spawn loop.
///
/// Closes GAP-8 from the Phase 01 structural audit. Pre-patch the
/// reconciler hardcoded an empty `Vec` at both action arms with a
/// comment justifying it for Job-kind; Service-kind silently inherited
/// the empty vec even though `Service` carries three probe vectors
/// (GAP-6 admission close-out). The runtime now calls this helper at
/// hydrate-desired time and stamps the result onto
/// [`WorkloadLifecycleState::probe_descriptors`]; the reconciler
/// clones it into both action arms.
///
/// **Projection order is canonical**: `startup → readiness → liveness`.
/// This matches [`overdrive_core::observation::ProbeRole`]'s declared order
/// (`Startup`, `Readiness`, `Liveness`) and is the order
/// `ProbeRunner::start_alloc` consumes the vec via `iter().enumerate()`,
/// so `probe_idx` lands at a deterministic position per role. Reordering
/// the concatenation would break the downstream
/// `(alloc_id, probe_idx) → ProbeResultRow` slot mapping that the
/// `ServiceLifecycleReconciler` hydrate path reads.
///
/// Per-variant projection:
///
/// - `WorkloadIntent::Job(_)` → empty vec (Job-kind has no probe
///   surface per ADR-0054 §3; `ProbeRunner` is a Service-kind concern).
/// - `WorkloadIntent::Service(svc)` → `svc.startup_probes ++
///   svc.readiness_probes ++ svc.liveness_probes` (clones, since the
///   helper is `pub fn(&WorkloadIntent)` and the projection escapes
///   the borrow).
/// - `WorkloadIntent::Schedule(_)` → empty vec (the schedule's per-fire
///   instance is a Job, not a Service; probes on a Schedule's inner
///   Job make no semantic sense in Phase 1).
#[must_use]
pub fn project_probe_descriptors(
    intent: &overdrive_core::aggregate::WorkloadIntent,
) -> Vec<ProbeDescriptor> {
    match intent {
        overdrive_core::aggregate::WorkloadIntent::Job(_)
        | overdrive_core::aggregate::WorkloadIntent::Schedule(_) => Vec::new(),
        overdrive_core::aggregate::WorkloadIntent::Service(svc) => {
            let mut out = Vec::with_capacity(
                svc.startup_probes.len() + svc.readiness_probes.len() + svc.liveness_probes.len(),
            );
            out.extend(svc.startup_probes.iter().cloned());
            out.extend(svc.readiness_probes.iter().cloned());
            out.extend(svc.liveness_probes.iter().cloned());
            out
        }
    }
}

/// Project a workload intent's **declared Service listener ports** for the
/// canonical-workload-address inbound-TPROXY path (D-A1 / D-BLOCKER1, GH
/// #241). Mirrors [`project_probe_descriptors`] one-for-one in shape.
///
/// This is the producer half of the **one-source / two-readers** invariant
/// (D-BLOCKER1): the declared `svc.listeners[].port` set is the SINGLE
/// source the inbound-rule `dport` install (step 03-01) and the
/// ServiceLifecycle backend projection both read. Keeping
/// this projection bottomed-out in `svc.listeners` is load-bearing — if a
/// second path derived the port set from anywhere else, the S-PORTSET
/// equality property (finalized 02-01) would break.
///
/// Per-variant projection:
///
/// - [`overdrive_core::aggregate::WorkloadIntent::Service(svc)`] →
///   `svc.listen_ports()` — TCP listener ports only, each emitted once in
///   first-TCP-listener order, read through the single
///   [`overdrive_core::aggregate::Service::listen_ports`] source (D-BLOCKER1).
/// - [`overdrive_core::aggregate::WorkloadIntent::Job(_)`] → empty vec (Job-kind has
///   no listener surface; the canonical-address inbound path is a
///   Service-kind concern, same boundary as probes per ADR-0054 §3).
/// - [`overdrive_core::aggregate::WorkloadIntent::Schedule(_)`] → empty vec (the
///   schedule's per-fire instance is a Job, not a Service — no listeners).
#[must_use]
pub fn project_service_listen_ports(
    intent: &overdrive_core::aggregate::WorkloadIntent,
) -> Vec<std::num::NonZeroU16> {
    match intent {
        overdrive_core::aggregate::WorkloadIntent::Job(_)
        | overdrive_core::aggregate::WorkloadIntent::Schedule(_) => Vec::new(),
        overdrive_core::aggregate::WorkloadIntent::Service(svc) => svc.listen_ports(),
    }
}

/// Project the Service's full declared listener list without changing its
/// protocols, order, or multiplicity.
fn project_declared_listeners(intent: &WorkloadIntent) -> Vec<Listener> {
    match intent {
        WorkloadIntent::Job(_) | WorkloadIntent::Schedule(_) => Vec::new(),
        WorkloadIntent::Service(service) => service.listeners.clone(),
    }
}

/// Reconstruct the immutable allocation inputs for a live allocation whose
/// process and C3 namespace survived a control-plane owner restart.
///
/// This is the same intent → driver/resources/probes/listeners projection the
/// Start/Restart actions use, with runtime network fields deliberately empty;
/// the control-plane boot recovery injects those fields from the adopted slot
/// before reinstalling its process-local identity/intercept. A Schedule has no
/// continuously-running allocation of its own and therefore returns `None`.
#[must_use]
pub fn allocation_spec_for_live_intent(
    intent: &WorkloadIntent,
    alloc: &AllocationId,
) -> Option<AllocationSpec> {
    let (workload_id, driver, resources) = match intent {
        WorkloadIntent::Job(job) => (&job.id, &job.driver, job.resources),
        WorkloadIntent::Service(service) => (&service.id, &service.driver, service.resources),
        WorkloadIntent::Schedule(_) => return None,
    };
    let driver = match driver {
        WorkloadDriver::Vm(vm) => DriverPayload::Vm(vm.to_payload(workload_id)),
    };
    Some(AllocationSpec {
        alloc: alloc.clone(),
        identity: SpiffeId::for_workload(workload_id),
        driver,
        resources,
        probe_descriptors: project_probe_descriptors(intent),
        declared_listeners: project_declared_listeners(intent),
        transport: None,
    })
}

/// What the retry pacing remembers of one paced action: how often it went out
/// and when it last did. The retry deadline is
/// `last_attempt_at + teardown_backoff(attempts)`, recomputed every tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PacedEmission {
    /// Emissions so far.
    pub attempts: u32,
    /// Wall-clock time of the latest emission.
    pub last_attempt_at: UnixInstant,
}

/// `WorkloadLifecycle` reconciler's typed view — the runtime-persisted
/// private memory per ADR-0035.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct WorkloadLifecycleView {
    /// Durable issued-allocation ledger. Each key is consumed when a fresh
    /// allocation identity is reserved; its value carries the workload
    /// failure count for that candidate.
    #[serde(default)]
    pub restart_counts: BTreeMap<AllocationId, u32>,
    /// Wall-clock observation timestamp of the last Workload Failure per
    /// candidate. Generation and Platform Reclamation carry this input when
    /// they reserve a successor without stamping a new failure.
    #[serde(default)]
    pub last_failure_seen_at: BTreeMap<AllocationId, UnixInstant>,
    /// Set of `spec_digest`s for which `Action::ReleaseServiceVip`
    /// has already been emitted.
    ///
    /// Records the *input* "we already emitted release for this digest;
    /// do not re-emit" (per `.claude/rules/development.md` § "Persist
    /// inputs, not derived state"). Per ADR-0049 (amendment 2026-06-28)
    /// the release fires on logical-workload **deletion**
    /// (`desired.job.is_none()`), not on a terminal alloc — hence the
    /// `_for_deletion` name. The CBOR `#[serde(alias = ...)]` keeps any
    /// pre-rename persisted `released_for_terminal` blob readable
    /// (additive serde evolution per § "Reconciler I/O → Schema
    /// evolution"); the semantics are unchanged.
    #[serde(default, alias = "released_for_terminal")]
    pub released_for_deletion: BTreeSet<overdrive_core::id::ContentHash>,
    /// The desired generation each issued allocation id serves (ADR-0335).
    /// Written at the two issuing sites (the restart arm and the placement
    /// arm) in the same `next_view` as the id's `restart_counts` entry and with
    /// the same lifetime; the value is `desired.generation` at issue in every
    /// case. A persisted *input* per `.claude/rules/development.md` § "Persist
    /// inputs, not derived state": it records what was issued, never that a
    /// launch happened. Additive `#[serde(default)]` CBOR field.
    #[serde(default)]
    pub issued_generation: BTreeMap<AllocationId, u64>,
    /// Network-reclaim attempts per allocation (D-295-R11). Persisted input
    /// of the reclaim backoff; the deadline is recomputed every tick from
    /// this and [`Self::reclaim_emitted_at`] against the live backoff policy.
    #[serde(default)]
    pub reclaim_attempts: BTreeMap<AllocationId, u32>,
    /// Wall-clock time the last `ReclaimAllocationNetwork` was emitted per
    /// allocation (D-295-R11). Persisted input of the reclaim backoff.
    #[serde(default)]
    pub reclaim_emitted_at: BTreeMap<AllocationId, UnixInstant>,
    /// Emissions of each paced teardown action, keyed by the action's
    /// correlation (derived from the deletion revision, so a re-deleted id
    /// starts afresh). Persisted input of the teardown retry pacing; it never
    /// records that an effect is in place, which the planner decides from
    /// observed state alone.
    #[serde(default)]
    pub paced_emissions: BTreeMap<CorrelationKey, PacedEmission>,
}

#[cfg(test)]
mod project_service_listen_ports_tests {
    //! Producer-side unit partition for `project_service_listen_ports`
    //! (canonical-workload-address-inbound-tproxy step 01-02, D-A1 /
    //! D-BLOCKER1). The projection is a pure function — its signature IS
    //! the driving port (port-to-port at the domain layer). It mirrors
    //! `project_probe_descriptors`: a Service projects its declared
    //! listener ports; Job and Schedule each project the empty vec.
    //!
    //! Fixtures build the `Service` arm end-to-end via
    //! `Service::from_submit` (the parser-side path), so the projection
    //! is exercised against the same `svc.listeners` shape the runtime
    //! hydrate path uses and the bridge reads in 02-01 — keeping the
    //! S-PORTSET equality property structurally honest (D-BLOCKER1: one
    //! source, two readers).

    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use std::num::{NonZeroU16, NonZeroU32};

    use proptest::prelude::*;

    use overdrive_core::aggregate::{
        CronExpr, DriverInput, Job, ResourcesInput, Schedule, Service, Vm, WorkloadDriver,
        WorkloadIntent,
    };
    use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
    use overdrive_core::id::WorkloadId;
    use overdrive_core::traits::driver::Resources;

    use super::project_service_listen_ports;

    fn wid(s: &str) -> WorkloadId {
        WorkloadId::new(s).expect("valid WorkloadId")
    }

    fn make_job(id: &str) -> Job {
        Job {
            id: wid(id),
            replicas: NonZeroU32::new(1).expect("1 is non-zero"),
            resources: Resources {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            driver: WorkloadDriver::Vm(Vm {
                volume: None,
                command: "/bin/serve".to_string(),
                args: vec![],
                kernel: "/kernel".to_string(),
                rootfs: "/rootfs".to_string(),
                nested_virtualization: false,
            }),
        }
    }

    /// Build a `WorkloadIntent::Service` carrying the given listener
    /// ports (all TCP) via the validating parser-side path.
    fn service_with_ports(ports: &[u16]) -> WorkloadIntent {
        let listeners =
            ports.iter().map(|p| ListenerInput { port: *p, protocol: "tcp".to_string() }).collect();
        let input = ServiceSpecInput {
            id: "svc".to_string(),
            replicas: 1,
            resources: ResourcesInput {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
                volume: None,
                command: "/bin/serve".to_string(),
                args: vec![],
                kernel: "/kernel".to_string(),
                rootfs: "/rootfs".to_string(),
                nested_virtualization: false,
            }),
            listeners,
            startup_probes: vec![],
            readiness_probes: vec![],
            liveness_probes: vec![],
        };
        let svc = Service::from_submit(input).expect("canonical ServiceSpecInput is valid");
        WorkloadIntent::Service(svc)
    }

    #[test]
    fn service_projects_its_declared_listener_ports() {
        // Declared in DESCENDING order on purpose: an ascending input
        // (e.g. [8080, 9090]) cannot distinguish an order-PRESERVING
        // projection from one that sorts its output — both yield the
        // same vec. A descending declaration makes the "declaration
        // order" claim falsifiable: a sorting projection would yield
        // [8080, 9090] and fail this assertion.
        let intent = service_with_ports(&[9090, 8080]);

        let projected = project_service_listen_ports(&intent);

        let expected: Vec<NonZeroU16> = vec![
            NonZeroU16::new(9090).expect("9090 is non-zero"),
            NonZeroU16::new(8080).expect("8080 is non-zero"),
        ];
        assert_eq!(
            projected, expected,
            "Service must project its listener ports in declaration order \
             (a sorting projection would yield [8080, 9090] and fail here)",
        );
    }

    #[test]
    fn job_kind_projects_the_empty_port_set() {
        let intent = WorkloadIntent::Job(make_job("a-job"));

        let projected = project_service_listen_ports(&intent);

        assert!(
            projected.is_empty(),
            "Job-kind has no listener surface — must project the empty vec, got {projected:?}",
        );
    }

    #[test]
    fn schedule_kind_projects_the_empty_port_set() {
        let intent = WorkloadIntent::Schedule(Schedule {
            id: wid("a-schedule"),
            job: make_job("a-schedule"),
            cron_expr: CronExpr::new("0 * * * *").expect("valid cron"),
        });

        let projected = project_service_listen_ports(&intent);

        assert!(
            projected.is_empty(),
            "Schedule-kind has no listener surface — must project the empty vec, got {projected:?}",
        );
    }

    /// Outcome anchor: OUT-ND295-SHARED-SWITCH.
    /// S-ND295-21 — The Service listener projection keeps first-TCP order,
    /// deduplicates TCP ports, and excludes UDP listeners.
    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn service_projection_keeps_first_tcp_order_deduplicates_tcp_and_excludes_udp() {
        use overdrive_core::aggregate::Listener;
        use overdrive_core::dataplane::Proto;

        let intent = WorkloadIntent::Service(Service {
            id: wid("mixed-listeners"),
            replicas: NonZeroU32::new(1).expect("one replica"),
            resources: Resources {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            driver: WorkloadDriver::Vm(Vm {
                volume: None,
                command: "/bin/serve".to_owned(),
                args: Vec::new(),
                kernel: "/kernel".to_owned(),
                rootfs: "/rootfs".to_owned(),
                nested_virtualization: false,
            }),
            listeners: vec![
                Listener { port: NonZeroU16::new(8080).expect("non-zero"), protocol: Proto::Tcp },
                Listener { port: NonZeroU16::new(53).expect("non-zero"), protocol: Proto::Udp },
                Listener { port: NonZeroU16::new(8080).expect("non-zero"), protocol: Proto::Tcp },
                Listener { port: NonZeroU16::new(8443).expect("non-zero"), protocol: Proto::Tcp },
                Listener { port: NonZeroU16::new(8080).expect("non-zero"), protocol: Proto::Udp },
            ],
            startup_probes: Vec::new(),
            readiness_probes: Vec::new(),
            liveness_probes: Vec::new(),
        });

        assert_eq!(
            project_service_listen_ports(&intent),
            [NonZeroU16::new(8080).expect("non-zero"), NonZeroU16::new(8443).expect("non-zero")]
        );
    }

    proptest! {
        /// Producer side of S-PORTSET (finalized 02-01): over an
        /// arbitrary non-empty set of distinct listener ports, the
        /// projected set equals the declared set. D-BLOCKER1 — the
        /// projection bottoms out in `svc.listeners`, the single source
        /// the inbound-rule `dport` (03-01) and the bridge (02-01) also
        /// read.
        #[test]
        fn service_projection_equals_declared_listener_set(
            ports in prop::collection::btree_set(
                (1u16..=u16::MAX).prop_filter(
                    "listener ports exclude the guest-transport reserved range",
                    |port| !overdrive_core::guest_transport::guest_reserved_ports().contains(port),
                ),
                1..=8,
            )
        ) {
            let declared: Vec<u16> = ports.iter().copied().collect();
            let intent = service_with_ports(&declared);

            let projected = project_service_listen_ports(&intent);

            let expected: Vec<NonZeroU16> = declared
                .iter()
                .map(|p| NonZeroU16::new(*p).expect("port is non-zero"))
                .collect();
            prop_assert_eq!(
                projected,
                expected,
                "projected listener-port set must equal the declared listener set",
            );
        }
    }
}

#[cfg(test)]
mod service_vip_release_emission_tests {
    //! Direct unit partition for [`service_vip_release_emission`] — the
    //! private release-emission gate. The function signature IS the
    //! driving port (port-to-port at the domain scope), so calling it
    //! directly is the correct port-to-port shape for this seam.
    //!
    //! Pins the **withhold-not-release** trigger per ADR-0049
    //! (amendment 2026-06-28, D1 / crafter-facing design spec): the VIP
    //! is an identity bound to the *declared* workload and is released
    //! ONLY on logical-workload deletion (`desired.job.is_none()`),
    //! NEVER on a transient terminal-alloc while the workload stays
    //! declared. This is symmetric with the dial-by-name frontend `F`
    //! (ADR-0072: `FrontendAddrAllocator::release` = deletion-only).
    //!
    //! `desired.job` is the SSOT for "declared": the production hydrator
    //! (`reconciler_runtime::read_job`) returns `Some(job)` for a
    //! declared Service (the kind-agnostic projection) and `None` only
    //! when the spec intent is absent (withdrawn). A stop intent
    //! (`POST /v1/workloads/{id}/stop`) retains the spec key, so under a stop
    //! `desired.job` stays `Some(_)` — the case that must now RETAIN the
    //! VIP. The gate keys on `desired.job.is_none()` alone, never on
    //! `desired_to_stop`, `is_operator_stopped`, or `row.terminal`.

    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use std::collections::{BTreeMap, BTreeSet};
    use std::num::NonZeroU32;

    use overdrive_core::aggregate::{Job, Vm, WorkloadDriver, WorkloadKind};
    use overdrive_core::id::{ContentHash, WorkloadId};
    use overdrive_core::reconcilers::Action;
    use overdrive_core::traits::driver::Resources;

    use overdrive_core::guest_network::GuestAttachmentOccupancy;
    use overdrive_core::traits::GuestAttachmentObservation;

    use super::{WorkloadLifecycleState, WorkloadLifecycleView, service_vip_release_emission};

    fn wid(s: &str) -> WorkloadId {
        WorkloadId::new(s).expect("valid WorkloadId")
    }

    fn make_job(id: &str) -> Job {
        Job {
            id: wid(id),
            replicas: NonZeroU32::new(1).expect("1 is non-zero"),
            resources: Resources {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            driver: WorkloadDriver::Vm(Vm {
                volume: None,
                command: "/bin/serve".to_string(),
                args: vec![],
                kernel: "/kernel".to_string(),
                rootfs: "/rootfs".to_string(),
                nested_virtualization: false,
            }),
        }
    }

    fn fixture_digest() -> ContentHash {
        ContentHash::of(b"adr-0049-2026-06-28-withhold-fixture-digest")
    }

    /// Build the `desired` Service state the new release gate reads.
    ///
    /// `declared` selects the intent-presence axis the gate keys on:
    /// - `declared == true`  → `desired.job = Some(_)` (intent retained;
    ///   a stop retains the spec key, so `desired_to_stop` is also true).
    ///   The VIP MUST be retained.
    /// - `declared == false` → `desired.job = None` (intent withdrawn /
    ///   logical deletion). The VIP MUST be released.
    ///
    /// The gate is `actual`-independent (a terminal alloc no longer
    /// triggers release), so the fixture builds only `desired`. The
    /// "terminal alloc present yet still no release" falsifiability is
    /// covered at the reconciler-level acceptance test
    /// (`workload_lifecycle_release_service_vip.rs`), which drives a real
    /// terminal alloc through the full `reconcile`.
    fn desired_service_state(
        workload_id: &str,
        digest: ContentHash,
        declared: bool,
    ) -> WorkloadLifecycleState {
        WorkloadLifecycleState {
            current_startup_probe: None,
            workload_id: wid(workload_id),
            job: if declared { Some(make_job(workload_id)) } else { None },
            // A stop intent retains the spec key, so under a stop both
            // `desired_to_stop == true` AND `desired.job.is_some()`.
            // The new gate MUST ignore `desired_to_stop`.
            desired_to_stop: declared,
            generation: 0,
            nodes: BTreeMap::new(),
            allocations: BTreeMap::new(),
            workload_kind: WorkloadKind::Service,
            service_spec_digest: Some(digest),
            probe_descriptors: Vec::new(),
            declared_listeners: Vec::new(),
            guest_attachments: GuestAttachmentObservation {
                occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
                leases: BTreeMap::new(),
            },
            deletion: None,
        }
    }

    /// WITHHOLD: a Service whose intent is STILL DECLARED
    /// (`desired.job.is_some()`) MUST NOT emit `ReleaseServiceVip` — the
    /// VIP is an identity retained across the stopped-but-declared window
    /// (ADR-0049 D1), symmetric with the frontend `F`.
    ///
    /// This is the #251 RED → GREEN pin on the production gate. On the
    /// superseded release-on-terminal gate a declared Service with a
    /// terminal alloc returned `Some(ReleaseServiceVip)` (RED — which
    /// evicted the VIP memo mid-stop and broke name-retraction); on the
    /// new release-on-deletion gate a declared Service returns `None`.
    #[test]
    fn declared_service_retains_vip() {
        let digest = fixture_digest();
        let desired = desired_service_state("payments", digest, /* declared */ true);
        let view = WorkloadLifecycleView::default();

        let release = service_vip_release_emission(&desired, &view);

        assert!(
            release.is_none(),
            "a still-declared Service (desired.job.is_some()) MUST retain its VIP — \
             release is deletion-only per ADR-0049 (2026-06-28). got {release:?}",
        );
    }

    /// RELEASE-ON-DELETION: when the spec intent is WITHDRAWN
    /// (`desired.job.is_none()` — the same Absent/GC signal the
    /// reconciler keys on) and the digest is not already released, a
    /// Service MUST emit exactly one `ReleaseServiceVip` carrying that
    /// digest (ADR-0049 D1 positive direction).
    ///
    /// SCOPE: this pins the gate's release-on-deletion **logic**, not a
    /// v1-reachable production path. The `(job = None, digest = Some(_))`
    /// input is NOT producible by the v1 hydrator — `reconciler_runtime::
    /// read_job` returns `intent_digest = None` once the intent is
    /// withdrawn, so `service_spec_digest = None` and the gate's
    /// `let digest = desired.service_spec_digest?;` short-circuits.
    /// Release-on-deletion is therefore **inert** on the v1 convergence
    /// path (ADR-0049 D3); the stop-direction retention
    /// (`declared_service_retains_vip`) is the path that is live today.
    /// The logic pinned here goes live when the deletion verb wires a
    /// hydrate-time digest — tracked in `overdrive-sh/overdrive#211`; see
    /// the inline gap note in
    /// `tests/integration/vip_allocator_lifecycle.rs`.
    #[test]
    fn withdrawn_service_intent_releases_vip() {
        let digest = fixture_digest();
        let desired = desired_service_state("payments", digest, /* declared */ false);
        let view = WorkloadLifecycleView::default();

        let release = service_vip_release_emission(&desired, &view);

        match release {
            Some((Action::ReleaseServiceVip { spec_digest, .. }, recorded)) => {
                assert_eq!(
                    spec_digest, digest,
                    "release action must carry the workload's spec_digest"
                );
                assert_eq!(
                    recorded, digest,
                    "the recorded digest (stamped into released_for_deletion) must match"
                );
            }
            other => panic!(
                "withdrawn Service intent (desired.job.is_none()) MUST emit \
                 ReleaseServiceVip; got {other:?}"
            ),
        }
    }

    /// INERT-IN-V1: the production convergence path. When the intent is
    /// withdrawn, the v1 hydrator (`reconciler_runtime::read_job`) zeroes
    /// BOTH `desired.job` (the trigger) AND `desired.service_spec_digest`
    /// (`read_job` returns `intent_digest = None` once the intent is
    /// absent). With `(job = None, digest = None)` the gate's
    /// `service_spec_digest?` extraction short-circuits and NO release
    /// fires — release-on-deletion is inert in v1 production per ADR-0049
    /// D3, until `#211` wires a deletion verb that supplies the digest at
    /// hydrate time. This pins that inert behavior so a future
    /// digest-persistence change is a deliberate, test-visible decision
    /// (the test flips red the moment a withdrawn intent starts carrying
    /// a digest on the v1 path).
    #[test]
    fn withdrawn_service_without_digest_emits_no_release() {
        let desired = WorkloadLifecycleState {
            current_startup_probe: None,
            workload_id: wid("payments"),
            job: None,
            desired_to_stop: false,
            generation: 0,
            nodes: BTreeMap::new(),
            allocations: BTreeMap::new(),
            workload_kind: WorkloadKind::Service,
            // The v1 hydrator zeroes the digest alongside the intent.
            service_spec_digest: None,
            probe_descriptors: Vec::new(),
            declared_listeners: Vec::new(),
            guest_attachments: GuestAttachmentObservation {
                occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
                leases: BTreeMap::new(),
            },
            deletion: None,
        };
        let view = WorkloadLifecycleView::default();

        let release = service_vip_release_emission(&desired, &view);

        assert!(
            release.is_none(),
            "a withdrawn Service with no hydrated digest (the v1 production \
             shape) MUST NOT emit ReleaseServiceVip — release-on-deletion is \
             inert until #211 supplies the digest at hydrate time; got {release:?}",
        );
    }

    /// Idempotency short-circuit is unchanged by the gate swap: once the
    /// digest is recorded as already-released, a withdrawn intent does
    /// NOT re-emit. Pins that the rename of the View field preserved the
    /// short-circuit's role.
    #[test]
    fn withdrawn_service_does_not_reemit_when_already_recorded() {
        let digest = fixture_digest();
        let desired = desired_service_state("payments", digest, /* declared */ false);
        let mut released = BTreeSet::new();
        released.insert(digest);
        let view = WorkloadLifecycleView {
            restart_counts: BTreeMap::new(),
            last_failure_seen_at: BTreeMap::new(),
            released_for_deletion: released,
            issued_generation: BTreeMap::new(),
            reclaim_attempts: BTreeMap::new(),
            reclaim_emitted_at: BTreeMap::new(),
            paced_emissions: BTreeMap::new(),
        };

        let release = service_vip_release_emission(&desired, &view);

        assert!(
            release.is_none(),
            "re-tick with the digest already in released_for_deletion MUST NOT \
             re-emit ReleaseServiceVip; got {release:?}",
        );
    }
}

#[cfg(test)]
mod current_alloc_tests {
    //! Pure-fn partition for [`current_alloc`] (backend-instance-replacement
    //! step 01-02, ADR-0073 § 5 / DDD-13; review-01-02 non-blocking (a)).
    //!
    //! `current_alloc` is module-private — exposing it purely for an
    //! acceptance test would invent surface the ADR did not name
    //! (`Implement to the design — never invent API surface`). The
    //! reconcile-driven `@property` test S-BIR-CURRENT-ALLOC in
    //! `tests/acceptance/workload_lifecycle_restart.rs` proves the
    //! numeric-vs-lexical selection at the driving-port boundary; THIS
    //! module is its pure-fn complement — reachable here because private
    //! items are visible to in-crate `#[cfg(test)]` siblings. It drives
    //! `current_alloc` DIRECTLY over the richer histories the roadmap's
    //! literal S-BIR-CURRENT-ALLOC wording intended (≥3 rows, both
    //! double-digit suffixes, and the numeric-max == lexical-max
    //! coincidence) — coverage the two-row reconcile-driven property
    //! cannot reach.

    use std::time::Duration;

    use proptest::prelude::*;

    use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
    use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
    use overdrive_core::wall_clock::UnixInstant;

    use super::{WorkloadKind, current_alloc};

    /// Minimal Running alloc row at `alloc-payments-<suffix>`. Only the
    /// fields [`current_alloc`] inspects (`alloc_id`) are load-bearing;
    /// the rest are inert filler.
    fn row(suffix: u32) -> AllocStatusRow {
        AllocStatusRow {
            alloc_id: AllocationId::new(&format!("alloc-payments-{suffix}"))
                .expect("valid AllocationId"),
            workload_id: WorkloadId::new("payments").expect("valid WorkloadId"),
            node_id: NodeId::new("local").expect("valid NodeId"),
            state: AllocState::Running,
            updated_at: LogicalTimestamp {
                counter: u64::from(suffix),
                writer: NodeId::new("local").expect("valid NodeId"),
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
        }
    }

    #[test]
    fn empty_history_has_no_current_instance() {
        let allocs: Vec<&AllocStatusRow> = Vec::new();
        assert!(
            current_alloc(&allocs).is_none(),
            "current_alloc over an empty alloc set must be None",
        );
    }

    #[test]
    fn numeric_max_wins_over_lexical_max_across_three_rows() {
        // Suffixes 2, 10, 11: lexical order on the raw AllocationId is
        // `...-10 < ...-11 < ...-2` (the BTreeMap trap), so a lexical-max
        // helper would pick `...-2`. The numeric max is 11.
        let rows = [row(2), row(10), row(11)];
        let refs: Vec<&AllocStatusRow> = rows.iter().collect();

        let current = current_alloc(&refs).expect("non-empty history has a current instance");

        assert_eq!(
            current.alloc_id.as_str(),
            "alloc-payments-11",
            "current_alloc picks the NUMERIC-max suffix (11), not the lexical max (2)",
        );
    }

    #[test]
    fn both_double_digit_suffixes_pick_the_numeric_max() {
        // Both double-digit (12, 20): lexical and numeric agree on 20
        // here, but this pins the double-digit-vs-double-digit branch the
        // two-row reconcile property never reaches.
        let rows = [row(12), row(20)];
        let refs: Vec<&AllocStatusRow> = rows.iter().collect();

        let current = current_alloc(&refs).expect("non-empty history has a current instance");

        assert_eq!(
            current.alloc_id.as_str(),
            "alloc-payments-20",
            "current_alloc picks 20 over 12 (both double-digit)",
        );
    }

    proptest! {
        /// Over an arbitrary non-empty alloc history with DISTINCT attempt
        /// suffixes — spanning single- and double-digit values, in
        /// arbitrary insertion order — `current_alloc` returns the row
        /// whose suffix is numerically maximal. This is the pure-fn form
        /// of the numeric-current invariant the roadmap's S-BIR-CURRENT-
        /// ALLOC wording pins; it covers the numeric-max == lexical-max
        /// coincidence (e.g. a single-digit-only history) and the
        /// lexical-trap divergence (a double-digit max below a single-
        /// digit lexical max) in one property.
        #[test]
        fn current_alloc_returns_the_numeric_max_suffix(
            suffixes in prop::collection::btree_set(0_u32..=99, 1..=8)
        ) {
            // Shuffle insertion order off the sorted BTreeSet so the
            // result cannot accidentally depend on iteration position.
            let mut ordered: Vec<u32> = suffixes.iter().copied().collect();
            ordered.reverse();
            let expected_max = *ordered.iter().max().expect("non-empty set");

            let rows: Vec<AllocStatusRow> = ordered.iter().map(|s| row(*s)).collect();
            let refs: Vec<&AllocStatusRow> = rows.iter().collect();

            let current = current_alloc(&refs).expect("non-empty history has a current instance");

            prop_assert_eq!(
                current.alloc_id.as_str(),
                format!("alloc-payments-{expected_max}"),
                "current_alloc must return the numeric-max-suffix row",
            );
        }
    }
}

#[cfg(test)]
mod is_intentionally_stopped_tests {
    //! Ground-truth sub-predicate assertions for [`is_intentionally_stopped`]
    //! — closes 02-01 review finding D2 (testing theater in S-VM-32).
    //!
    //! `is_intentionally_stopped` is module-private — exposing it purely
    //! for an acceptance test would invent surface ADR-0083 §D6 does not
    //! name (the ADR sanctions exactly ONE new *public* Ending-Class
    //! predicate, `overdrive_core::transition_reason::is_platform_reclaimed`; per
    //! CLAUDE.md "Implement to the design — never invent API surface").
    //! Reached here because private items are visible to in-crate
    //! `#[cfg(test)]` siblings, mirroring [`super::current_alloc_tests`].
    //!
    //! `tests/acceptance/vm_reclamation_plan_purity.rs`'s S-VM-32 totality/
    //! disjointness property is structurally unable to pin the
    //! classifier's CORRECTNESS: with `is_platform_reclaimed` structurally
    //! `false` today, `workload-failure := terminal &&
    //! !intentional-stop && !platform-reclaimed` absorbs whatever
    //! `intentional-stop` misclassifies, so "exactly one of three" holds
    //! regardless of what the intentional-stop leg actually computes — a
    //! tautology, not a check (confirmed by the gut-and-revert proof in
    //! this feature's 02-01 review remediation). These assertions pin the
    //! REAL classifier's behaviour on named `StoppedBy` fixtures directly,
    //! independent of that tautology.

    use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
    use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
    use overdrive_core::transition_reason::{StoppedBy, TransitionReason};

    use super::{WorkloadKind, is_intentionally_stopped};

    /// Terminal alloc row whose `reason` carries `Stopped { by }` — the
    /// exit-observer write shape named in [`is_intentionally_stopped`]'s
    /// own docstring.
    fn stopped_by_reason_row(by: StoppedBy) -> AllocStatusRow {
        AllocStatusRow {
            alloc_id: AllocationId::new("alloc-ending-class-0").expect("valid AllocationId"),
            workload_id: WorkloadId::new("wl-ending-class").expect("valid WorkloadId"),
            node_id: NodeId::new("local").expect("valid NodeId"),
            state: AllocState::Terminated,
            updated_at: LogicalTimestamp {
                counter: 1,
                writer: NodeId::new("local").expect("valid NodeId"),
            },
            reason: Some(TransitionReason::Stopped { by }),
            detail: None,
            terminal: None,
            stderr_tail: None,
            kind: WorkloadKind::Job,
            listeners: Vec::new(),
            started_at: None,
            workload_addr: None,
            last_terminated: None,
            restart_count: 0,
        }
    }

    #[test]
    fn system_gc_terminal_row_is_intentionally_stopped() {
        assert!(
            is_intentionally_stopped(&stopped_by_reason_row(StoppedBy::SystemGc)),
            "a SystemGc-stopped terminal row must classify as intentionally stopped",
        );
    }

    #[test]
    fn operator_terminal_row_is_intentionally_stopped() {
        assert!(
            is_intentionally_stopped(&stopped_by_reason_row(StoppedBy::Operator)),
            "an Operator-stopped terminal row must classify as intentionally stopped",
        );
    }

    #[test]
    fn reconciler_terminal_row_is_not_intentionally_stopped() {
        assert!(
            !is_intentionally_stopped(&stopped_by_reason_row(StoppedBy::Reconciler)),
            "a Reconciler/crash-terminal row must NOT classify as intentionally stopped",
        );
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod baseline_nodes_tests {
    //! Unit partition for the moved `baseline_nodes_phase1` hydration helper
    //! (relocated here off `reconciler_runtime::baseline_nodes_phase1` in the
    //! ADR-0086 S3 hydration move). The `desired`/`actual` `WorkloadLifecycle`
    //! projection seeds this Phase-1 single-node baseline.

    use super::{NodeId, baseline_nodes_phase1};

    /// Pin every numeric field of `baseline_nodes_phase1`'s hardcoded local
    /// node. Kills the `*` mutation on `8 * 1024 * 1024 * 1024`; the exact 8 GiB
    /// value distinguishes every variant.
    #[test]
    fn baseline_nodes_phase1_pins_local_node_capacity() {
        let nodes = baseline_nodes_phase1(&NodeId::new("local").expect("valid NodeId"));
        assert_eq!(nodes.len(), 1, "phase 1 baseline must have exactly one node");

        let local_id = NodeId::new("local").expect("valid NodeId");
        let local = nodes.get(&local_id).expect("local node must be present");
        assert_eq!(local.capacity.cpu.millis(), 4_000, "cpu must be exactly 4000 mCPU");
        assert_eq!(
            local.capacity.memory.bytes(),
            8_u64 * 1024 * 1024 * 1024,
            "memory must be exactly 8 GiB",
        );
        assert_eq!(
            local.capacity.memory.bytes(),
            8_589_934_592_u64,
            "memory must be exactly 8 GiB = 8589934592 bytes",
        );
    }

    /// The baseline node is the node this process serves: a resolved id other
    /// than `local` is the only node placement can target.
    #[test]
    fn baseline_nodes_phase1_names_the_resolved_node_id() {
        let edge = NodeId::new("edge-1").expect("valid NodeId");
        let nodes = baseline_nodes_phase1(&edge);

        assert_eq!(nodes.keys().collect::<Vec<_>>(), vec![&edge]);
        assert_eq!(nodes[&edge].id, edge);
    }
}

#[cfg(test)]
mod eligibility_tests {
    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use std::collections::{BTreeMap, BTreeSet};
    use std::num::NonZeroU32;
    use std::time::{Duration, Instant};

    use super::{WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView};
    use overdrive_core::aggregate::{Job, Vm, WorkloadDriver, WorkloadKind};
    use overdrive_core::guest_network::GuestAttachmentOccupancy;
    use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
    use overdrive_core::reconcilers::{Reconciler, TickContext};
    use overdrive_core::traits::GuestAttachmentObservation;
    use overdrive_core::traits::driver::Resources;
    use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
    use overdrive_core::wall_clock::UnixInstant;

    fn failed_row(workload_id: &WorkloadId, alloc_id: &AllocationId) -> AllocStatusRow {
        let node_id = NodeId::new("node-0").expect("valid node id");
        AllocStatusRow {
            alloc_id: alloc_id.clone(),
            workload_id: workload_id.clone(),
            node_id: node_id.clone(),
            state: AllocState::Failed,
            updated_at: LogicalTimestamp { counter: 1, writer: node_id },
            reason: None,
            detail: None,
            terminal: None,
            stderr_tail: None,
            kind: WorkloadKind::Service,
            listeners: Vec::new(),
            started_at: None,
            workload_addr: None,
            last_terminated: None,
            restart_count: 0,
        }
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn restart_backoff_hook_uses_only_the_selected_failed_candidate() {
        let workload_id = WorkloadId::new("payments").expect("valid workload id");
        let alloc_id = AllocationId::new("alloc-payments-0").expect("valid allocation id");
        let job = Job {
            id: workload_id.clone(),
            replicas: NonZeroU32::new(1).expect("one replica"),
            resources: Resources {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(1024),
            },
            driver: WorkloadDriver::Vm(Vm {
                volume: None,
                command: "/bin/true".into(),
                args: vec![],
                kernel: "/kernel".into(),
                rootfs: "/rootfs".into(),
                nested_virtualization: false,
            }),
        };
        let desired = WorkloadLifecycleState {
            current_startup_probe: None,
            workload_id: workload_id.clone(),
            job: Some(job),
            desired_to_stop: false,
            generation: 0,
            nodes: BTreeMap::new(),
            allocations: BTreeMap::new(),
            workload_kind: WorkloadKind::Service,
            service_spec_digest: None,
            probe_descriptors: Vec::new(),
            declared_listeners: Vec::new(),
            guest_attachments: GuestAttachmentObservation {
                occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
                leases: BTreeMap::new(),
            },
            deletion: None,
        };
        let actual = WorkloadLifecycleState {
            current_startup_probe: None,
            workload_id: workload_id.clone(),
            allocations: BTreeMap::from([(alloc_id.clone(), failed_row(&workload_id, &alloc_id))]),
            ..desired.clone()
        };
        let seen_at = UnixInstant::from_unix_duration(Duration::from_secs(100));
        let view = WorkloadLifecycleView {
            restart_counts: BTreeMap::from([(alloc_id, 1)]),
            last_failure_seen_at: BTreeMap::from([(
                AllocationId::new("alloc-payments-0").expect("valid allocation id"),
                seen_at,
            )]),
            released_for_deletion: BTreeSet::new(),
            issued_generation: BTreeMap::new(),
            reclaim_attempts: BTreeMap::new(),
            reclaim_emitted_at: BTreeMap::new(),
            paced_emissions: BTreeMap::new(),
        };
        let tick = TickContext {
            now: Instant::now(),
            now_unix: seen_at,
            tick: 0,
            deadline: Instant::now() + Duration::from_secs(1),
        };

        assert_eq!(
            WorkloadLifecycle::canonical().next_evaluation_at(&desired, &actual, &view, &tick),
            Some(seen_at + super::backoff_for_attempt(1)),
            "the selected Failed allocation owns its future restart boundary",
        );
    }
}

/// GH #295 test support shared by [`restart_gating_acceptance`] and
/// [`reclaim_emission_acceptance`]: builders for one Service or Job workload's
/// hydrated `(desired, actual, view, tick)` and projections of the returned
/// actions. The fixtures set preconditions only; every oracle observes
/// `WorkloadLifecycle::reconcile` / `next_evaluation_at` output.
#[cfg(test)]
mod netns_density_lifecycle_fixture {
    use overdrive_core::byte_size::ByteSize;
    use overdrive_core::cpu_quantity::CpuQuantity;
    use std::collections::{BTreeMap, BTreeSet};
    use std::num::NonZeroU32;
    use std::time::{Duration, Instant};

    use overdrive_core::aggregate::{Job, Node, Vm, WorkloadDriver, WorkloadKind};
    use overdrive_core::guest_network::GuestAttachmentOccupancy;
    use overdrive_core::id::{AllocationId, NodeId, Region, WorkloadId};
    use overdrive_core::reconcilers::{Action, Reconciler, TickContext};
    use overdrive_core::traits::driver::Resources;
    use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
    use overdrive_core::traits::{GuestAttachmentLease, GuestAttachmentObservation};
    use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
    use overdrive_core::wall_clock::UnixInstant;

    use super::{WorkloadLifecycle, WorkloadLifecycleState, WorkloadLifecycleView};

    pub(super) const WORKLOAD: &str = "nd295-svc";

    pub(super) fn wid() -> WorkloadId {
        WorkloadId::new(WORKLOAD).expect("valid workload id")
    }

    pub(super) fn aid(suffix: u32) -> AllocationId {
        AllocationId::new(&format!("alloc-{WORKLOAD}-{suffix}")).expect("valid allocation id")
    }

    fn nid() -> NodeId {
        NodeId::new("local").expect("valid node id")
    }

    pub(super) const fn at(millis: u64) -> UnixInstant {
        UnixInstant::from_unix_duration(Duration::from_millis(millis))
    }

    pub(super) fn tick(now: UnixInstant) -> TickContext {
        let monotonic = Instant::now();
        TickContext {
            now: monotonic,
            now_unix: now,
            tick: 0,
            deadline: monotonic + Duration::from_secs(1),
        }
    }

    fn job() -> Job {
        Job {
            id: wid(),
            replicas: NonZeroU32::new(1).expect("one replica"),
            resources: Resources {
                cpu: CpuQuantity::from_millis(500),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            driver: WorkloadDriver::Vm(Vm {
                volume: None,
                command: "/sbin/serve".to_owned(),
                args: Vec::new(),
                kernel: "/srv/vm/kernel".to_owned(),
                rootfs: "/srv/vm/rootfs.ext4".to_owned(),
                nested_virtualization: false,
            }),
        }
    }

    fn nodes() -> BTreeMap<NodeId, Node> {
        BTreeMap::from([(
            nid(),
            Node {
                id: nid(),
                region: Region::new("local").expect("valid region"),
                capacity: Resources {
                    cpu: CpuQuantity::from_millis(4_000),
                    memory: ByteSize::new(8 * 1024 * 1024 * 1024),
                },
            },
        )])
    }

    /// The finished or live state of one allocation row, named by what
    /// happened to it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum RowFact {
        Pending,
        Running,
        Draining,
        Suspended,
        /// A crash the reconciler may restart (`Failed`).
        Crashed,
        /// A crash observed as `Terminated`.
        ExitedCrashed,
        /// A Job exit already finalized `Completed`.
        JobCompleted,
        /// A crash already finalized `BackoffExhausted`.
        BackoffExhausted,
        OperatorStopped,
        GcStopped,
    }

    impl RowFact {
        pub(super) const fn state(self) -> AllocState {
            match self {
                Self::Pending => AllocState::Pending,
                Self::Running => AllocState::Running,
                Self::Draining => AllocState::Draining,
                Self::Suspended => AllocState::Suspended,
                Self::Crashed | Self::BackoffExhausted => AllocState::Failed,
                Self::ExitedCrashed
                | Self::JobCompleted
                | Self::OperatorStopped
                | Self::GcStopped => AllocState::Terminated,
            }
        }

        /// True for the Failed and Terminated rows network reclaim may own.
        pub(super) const fn is_finished(self) -> bool {
            matches!(self.state(), AllocState::Failed | AllocState::Terminated)
        }
    }

    pub(super) fn row(suffix: u32, fact: RowFact, kind: WorkloadKind) -> AllocStatusRow {
        let crashed = TransitionReason::WorkloadCrashedImmediately {
            exit_code: Some(23),
            signal: None,
            stderr_tail: None,
        };
        let (reason, terminal) = match fact {
            RowFact::Pending | RowFact::Running | RowFact::Draining | RowFact::Suspended => {
                (None, None)
            }
            RowFact::Crashed | RowFact::ExitedCrashed => (Some(crashed), None),
            RowFact::JobCompleted => (
                Some(TransitionReason::Stopped { by: StoppedBy::Process }),
                Some(TerminalCondition::Completed { exit_code: 0 }),
            ),
            RowFact::BackoffExhausted => (
                Some(crashed),
                Some(TerminalCondition::BackoffExhausted {
                    attempts: super::RESTART_BACKOFF_CEILING,
                }),
            ),
            RowFact::OperatorStopped => (
                Some(TransitionReason::Stopped { by: StoppedBy::Reconciler }),
                Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
            ),
            RowFact::GcStopped => (
                Some(TransitionReason::Stopped { by: StoppedBy::Reconciler }),
                Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc }),
            ),
        };
        AllocStatusRow {
            alloc_id: aid(suffix),
            workload_id: wid(),
            node_id: nid(),
            state: fact.state(),
            updated_at: LogicalTimestamp { counter: u64::from(suffix) + 1, writer: nid() },
            reason,
            detail: None,
            terminal,
            stderr_tail: None,
            kind,
            listeners: Vec::new(),
            started_at: Some(at(1_000)),
            workload_addr: None,
            last_terminated: None,
            restart_count: 0,
        }
    }

    pub(super) fn observation(
        held: u32,
        retiring: u32,
        leases: BTreeMap<AllocationId, GuestAttachmentLease>,
    ) -> GuestAttachmentObservation {
        GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held, retiring },
            leases,
        }
    }

    /// Which intent the workload's desired projection carries.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Intent {
        /// The workload is declared and running.
        Declared,
        /// A stop intent is recorded.
        Stopped,
        /// The intent was withdrawn (deleted workload).
        Deleted,
    }

    /// The hydrated `(desired, actual)` pair. Both projections carry the same
    /// guest-attachment snapshot, as hydration reads it once per evaluation.
    pub(super) fn states(
        intent: Intent,
        kind: WorkloadKind,
        rows: impl IntoIterator<Item = AllocStatusRow>,
        guest_attachments: &GuestAttachmentObservation,
    ) -> (WorkloadLifecycleState, WorkloadLifecycleState) {
        let desired = WorkloadLifecycleState {
            current_startup_probe: None,
            workload_id: wid(),
            job: (intent != Intent::Deleted).then(job),
            desired_to_stop: intent == Intent::Stopped,
            generation: 0,
            nodes: nodes(),
            allocations: BTreeMap::new(),
            workload_kind: kind,
            service_spec_digest: None,
            probe_descriptors: Vec::new(),
            declared_listeners: Vec::new(),
            guest_attachments: guest_attachments.clone(),
            deletion: None,
        };
        let actual = WorkloadLifecycleState {
            current_startup_probe: None,
            job: None,
            desired_to_stop: false,
            allocations: rows.into_iter().map(|row| (row.alloc_id.clone(), row)).collect(),
            ..desired.clone()
        };
        (desired, actual)
    }

    /// A View that issued every allocation in `issued` (the durable ledger)
    /// and remembers `failure` as the current candidate's last failure.
    pub(super) fn view(
        issued: impl IntoIterator<Item = (AllocationId, u32)>,
        failure: Option<(AllocationId, UnixInstant)>,
    ) -> WorkloadLifecycleView {
        WorkloadLifecycleView {
            restart_counts: issued.into_iter().collect(),
            last_failure_seen_at: failure.into_iter().collect(),
            released_for_deletion: BTreeSet::new(),
            issued_generation: BTreeMap::new(),
            reclaim_attempts: BTreeMap::new(),
            reclaim_emitted_at: BTreeMap::new(),
            paced_emissions: BTreeMap::new(),
        }
    }

    pub(super) fn reconcile(
        desired: &WorkloadLifecycleState,
        actual: &WorkloadLifecycleState,
        view: &WorkloadLifecycleView,
        now: UnixInstant,
    ) -> (Vec<Action>, WorkloadLifecycleView) {
        WorkloadLifecycle::canonical().reconcile(desired, actual, view, &tick(now))
    }

    pub(super) fn next_evaluation_at(
        desired: &WorkloadLifecycleState,
        actual: &WorkloadLifecycleState,
        view: &WorkloadLifecycleView,
        now: UnixInstant,
    ) -> Option<UnixInstant> {
        WorkloadLifecycle::canonical().next_evaluation_at(desired, actual, view, &tick(now))
    }

    /// The allocation-lifecycle actions, without the `EnqueueEvaluation`
    /// wakeups the reconciler adds for its sibling reconcilers.
    pub(super) fn lifecycle_actions(actions: &[Action]) -> Vec<Action> {
        actions
            .iter()
            .filter(|action| !matches!(action, Action::EnqueueEvaluation { .. }))
            .cloned()
            .collect()
    }

    /// Allocations named by a reclaim, in emission order.
    pub(super) fn reclaimed(actions: &[Action]) -> Vec<AllocationId> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::ReclaimAllocationNetwork { alloc_id } => Some(alloc_id.clone()),
                _ => None,
            })
            .collect()
    }

    /// Allocations named by a non-reclaim allocation action (the cleanup
    /// owners a reclaim must never contend with).
    pub(super) fn owned_by_other_actions(actions: &[Action]) -> BTreeSet<AllocationId> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::StartAllocation { alloc_id, .. }
                | Action::RestartAllocation { alloc_id, .. }
                | Action::StopAllocation { alloc_id, .. }
                | Action::FinalizeFailed { alloc_id, .. } => Some(alloc_id.clone()),
                _ => None,
            })
            .collect()
    }

    /// The View with its two reclaim-bookkeeping fields cleared, so every
    /// other remembered input can be compared across evaluations.
    pub(super) fn without_reclaim_bookkeeping(
        view: &WorkloadLifecycleView,
    ) -> WorkloadLifecycleView {
        WorkloadLifecycleView {
            reclaim_attempts: BTreeMap::new(),
            reclaim_emitted_at: BTreeMap::new(),
            paced_emissions: BTreeMap::new(),
            ..view.clone()
        }
    }

    /// The lease strategy vocabulary: no lease, or one of the two lease states.
    pub(super) const LEASES: [Option<GuestAttachmentLease>; 3] =
        [None, Some(GuestAttachmentLease::Admitted), Some(GuestAttachmentLease::Retiring)];
}

/// GH #295 S-ND295-05C (D-295-R7, R8, R11; FD § "[REF] Component — node-wide guest-attachment admission (D-295-R6, R7, R8) — ACCEPTED 2026-09-24 (R7 user ruling of the same date)" (restart gating and at-cap recreate ordering); FD § "[REF] Lifecycle action — row-neutral reclaim (D-295-R11) — ACCEPTED 2026-09-24" (emission: the pending-restart exclusion)) — restart
/// gating counts the predecessor's lease: below the cap a due restart is
/// emitted; at the cap a due restart hands a leased predecessor to network
/// reclaim first; without a lease, or before the restart is due, nothing is
/// emitted; and a restart refused by a race consumes no restart budget.
#[cfg(test)]
mod restart_gating_acceptance {
    #![allow(clippy::doc_markdown)]

    use std::collections::BTreeMap;
    use std::time::Duration;

    use proptest::prelude::*;

    use overdrive_core::aggregate::WorkloadKind;
    use overdrive_core::guest_network::MAX_GUEST_NETWORK_ATTACHMENTS;
    use overdrive_core::reconcilers::Action;
    use overdrive_core::traits::GuestAttachmentLease;

    use super::netns_density_lifecycle_fixture::{
        Intent, LEASES, RowFact, aid, at, lifecycle_actions, next_evaluation_at, observation,
        reconcile, row, states, view,
    };
    use super::{RESTART_BACKOFF_CEILING, backoff_for_attempt};

    const CAP: u32 = MAX_GUEST_NETWORK_ATTACHMENTS;
    /// The predecessor's failure was observed at this instant.
    const SEEN_AT_MS: u64 = 100_000;

    /// Node-wide held attachments, clustered on the cap boundary. At least
    /// one, because the predecessor's own lease (when present) is counted.
    fn held_strategy() -> impl Strategy<Value = u32> {
        prop_oneof![1..CAP - 1, (CAP - 1)..=(CAP + 1), (CAP + 2)..=u32::MAX]
    }

    fn lease_strategy() -> impl Strategy<Value = Option<GuestAttachmentLease>> {
        prop::sample::select(LEASES.to_vec())
    }

    proptest! {
        /// Outcome anchor: OUT-ND295-SHARED-SWITCH.
        /// S-ND295-05C — A due restart counts its predecessor, and at the cap
        /// the predecessor is cleaned up first.
        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn a_due_restart_counts_its_predecessor_and_reclaims_it_first_at_the_cap(
            held in held_strategy(),
            lease in lease_strategy(),
            attempts in 0..RESTART_BACKOFF_CEILING,
            elapsed_past_due_ms in 0_u64..=10_000,
        ) {
            let predecessor = aid(0);
            let leases = lease
                .map(|lease| BTreeMap::from([(predecessor.clone(), lease)]))
                .unwrap_or_default();
            let snapshot = observation(held, 0, leases);
            let (desired, actual) = states(
                Intent::Declared,
                WorkloadKind::Service,
                [row(0, RowFact::Crashed, WorkloadKind::Service)],
                &snapshot,
            );
            let seen_at = at(SEEN_AT_MS);
            let prior = view([(predecessor.clone(), attempts)], Some((predecessor.clone(), seen_at)));
            let now = seen_at
                + backoff_for_attempt(attempts)
                + Duration::from_millis(elapsed_past_due_ms);

            let (actions, next) = reconcile(&desired, &actual, &prior, now);
            let emitted = lifecycle_actions(&actions);

            if held < CAP {
                prop_assert_eq!(emitted.len(), 1, "below the cap one restart is emitted: {:?}", emitted);
                prop_assert!(
                    matches!(&emitted[0], Action::RestartAllocation { alloc_id, spec, .. }
                        if *alloc_id == predecessor && spec.alloc != predecessor),
                    "held {held} below the cap restarts the predecessor into a fresh id: {emitted:?}",
                );
            } else if lease.is_some() {
                prop_assert_eq!(
                    &emitted,
                    &vec![Action::ReclaimAllocationNetwork { alloc_id: predecessor }],
                    "at the cap (held {}) a leased predecessor is reclaimed instead of restarted",
                    held,
                );
                // No successor is reserved and the restart inputs are untouched.
                prop_assert_eq!(&next.restart_counts, &prior.restart_counts);
                prop_assert_eq!(&next.last_failure_seen_at, &prior.last_failure_seen_at);
            } else {
                prop_assert!(
                    actions.is_empty(),
                    "at the cap (held {held}) with no predecessor lease nothing is emitted: {actions:?}",
                );
                prop_assert_eq!(&next, &prior, "waiting for room changes no remembered input");
            }
        }

        /// Outcome anchor: OUT-ND295-SHARED-SWITCH.
        /// S-ND295-05C — A restart that is not yet due emits nothing at any
        /// occupancy; the predecessor keeps its counted lease through the
        /// backoff window.
        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn a_restart_that_is_not_yet_due_emits_nothing_at_any_occupancy(
            held in held_strategy(),
            lease in lease_strategy(),
            attempts in 0..RESTART_BACKOFF_CEILING,
            before_due_ms in 1_u64..=1_000,
        ) {
            let predecessor = aid(0);
            let leases = lease
                .map(|lease| BTreeMap::from([(predecessor.clone(), lease)]))
                .unwrap_or_default();
            let snapshot = observation(held, 0, leases);
            let (desired, actual) = states(
                Intent::Declared,
                WorkloadKind::Service,
                [row(0, RowFact::Crashed, WorkloadKind::Service)],
                &snapshot,
            );
            let seen_at = at(SEEN_AT_MS);
            let prior = view([(predecessor.clone(), attempts)], Some((predecessor, seen_at)));
            let deadline = seen_at + backoff_for_attempt(attempts);
            let backoff_ms = u64::try_from(backoff_for_attempt(attempts).as_millis())
                .expect("backoff fits u64 milliseconds");
            let now = at(SEEN_AT_MS + backoff_ms - before_due_ms.min(backoff_ms));

            let (actions, next) = reconcile(&desired, &actual, &prior, now);

            prop_assert!(actions.is_empty(), "held {held}, lease {lease:?}: not yet due emits nothing: {actions:?}");
            prop_assert_eq!(&next, &prior, "the backoff window changes no remembered input");
            prop_assert_eq!(
                next_evaluation_at(&desired, &actual, &prior, now),
                Some(deadline),
                "the workload wakes exactly when its restart becomes due",
            );
        }

        /// Outcome anchor: OUT-ND295-SHARED-SWITCH.
        /// S-ND295-05C — A restart refused by a race consumes no restart
        /// budget and never reuses the reserved successor id.
        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn a_raced_restart_refusal_consumes_no_restart_budget(
            attempts in 0..RESTART_BACKOFF_CEILING,
            raced_refusals in 1_u32..=(RESTART_BACKOFF_CEILING + 3),
            predecessor_lease in prop::sample::select(vec![
                GuestAttachmentLease::Admitted,
                GuestAttachmentLease::Retiring,
            ]),
        ) {
            let predecessor = aid(0);
            let seen_at = at(SEEN_AT_MS);
            let now = seen_at + backoff_for_attempt(attempts);
            let rows = [row(0, RowFact::Crashed, WorkloadKind::Service)];
            let room = observation(
                CAP - 1,
                0,
                BTreeMap::from([(predecessor.clone(), predecessor_lease)]),
            );
            let initial = view([(predecessor.clone(), attempts)], Some((predecessor.clone(), seen_at)));
            let (desired, actual) = states(Intent::Declared, WorkloadKind::Service, rows.clone(), &room);

            // Each evaluation saw room, emitted a restart, and the pool's
            // `assign` refused it: no successor row ever appears.
            let mut current = initial.clone();
            let mut reserved = Vec::new();
            for refusal in 0..raced_refusals {
                let (actions, next) = reconcile(&desired, &actual, &current, now);
                let emitted = lifecycle_actions(&actions);
                let successor = match emitted.as_slice() {
                    [Action::RestartAllocation { alloc_id, spec, .. }] if *alloc_id == predecessor => {
                        spec.alloc.clone()
                    }
                    other => {
                        return Err(TestCaseError::fail(format!(
                            "refusal {refusal}: a due restart with room is emitted, got {other:?}"
                        )));
                    }
                };
                prop_assert!(
                    !reserved.contains(&successor) && successor != predecessor,
                    "refusal {refusal}: successor {successor} was already reserved or is the predecessor",
                );
                prop_assert!(next.restart_counts.contains_key(&successor), "the successor id stays reserved");
                prop_assert_eq!(
                    next.restart_counts.get(&predecessor),
                    initial.restart_counts.get(&predecessor),
                    "refusal {}: the predecessor's restart budget is not consumed",
                    refusal,
                );
                prop_assert_eq!(
                    next.last_failure_seen_at.get(&predecessor),
                    initial.last_failure_seen_at.get(&predecessor),
                    "refusal {}: the predecessor's backoff input is unchanged",
                    refusal,
                );
                reserved.push(successor);
                current = next;
            }

            // The runtime's immediate re-evaluation after the refusal sees the
            // node at the cap: the predecessor cleanup attempt failed, so its
            // lease still counts, and the due restart hands it to reclaim.
            let at_cap = observation(
                CAP,
                1,
                BTreeMap::from([(predecessor.clone(), GuestAttachmentLease::Retiring)]),
            );
            let (desired_at_cap, actual_at_cap) =
                states(Intent::Declared, WorkloadKind::Service, rows.clone(), &at_cap);
            let (actions, after_cap) = reconcile(&desired_at_cap, &actual_at_cap, &current, now);
            prop_assert_eq!(
                lifecycle_actions(&actions),
                vec![Action::ReclaimAllocationNetwork { alloc_id: predecessor.clone() }],
                "after a raced refusal at the cap the predecessor is reclaimed first",
            );
            prop_assert_eq!(&after_cap.restart_counts, &current.restart_counts);
            prop_assert_eq!(&after_cap.last_failure_seen_at, &current.last_failure_seen_at);

            // Once the reclaim frees the slot the restart is emitted with a
            // fresh successor id, never a reserved one.
            let freed = observation(CAP - 1, 0, BTreeMap::new());
            let (desired_freed, actual_freed) =
                states(Intent::Declared, WorkloadKind::Service, rows, &freed);
            let (actions, after_room) = reconcile(&desired_freed, &actual_freed, &after_cap, now);
            match lifecycle_actions(&actions).as_slice() {
                [Action::RestartAllocation { alloc_id, spec, .. }] if *alloc_id == predecessor => {
                    prop_assert!(
                        !reserved.contains(&spec.alloc),
                        "the restart after room returns mints a fresh id, got reserved {}",
                        spec.alloc,
                    );
                }
                other => {
                    return Err(TestCaseError::fail(format!(
                        "with room again the due restart is emitted, got {other:?}"
                    )));
                }
            }
            prop_assert_eq!(
                after_room.restart_counts.get(&predecessor),
                initial.restart_counts.get(&predecessor),
                "no raced refusal consumed restart budget",
            );
        }
    }
}

/// GH #295 S-ND295-55 (D-295-R11; FD § "[REF] Lifecycle action — row-neutral reclaim (D-295-R11) — ACCEPTED 2026-09-24" (emission through retry forever)) — every leased, unowned,
/// Failed or Terminated allocation is reclaimed from every reconcile return
/// path, in `AllocationId` order; a pending restart owns its predecessor until
/// it is due at the cap; a failing reclaim is re-emitted no sooner than one
/// backoff later, with no attempt ceiling, until the lease disappears.
#[cfg(test)]
mod reclaim_emission_acceptance {
    #![allow(clippy::doc_markdown)]

    use std::collections::{BTreeMap, BTreeSet};
    use std::time::Duration;

    use proptest::prelude::*;

    use overdrive_core::aggregate::WorkloadKind;
    use overdrive_core::guest_network::MAX_GUEST_NETWORK_ATTACHMENTS;
    use overdrive_core::id::AllocationId;
    use overdrive_core::reconcilers::Action;
    use overdrive_core::traits::GuestAttachmentLease;
    use overdrive_core::wall_clock::UnixInstant;

    use super::netns_density_lifecycle_fixture::{
        Intent, LEASES, RowFact, aid, at, lifecycle_actions, next_evaluation_at, observation,
        owned_by_other_actions, reclaimed, reconcile, row, states, view,
        without_reclaim_bookkeeping,
    };
    use super::{RESTART_BACKOFF_CEILING, RESTART_BACKOFF_DURATION, backoff_for_attempt};

    const CAP: u32 = MAX_GUEST_NETWORK_ATTACHMENTS;
    const NOW_MS: u64 = 500_000;

    /// `instant` minus `millis` (every instant here is far past the epoch).
    fn before(instant: UnixInstant, millis: u64) -> UnixInstant {
        UnixInstant::from_unix_duration(
            instant.as_unix_duration().saturating_sub(Duration::from_millis(millis)),
        )
    }

    /// Every early return of `reconcile_inner` plus the restart, finalize, and
    /// placement tails (FD § "[REF] Lifecycle action — row-neutral reclaim (D-295-R11) — ACCEPTED 2026-09-24" (computed on every path)).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ReturnPath {
        StopBranchStopping,
        StopBranchComplete,
        DeletedStopping,
        DeletedComplete,
        JobTerminalFence,
        RunningGuard,
        DrainingGuard,
        OperatorStopVeto,
        JobNaturalExit,
        DueRestartWithRoom,
        CeilingFinalize,
        FinalizedAtCeiling,
        FreshPlacement,
        PlacementRefusedAtCap,
        /// The restart is due at the cap and the predecessor (the current
        /// allocation) holds no lease: the workload waits for room like any
        /// placement and emits nothing of its own (FD restart-gating table,
        /// "`held >= MAX`, the restart is due, and the predecessor holds no
        /// lease"), while its leased, finished leftovers are still reclaimed.
        DueRestartAtCapUnleasedPredecessor,
    }

    impl ReturnPath {
        const ALL: [Self; 15] = [
            Self::StopBranchStopping,
            Self::StopBranchComplete,
            Self::DeletedStopping,
            Self::DeletedComplete,
            Self::JobTerminalFence,
            Self::RunningGuard,
            Self::DrainingGuard,
            Self::OperatorStopVeto,
            Self::JobNaturalExit,
            Self::DueRestartWithRoom,
            Self::CeilingFinalize,
            Self::FinalizedAtCeiling,
            Self::FreshPlacement,
            Self::PlacementRefusedAtCap,
            Self::DueRestartAtCapUnleasedPredecessor,
        ];

        const fn intent(self) -> Intent {
            match self {
                Self::StopBranchStopping | Self::StopBranchComplete => Intent::Stopped,
                Self::DeletedStopping | Self::DeletedComplete => Intent::Deleted,
                _ => Intent::Declared,
            }
        }

        const fn kind(self) -> WorkloadKind {
            match self {
                Self::JobTerminalFence | Self::JobNaturalExit => WorkloadKind::Job,
                _ => WorkloadKind::Service,
            }
        }

        /// The current (highest-suffix) allocation that routes the evaluation
        /// onto this path.
        const fn current(self) -> RowFact {
            match self {
                Self::StopBranchStopping | Self::DeletedStopping | Self::RunningGuard => {
                    RowFact::Running
                }
                Self::StopBranchComplete
                | Self::JobNaturalExit
                | Self::DueRestartWithRoom
                | Self::CeilingFinalize
                | Self::DueRestartAtCapUnleasedPredecessor => RowFact::Crashed,
                Self::DeletedComplete => RowFact::ExitedCrashed,
                Self::JobTerminalFence => RowFact::JobCompleted,
                Self::DrainingGuard => RowFact::Draining,
                Self::OperatorStopVeto => RowFact::OperatorStopped,
                Self::FinalizedAtCeiling => RowFact::BackoffExhausted,
                Self::FreshPlacement | Self::PlacementRefusedAtCap => RowFact::GcStopped,
            }
        }

        /// Superseded-row facts that leave this path's routing unchanged. A
        /// Job's natural-exit handler finds any active natural exit, so its
        /// leftovers are live or intentionally stopped.
        fn leftover_facts(self) -> Vec<RowFact> {
            if self == Self::JobNaturalExit {
                return vec![
                    RowFact::Pending,
                    RowFact::Draining,
                    RowFact::Suspended,
                    RowFact::OperatorStopped,
                    RowFact::GcStopped,
                ];
            }
            vec![
                RowFact::Pending,
                RowFact::Draining,
                RowFact::Suspended,
                RowFact::Crashed,
                RowFact::ExitedCrashed,
                RowFact::JobCompleted,
                RowFact::BackoffExhausted,
                RowFact::OperatorStopped,
                RowFact::GcStopped,
            ]
        }

        /// The restart ledger entry of the current allocation.
        const fn current_restart_count(self) -> u32 {
            match self {
                Self::CeilingFinalize | Self::FinalizedAtCeiling => RESTART_BACKOFF_CEILING,
                _ => 0,
            }
        }

        const fn at_cap(self) -> bool {
            matches!(self, Self::PlacementRefusedAtCap | Self::DueRestartAtCapUnleasedPredecessor)
        }

        /// The path is defined by its current allocation holding no lease.
        const fn predecessor_unleased(self) -> bool {
            matches!(self, Self::DueRestartAtCapUnleasedPredecessor)
        }
    }

    fn fact_strategy(path: ReturnPath) -> impl Strategy<Value = RowFact> {
        prop::sample::select(path.leftover_facts())
    }

    fn lease_strategy() -> impl Strategy<Value = Option<GuestAttachmentLease>> {
        prop::sample::select(LEASES.to_vec())
    }

    /// A superseded row: its fact and its lease, if any.
    type Leftover = (RowFact, Option<GuestAttachmentLease>);

    /// Up to four superseded rows with any fact and lease; for the
    /// unleased-predecessor path, the first is always a leased, finished row,
    /// so that path's reclaim is exercised in every case.
    fn leftovers_strategy(path: ReturnPath) -> BoxedStrategy<Vec<Leftover>> {
        let any_leftovers = prop::collection::vec((fact_strategy(path), lease_strategy()), 0..=4);
        if !path.predecessor_unleased() {
            return any_leftovers.boxed();
        }
        let finished: Vec<RowFact> =
            path.leftover_facts().into_iter().filter(|fact| fact.is_finished()).collect();
        let leased = prop::sample::select(vec![
            GuestAttachmentLease::Admitted,
            GuestAttachmentLease::Retiring,
        ]);
        let first = (prop::sample::select(finished), leased.prop_map(Some));
        let rest = prop::collection::vec((fact_strategy(path), lease_strategy()), 0..=3);
        (first, rest)
            .prop_map(|(first, rest)| std::iter::once(first).chain(rest).collect::<Vec<_>>())
            .boxed()
    }

    /// The current row's lease: none on the unleased-predecessor path.
    fn current_lease_strategy(path: ReturnPath) -> BoxedStrategy<Option<GuestAttachmentLease>> {
        if path.predecessor_unleased() { Just(None).boxed() } else { lease_strategy().boxed() }
    }

    /// A path, its superseded rows (suffixes `0..n`), and the current row's
    /// lease.
    fn scenario_strategy()
    -> impl Strategy<Value = (ReturnPath, Vec<Leftover>, Option<GuestAttachmentLease>)> {
        prop::sample::select(ReturnPath::ALL.to_vec()).prop_flat_map(|path| {
            (Just(path), leftovers_strategy(path), current_lease_strategy(path))
        })
    }

    proptest! {
        /// Outcome anchor: OUT-ND295-SHARED-SWITCH.
        /// S-ND295-55 — Every leased, unowned, finished allocation is reclaimed
        /// from every reconcile path.
        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn every_return_path_reclaims_leased_unowned_finished_allocations(
            (path, leftovers, current_lease) in scenario_strategy(),
            other_workloads_held in 0_u32..=64,
        ) {
            let current_suffix = u32::try_from(leftovers.len()).expect("at most four leftovers");
            let current = aid(current_suffix);
            let mut rows = Vec::with_capacity(leftovers.len() + 1);
            let mut facts = BTreeMap::new();
            let mut leases = BTreeMap::new();
            for (suffix, (fact, lease)) in (0_u32..).zip(&leftovers) {
                rows.push(row(suffix, *fact, path.kind()));
                facts.insert(aid(suffix), *fact);
                if let Some(lease) = lease {
                    leases.insert(aid(suffix), *lease);
                }
            }
            rows.push(row(current_suffix, path.current(), path.kind()));
            facts.insert(current.clone(), path.current());
            if let Some(lease) = current_lease {
                leases.insert(current, lease);
            }
            let held = if path.at_cap() {
                CAP
            } else {
                u32::try_from(leases.len()).expect("few leases") + other_workloads_held
            };
            let issued = (0..=current_suffix).map(|suffix| {
                let count = if suffix == current_suffix { path.current_restart_count() } else { 0 };
                (aid(suffix), count)
            });
            let prior = view(issued, None);
            let now = at(NOW_MS);

            let leased = observation(held, 0, leases.clone());
            let (desired, actual) = states(path.intent(), path.kind(), rows.clone(), &leased);
            let (actions, next) = reconcile(&desired, &actual, &prior, now);

            let unleased = observation(held, 0, BTreeMap::new());
            let (desired_base, actual_base) = states(path.intent(), path.kind(), rows, &unleased);
            let (base_actions, base_next) = reconcile(&desired_base, &actual_base, &prior, now);

            // The path's own decision is unchanged by the leases.
            let own: Vec<Action> = lifecycle_actions(&actions)
                .into_iter()
                .filter(|action| !matches!(action, Action::ReclaimAllocationNetwork { .. }))
                .collect();
            prop_assert_eq!(&own, &lifecycle_actions(&base_actions), "{:?}: own decision changed", path);
            prop_assert!(reclaimed(&base_actions).is_empty(), "{path:?}: nothing is reclaimed without a lease");

            // The reclaim set: leased, finished, and named by no other action,
            // in AllocationId order.
            let owned = owned_by_other_actions(&actions);
            let expected: Vec<AllocationId> = leases
                .keys()
                .filter(|alloc| facts[*alloc].is_finished() && !owned.contains(*alloc))
                .cloned()
                .collect();
            let emitted = reclaimed(&actions);
            prop_assert_eq!(&emitted, &expected, "{:?}: reclaim set", path);
            let emitted_set: BTreeSet<AllocationId> = emitted.iter().cloned().collect();
            prop_assert!(emitted_set.is_disjoint(&owned), "{path:?}: a reclaim contends with another action");

            // Its bookkeeping: each emission is remembered at this tick as a
            // first attempt; every other remembered input is the path's own.
            for alloc in &emitted {
                prop_assert_eq!(next.reclaim_emitted_at.get(alloc), Some(&now));
                prop_assert_eq!(next.reclaim_attempts.get(alloc), Some(&1));
            }
            prop_assert_eq!(
                next.reclaim_emitted_at.keys().cloned().collect::<BTreeSet<_>>(),
                emitted_set,
                "{:?}: bookkeeping only for emitted reclaims",
                path,
            );
            prop_assert_eq!(without_reclaim_bookkeeping(&next), without_reclaim_bookkeeping(&base_next));
        }

        /// Outcome anchor: OUT-ND295-SHARED-SWITCH.
        /// S-ND295-55 — A pending restart owns its predecessor until it is due
        /// at the cap; superseded leftovers are reclaimed meanwhile.
        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn a_pending_restart_owns_its_predecessor_until_due_at_the_cap(
            held in prop_oneof![2..CAP - 1, (CAP - 1)..=(CAP + 1), (CAP + 2)..=u32::MAX],
            predecessor_lease in prop::sample::select(vec![
                GuestAttachmentLease::Admitted,
                GuestAttachmentLease::Retiring,
            ]),
            leftover_lease in prop::sample::select(vec![
                GuestAttachmentLease::Admitted,
                GuestAttachmentLease::Retiring,
            ]),
            attempts in 0..RESTART_BACKOFF_CEILING,
            offset_ms in -1_000_i64..=5_000,
        ) {
            let leftover = aid(0);
            let predecessor = aid(1);
            let rows = [
                row(0, RowFact::Crashed, WorkloadKind::Service),
                row(1, RowFact::Crashed, WorkloadKind::Service),
            ];
            let snapshot = observation(
                held,
                0,
                BTreeMap::from([
                    (leftover.clone(), leftover_lease),
                    (predecessor.clone(), predecessor_lease),
                ]),
            );
            let (desired, actual) = states(Intent::Declared, WorkloadKind::Service, rows, &snapshot);
            let seen_at = at(NOW_MS);
            let prior = view(
                [(leftover.clone(), 0), (predecessor.clone(), attempts)],
                Some((predecessor.clone(), seen_at)),
            );
            let deadline = seen_at + backoff_for_attempt(attempts);
            let now = if offset_ms < 0 {
                before(deadline, offset_ms.unsigned_abs())
            } else {
                deadline + Duration::from_millis(offset_ms.unsigned_abs())
            };
            let due = offset_ms >= 0;

            let (actions, _next) = reconcile(&desired, &actual, &prior, now);

            let mut expected = vec![leftover];
            if due && held >= CAP {
                expected.push(predecessor.clone());
            }
            prop_assert_eq!(
                reclaimed(&actions),
                expected,
                "held {}, due {}: the leftover is always reclaimed; the predecessor only when due at the cap",
                held,
                due,
            );
            let restarted = actions.iter().any(|action| {
                matches!(action, Action::RestartAllocation { alloc_id, .. } if *alloc_id == predecessor)
            });
            prop_assert_eq!(restarted, due && held < CAP, "held {}, due {}: restart emission", held, due);
        }

        /// Outcome anchor: OUT-ND295-SHARED-SWITCH.
        /// S-ND295-55 — A failing reclaim backs off one second and never stops.
        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn a_failing_reclaim_backs_off_one_second_and_never_stops(
            failures in 1_u32..=(RESTART_BACKOFF_CEILING * 3),
            early_ms in 1_u64..=999,
            late_ms in 0_u64..=500,
        ) {
            prop_assert_eq!(RESTART_BACKOFF_DURATION, Duration::from_secs(1), "the cadence is one second");
            // A restart predecessor whose one-shot cleanup failed: its lease
            // is Retiring while its successor runs.
            let predecessor = aid(0);
            let successor = aid(1);
            let rows = [
                row(0, RowFact::Crashed, WorkloadKind::Service),
                row(1, RowFact::Running, WorkloadKind::Service),
            ];
            let leased = observation(
                2,
                1,
                BTreeMap::from([
                    (predecessor.clone(), GuestAttachmentLease::Retiring),
                    (successor.clone(), GuestAttachmentLease::Admitted),
                ]),
            );
            let (desired, actual) =
                states(Intent::Declared, WorkloadKind::Service, rows.clone(), &leased);
            let mut current = view([(predecessor.clone(), 0), (successor.clone(), 1)], None);
            let mut now: UnixInstant = at(NOW_MS);

            for attempt in 1..=failures {
                let (actions, next) = reconcile(&desired, &actual, &current, now);
                prop_assert_eq!(
                    reclaimed(&actions),
                    vec![predecessor.clone()],
                    "attempt {} at {:?}: the reclaim is emitted with no attempt ceiling",
                    attempt,
                    now,
                );
                prop_assert_eq!(next.reclaim_attempts.get(&predecessor), Some(&attempt));
                prop_assert_eq!(next.reclaim_emitted_at.get(&predecessor), Some(&now));
                let deadline = now + backoff_for_attempt(attempt);
                prop_assert_eq!(
                    next_evaluation_at(&desired, &actual, &next, now),
                    Some(deadline),
                    "attempt {}: the workload wakes at the reclaim deadline",
                    attempt,
                );

                // The dispatch failed and the runtime re-evaluates before the
                // deadline: nothing is re-emitted and nothing is remembered.
                let early = before(deadline, early_ms);
                let (early_actions, early_next) = reconcile(&desired, &actual, &next, early);
                prop_assert!(
                    reclaimed(&early_actions).is_empty(),
                    "attempt {attempt}: no re-emission {early_ms} ms before the deadline"
                );
                prop_assert_eq!(&early_next.reclaim_attempts, &next.reclaim_attempts);
                prop_assert_eq!(&early_next.reclaim_emitted_at, &next.reclaim_emitted_at);

                current = early_next;
                now = deadline + Duration::from_millis(late_ms);
            }

            // The lease is released: nothing is emitted, the entries are
            // pruned, and no reclaim deadline remains.
            let released = observation(
                1,
                0,
                BTreeMap::from([(successor, GuestAttachmentLease::Admitted)]),
            );
            let (desired_released, actual_released) =
                states(Intent::Declared, WorkloadKind::Service, rows, &released);
            let (actions, pruned) = reconcile(&desired_released, &actual_released, &current, now);
            prop_assert!(reclaimed(&actions).is_empty(), "a released lease is never reclaimed");
            prop_assert!(!pruned.reclaim_attempts.contains_key(&predecessor));
            prop_assert!(!pruned.reclaim_emitted_at.contains_key(&predecessor));
            prop_assert_eq!(next_evaluation_at(&desired_released, &actual_released, &pruned, now), None);
        }
    }
}

/// RESTART-SSOT regression obligation 4 (GH #324; feature-delta § *Restart
/// decision*): `restart_after_failure` — the decision
/// `ReconcilerRuntime::restart_status_for_alloc` returns as its `.1` — is
/// `true` exactly when one `WorkloadLifecycle::reconcile` over the workload,
/// past the backoff deadline and below the guest-attachment cap, emits
/// `RestartAllocation` for the current allocation. Generated over every
/// workload kind, the restart count around the ceiling, a pending desired
/// generation, the intent (declared, stopped, absent) and a current row of
/// every class, after a lineage of intentionally stopped and
/// platform-reclaimed rows (the shape the delta's "single row" paragraph
/// proves production produces). A mutation of the predicate's `<`, of either
/// exemption, of the `Draining`, `run_desired` or Job clause fails it; a
/// `kind == Job` → `kind != Service` mutation fails on a `Schedule` row. The
/// accessor's own projection of this decision is pinned by obligations 1–3
/// (`reconciler_runtime` tests).
#[cfg(test)]
#[allow(clippy::expect_used)]
mod restart_ssot_agreement {
    use proptest::prelude::*;

    use overdrive_core::aggregate::WorkloadKind;
    use overdrive_core::reconcilers::Action;
    use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow};
    use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};

    use super::netns_density_lifecycle_fixture::{
        Intent, RowFact, at, observation, reconcile, row, states, view,
    };
    use super::{RESTART_BACKOFF_CEILING, current_alloc, restart_after_failure};

    /// The current row's class (feature-delta obligation 4's list).
    #[derive(Debug, Clone, Copy)]
    enum Class {
        /// `Failed` with a crash exit.
        Crashed,
        /// `Terminated` with a crash exit.
        ExitedCrashed,
        /// `Failed` because the driver refused the start.
        StartRejected,
        /// `Terminated` by a liveness kill (crash-class, ADR-0087 D5).
        LivenessKilled,
        /// `Terminated` by platform reclamation (ADR-0083).
        PlatformReclaimed,
        OperatorStopped,
        GcStopped,
        Draining,
        Running,
        Pending,
        /// A Job exit already finalized `Completed`.
        NaturalExitCompleted,
        /// A crash already finalized `BackoffExhausted`.
        BackoffExhausted,
    }

    const CLASSES: [Class; 12] = [
        Class::Crashed,
        Class::ExitedCrashed,
        Class::StartRejected,
        Class::LivenessKilled,
        Class::PlatformReclaimed,
        Class::OperatorStopped,
        Class::GcStopped,
        Class::Draining,
        Class::Running,
        Class::Pending,
        Class::NaturalExitCompleted,
        Class::BackoffExhausted,
    ];

    fn current_row(suffix: u32, class: Class, kind: WorkloadKind) -> AllocStatusRow {
        let stopped = |by| AllocStatusRow {
            state: AllocState::Terminated,
            reason: Some(TransitionReason::Stopped { by: StoppedBy::Reconciler }),
            terminal: Some(TerminalCondition::Stopped { by }),
            ..row(suffix, RowFact::ExitedCrashed, kind)
        };
        match class {
            Class::Crashed => row(suffix, RowFact::Crashed, kind),
            Class::ExitedCrashed => row(suffix, RowFact::ExitedCrashed, kind),
            Class::StartRejected => AllocStatusRow {
                reason: Some(TransitionReason::VmKernelNotFound { path: "/srv/vm/kernel".into() }),
                ..row(suffix, RowFact::Crashed, kind)
            },
            Class::LivenessKilled => stopped(StoppedBy::LivenessProbe),
            Class::PlatformReclaimed => AllocStatusRow {
                state: AllocState::Terminated,
                reason: Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed }),
                terminal: None,
                ..row(suffix, RowFact::ExitedCrashed, kind)
            },
            Class::OperatorStopped => row(suffix, RowFact::OperatorStopped, kind),
            Class::GcStopped => row(suffix, RowFact::GcStopped, kind),
            Class::Draining => row(suffix, RowFact::Draining, kind),
            Class::Running => row(suffix, RowFact::Running, kind),
            Class::Pending => row(suffix, RowFact::Pending, kind),
            Class::NaturalExitCompleted => row(suffix, RowFact::JobCompleted, kind),
            Class::BackoffExhausted => row(suffix, RowFact::BackoffExhausted, kind),
        }
    }

    /// An earlier row of the lineage: intentionally stopped or reclaimed.
    fn earlier_row(suffix: u32, reclaimed: bool, kind: WorkloadKind) -> AllocStatusRow {
        if reclaimed {
            current_row(suffix, Class::PlatformReclaimed, kind)
        } else {
            current_row(suffix, Class::OperatorStopped, kind)
        }
    }

    impl Class {
        /// Whether a launch can follow a row of this class and end before it ran: the row has
        /// ended and carries no final claim (a `Running` or `Pending` row is still live, a finished
        /// Job or an exhausted budget is final). A Job (or Schedule) row that ended on its own is
        /// final too: a Job relaunches only after a platform reclamation or a stop its operator
        /// lifted.
        const fn can_precede_an_abandoned_launch(self, kind: WorkloadKind) -> bool {
            match self {
                Self::Draining
                | Self::Running
                | Self::Pending
                | Self::NaturalExitCompleted
                | Self::BackoffExhausted => false,
                Self::PlatformReclaimed | Self::OperatorStopped => true,
                Self::Crashed
                | Self::ExitedCrashed
                | Self::StartRejected
                | Self::LivenessKilled
                | Self::GcStopped => matches!(kind, WorkloadKind::Service),
            }
        }

        /// An intentional stop: only a committed generation lifts it, so a launch after it was
        /// issued for a pending generation.
        const fn is_intentional_stop(self) -> bool {
            matches!(self, Self::OperatorStopped | Self::GcStopped)
        }
    }

    /// A launch that ended before it ran (`Terminated`, no terminal claim, never started).
    fn abandoned_row(suffix: u32, lost: bool, kind: WorkloadKind) -> AllocStatusRow {
        AllocStatusRow {
            state: AllocState::Terminated,
            reason: Some(if lost {
                TransitionReason::LaunchLostWithControlPlane
            } else {
                TransitionReason::LaunchSuperseded
            }),
            terminal: None,
            started_at: None,
            ..row(suffix, RowFact::ExitedCrashed, kind)
        }
    }

    fn kind_strategy() -> impl Strategy<Value = WorkloadKind> {
        prop::sample::select(vec![WorkloadKind::Job, WorkloadKind::Service, WorkloadKind::Schedule])
    }

    fn intent_strategy() -> impl Strategy<Value = Intent> {
        prop::sample::select(vec![Intent::Declared, Intent::Stopped, Intent::Deleted])
    }

    /// An operator stop by the exit observer: reason `Stopped { Operator }`, no terminal.
    fn observer_operator_stopped_row(suffix: u32, kind: WorkloadKind) -> AllocStatusRow {
        AllocStatusRow {
            reason: Some(TransitionReason::Stopped { by: StoppedBy::Operator }),
            terminal: None,
            ..row(suffix, RowFact::OperatorStopped, kind)
        }
    }

    /// The former disagreement, pinned directly (CONTRACT_SHAPE: pure-function): the current
    /// row is an abandoned launch, the row that ran is operator-stopped, and no generation is
    /// pending, so the operator-stop veto stands and the reconciler places no successor. The
    /// decision gets the inputs `reconcile` derives: `failed` = the current row, `ran` = the
    /// count basis, the restart count of `ran`, and the pending read on `ran`.
    #[test]
    fn restart_after_failure_honours_the_operator_stop_veto_on_the_count_basis() {
        for observer_writer in [false, true] {
            for lost in [false, true] {
                let stopped = if observer_writer {
                    observer_operator_stopped_row(0, WorkloadKind::Service)
                } else {
                    current_row(0, Class::OperatorStopped, WorkloadKind::Service)
                };
                let abandoned = abandoned_row(1, lost, WorkloadKind::Service);
                let refs = [&stopped, &abandoned];
                let no_generation_view =
                    view([(stopped.alloc_id.clone(), 0), (abandoned.alloc_id.clone(), 1)], None);
                assert!(
                    !restart_after_failure(
                        WorkloadKind::Service,
                        true,
                        &refs,
                        &no_generation_view,
                        0
                    ),
                    "restart_after_failure must not place a successor while the operator stop \
                     stands (observer writer {observer_writer}, abandoned lost {lost})"
                );

                // The agreement half: one `reconcile` over the same rows, no generation
                // pending, far past every backoff window and below the cap, emits no restart.
                let mut lifecycle_view =
                    view([(stopped.alloc_id.clone(), 0), (abandoned.alloc_id.clone(), 1)], None);
                lifecycle_view.issued_generation.clear();
                let (desired, actual) = states(
                    Intent::Declared,
                    WorkloadKind::Service,
                    vec![stopped.clone(), abandoned.clone()],
                    &observation(0, 0, std::collections::BTreeMap::new()),
                );
                let (actions, _) =
                    reconcile(&desired, &actual, &lifecycle_view, at(1_000 + 24 * 60 * 60 * 1_000));
                assert!(
                    !actions
                        .iter()
                        .any(|action| matches!(action, Action::RestartAllocation { .. })),
                    "reconcile must emit no RestartAllocation while the operator stop stands \
                     (observer writer {observer_writer}, abandoned lost {lost}): {actions:?}"
                );
            }
        }
    }

    proptest! {
        /// CONTRACT_SHAPE: pure-function.
        #[test]
        fn restart_after_failure_agrees_with_one_reconcile(
            kind in kind_strategy(),
            attempts in 0..=2 * RESTART_BACKOFF_CEILING,
            generation_replacement in any::<bool>(),
            intent in intent_strategy(),
            class in prop::sample::select(CLASSES.to_vec()),
            lineage in prop::collection::vec(any::<bool>(), 0..=2),
            abandoned_successor in prop::option::of(any::<bool>()),
        ) {
            let earlier = u32::try_from(lineage.len()).expect("at most two earlier rows");
            let mut rows: Vec<AllocStatusRow> = lineage
                .iter()
                .enumerate()
                .map(|(n, reclaimed)| {
                    earlier_row(u32::try_from(n).expect("small index"), *reclaimed, kind)
                })
                .collect();
            let ran_row = current_row(earlier, class, kind);
            rows.push(ran_row.clone());
            let issued = rows.iter().map(|r| (r.alloc_id.clone(), 0)).chain([(ran_row.alloc_id.clone(), attempts)]);
            let mut lifecycle_view = view(issued, Some((ran_row.alloc_id, at(1_000))));
            lifecycle_view.issued_generation.clear();
            // The launch placed after `ran_row` may have ended before it ran: an abandoned row,
            // the workload's current allocation, carrying a count of its own (a crash restart's
            // `attempts + 1`) that no decision may read. The decision reads the count basis.
            //
            // A finished Job (a Job row carrying a terminal claim, an operator stop included) is
            // never replaced (ADR-0335 item 3, H1): `generation_replacement_pending` reads false
            // for it, so no launch is issued after it and no generation is pending against it.
            // Both inputs below are unreachable for it and are left out.
            let finished_job = kind == WorkloadKind::Job && ran_row.terminal.is_some();
            let abandoned_successor = abandoned_successor
                .filter(|_| class.can_precede_an_abandoned_launch(kind) && !finished_job);
            let generation_replacement = !finished_job
                && (generation_replacement
                    || (abandoned_successor.is_some() && class.is_intentional_stop()));
            if let Some(lost) = abandoned_successor {
                let successor = abandoned_row(earlier + 1, lost, kind);
                lifecycle_view
                    .restart_counts
                    .insert(successor.alloc_id.clone(), attempts.saturating_add(1));
                rows.push(successor);
            }
            let refs: Vec<&AllocStatusRow> = rows.iter().collect();
            let current = current_alloc(&refs).expect("a current row").alloc_id.clone();
            let (mut desired, actual) = states(
                intent,
                kind,
                rows.clone(),
                &observation(0, 0, std::collections::BTreeMap::new()),
            );
            desired.generation = u64::from(generation_replacement);
            let run_desired = desired.job.is_some() && !desired.desired_to_stop;

            // Far past every backoff window, below the attachment cap.
            let now = at(1_000 + 24 * 60 * 60 * 1_000);
            let (actions, _) = reconcile(&desired, &actual, &lifecycle_view, now);
            let restarted = actions.iter().any(|action| matches!(
                action,
                Action::RestartAllocation { alloc_id, .. } if *alloc_id == current
            ));

            prop_assert_eq!(
                restart_after_failure(
                    kind,
                    run_desired,
                    &refs,
                    &lifecycle_view,
                    desired.generation
                ),
                restarted,
                "restart_after_failure must agree with one reconcile: {:?} row of a {:?} at {} \
                 attempts, generation pending {}, intent {:?}, abandoned successor {:?}",
                class, kind, attempts, generation_replacement, intent, abandoned_successor
            );
        }
    }
}

#[cfg(test)]
mod teardown_planner_properties {
    //! Pure properties of the teardown planner. `plan_teardown` and
    //! `remaining_stages` are pure functions over `DeletionFacts`; their
    //! signatures are the driving port at domain scope. Rows are drawn from the
    //! production-reachable `AllocState` set of one workload.

    use std::time::Duration;

    use proptest::prelude::*;

    use overdrive_core::aggregate::WorkloadKind;
    use overdrive_core::aggregate::lineage::{DeletionActor, DeletionRequest, TeardownStage};
    use overdrive_core::id::{AllocationId, ContentHash, NodeId, WorkloadId};
    use overdrive_core::reconcilers::Action;
    use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
    use overdrive_core::wall_clock::UnixInstant;

    use overdrive_core::traits::volume_backing::VolumePresence;

    use super::{Deletion, DeletionFacts, plan_teardown, remaining_stages};

    fn workload() -> WorkloadId {
        WorkloadId::new("planned").expect("valid workload")
    }

    fn deletion(volumes: bool) -> Deletion {
        Deletion {
            request: DeletionRequest {
                actor: DeletionActor::Unattributed,
                requested_at: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000)),
                volumes,
            },
            revision: ContentHash::of(b"deletion-revision"),
            volume: None,
            purge: super::DataplanePurge::Unread,
            addresses: super::AddressReport::Unread,
        }
    }

    fn row(index: usize, state: AllocState) -> AllocStatusRow {
        AllocStatusRow {
            alloc_id: AllocationId::new(&format!("alloc-planned-{index}"))
                .expect("valid allocation"),
            workload_id: workload(),
            node_id: NodeId::new("local").expect("valid node"),
            state,
            updated_at: LogicalTimestamp {
                counter: 1,
                writer: NodeId::new("local").expect("valid node"),
            },
            reason: None,
            detail: None,
            terminal: None,
            stderr_tail: None,
            kind: WorkloadKind::Service,
            listeners: Vec::new(),
            started_at: None,
            workload_addr: None,
            last_terminated: None,
            restart_count: 0,
        }
    }

    fn any_state() -> impl Strategy<Value = AllocState> {
        prop_oneof![
            Just(AllocState::Pending),
            Just(AllocState::Running),
            Just(AllocState::Draining),
            Just(AllocState::Suspended),
            Just(AllocState::Terminated),
            Just(AllocState::Failed),
        ]
    }

    fn rows_of(states: &[AllocState]) -> Vec<AllocStatusRow> {
        states.iter().enumerate().map(|(index, state)| row(index, *state)).collect()
    }

    fn facts_of(rows: &[AllocStatusRow]) -> DeletionFacts<'_> {
        DeletionFacts {
            allocations: rows.iter().collect(),
            volume: None,
            purge: super::DataplanePurge::Landed,
            addresses: super::AddressReport::Read(super::HeldAddresses::default()),
        }
    }

    fn facts_with_volume(rows: &[AllocStatusRow], volume: VolumePresence) -> DeletionFacts<'_> {
        DeletionFacts {
            allocations: rows.iter().collect(),
            volume: Some(volume),
            purge: super::DataplanePurge::Landed,
            addresses: super::AddressReport::Read(super::HeldAddresses::default()),
        }
    }

    fn any_presence() -> impl Strategy<Value = VolumePresence> {
        prop_oneof![
            Just(VolumePresence::Absent),
            Just(VolumePresence::Present),
            Just(VolumePresence::PoolUnavailable),
        ]
    }

    fn is_live(state: AllocState) -> bool {
        matches!(state, AllocState::Pending | AllocState::Running | AllocState::Draining)
    }

    fn stopped(actions: &[Action]) -> Vec<&AllocationId> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::StopAllocation { alloc_id, .. } => Some(alloc_id),
                _ => None,
            })
            .collect()
    }

    proptest! {
        /// The volume stage applies after the allocations end and nowhere
        /// else: a reclaim is emitted only while the pool reports the volume
        /// present and no allocation is live, a pool the node cannot see never
        /// satisfies the stage or completes the deletion, and an absent volume
        /// with nothing live completes.
        #[test]
        fn the_volume_is_reclaimed_only_when_present_with_nothing_live(
            states in prop::collection::vec(any_state(), 0..8),
            presence in any_presence(),
        ) {
            let deletion = deletion(true);
            let rows = rows_of(&states);
            let facts = facts_with_volume(&rows, presence);
            let plan = plan_teardown(&workload(), &deletion, &facts);
            let remaining = remaining_stages(&facts, &deletion.request);
            let live = states.iter().any(|state| is_live(*state));
            let reclaims = plan
                .iter()
                .filter(|action| matches!(action, Action::ReclaimWorkloadVolume { .. }))
                .count();
            let completes = plan
                .iter()
                .any(|action| matches!(action, Action::CompleteWorkloadDeletion { .. }));

            prop_assert_eq!(reclaims, usize::from(!live && presence == VolumePresence::Present));
            prop_assert_eq!(completes, !live && presence == VolumePresence::Absent);
            prop_assert_eq!(
                remaining.contains(&TeardownStage::ErasingVolume),
                presence != VolumePresence::Absent
            );
            if presence == VolumePresence::PoolUnavailable {
                prop_assert!(!completes);
                prop_assert!(remaining.contains(&TeardownStage::ErasingVolume));
            }
            if reclaims == 1 {
                prop_assert_eq!(plan.len(), 1);
            }
        }

        /// A deletion without a volume stage (the request keeps volumes, or the
        /// spec declares none) never reclaims and never lists the stage.
        #[test]
        fn a_deletion_without_a_volume_stage_never_reclaims(
            states in prop::collection::vec(any_state(), 0..8),
            volumes in any::<bool>(),
        ) {
            let deletion = deletion(volumes);
            let rows = rows_of(&states);
            let facts = facts_of(&rows);
            let plan = plan_teardown(&workload(), &deletion, &facts);

            let no_reclaim = plan
                .iter()
                .all(|action| !matches!(action, Action::ReclaimWorkloadVolume { .. }));
            prop_assert!(no_reclaim);
            prop_assert!(!remaining_stages(&facts, &deletion.request)
                .contains(&TeardownStage::ErasingVolume));
        }

        /// Re-planning after the first plan's stops took effect never re-emits
        /// a stop the plan already issued, and never reopens a satisfied stage.
        #[test]
        fn replan_after_applying_the_plan_does_not_repeat_it(
            states in prop::collection::vec(any_state(), 0..8),
            volumes in any::<bool>(),
        ) {
            let deletion = deletion(volumes);
            let rows = rows_of(&states);
            let first = plan_teardown(&workload(), &deletion, &facts_of(&rows));

            let applied: Vec<AllocStatusRow> = rows
                .iter()
                .map(|row| {
                    let stopped_now = stopped(&first).contains(&&row.alloc_id);
                    row_with(row, if stopped_now { AllocState::Terminated } else { row.state })
                })
                .collect();
            let second = plan_teardown(&workload(), &deletion, &facts_of(&applied));

            for alloc_id in stopped(&first) {
                prop_assert!(!stopped(&second).contains(&alloc_id));
            }
            let before = remaining_stages(&facts_of(&rows), &deletion.request);
            let after = remaining_stages(&facts_of(&applied), &deletion.request);
            prop_assert!(after.iter().all(|stage| before.contains(stage)));
            prop_assert_eq!(
                plan_teardown(&workload(), &deletion, &facts_of(&applied)),
                second,
            );
        }

        /// A satisfied stage is never planned again: once no stage remains the
        /// plan is the single completion and stops nothing; while one remains
        /// the plan never completes.
        #[test]
        fn a_satisfied_stage_never_reemits(
            states in prop::collection::vec(any_state(), 0..8),
            volumes in any::<bool>(),
        ) {
            let deletion = deletion(volumes);
            let rows = rows_of(&states);
            let facts = facts_of(&rows);
            let plan = plan_teardown(&workload(), &deletion, &facts);
            let remaining = remaining_stages(&facts, &deletion.request);

            let ending_satisfied = !remaining.contains(&TeardownStage::EndingAllocations);
            let live = states.iter().any(|state| {
                matches!(state, AllocState::Pending | AllocState::Running | AllocState::Draining)
            });
            prop_assert_eq!(ending_satisfied, !live);
            if remaining.is_empty() {
                prop_assert_eq!(plan.len(), 1);
                let is_completion = matches!(&plan[0], Action::CompleteWorkloadDeletion { .. });
                prop_assert!(is_completion);
            } else {
                let only_stops =
                    plan.iter().all(|action| matches!(action, Action::StopAllocation { .. }));
                prop_assert!(only_stops);
            }
        }
    }

    /// What `actual` hydrated of the deletion's volume stage: nothing read yet,
    /// a stage that does not apply, or the pool's report. Each is reachable in
    /// production (`desired` and `actual` are separate reads; the stage applies
    /// only to a volume erase of a spec that declares a volume).
    #[derive(Debug, Clone, Copy)]
    enum HydratedVolume {
        Unread,
        NotApplicable,
        Reported(VolumePresence),
    }

    fn any_hydrated_volume() -> impl Strategy<Value = HydratedVolume> {
        prop_oneof![
            Just(HydratedVolume::Unread),
            Just(HydratedVolume::NotApplicable),
            any_presence().prop_map(HydratedVolume::Reported),
        ]
    }

    /// The `(desired, actual)` pair the reconciler hydrates for a workload whose
    /// head records `deletion`, with `actual` carrying `rows` and the volume
    /// report `hydrated`.
    fn hydrated_pair(
        recorded: Option<Deletion>,
        rows: &[AllocStatusRow],
        hydrated: HydratedVolume,
    ) -> (super::WorkloadLifecycleState, super::WorkloadLifecycleState) {
        use super::netns_density_lifecycle_fixture::{Intent, states};
        use overdrive_core::guest_network::GuestAttachmentOccupancy;
        use overdrive_core::traits::GuestAttachmentObservation;

        let attachments = GuestAttachmentObservation {
            occupancy: GuestAttachmentOccupancy { held: 0, retiring: 0 },
            leases: std::collections::BTreeMap::new(),
        };
        let (mut desired, mut actual) =
            states(Intent::Deleted, WorkloadKind::Job, rows.iter().cloned(), &attachments);
        desired.workload_id = workload();
        actual.workload_id = workload();
        desired.deletion = recorded;
        actual.deletion = match hydrated {
            HydratedVolume::Unread => None,
            HydratedVolume::NotApplicable => Some(Deletion {
                volume: None,
                purge: super::DataplanePurge::Landed,
                addresses: super::AddressReport::Read(super::HeldAddresses::default()),
                ..deletion(false)
            }),
            HydratedVolume::Reported(presence) => Some(Deletion {
                volume: Some(presence),
                purge: super::DataplanePurge::Landed,
                addresses: super::AddressReport::Read(super::HeldAddresses::default()),
                ..deletion(false)
            }),
        };
        (desired, actual)
    }

    proptest! {
        /// The public `remaining_teardown_stages` agrees with the planner the
        /// reconciler runs: the deletion completes (through `reconcile`, the
        /// driving port) exactly when the list is empty, the answer is `None`
        /// exactly when `desired` records no deletion, and the list is the one
        /// `remaining_stages` decides from the same observed facts.
        #[test]
        fn the_public_remaining_agrees_with_the_planner(
            states in prop::collection::vec(any_state(), 0..8),
            volumes in any::<bool>(),
            records_deletion in any::<bool>(),
            hydrated in any_hydrated_volume(),
        ) {
            use super::netns_density_lifecycle_fixture::{at, tick};
            use super::{WorkloadLifecycle, WorkloadLifecycleView};
            use overdrive_core::reconcilers::Reconciler;

            let rows = rows_of(&states);
            let recorded = records_deletion.then(|| deletion(volumes));
            let (desired, actual) = hydrated_pair(recorded, &rows, hydrated);

            let answer = super::remaining_teardown_stages(&desired, &actual);
            prop_assert_eq!(answer.is_none(), !records_deletion);

            if let Some(remaining) = answer {
                let deleting = recorded.expect("a deletion is recorded");
                let facts = super::DeletionFacts::observe(&actual);
                prop_assert_eq!(&remaining, &remaining_stages(&facts, &deleting.request));

                let (actions, _) = WorkloadLifecycle::canonical().reconcile(
                    &desired,
                    &actual,
                    &WorkloadLifecycleView::default(),
                    &tick(at(1_700_000_000_000)),
                );
                let completions = actions
                    .iter()
                    .filter(|action| matches!(action, Action::CompleteWorkloadDeletion { .. }))
                    .count();
                prop_assert_eq!(completions, usize::from(remaining.is_empty()));
                prop_assert_eq!(
                    remaining.contains(&TeardownStage::EndingAllocations),
                    states.iter().any(|state| is_live(*state))
                );
            }
        }
    }

    fn row_with(source: &AllocStatusRow, state: AllocState) -> AllocStatusRow {
        AllocStatusRow { state, ..source.clone() }
    }
}
