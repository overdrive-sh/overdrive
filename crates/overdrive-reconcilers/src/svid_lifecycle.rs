//! `svid-lifecycle` — the workload-SVID reconciler primitives (ADR-0067).
//!
//! This module is the home for the pure `SvidLifecycle` reconciler that
//! converges the in-process held-SVID set against the Running-allocation set
//! (`running ∧ ¬held → IssueSvid`, `running ∧ held(near-expiry) → IssueSvid`
//! rotate, `¬running ∧ held → DropSvid`; ADR-0067 D2, feature-delta D-OC-1).
//! The reconciler, its `State` projection, and its retry-memory `View` land in
//! step 01-04; this step (01-03) defines ONLY the projection the held set
//! yields into the reconciler's `actual`:
//!
//! [`HeldSvidFacts`] — the per-allocation *projection* of a held
//! [`SvidMaterial`](overdrive_core::traits::ca::SvidMaterial) the
//! `IdentityMgr::held_snapshot` surface returns. It carries the two facts the
//! reconciler's `running ∧ ¬held` and near-expiry decisions read — the
//! `spiffe_id` and the `not_after` validity end — and DELIBERATELY NOT the leaf
//! private key: the key never leaves `IdentityMgr` (ADR-0067 K2 — leak
//! resistance; the held `SvidMaterial`'s `leaf_key` stays inside the holder).
//!
//! # Why a projection, not the full `SvidMaterial`
//!
//! The reconciler's `actual` must be a pure value the runtime can hold and
//! compare. Projecting to the two non-secret facts (a) keeps the node-held leaf
//! key off the reconciler's input surface entirely, and (b) gives the
//! near-expiry seam (ADR-0067 rev 3 D8) the `not_after` it compares against
//! `tick.now_unix` — a value that, post the ADR-0063 rev 2 amendment, equals
//! the `issued_certificates` audit row's `not_after` and derives from the same
//! injected clock, so the comparison is sound and DST-deterministic.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use overdrive_core::SpiffeId;
use overdrive_core::aggregate::lineage::in_scope_alloc_rows;
use overdrive_core::ca::WORKLOAD_SVID_TTL;
use overdrive_core::ca::issued_certificate_row::IssuedFor;
// `HeldSvidFacts` relocated to `overdrive_core::identity` per ADR-0086 D6 (it crosses the
// `HeldSvidView` core read-port signature). This module still uses it in
// `SvidLifecycleState::actual` and re-exports it via `reconcilers::mod`.
use overdrive_core::id::{AllocationId, ContentHash, CorrelationKey, NodeId, WorkloadId};
use overdrive_core::identity::HeldSvidFacts;
use overdrive_core::reconcilers::{HydrateError, HydrationContext};
use overdrive_core::traits::observation_store::{AllocState, ObservationRowKind};
use overdrive_core::wall_clock::UnixInstant;

use super::{Action, Reconciler, ReconcilerName, TargetResource, TickContext, backoff_for_attempt};

/// The per-allocation `desired` fact the `SvidLifecycle` reconciler needs to
/// emit [`Action::IssueSvid`] for a Running allocation — the inputs to the pure
/// `SpiffeId::for_workload` derivation plus the issuing node.
///
/// The runtime's hydrate-desired projects one of these per Running
/// `alloc_status` observation row (filtered to the target workload), exactly as
/// the `WorkloadLifecycle` / `ServiceLifecycle` arms project the running set.
/// The `AllocationId` is the [`SvidLifecycleState::desired`] map key;
/// `RunningAlloc` carries the remaining two fields the issuance request names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningAlloc {
    /// The workload the allocation belongs to — the first component of the
    /// derived `spiffe://overdrive.local/workload/<workload>` identity.
    pub workload_id: WorkloadId,
    /// The node the allocation runs on — carried on `IssueSvid` so the action is
    /// self-describing (the `issued_certificates` row's `node_id`, ADR-0067 D2).
    pub node_id: NodeId,
}

/// `desired` / `actual` projection for the `SvidLifecycle` reconciler
/// (ADR-0067 D1/D4).
///
/// As with [`WorkflowLifecycleState`](super::WorkflowLifecycleState), ONE
/// `State` type is instantiated by the runtime in two roles:
///
/// * **`desired`** — `desired` carries the currently-**Running** allocations
///   (`actual` is ignored on this value), keyed by [`AllocationId`].
/// * **`actual`** — `actual` carries the [`IdentityMgr`]-held snapshot
///   (`desired` is ignored on this value), keyed by [`AllocationId`].
///
/// `reconcile` reads `desired.desired` and `actual.actual` / `actual.ever_issued`
/// to converge the two sets. Both maps are [`BTreeMap`] / [`BTreeSet`] for
/// deterministic iteration across DST seeds per `.claude/rules/development.md` §
/// "Ordered-collection choice" — the reconcile body iterates them and the
/// held-set invariant walks the result.
///
/// [`IdentityMgr`]: ../../../overdrive_control_plane/identity_mgr/struct.IdentityMgr.html
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SvidLifecycleState {
    /// The Running-allocation set (the `desired` role). Keyed by
    /// [`AllocationId`]; the value carries the issuance-request fields.
    pub desired: BTreeMap<AllocationId, RunningAlloc>,
    /// The held-SVID snapshot (the `actual` role) — presence of a key means the
    /// allocation is currently held; the value is the non-secret
    /// [`HeldSvidFacts`] projection (`IdentityMgr::held_snapshot`).
    pub actual: BTreeMap<AllocationId, HeldSvidFacts>,
    /// The DURABLE restart-recovery success signal (ADR-0067 rev 5 D10, ADR-0345):
    /// the set of `AllocationId`s observed in the `issued_certificates` audit rows
    /// whose `issued_for` is `Allocation`. A running alloc in this set was
    /// *successfully issued before* (audit-before-hold, ADR-0063 D6 — the row
    /// exists only on a prior successful mint).
    ///
    /// This is the volatile-held-set's durable complement: `¬held ∧ ever_issued`
    /// is the unambiguous *restart marker* (minted-then-lost-hold), distinguished
    /// from `¬held ∧ ¬ever_issued` (genuinely never-succeeded). It is a
    /// recomputed-each-tick projection of the durable audit rows — derived at read
    /// time in `hydrate_actual`, NEVER persisted (the audit row is an existing
    /// observation INPUT the reconciler READS; it writes nothing). Keyed on the
    /// allocation, not the identity: every allocation of a workload shares the
    /// workload identity (ADR-0344), so a sibling allocation never inherits
    /// another's recovery.
    ///
    /// Empty on a `desired`-role value (`hydrate_desired` fills only `desired`);
    /// the reconcile body reads `actual.ever_issued` off the `actual`-role value.
    pub ever_issued: BTreeSet<AllocationId>,
}

/// Per-allocation issue-retry memory — the INPUTS the backoff schedule consumes
/// (ADR-0067 D8; the `development.md` § "Reconciler I/O" `RetryMemory` shape).
///
/// This is retry-policy memory for a FAILED `IssueSvid`, NOT an issuance success
/// fact: there is deliberately NO `serial` (a post-dispatch executor output the
/// pure reconciler cannot know — and the runtime persists `next_view` BEFORE
/// dispatch, so a "success" View could be durably written when the CA / audit
/// write then fails), NO `issued_at`-as-proof, NO `spiffe_id`, and NO derived
/// `expires_at` / `next_renewal_at` deadline. The success fact lives in the
/// `issued_certificates` observation row; "is this alloc held?" is answered by
/// `actual` (the held set), never by the View.
///
/// The backoff DEADLINE is recomputed every tick from these two inputs +
/// [`backoff_for_attempt`] (`last_failure_seen_at + backoff_for_attempt(attempts)`)
/// — never persisted, so a future operator-tunable backoff policy lands without a
/// schema migration (`.claude/rules/development.md` § "Persist inputs, not
/// derived state").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueRetry {
    /// Failed-issue attempt count (input to the backoff schedule).
    #[serde(default)]
    pub attempts: u32,
    /// When the last failed issue was observed (input; the backoff DEADLINE is
    /// recomputed each tick from this + the policy, never persisted).
    #[serde(default = "epoch_zero")]
    pub last_failure_seen_at: UnixInstant,
}

/// Default `last_failure_seen_at` for serde — [`UnixInstant`] does not implement
/// `Default`, so we provide an epoch-zero value for new rows where no failure has
/// been observed yet (the `ServiceMapHydrator::RetryMemory` precedent).
const fn epoch_zero() -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::ZERO)
}

impl Default for IssueRetry {
    fn default() -> Self {
        Self { attempts: 0, last_failure_seen_at: epoch_zero() }
    }
}

/// Typed memory for the `SvidLifecycle` reconciler — RETRY MEMORY ONLY
/// (ADR-0067 D8).
///
/// The View's only job is to let a *failed* `IssueSvid` back off instead of
/// re-firing every tick: it persists, per allocation, the retry inputs
/// ([`IssueRetry`]). It carries NO issuance success fact (no `serial` /
/// `issued_at` / `spiffe_id`) and NO derived future-event field (no `expires_at`
/// / `next_renewal_at`) — those are review-rejection smells per ADR-0067 D8 (the
/// success fact lives in the `issued_certificates` observation row; held-ness is
/// `actual`; the near-expiry deadline is recomputed from the held cert's real
/// `not_after`, read off `actual`).
///
/// SIX derives (incl. `Eq`) — NOT the usual four: the runtime's NextView **diff**
/// compares the returned `next_view` against the prior to decide whether to write
/// through, so `Eq` is required (`reconciler_runtime`'s persist-on-change path).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SvidLifecycleView {
    /// Per-allocation issue-retry memory. An absent entry ⇒ no failed issue
    /// attempt recorded; the next `running ∧ ¬held` tick issues immediately.
    #[serde(default)]
    pub retry: BTreeMap<AllocationId, IssueRetry>,
}

/// The near-expiry threshold (seconds) the LIVE near-expiry rotation branch
/// compares the held cert's REAL `not_after` against (`held.not_after <=
/// tick.now_unix + NEAR_EXPIRY_THRESHOLD_SECS` ⇒ near-expiry; ADR-0067 D8,
/// feature-delta D-OC-3).
///
/// DERIVED from [`WORKLOAD_SVID_TTL`] — it is ½ × the workload-SVID TTL (1800s
/// today, since the TTL is 3600s). It is NOT a bare literal: `Duration::as_secs`
/// and `u64 / 2` are both `const`, so the threshold tracks a TTL-policy change
/// at compile time. Re-issuing at the half-life leaves a full ½-TTL window for
/// the rotate `IssueSvid` to complete and the new leaf to be held before the old
/// one expires.
pub const NEAR_EXPIRY_THRESHOLD_SECS: u64 = WORKLOAD_SVID_TTL.as_secs() / 2;

/// Executor-latency budget reserved before a held cert's `not_after`: the LAST
/// clamped rotation attempt must fire at least this long before expiry so the
/// executor can complete the mint + `issue_and_audit` write + hold-swap and the
/// new leaf is held before the old one dies (ADR-0067 rev 7 D8). A flat
/// latency budget, NOT a scheduling-jitter budget — one tick (~100ms) is too
/// tight under a loaded control plane.
///
/// The rotation re-emit deadline is `min(last_failure_seen_at +
/// backoff_for_attempt(attempts), held.not_after − ROTATION_DEADLINE_MARGIN)`, so
/// a growing backoff knob can never push the next rotation attempt at or past the
/// held cert's `not_after` (the rotation-backoff-clamp invariant). Crate-private
/// (shared with the gateway identity reconciler) — NOT public API per ADR-0067 rev 7.
pub(crate) const ROTATION_DEADLINE_MARGIN: Duration = Duration::from_secs(60);

// ADR-0067 rev 7 invariant guard: the margin must live INSIDE the near-expiry
// window, else the clamp could be pushed past the window it sits in. 60s ≪ 1800s
// today; this const assertion fails the build if a future TTL shrink inverts it.
const _: () = assert!(ROTATION_DEADLINE_MARGIN.as_secs() < NEAR_EXPIRY_THRESHOLD_SECS);

/// The near-expiry predicate: is the held cert's REAL `not_after` within
/// [`NEAR_EXPIRY_THRESHOLD_SECS`] of `now` (ADR-0067 D8)? Inclusive at the
/// boundary (`<=`): a cert expiring at exactly `now + threshold` rotates.
///
/// Extracted into its own function so the threshold-window computation and the
/// `<=` comparison are one named, reviewable predicate. The `<=` boundary is a
/// LIVE mutation target killed by S-OC-03
/// (`near_expiry_boundary_is_inclusive_at_half_ttl`).
fn near_expiry(not_after: UnixInstant, now: UnixInstant) -> bool {
    not_after <= now + Duration::from_secs(NEAR_EXPIRY_THRESHOLD_SECS)
}

/// Recompute the issue retry boundary from persisted inputs and the live
/// policy. The derived deadline is never stored in the View.
fn issue_retry_deadline(retry: &IssueRetry) -> UnixInstant {
    retry.last_failure_seen_at + backoff_for_attempt(retry.attempts)
}

/// Recompute the clamped rotation boundary from persisted retry inputs and the
/// observed held certificate validity end.
fn rotation_retry_deadline(held: &HeldSvidFacts, retry: &IssueRetry) -> UnixInstant {
    let expiry_deadline = UnixInstant::from_unix_duration(
        held.not_after.as_unix_duration().saturating_sub(ROTATION_DEADLINE_MARGIN),
    );
    issue_retry_deadline(retry).min(expiry_deadline)
}

/// The workload-SVID lifecycle reconciler (ADR-0067 D1).
pub struct SvidLifecycle {
    name: ReconcilerName,
}

impl SvidLifecycle {
    /// Construct the canonical `svid-lifecycle` instance.
    ///
    /// # Panics
    ///
    /// Never — `Self::NAME` is a compile-time string literal satisfying every
    /// `ReconcilerName` validation rule.
    #[must_use]
    pub fn canonical() -> Self {
        #[allow(clippy::expect_used)]
        let name = ReconcilerName::new(<Self as Reconciler>::NAME)
            .expect("'svid-lifecycle' is a valid ReconcilerName by construction");
        Self { name }
    }
}

/// Derive the deterministic [`CorrelationKey`] for an identity action against an
/// allocation: `target = "svid-lifecycle/<alloc>"`, `spec_hash =
/// ContentHash::of(<spiffe-uri bytes>)`, `purpose ∈ {"issue-svid",
/// "rotate-svid", "drop-svid"}` (ADR-0067 D2 — the ADR-0035 reconciler-I/O correlation
/// discipline; the content identity is the SVID's own SPIFFE URI, which names the
/// workload and so is stable across ticks and across all allocations of the
/// workload, NOT a per-attempt request id; the per-allocation `target` keeps the
/// keys unique).
fn identity_correlation(
    alloc: &AllocationId,
    spiffe_id: &SpiffeId,
    purpose: &str,
) -> CorrelationKey {
    let target = format!("svid-lifecycle/{alloc}");
    let spec_hash = ContentHash::of(spiffe_id.as_str().as_bytes());
    CorrelationKey::derive(&target, &spec_hash, purpose)
}

#[async_trait::async_trait]
impl Reconciler for SvidLifecycle {
    /// Canonical kebab-case name; single compile-time anchor.
    const NAME: &'static str = "svid-lifecycle";

    type State = SvidLifecycleState;
    type View = SvidLifecycleView;

    fn name(&self) -> &ReconcilerName {
        &self.name
    }

    /// Row-backed: `svid-lifecycle` converges `desired = Running allocs`
    /// against `actual = held leaf-key set`, so an accepted `alloc_status`
    /// transition (a Running → Failed / Terminated fires the
    /// `¬running ∧ held → DropSvid` branch — O2) must wake it (ADR-0084 §5
    /// single-cut migration — the declarative replacement for the deleted
    /// `exit_observer` producer-push). It authors no `alloc_status` rows and
    /// converges by reading them back (ADR-0079), so the interest is
    /// loop-free.
    fn interests(&self) -> &'static [ObservationRowKind] {
        &[ObservationRowKind::AllocStatus]
    }

    /// Every workload with a Running allocation row, unioned with every workload
    /// a held SVID's identity names (D-1a-i): `desired` plus held. `ever_issued`
    /// makes nothing managed, and a held identity that does not invert to a
    /// workload (a gateway identity) is not returned. A read failure is the
    /// whole call's failure.
    async fn managed_targets(
        &self,
        ctx: &HydrationContext<'_>,
    ) -> Result<BTreeSet<TargetResource>, HydrateError> {
        let rows = ctx
            .observation_store
            .alloc_status_rows()
            .await
            .map_err(|e| HydrateError::ObservationRead(e.to_string()))?;
        let mut targets: BTreeSet<TargetResource> = rows
            .iter()
            .filter(|row| row.state == AllocState::Running)
            .map(|row| crate::workload_target(&row.workload_id))
            .collect();
        targets.extend(
            ctx.held_svid_view
                .held_snapshot()
                .values()
                .filter_map(|facts| facts.spiffe_id.workload_id())
                .map(|workload_id| crate::workload_target(&workload_id)),
        );
        Ok(targets)
    }

    /// Pure-sync `reconcile` (ADR-0035 / ADR-0067 D1/D8). Converges
    /// `desired = Running allocs` (`desired.desired`) against
    /// `actual = held set` (`actual.actual`) and maintains the retry-memory View:
    ///
    /// - **`running ∧ ¬held ∧ ever_issued`** (RESTART RECOVERY, ADR-0067 rev 5
    ///   D10) → emit [`Action::IssueSvid`] **IMMEDIATELY, bypassing the backoff
    ///   gate**, and CLEAR the alloc's `IssueRetry` entry. `ever_issued` means the
    ///   allocation is present in `actual.ever_issued` (the
    ///   `issued_certificates` audit-row allocation set, ADR-0345) — an unambiguous restart marker (a prior successful mint whose
    ///   hold was lost when the holder was reset). Evaluated BEFORE the backoff
    ///   gate, so a stale retry entry (a record-on-emit artifact from the prior
    ///   successful issue) can no longer suppress recovery. This is the ordinary
    ///   first-issue branch running again — NOT the gated #40 rotation path.
    /// - **`running ∧ ¬held ∧ ¬ever_issued`** (first-issue / genuinely-failing) →
    ///   emit [`Action::IssueSvid`] carrying the pure-derived
    ///   [`SpiffeId::for_workload`] identity, the issuing `node_id`, and the
    ///   derived `issue-svid` correlation — BUT only when no [`IssueRetry`] entry
    ///   exists for the alloc OR the backoff window has elapsed (`tick.now_unix >=
    ///   last_failure_seen_at + backoff_for_attempt(attempts)`; the deadline is
    ///   recomputed each tick from the persisted inputs + the live policy, NEVER
    ///   persisted). Each emitted `IssueSvid` bumps the alloc's `IssueRetry` in
    ///   `next_view` (`attempts += 1`, `last_failure_seen_at = tick.now_unix`) —
    ///   the `bump_if_dispatched` shape, so a re-issue that then FAILS backs off
    ///   (the pure reconciler infers "still failing" from the alloc remaining
    ///   `¬held ∧ ¬ever_issued` next tick with a retry entry).
    /// - **`¬running ∧ held`** → emit [`Action::DropSvid`] so the executor drops
    ///   the held leaf key (ADR-0067 O2 — leak resistance on stop).
    /// - **`running ∧ held ∧ ¬near-expiry`** → clear-on-success: clear the alloc's
    ///   `IssueRetry` entry (the issue succeeded — it is now in `actual` with a
    ///   full-TTL `not_after`; this is also the post-rotation-success landing, a
    ///   completed rotation having advanced `not_after` past the ½-TTL window) and
    ///   converge to no-op (ADR-0067 rev 7 D10).
    /// - **`running ∧ held ∧ near-expiry`** → the LIVE near-expiry ROTATION branch
    ///   (feature-delta D-OC-1/2/3, decision A1): when the held cert's real
    ///   `not_after` (read off `actual`, D4) is within [`NEAR_EXPIRY_THRESHOLD_SECS`]
    ///   (½ × `WORKLOAD_SVID_TTL`) of `tick.now_unix`, emit a rotate
    ///   [`Action::IssueSvid`] carrying the HELD `spiffe_id`, the running
    ///   `node_id`, and a `"rotate-svid"` correlation (distinguishing it from the
    ///   restart-recovery / first-issue `"issue-svid"` path). Internal near-expiry
    ///   reissue is a reconciler ACTION, not a workflow
    ///   (`.claude/rules/workflows.md`). Rev 7: this rotation participates in the
    ///   SAME `IssueRetry` / `backoff_for_attempt` machinery as the first-issue
    ///   path, so a *failed* rotate backs off instead of re-firing every tick. The
    ///   first rotate on a freshly-near-expiry cert fires immediately (no entry
    ///   yet); a re-fire after a failure is suppressed only when BOTH the
    ///   backoff-spacing window has NOT elapsed AND the alloc is outside the expiry
    ///   "panic zone". The re-emit deadline is CLAMPED to
    ///   `min(last_failure_seen_at + backoff_for_attempt(attempts), held.not_after
    ///   − ROTATION_DEADLINE_MARGIN)` — the rotation-backoff-clamp invariant: a
    ///   near-expiry cert is ALWAYS re-attempted before `held.not_after`,
    ///   regardless of the backoff policy. Each emitted rotate BUMPS the entry
    ///   (`attempts += 1`, `last_failure_seen_at = tick.now_unix`); a successful
    ///   rotate lands in `held ∧ ¬near-expiry` next tick, which clears it.
    /// - **GC** — `IssueRetry` entries for allocations no longer Running are
    ///   dropped from `next_view` (mirror `ServiceMapHydrator`'s `retain`).
    ///
    /// The body holds no `.await`, reads wall-clock only via `tick.now_unix`,
    /// consults no RNG, and holds no CA / ObservationStore handle — it builds the
    /// `SpiffeId` purely and passes it in the action; CA I/O is the executor's
    /// (D3). dst-lint holds.
    fn reconcile(
        &self,
        desired: &Self::State,
        actual: &Self::State,
        view: &Self::View,
        tick: &TickContext,
    ) -> (Vec<Action>, Self::View) {
        let mut actions: Vec<Action> = Vec::new();
        let mut next_view = view.clone();

        // Per running alloc, in the ADR-0067 rev 5/rev 7 D10 priority order:
        //   held ∧ ¬near-expiry → success: no-op; clear retry
        //   held ∧ near-expiry  → rotation: IssueSvid backoff-gated + deadline-
        //                         clamped; bump retry on emit (rev 7)
        //   ¬held ∧ ever_issued → restart recovery: IssueSvid IMMEDIATELY
        //                         (bypass the backoff gate); clear retry
        //   ¬held ∧ ¬ever_issued → first-issue / failing: IssueSvid backoff-gated;
        //                          record/keep the failure memory
        for (alloc_id, running) in &desired.desired {
            if let Some(held) = actual.actual.get(alloc_id) {
                // running ∧ held ∧ ¬near-expiry → genuine success (first issue
                // completed OR a prior rotation completed — a completed rotation
                // advances `not_after` to `now + full TTL`, outside the ½-TTL
                // window, so this IS the post-rotation-success landing). Clear any
                // recorded retry memory (clear-on-success) and converge to no-op
                // (ADR-0067 rev 7 D10). The `held ∧ near-expiry` rotation case is
                // handled below.
                if !near_expiry(held.not_after, tick.now_unix) {
                    next_view.retry.remove(alloc_id);
                    continue;
                }

                // running ∧ held ∧ near-expiry → the LIVE near-expiry ROTATION
                // branch (ADR-0067 D8 rev 7; feature-delta D-OC-1/2/3). Internal
                // SVID near-expiry reissue is a reconciler ACTION, not a workflow
                // (`.claude/rules/workflows.md`): a single internal mint+swap with
                // no external DNS-propagation wait. It reads the held cert's REAL
                // `not_after` (`HeldSvidFacts.not_after`, an OBSERVED fact off
                // `actual`, D4 — NOT a View field; there is no `expires_at`
                // anywhere) and participates in the SAME `IssueRetry` /
                // `backoff_for_attempt` machinery as the first-issue path, so a
                // *failed* rotate (a CA / audit-write failure lands no new hold —
                // D6 audit-before-hold — leaving the alloc `held ∧ near-expiry`)
                // backs off instead of re-firing every tick (rev 7 — the hot-loop
                // fix). The FIRST rotate on a freshly-near-expiry cert has no
                // entry yet, so it fires immediately (preserving rev 6's "emit on
                // near-expiry" intent); only a re-fire after a failed rotate backs
                // off.
                //
                // The re-emit DEADLINE is CLAMPED to
                //   min(last_failure_seen_at + backoff_for_attempt(attempts),  // spacing
                //       held.not_after − ROTATION_DEADLINE_MARGIN)             // the wall
                // so a growing backoff knob can NEVER schedule the next rotation
                // attempt at or beyond `held.not_after` (the rotation-backoff-clamp
                // invariant). Suppress this tick IFF BOTH terms suppress — inside
                // the backoff-spacing window AND outside the expiry "panic zone".
                // `UnixInstant` has `Add<Duration>` but no `Sub<Duration>`, so the
                // wall term is written in addition form: `now + MARGIN < not_after`
                // ⇔ `now < not_after − MARGIN`.
                if let Some(retry) = next_view.retry.get(alloc_id) {
                    let inside_backoff_window = tick.now_unix < issue_retry_deadline(retry);
                    let outside_panic_zone =
                        tick.now_unix + ROTATION_DEADLINE_MARGIN < held.not_after;
                    if inside_backoff_window && outside_panic_zone {
                        // Suppress the rotate this tick — preserve the entry
                        // UNCHANGED (NOT cleared, NOT bumped) so the deadline
                        // recomputes identically next tick.
                        continue;
                    }
                }

                // Emit the rotate (no entry yet, OR backoff elapsed, OR in the
                // panic zone) and BUMP the retry entry — the `bump_if_dispatched`
                // shape, so a re-emit that then FAILS backs off. Persist INPUTS
                // (`attempts`, `last_failure_seen_at`), never the deadline. A
                // SUCCESSFUL rotate advances `not_after` to `now + full TTL` →
                // next tick lands in `held ∧ ¬near-expiry` → clear (above).
                let correlation = identity_correlation(alloc_id, &held.spiffe_id, "rotate-svid");
                actions.push(Action::IssueSvid {
                    alloc_id: alloc_id.clone(),
                    spiffe_id: held.spiffe_id.clone(),
                    node_id: running.node_id.clone(),
                    correlation,
                });
                let entry = next_view.retry.entry(alloc_id.clone()).or_default();
                entry.attempts = entry.attempts.saturating_add(1);
                entry.last_failure_seen_at = tick.now_unix;
                continue;
            }

            // ¬held — derive the workload identity once; it names the SVID the
            // action requests.
            let spiffe_id = SpiffeId::for_workload(&running.workload_id);

            // ¬held ∧ ever_issued → RESTART RECOVERY (ADR-0067 rev 5 D10): a
            // prior successful mint whose hold was lost to a control-plane
            // restart, proven by the `issued_certificates` audit row's identity
            // allocation being in `actual.ever_issued`. Re-issue IMMEDIATELY, BYPASSING the
            // backoff gate — and clear any stale retry entry, because a durable
            // success is proven (no failure is pending). This is the fix for the
            // `restart_after_successful_issue_before_clear` defect: the
            // `ever_issued` check is evaluated BEFORE the backoff gate, so a stale
            // retry entry (a record-on-emit artifact from the prior successful
            // issue) can no longer suppress recovery. It is the ordinary
            // first-issue branch running again because the holder was reset —
            // NOT the gated #40 rotation path.
            if actual.ever_issued.contains(alloc_id) {
                next_view.retry.remove(alloc_id);
                let correlation = identity_correlation(alloc_id, &spiffe_id, "issue-svid");
                actions.push(Action::IssueSvid {
                    alloc_id: alloc_id.clone(),
                    spiffe_id,
                    node_id: running.node_id.clone(),
                    correlation,
                });
                continue;
            }

            // ¬held ∧ ¬ever_issued — first-issue / genuinely-failing path. Backoff
            // gate: emit only when no prior failed attempt is recorded OR the
            // backoff window has elapsed. The DEADLINE is recomputed here from the
            // persisted inputs (`attempts` + `last_failure_seen_at`) + the live
            // `backoff_for_attempt` policy — never persisted (a `next_attempt_at`
            // field would be a persist-derived-state smell;
            // `.claude/rules/development.md` § "Persist inputs, not derived
            // state").
            if let Some(retry) = next_view.retry.get(alloc_id) {
                let deadline = issue_retry_deadline(retry);
                if tick.now_unix < deadline {
                    // Inside the backoff window — suppress the re-issue this
                    // tick; the retry entry is preserved (NOT cleared, NOT
                    // bumped) so the deadline recomputes identically next tick.
                    continue;
                }
            }

            let correlation = identity_correlation(alloc_id, &spiffe_id, "issue-svid");
            actions.push(Action::IssueSvid {
                alloc_id: alloc_id.clone(),
                spiffe_id,
                node_id: running.node_id.clone(),
                correlation,
            });

            // Record the attempt: bump the retry memory so a re-issue that then
            // FAILS backs off (the alloc remains `¬held` next tick with a
            // recorded entry). Persist INPUTS — `attempts` (count) and
            // `last_failure_seen_at` (`tick.now_unix`, the observation
            // timestamp), never the deadline.
            let entry = next_view.retry.entry(alloc_id.clone()).or_default();
            entry.attempts = entry.attempts.saturating_add(1);
            entry.last_failure_seen_at = tick.now_unix;
        }

        // ¬running ∧ held → DropSvid.
        for (alloc_id, held) in &actual.actual {
            if desired.desired.contains_key(alloc_id) {
                continue;
            }
            let correlation = identity_correlation(alloc_id, &held.spiffe_id, "drop-svid");
            actions.push(Action::DropSvid { alloc_id: alloc_id.clone(), correlation });
        }

        // GC: drop retry memory for allocations no longer in the Running set
        // (mirror `ServiceMapHydrator`'s `retain`). The clear-on-success path
        // above already removed entries for now-held running allocs; this prunes
        // entries for allocs that have left the running set entirely.
        next_view.retry.retain(|alloc_id, _| desired.desired.contains_key(alloc_id));

        // The §18 self-re-enqueue gate treats an all-Noop vector as "converged
        // this tick"; emit a single Noop when nothing needed doing so the gate
        // reads the converged shape (mirrors `WorkflowLifecycle::reconcile`).
        if actions.is_empty() {
            actions.push(Action::Noop);
        }

        (actions, next_view)
    }

    /// Return the earliest future boundary for a suppressed issue or rotate.
    ///
    /// This mirrors the two no-action gates in [`Self::reconcile`], but keeps
    /// the policy here with the SVID lifecycle rather than making the runtime
    /// infer it from View shape alone.
    fn next_evaluation_at(
        &self,
        desired: &Self::State,
        actual: &Self::State,
        next_view: &Self::View,
        tick: &TickContext,
    ) -> Option<UnixInstant> {
        let first_issue_deadlines = desired.desired.keys().filter_map(|alloc_id| {
            if actual.actual.contains_key(alloc_id) {
                return None;
            }
            if actual.ever_issued.contains(alloc_id) {
                return None;
            }
            next_view.retry.get(alloc_id).map(issue_retry_deadline)
        });

        let rotation_deadlines = desired.desired.keys().filter_map(|alloc_id| {
            let held = actual.actual.get(alloc_id)?;
            if !near_expiry(held.not_after, tick.now_unix) {
                return None;
            }
            let retry = next_view.retry.get(alloc_id)?;
            Some(rotation_retry_deadline(held, retry))
        });

        first_issue_deadlines
            .chain(rotation_deadlines)
            .filter(|deadline| *deadline > tick.now_unix)
            .min()
    }

    /// Hydrate the `desired` set — the Running allocations for this workload
    /// (ADR-0067 D1; moved off `reconciler_runtime::hydrate_svid_desired_running`
    /// + `svid_desired_state`, ADR-0086 S3).
    async fn hydrate_desired(
        &self,
        ctx: &HydrationContext<'_>,
        target: &TargetResource,
    ) -> Result<Self::State, HydrateError> {
        let workload_id = super::workload_id_from_target(target)?;
        let desired = hydrate_svid_desired_running(ctx, &workload_id).await?;
        Ok(svid_desired_state(desired))
    }

    /// Hydrate the `actual` set — the held-set-as-`actual` (filtered to the
    /// target workload by identity equality with `SpiffeId::for_workload`, ADR-0067 D5b) PLUS the
    /// durable `ever_issued` audit-row signal (moved off
    /// `reconciler_runtime::hydrate_svid_actual_held`, ADR-0086 S3).
    async fn hydrate_actual(
        &self,
        ctx: &HydrationContext<'_>,
        target: &TargetResource,
    ) -> Result<Self::State, HydrateError> {
        let workload_id = super::workload_id_from_target(target)?;
        hydrate_svid_actual_held(ctx, &workload_id).await
    }
}

// ---------------------------------------------------------------------------
// Hydration bodies — moved off the central `reconciler_runtime` free fns
// (ADR-0086 S3).
// ---------------------------------------------------------------------------

/// Project the `desired` set — the Running allocations for `workload_id`.
async fn hydrate_svid_desired_running(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<BTreeMap<AllocationId, RunningAlloc>, HydrateError> {
    let rows = ctx
        .observation_store
        .alloc_status_rows()
        .await
        .map_err(|e| HydrateError::ObservationRead(e.to_string()))?;
    // Only the current incarnation's rows: the head read scopes them. A workload
    // with no head has no incarnation and no Running allocation to issue for.
    let Some(head) = crate::workload_lifecycle::read_head(ctx, workload_id).await? else {
        return Ok(BTreeMap::new());
    };
    let mut desired: BTreeMap<AllocationId, RunningAlloc> = BTreeMap::new();
    for row in in_scope_alloc_rows(&head, workload_id, rows.iter())
        .into_iter()
        .filter(|r| r.state == AllocState::Running)
    {
        desired.insert(
            row.alloc_id.clone(),
            RunningAlloc { workload_id: row.workload_id.clone(), node_id: row.node_id.clone() },
        );
    }
    Ok(desired)
}

/// Build the `desired`-role `SvidLifecycleState` from the Running-allocation
/// set; the `actual` / `ever_issued` fields are filled by the actual-side
/// projection.
const fn svid_desired_state(desired: BTreeMap<AllocationId, RunningAlloc>) -> SvidLifecycleState {
    SvidLifecycleState { desired, actual: BTreeMap::new(), ever_issued: BTreeSet::new() }
}

/// Project the `actual` set — the held snapshot filtered to the target workload,
/// plus the global `ever_issued` audit-row allocation set.
async fn hydrate_svid_actual_held(
    ctx: &HydrationContext<'_>,
    workload_id: &WorkloadId,
) -> Result<SvidLifecycleState, HydrateError> {
    let actual = ctx
        .held_svid_view
        .held_snapshot()
        .into_iter()
        .filter(|(_, facts)| facts.spiffe_id == SpiffeId::for_workload(workload_id))
        .collect();
    let audit_rows = ctx
        .observation_store
        .issued_certificate_rows()
        .await
        .map_err(|e| HydrateError::ObservationRead(e.to_string()))?;
    let ever_issued: BTreeSet<AllocationId> = audit_rows
        .into_iter()
        .filter_map(|row| match row.issued_for {
            IssuedFor::Allocation(alloc_id) => Some(alloc_id),
            IssuedFor::Gateway => None,
        })
        .collect();
    Ok(SvidLifecycleState { desired: BTreeMap::new(), actual, ever_issued })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Instant;

    use super::{
        HeldSvidFacts, IssueRetry, RunningAlloc, SvidLifecycle, SvidLifecycleState,
        SvidLifecycleView,
    };
    use overdrive_core::SpiffeId;
    use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
    use overdrive_core::reconcilers::{Reconciler, TickContext};
    use overdrive_core::wall_clock::UnixInstant;
    use std::time::Duration;

    /// `HeldSvidFacts` is a faithful two-field projection: constructing it from a
    /// `spiffe_id` + `not_after` exposes exactly those two values back through
    /// its public fields. This pins the projection shape the
    /// `IdentityMgr::held_snapshot` surface produces (01-03) and the
    /// `SvidLifecycle` reconciler `actual` consumes (01-04) — a regression that
    /// dropped or swapped a field is caught here.
    #[test]
    fn held_svid_facts_carries_the_identity_and_validity_end() {
        let spiffe = SpiffeId::new("spiffe://overdrive.local/workload/payments")
            .expect("valid workload SpiffeId");
        let not_after = UnixInstant::from_unix_duration(Duration::from_secs(1_700_003_600));

        let facts = HeldSvidFacts { spiffe_id: spiffe.clone(), not_after };

        assert_eq!(facts.spiffe_id, spiffe, "projection preserves the held identity");
        assert_eq!(facts.not_after, not_after, "projection preserves the validity-window end");
    }

    /// CONTRACT_SHAPE: pure-function.
    #[test]
    fn retry_deadline_hook_returns_only_the_earliest_future_issue_or_rotation_boundary() {
        let workload_id = WorkloadId::new("payments").expect("valid workload id");
        let alloc_id = AllocationId::new("payments-0").expect("valid allocation id");
        let node_id = NodeId::new("node-0").expect("valid node id");
        let spiffe_id = SpiffeId::for_workload(&workload_id);
        let running = RunningAlloc { workload_id, node_id };
        let mut desired_allocs = BTreeMap::new();
        desired_allocs.insert(alloc_id.clone(), running);
        let desired =
            SvidLifecycleState { desired: desired_allocs, ..SvidLifecycleState::default() };
        let seen_at = UnixInstant::from_unix_duration(Duration::from_secs(100));
        let mut retry = BTreeMap::new();
        retry.insert(alloc_id.clone(), IssueRetry { attempts: 1, last_failure_seen_at: seen_at });
        let view = SvidLifecycleView { retry };
        let actual = SvidLifecycleState::default();
        let tick = TickContext {
            now: Instant::now(),
            now_unix: seen_at,
            tick: 0,
            deadline: Instant::now() + Duration::from_secs(1),
            nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
        };

        let reconciler = SvidLifecycle::canonical();
        assert_eq!(
            reconciler.next_evaluation_at(&desired, &actual, &view, &tick),
            Some(seen_at + Duration::from_secs(1)),
            "unheld, never-issued allocation owns the future retry boundary",
        );

        let held = HeldSvidFacts {
            spiffe_id,
            not_after: UnixInstant::from_unix_duration(Duration::from_secs(1_800)),
        };
        let actual = SvidLifecycleState {
            actual: BTreeMap::from([(alloc_id.clone(), held)]),
            ..SvidLifecycleState::default()
        };
        let rotation_seen_at = UnixInstant::from_unix_duration(Duration::from_secs(3_000));
        let rotation_view = SvidLifecycleView {
            retry: BTreeMap::from([(
                alloc_id,
                IssueRetry { attempts: 1, last_failure_seen_at: rotation_seen_at },
            )]),
        };
        assert_eq!(
            reconciler.next_evaluation_at(&desired, &actual, &rotation_view, &tick),
            Some(UnixInstant::from_unix_duration(Duration::from_secs(1_740))),
            "near-expiry rotation is clamped to not_after minus its margin",
        );
    }
}
