# RCA: ServiceLifecycle View and terminal allocation rows are never pruned (GH #320)

Investigated at HEAD `02d0787b7` (branch `marcus-sa/nw-bugfix-servicelifecycle-view`). Read-only; no source changed.
All paths are relative to the repo root. Line numbers are current HEAD, not the issue's.

## 0. Verdict in brief

- **Root cause (1-2 sentences):** nothing in the system owns end-of-life for a terminal allocation. The `ObservationStore` trait has no delete or archive for `alloc_status` / probe-result rows, and no reconciler prunes its per-alloc `View` state. `ServiceLifecycle` hydrates *every row the workload ever had* and treats "row exists" as "alloc is relevant", so the View's dedup sets (`terminal_announced`, `stable_announced`) are load-bearing for every dead alloc and cannot be pruned independently.
- **The issue is partly stale.** Four of the cited maps no longer exist (removed by commit `60fd13746` "implement probe run counting", ADR-0191). The liveness "re-insert every tick" claim is **refuted** at HEAD.
- **Severity is lower than filed for the crash-loop / liveness path.** `WorkloadLifecycle` caps non-exempt restarts at `RESTART_BACKOFF_CEILING = 5`. Unbounded growth needs the exempt paths (platform reclamation, operator `workload restart` generation replacement) or very long lifetimes.

## 1. Verification of every cited claim against HEAD

`ServiceLifecycleView` at HEAD (`crates/overdrive-reconcilers/src/service_lifecycle.rs:278-339`) has exactly **four** fields:

```rust
pub struct ServiceLifecycleView {
    pub stable_announced: BTreeSet<AllocationId>,                                   // :284
    pub observed: BTreeSet<AllocationId>,                                           // :301
    pub terminal_announced: BTreeSet<AllocationId>,                                 // :330
    #[serde(default)]
    pub liveness_last_acted_run: BTreeMap<(AllocationId, ProbeIdx), ProbeRunSeq>,   // :338
}
```

| Issue claim | Status | Current evidence |
|---|---|---|
| `observed` insert-only (`:511`) | **Confirmed**, now `:502` | `next_view.observed.insert(alloc_id.clone());` |
| `stable_announced` insert-only (`:554`, `:578`) | **Confirmed**, now `:531`, `:555` | only `.insert`s |
| `terminal_announced` insert-only (`:603`, `:621`, `:639`) | **Confirmed**, now `:580`, `:598`, `:619` | only `.insert`s |
| `startup_attempts_per_alloc`, `startup_last_fail_seen_at` kept on startup failure | **Refuted / stale: fields do not exist** | removed in `60fd13746` (2026-10-28). `git show 60fd13746^:.../service_lifecycle.rs` still has `startup_attempts_per_alloc` at :277. Attempts are now read from the producer's row streak (`:607-611`, `row.same_status_runs`). |
| `readiness_consecutive_successes` leak | **Refuted / stale: field does not exist** | same commit. `compute_backend_healthy` reads `row.same_status_runs` (`:1150-1154`). |
| `liveness_consecutive_failures` re-inserted every tick on a dead alloc | **Refuted / stale** | field does not exist; replaced by `liveness_last_acted_run`, which is written only on emission (below). |
| `ViewStore::delete` exists, nothing calls it | **Confirmed** | declared `crates/overdrive-control-plane/src/view_store/mod.rs:219`; impls `redb.rs`, `overdrive-sim/src/adapters/view_store.rs:236`; the only callers are the adapters' own unit tests. `delete` is per `(reconciler, target)` row, not per alloc entry inside a View, so it cannot help here. The trait doc itself says "Phase 1 deferral acceptable". |
| Hydration loops over every alloc with one `list_probe_results_for_alloc` each | **Confirmed**, now `:871-876` | see excerpt below. |
| No `ObservationStore` delete for `alloc_status` / probe rows | **Confirmed** | `crates/overdrive-core/src/traits/observation_store.rs`: the only mutators are `write` (`:1790`), `write_alloc_lifecycle` (`:1802`), `write_probe_result` (`:2209`). `grep delete\|prune\|remove` finds only comment text. |

### 1.1 Liveness claim: the decisive excerpt

```rust
// service_lifecycle.rs:996-1025
fn liveness_terminate_action(alloc_id, fact, latest_row, next_view) -> Option<Action> {
    if !fact.has_liveness_probe { return None; }
    let row = latest_row?;
    let crossed = matches!(&row.status, ProbeStatus::Fail { .. })
        && row.same_status_runs.get() >= fact.liveness_failure_threshold;
    let key = (alloc_id.clone(), ProbeIdx::new(0));
    let newer_than_last_action =
        next_view.liveness_last_acted_run.get(&key).is_none_or(|last| row.run_seq > *last);
    if fact.state != AllocState::Running || !crossed || !newer_than_last_action {
        return None;                                   // <-- non-Running exits BEFORE any insert
    }
    next_view.liveness_last_acted_run.insert(key, row.run_seq);   // :1015 only after deciding to emit
    Some(Action::StopAllocation { .. })
}
```

- `collect_liveness_actions` (`:974-989`) still iterates non-Running allocs that are not in `terminal_announced`, as the issue says. But `liveness_terminate_action` returns `None` for them before touching the View.
- No per-tick counter exists, so there is no per-tick increment, and a dead alloc causes **no** spurious `StopAllocation`.
- `liveness_last_acted_run` gets one entry per alloc that was ever liveness-terminated (one per crossing). It is bounded by the number of liveness kills, which is itself bounded by the restart ceiling (section 3). It is insert-only, but not per-tick.
- A non-Running alloc has no behavioural consequence. A `Failed` alloc whose startup never passed is the only dead-alloc case that re-enters the main loop, and it is deduped by `terminal_announced` (`:488`).

**Behavioural consequence beyond memory: none found for the liveness path.** The growth is memory, CBOR size, and fsync cost only. There is one coupling that would turn *pruning* into a behaviour change (section 4.2).

### 1.2 Per-tick cost claims

- Write-through: the runtime elides the fsync when `current == view` (`crates/overdrive-control-plane/src/reconciler_runtime.rs:762-764`). A converged, quiescent workload does **not** re-write its View every tick. The issue's "CBOR write-through and fsync grow without bound every tick" is overstated: it fires only on ticks that change the View, but each such write serialises the whole (growing) blob.
- Hydration cost, `has_alloc_mid_startup_window` and `next_evaluation_at` are confirmed linear in history:
  - `hydrate_service_alloc_facts` (`:854-922`) does `alloc_status_rows()` (full table scan, filtered in memory `:871`) plus one `list_probe_results_for_alloc` per surviving row.
  - `has_alloc_mid_startup_window` (`:345-349`) scans `observed`.
  - `reconcile` loops all of `actual.allocs` (`:473`), and `service_backend_row_actions` / `collect_liveness_actions` loop it again.
  - `WorkloadLifecycle`'s `alloc_status_rows()` and `next_allocation_attempt` scale the same way.

## 2. Five Whys

PROBLEM: a long-lived Service's per-workload View, per-tick hydration, and the observation tables grow with total allocation history rather than with live allocations.

```
WHY 1A (symptom): View sets and hydrated `actual.allocs` grow by one entry per allocation ever minted
  [Evidence: service_lifecycle.rs:502,531,555,580,598,619 only insert; hydrate :871 returns every
   row for the workload; no remove/retain on any view field (grep of next_view.*.remove|retain|clear = none)]
  WHY 2A: the reconciler cannot drop a dead alloc from the View, because the View is the dedup memory for rows that never go away
    [Evidence: :474-490 `continue` on stable_announced / terminal_announced. Without the entry a dead
     Failed row re-enters branches (c)/(b) and re-emits FinalizeFailed, the "latent re-emission bug"
     described in the :310-314 docstring]
    WHY 3A: the row it dedups against is permanent: hydration is "every row of this workload" and the rows are never retired
      [Evidence: hydrate_service_alloc_facts :865-871 `alloc_status_rows()` filtered only by workload_id;
       alloc_status_rows has no state filter; ObservationStore trait has no delete (observation_store.rs
       mutators :1790/:1802/:2209)]
      WHY 4A: the observation layer was designed append/LWW-only. A terminal alloc is just another row, and "relevance" was never a concept
        [Evidence: LWW winner per key, rows carry no archived/retired marker; whitepaper §4 "tombstones, full
         rows over field diffs" is cited in the write() docstring :1777-1778 but no tombstone/GC row family
         exists; ViewStore::delete docstring says "Phase 1 deferral acceptable — leaked rows are bounded
         by reconciler-kind cardinality, not tick count", a premise that holds for per-target rows but
         not for per-alloc entries inside a View]
        WHY 5A (ROOT CAUSE A): no lifecycle owner is assigned to the end-of-life of a terminal allocation
          (row retirement + probe-row retirement + the per-reconciler memory keyed on it). Each reconciler
          therefore keeps its own per-alloc memory forever.
          [Evidence: same insert-only shape in WorkloadLifecycle (restart_counts :2066,
           last_failure_seen_at :2071) and SvidLifecycle.retry; no code path references a retired alloc]

WHY 1B (symptom): the ServiceLifecycle View has no prune step even for state that is provably dead
  [Evidence: reconcile has no end-of-tick retain; liveness_last_acted_run :1015 insert-only]
  WHY 2B: the author treated "keys that appear in actual" as the only universe and never wrote the converse (keys absent from actual)
    WHY 3B: with permanent rows, "absent from actual" never happens, so a naive `retain(in actual)` would be inert, and the
      alternatives (prune by "terminal") are unsafe (section 4)
      WHY 4B: the dedup role of terminal_announced/stable_announced and a workload-wide
        `!terminal_announced.is_empty()` heuristic (:1137) couple View retention to the hydration universe
        [Evidence: compute_backend_healthy :1133-1144 keys on set NON-EMPTINESS, not membership]
        WHY 5B (ROOT CAUSE B): the reconciler's correctness contract (dedup + a successor-gating predicate) is encoded
          in the set of retained ids, not in a derivable relation between rows (e.g. "has a lower-attempt
          predecessor", "is superseded"). So View retention cannot be reasoned about locally.

WHY 1C (symptom): per-tick hydration and `has_alloc_mid_startup_window` cost grows linearly with history
  WHY 2C: hydration reads all rows plus N probe-result lists (N+1 reads)
    WHY 3C: the probe-result table is keyed (alloc_id, role, probe_idx) with no retirement either
      WHY 4C: probe rows were designed as LWW streak carriers (ADR-0191), written by the ProbeRunner; nobody deletes them after the alloc ends
        WHY 5C (ROOT CAUSE C = same family as A): the missing GC for terminal allocations is the root issue, as the issue's caveat says.
```

Branches A and C converge on one root: absent end-of-life ownership. B is the View-local consequence that makes a View-only fix unsafe or inert.

### 2.1 Backwards chain validation

- Root A means rows persist, so hydration is O(history) (1C), so the dedup sets must persist (1A/2A). Consistent.
- Root B means a View prune keyed on "terminal" is unsafe (section 4); a prune keyed on "absent from actual" is safe but inert. Consistent with the View never shrinking despite `ViewStore::delete` existing.
- Cross-check: the liveness map is the only entry that is not row-coupled, and it is bounded by kills. Consistent with section 1.1.
- Completeness gap, flagged as a hypothesis: I did not measure actual blob size. Per-entry cost is about one `AllocationId` string (`alloc-<workload>-<N>`, tens of bytes) in up to three sets, so even thousands of allocs are on the order of 100 KB. The cost is real but slow.

## 3. How severe is it in production? (RESTART_BACKOFF_CEILING)

```rust
// workload_lifecycle.rs:34, 52
pub const RESTART_BACKOFF_CEILING: u32 = 5;
pub const fn restart_decision(attempts: u32, platform_reclaimed: bool, generation_replacement: bool) -> bool {
    attempts < RESTART_BACKOFF_CEILING || platform_reclaimed || generation_replacement
}
// :1226-1234 successor_attempts = predecessor + 1 unless generation_replacement || platform_reclaimed
```

- Crash loops and liveness kills (liveness terminates restart under the SAME budget, `:1142-1180`) increment `restart_counts` along the chain and **never reset on Stable**. Each workload therefore mints at most about 5 chained restarts via crash or liveness before `ServiceFailed`.
- Unbounded alloc minting needs the exempt paths:
  - platform reclamation (`is_platform_reclaimed`, attempts carried unchanged),
  - operator `overdrive workload restart` (generation replacement, attempts carried unchanged).
- Corollary: the issue's "production path: any long-lived Service that restarts repeatedly (crash loops, liveness kills)" overstates. A long-lived Service with occasional reclamations or operator restarts grows slowly and unboundedly. That fits P2, not an incident.

## 4. The critical ordering hazard (question 4)

### 4.1 Does pruning terminal_announced re-trigger emissions?

Reconcile iterates `actual.allocs` = every row of the workload (`:473`). For each alloc id *not* in `stable_announced` / `terminal_announced`, it re-runs the branches:

| Dead alloc shape (row still hydrated) | After its entry is pruned, next tick |
|---|---|
| `Failed`, `started_at = None` | re-inserts `terminal_announced` (`:580`), no action. Harmless churn, but the View toggles, so it is not converged. |
| `Failed`, `started_at = Some`, within startup deadline, no Pass | **Re-emits `FinalizeFailed { ServiceFailed::EarlyExit }`** (`:588-599`) |
| `Failed`/`Pending`, attempts >= max, deadline elapsed, no Pass | **Re-emits `FinalizeFailed { StartupProbeFailed }`** (`:612-620`) |
| `Running` and Stable-announced (live) | pruning it would **re-emit `Stable`**. Live allocs must never be pruned. |
| `Terminated` | `startup_probe_failed_action` returns `None` (`:1192`); only `observed` is re-added (and `has_alloc_mid_startup_window` flips true again until `observed` is cleaned) |

**Verdict:** pruning is safe **only if hydration also stops returning the pruned alloc**. Pruning on a predicate that is true while the row is still hydrated re-emits terminal actions. The runtime's action-emitted self-re-enqueue (`:310-314`) turns this into a hot loop on a dead alloc, which is exactly the busy-loop the dedup was added to prevent (GAP-9).

### 4.2 Second hazard: `compute_backend_healthy` depends on non-emptiness of `terminal_announced`

```rust
// service_lifecycle.rs:1136-1144
if !fact.startup_probes_empty
    && !next_view.terminal_announced.is_empty()
    && !matches!(fact.latest_startup_probe, Some(ProbeStatus::Pass))
{
    // A fresh successor has no startup observation yet. Keep it out of backend eligibility ...
    return false;
}
```

This is a workload-wide "a predecessor ever terminated" heuristic. If the failed predecessor leaves `terminal_announced` while a successor is Running without a startup Pass yet, the set can become empty. A fresh successor (no readiness probe) is then `healthy = true` too early, a silent regression of the successor-gating behaviour. The proptest at `:1295-1315` pins the non-emptiness semantics, so it would also need to change. Any prune that can empty the set needs this predicate re-expressed against `actual` (for example "an alloc with a lower attempt suffix exists in `actual`") **first**. Note the heuristic is already a smell under `.claude/rules/design.md` ("a fallback is a design defect") and `rust.md` (state keyed on set shape).

### 4.3 What predicate is safe?

- **Safe and inert today:** `retain(|id| actual.allocs.contains_key(id))` for all four fields. Retention is keyed on "present in this tick's hydrated `actual`". Because hydration returns every row, it prunes nothing until rows are retired. It becomes correct and effective the moment an observation GC lands (Option B), and is the right View half of that design.
  - Caveat: `actual.allocs` is empty when the workload's Service intent is absent (`hydrate_service_lifecycle_actual` early-returns, `:930-936`). Retain-on-absent would then wipe the View on a transient intent-read miss or a workload delete/re-create. It must be gated on intent present, or it must be a no-op when `allocs` is empty and the spec absent. The same early return happens for `Job` / `Schedule` variants.
- **Safe and effective without row GC (design needed):** define "relevant" = every non-terminal alloc plus the single current alloc (numerically highest attempt, via the existing public `current_alloc` SSOT in `workload_lifecycle.rs` / `alloc_attempt_index`). Filter *both* hydration and View retention with the same predicate. Open questions are in section 5.

## 5. Options

Everything marked **[DESIGN DECISION]** adds public/cross-crate surface or changes ownership and must be surfaced to the user per CLAUDE.md "Implement to the design" and `design.md`. Nothing here is to be invented by a crafter.

### Option A: View-only convergence (no new public API)

Contents:
1. In `ServiceLifecycleReconciler::reconcile`, after the loops, add a single private prune step: `retain` all four fields (`stable_announced`, `observed`, `terminal_announced`, `liveness_last_acted_run` keyed on `.0`) to ids present in `actual.allocs`, **gated on a hydrated spec** (non-empty `actual.allocs` or `service_dataplane` present), to avoid wiping on an intent-read miss.
2. Because hydration is unchanged, this is effective only for rows that vanish. It is a safe no-op today. **A alone does not fix #320's growth.** State this plainly.
3. Optional within A, **only** if the user approves the semantic: hydrate a bounded "relevant" set (all non-terminal allocs + the current alloc + any terminal alloc whose terminal verdict is not yet recorded on the row) and prune the View to the same set. That requires first re-expressing the `:1137` predicate against `actual` (section 4.2) and deciding the "superseded alloc whose EarlyExit was never emitted" semantics (is a silently skipped terminal acceptable? **[DESIGN DECISION]**). Internal-structure choices (private helper names, signature) are the crafter's.
4. Tests (section 7).

Pros: no new trait surface, small blast radius, no CR-SQLite concerns. Cons: without 3 it is inert; with 3 hydration semantics change and the `:1137` gate must be re-derived.

### Option B: A + observation-row GC with a named owner

Needs, all **[DESIGN DECISION]**:
1. **New `ObservationStore` surface**, a new public port method (delete, archive/tombstone, or "retire alloc" family). The trait contract (preconditions, postconditions, edge cases, invariants, DST equivalence harness `LocalObservationStore` vs `SimObservationStore` per `development.md` "Trait definitions specify behavior") must be designed by the architect.
2. **Owner.** Candidates, with the evidence for each:
   - `WorkloadLifecycle`: sole restart authority, mints alloc ids, owns `current_alloc` / `restart_counts`; natural owner of "this alloc is superseded and finalized". It already pairs a GC branch (`desired.job.is_none()`, `:826-830` region).
   - exit observer (`crates/overdrive-control-plane/src/worker/exit_observer.rs`): authors `alloc_status` rows; it is an executor, not a reconciler, and `reconcilers.md` says executors do not hold convergence logic.
   - A new host-backed GC reconciler (`resync_schedule`), modelled on `vm-reclamation`.
   - It must **not** be `ServiceLifecycle`: it authors `service_backends` health only, and "converge only on what you author" (`reconcilers.md`, ADR-0079) forbids deleting rows it does not own. Also `ServiceLifecycle` and `WorkloadLifecycle` both consume `alloc_status`; one reader pruning would starve the other.
3. **Gossip / LWW implications.** Observation rows are gossiped last-write-wins (Corrosion / CR-SQLite). A plain delete in a CRDT is resurrected by any peer holding an older copy unless it is a **tombstone** (full-row, higher `LogicalTimestamp`, per the whitepaper §4 "tombstones, full rows over field diffs" referenced at `observation_store.rs:1777`). The design needs a tombstone row with a retention window and a decision on how long a dead alloc's probe rows survive. Single-node Phase 1 (`LocalObservationStore`) makes a hard delete sufficient today, but the trait contract must not preclude tombstones. A resurrected alloc row would silently re-trigger the section 4.1 re-emission.
4. **Alloc-id minting floor.** `next_allocation_attempt` takes `max(attempt suffix)` over the hydrated rows **and** `view.restart_counts.keys()` (`workload_lifecycle.rs:1397-1401`). `restart_counts` is the durable minting ledger. Row GC must keep the max suffix durable somewhere, or ids get reused (a reused id plus retained probe/LWW state is a correctness bug). So `WorkloadLifecycle.restart_counts` must NOT be pruned naively either; it is documented as a "durable issued-allocation ledger". Whether it keeps only the max, or all keys, is part of the design.
5. **Lifecycle occurrences.** `alloc_lifecycle_occurrences` is a separate row family bounded per alloc (`ALLOC_LIFECYCLE_OCCURRENCES_PER_ALLOC = 64`, `:414`) but unbounded in alloc count. The GC design must say whether it is retired together (forensic value: `development.md` "A convergent record cannot answer 'did it happen'" and the crash-observability work in ADR-0078 argue it carries the occurrence history operators need).
6. Retention policy: the user-visible `workload describe` / `alloc status` history is the consumer. Decide how many terminal allocs to keep (for example the last K) rather than zero.
7. Quint: the GC is a crash-sensitive multi-owner protocol (row retire, view prune, hydration, mint floor), so `design.md` "Concurrent protocols carry a model-checked Quint specification" applies. The DESIGN must carry a `Formal protocol model` section.

Then the View half is Option A's step 1, now effective, plus the ordering rule below.

**Required ordering (Option B):** (1) GC retires the row, (2) hydration no longer returns it, (3) only then may the View drop the entry. Because the View prune is keyed on "absent from hydrated actual", step 3 follows from step 2 automatically, so no cross-reconciler coordination is needed beyond the row being gone. The window where the row is gone but the View entry remains is harmless (a stale entry), whereas the reverse order is the section 4.1 hazard.

### Premise check (`development.md` "Ground the premise")

Production reachability of unbounded growth: only via platform reclamation or operator generation restarts (section 3); crash and liveness loops are capped at 5. Surface this to the user when presenting options, since it affects priority and whether Option B is worth its design cost versus a smaller retained-history policy.

## 6. Other reconcilers (question 3, kept short)

| Reconciler | Per-alloc state | Pruned? | Notes |
|---|---|---|---|
| `WorkloadLifecycle` | `restart_counts` (`:2066`), `last_failure_seen_at` (`:2071`) | `last_failure_seen_at` partially removed (`:950`, `:1062`, `:1071`, `.clear()` `:823/:868`); `restart_counts` **never removed, by design** ("durable issued-allocation ledger", minting floor `:1397-1401`; `:795-802` says "intentionally left intact") | not a defect, but it is the reason rows cannot be GC'd without a replacement floor |
| `WorkloadLifecycle` | `reclaim_attempts`, `reclaim_emitted_at` (`:2102,2106`) | **Yes**, `retain(|id| guest_attachments.leases.contains_key(id))` at `:508-509` | the in-tree precedent for "converge View on the live set": retain keyed on a hydrated `actual` collection |
| `SvidLifecycle` | `retry: BTreeMap<AllocationId, IssueRetry>` (`svid_lifecycle.rs:171-176`) | entries are retry memory for a failed issue; not examined in depth here | flag for follow-up |
| `BackendDiscoveryBridge` | field-less View (ADR-0079; `reconcilers.md`) | n/a | no growth |

`reclaim_attempts.retain(...)` at `workload_lifecycle.rs:508` is the template for the `ServiceLifecycle` prune: same crate, same style, same "key set equals the live hydrated set" idea. It is safe there because the leases set is itself bounded by live resources.

## 7. Files affected, risk, tests

### Files

- Option A: `crates/overdrive-reconcilers/src/service_lifecycle.rs` (prune step in `reconcile`, plus, if approved, the `:1137` predicate and the hydration filter in `hydrate_service_alloc_facts`).
- Option B adds, all pending design approval: `crates/overdrive-core/src/traits/observation_store.rs` (trait method(s) and contract docs); `crates/overdrive-store-local/src/observation_backend.rs` and `crates/overdrive-sim/src/adapters/observation_store.rs` (both adapters); the equivalence harness `crates/overdrive-core/src/testing/observation_store.rs`; the owning reconciler (probably `workload_lifecycle.rs`) plus its `Action` variant and action-shim executor (`crates/overdrive-control-plane/src/action_shim/`); `specs/quint/<subsystem>/`; an ADR and a feature-delta.

### Risk

- **A, step 1 only: low.** Behaviour-preserving while rows persist. The risk is the empty-`actual` wipe (gate it) and the toggle churn.
- **A with hydration filtering: medium.** It changes `:1137` semantics, may drop an unemitted superseded `EarlyExit`, and changes `next_evaluation_at` scheduling.
- **B: high.** New port plus gossip semantics, mint-floor correctness, occurrence history loss, and an alloc-resurrection re-emission loop.
- Mutation-gate note: the prune is reconcile logic, a mandatory mutation target (>=80%).

### Regression tests (drive causes, not fabricated consequences; `testing.md`)

1. **Tier 1, pure reconcile (default lane, `crates/overdrive-core/tests/acceptance/service_lifecycle_reconcile_branches.rs` style).**
   - (a) *Prune of departed allocs:* View holds ids {A (stable), B (terminal), C (observed)}; `actual.allocs` contains only C; assert `next_view` retains only C and that `liveness_last_acted_run` entries for A/B are gone.
   - (b) *Ordering hazard, the key test:* View holds terminal id D, `actual.allocs` still contains D as `Failed` within deadline; assert **zero** `FinalizeFailed` actions and D retained. This pins that the prune must key on hydrated presence and fails if someone prunes on "terminal".
   - (c) *Empty-actual guard:* spec absent leads to empty `actual`; assert the View is not wiped.
   - (d) *Convergence property (proptest):* for any `(view, actual)`, `reconcile(view, actual)` applied twice yields a fixed point (`next_view` equals the View of the second tick) and `next_view` keys are a subset of `actual.allocs` keys.
   - (e) Liveness: non-Running alloc with a Fail row yields no action and no View change (locks the refuted-claim behaviour).
2. **Tier 1, DST over the production owner path (`overdrive-sim`, seeded; Option B only).** Crash loop to the ceiling plus reclamation cycles; invariants: `assert_always!(view keys ⊆ rows)`, `assert_always!(no duplicate FinalizeFailed per alloc)`, `assert_eventually!(view size <= live + K)`; seed printed. Needs `SimObservationStore` to implement the new GC.
3. **Conformance:** `quint-connect` against the GC spec if Option B's DESIGN produces one.
4. **Predicate re-expression:** if `:1137` changes, replace the proptest at `:1295-1315` with one asserting the new membership-based rule, and add a case where a predecessor is pruned from the View but present in `actual`.

## 8. Items that need user approval before anyone implements

1. Is Option A step 1 alone acceptable as the first slice, given that it is inert until rows are retired? Or should #320 be re-scoped (and the issue body corrected: stale field names, the refuted liveness claim, the ceiling-5 bound)?
2. Does hydration get a "relevant alloc" filter (changes `ServiceLifecycle` semantics, may skip an unemitted superseded terminal), and what is the definition? **[DESIGN DECISION]**
3. New `ObservationStore` retirement method: shape (delete vs tombstone vs archive), contract, DST equivalence. **[DESIGN DECISION, new public API]**
4. GC owner: `WorkloadLifecycle` vs new host-backed reconciler vs exit observer. **[DESIGN DECISION]**
5. Retention policy for terminal history (last K, age) and whether `alloc_lifecycle_occurrences` and probe rows retire with the alloc. **[DESIGN DECISION]**
6. Where the alloc-id mint floor lives after row GC (`restart_counts` keys vs a dedicated max). **[DESIGN DECISION]**
7. Re-expression of the `terminal_announced.is_empty()` gate (`:1137`) against `actual`. **[DESIGN DECISION on predicate meaning]**

Per CLAUDE.md "Deferrals require GitHub issues": any piece deferred out of #320 needs user approval before an issue is created. None was created here.

## 9. Evidence caveats

- Not measured at runtime (read-only task): View blob size over time. Treated as a hypothesis.
- I did not trace `SvidLifecycle.retry` removal (`svid_lifecycle.rs`) beyond the type definition; flagged for follow-up.
- Dedup-hazard rows in section 4.1 are derived from reading the branch conditions, not from running a reproduction. Regression test 1(b) is the reproduction to run.
