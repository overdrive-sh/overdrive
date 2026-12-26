# Feature delta: terminal allocation retirement (GH #320)

Wave: DESIGN, propose mode. Status: **PROPOSED, nothing accepted.** Decisions D6-D11 await user approval (`.claude/rules/design.md`). Depends on `docs/feature/random-allocation-identity/feature-delta.md` (D1-D5: random ids, explicit `ordinal`, ordinal floor); this feature does not compile or make sense without it. Code anchors are at HEAD `b525ba4f1fd1da32befa7253c7ddef56903c0717`. Evidence: `docs/analysis/root-cause-analysis-service-lifecycle-view-unbounded-growth.md` (RCA), `docs/research/orchestration/terminal-allocation-garbage-collection-comprehensive-research.md` (research F5, F10, F11, F13).

ADRs (one decision each): ADR-0415 (D6), ADR-0416 (D7), ADR-0417 (D8), ADR-0418 (D9), ADR-0419 (D10), ADR-0420 (D11). Amends accepted: **0384** (incarnation floor: removed by D11), **0101** D2 (`ServiceLifecycleState` field set, D9), **0104/0108** (View ledger pruned, D9), the workload-deletion teardown contract (D10; ADR-0381 family, stage list). Dropped from the previous proposal: the retirement watermark and mint floor (old ADR-0411, ADR-0416), the history-wide eligibility rewrite (old ADR-0415, already done by commit `0b45efaa5`: `compute_backend_healthy` at `service_lifecycle.rs:1196` reads `startup_probes_empty` and `stable_committed`, never `terminal_announced`), and `alloc_status_rows` completeness (belongs to #337).

## 1. Premise (ground it)

Production path: `overdrive serve` running a Service or Job, then `overdrive deploy`, repeated `overdrive workload restart <id>` and VM platform reclamation (both exempt from `RESTART_BACKOFF_CEILING`, `workload_lifecycle.rs:52`; exemption carried from the previous round, not re-read), and `overdrive workload delete`. Each restart issues a successor row and leaves the predecessor's `alloc_status` row, lifecycle occurrences and probe rows. Nothing deletes them: the only observation pruning at HEAD is the 64-per-allocation occurrence eviction (`ALLOC_LIFECYCLE_OCCURRENCES_PER_ALLOC`, `observation_store.rs:417`), and `complete_workload_deletion` raises the floor and deletes intent but touches no row (`complete_workload_deletion.rs:~64-107`; test `reuse_the_id.rs:152`). Readers scanning the rows: `hydrate_workload_lifecycle_actual` (`workload_lifecycle.rs:882`), `ServiceLifecycle` (`service_lifecycle.rs:952`), `vm_reclamation.rs:326-368`, `GET /v1/allocs` (`handlers.rs:1883`). Per-allocation View maps grow with them: `WorkloadLifecycleView.{restart_counts,last_failure_seen_at,issued_generation,reclaim_attempts,reclaim_emitted_at}` (`workload_lifecycle.rs:2629`, insert-only except the clears at `:1059,:1103,:1151,:1169` and the reclaim `retain` at `:466-469`) and `ServiceLifecycleView.{observed,terminal_announced,liveness_last_acted_run,startup_last_acted_run}` (`service_lifecycle.rs:~364-407`, insert-only except one `terminal_announced.remove` at `:644`).

Severity (RCA section 3): slow steady growth in memory, CBOR blob size and per-tick reads; crash and liveness loops stop at the ceiling, unbounded growth needs operator restarts or reclamations. A bounded View alone is inert while rows are held (RCA section 4.3), so retirement and pruning ship together.

Stale claims in GH #320 (four named View maps no longer exist; "liveness re-inserts every tick" is refuted) are in RCA section 1; the user corrects the issue.

## 2. Decisions for approval

| Id | Decision | ADR | Amends |
|---|---|---|---|
| D6 | One `ObservationStore::retire_allocations(ids)` deletes the rows of the named terminal allocations atomically; late probe writes become update-only; no watermark | 0415 | none (adds) |
| D7 | `WorkloadLifecycle` decides, via `Action::RetireAllocations`; eligible = terminal and lease-free; level-triggered, no View marker | 0416 | none |
| D8 | Retention: the current allocation plus the five next-highest ordinals are kept; the rest retire when eligible; count-based, fixed | 0417 | none |
| D9 | Per-allocation View state is pruned to the hydrated set before the tick's issuance; `ServiceLifecycleState` gains `listing: AllocationListing` | 0418 | 0101 D2, 0104/0108 |
| D10 | Workload teardown gains a `RetiringAllocations` stage before `CompleteWorkloadDeletion`: a deleted workload holds no row | 0419 | workload-deletion teardown |
| D11 | **Recommended:** remove the incarnation floor (D4 of the sibling feature becomes unnecessary) | 0420 | **0384**, sibling ADR-0414 |

Surfaced scope decisions (no ADR): **S1** drop the watermark and the multi-node retirement mechanism; the gossip case moves to existing GH #337 (this design could not run `gh`; the previous round verified #337 open on 2026-11-02, re-verify with `gh issue view 337 --comments` before acceptance, and the user decides whether to add a comment narrowing it to "retirement of never-reused ids under gossip merge"). **S2** the window of five is fixed and not configurable (Kubernetes `revisionHistoryLimit` is per-owner configurable, research F6): a hardcoded limit with no config surface, so a tracking issue is proposed, not created; an existing-issue search was not possible without `gh`.

## 3. Interface contracts

### 3.1 `overdrive-core`: `ObservationStore` (D6)

One new required method (no default; every implementer must forward or implement it):

```
async fn retire_allocations(&self, alloc_ids: &BTreeSet<AllocationId>)
    -> Result<(), ObservationStoreError>;
```

New error variant `ObservationStoreError::RetirementRefused { alloc_id: AllocationId }` with a constructor per `rust.md`. Contract (belongs in the trait rustdoc):

- **Precondition, per id with a held `alloc_status` row:** `state.is_terminal()`. Any other row makes the whole call fail with `RetirementRefused` naming the lowest such id, and nothing changes. An id with no row is skipped.
- **Postcondition on `Ok`:** for every named id, the `alloc_status` row, every `alloc_lifecycle_occurrences` entry, every probe-result row and the `workload_svid_issue_status` row (keyed by allocation id, `observation_store.rs:1207`; nothing reads it, `:1576`) are absent. One atomic mutation; on `Err` nothing changed. Other allocations' rows are unchanged.
- **Idempotent:** re-retiring, or retiring an absent id, is `Ok` with no mutation. The empty set is `Ok`.
- **No subscription event.** Durable across restart.
- **Update-only probe writes:** `write_probe_result` for an allocation with no `alloc_status` row returns `Ok(())` with no mutation and no event (the shape of an LWW loser), decided inside the same transaction as the write. The sole production caller is `probe_runner/mod.rs:748` `record_probe_status`, which does not read the allocation row; tasks start after the Running row. `write_alloc_lifecycle` is unchanged: its updaters read the prior row and abstain or carry it (`exit_observer.rs:520-523`, the `FinalizeFailed` and `StopAllocation` arms, `reclamation.rs:371`), and an in-flight updater targets one of the newest allocations, never one outside a window of six.
- **Implementers (19 `ObservationStore for` matches in 17 files):** `LocalObservationStore` (`store-local/.../observation_backend.rs:575`, one redb write transaction), `SimObservationStore` (`sim/.../observation_store.rs:716`, equal semantics, `BTreeMap` iteration), and 17 forwarding wrappers or test stores (`terminal_contention.rs`, `driver_neutral_allocation_replacement.rs`, `mtls_resolve_adapter.rs`, `prelaunch_outcome_acceptance.rs`, `replacement_acceptance.rs`, `quint_workload_deletion.rs`, `quint_restart_generation.rs`, `quint_stream_conformance/stream_snapshot.rs`, `exit_observer_lost_race.rs`, `dns_responder_bind.rs`, `dns_name_index.rs` x3, `issue_fault_store.rs`, `action_shim_crash_observability.rs`, `interest_router.rs`, `workload_identity_manager/lifecycle.rs`). The LWW trait-conformance harness (`overdrive_core::testing::observation_store`) gains the retirement and update-only cases and runs against both adapters.
- No persisted-layout change: no new table, no new envelope. Pinned accessors for the conformance projection: `alloc_status_rows`, `alloc_status_row`, `list_probe_results_for_alloc`, `alloc_lifecycle_occurrences` (existing, read-only).

### 3.2 `overdrive-core`: `Action` (D7)

`Action::RetireAllocations { alloc_ids: BTreeSet<AllocationId> }`. Requests the operation of 3.1. Emitted only by `WorkloadLifecycle`. Executor: a new arm in `action_shim::dispatch_single` calling `retire_allocations`; any error is the dispatch error for that action, no retry or alternative path in the executor; it writes no row and calls no driver; it is not an allocation-mutating action for `is_alloc_mutating_action` (`workload_lifecycle.rs:~757`). One forwarding arm through `AnyReconciler`.

### 3.3 `overdrive-reconcilers`: `WorkloadLifecycle` (D7, D8, D9, D10)

- `pub const TERMINAL_ALLOC_RETENTION: u32 = 5` (independent of `RESTART_BACKOFF_CEILING`; no decision depends on the two being equal).
- **Retire planner (pinned as behaviour; names and shape are the crafter's).** Over the hydrated rows (`actual.allocations`, all of the workload's held in-scope rows) ordered by `ordinal` descending: the first `TERMINAL_ALLOC_RETENTION + 1` are kept whatever their state (the current allocation and five superseded). Every later row that is terminal and whose id holds no lease in `actual.guest_attachments.leases` is named in one `Action::RetireAllocations`. A later row that is non-terminal or leased stays and does **not** block newer rows (there is no watermark, so no head-of-line pinning). No named row means no action. Applies on every branch of `reconcile` (run, operator stop, withdrawn intent), appended at the wrapper level beside the VIP-release augmentation. `Action::ReclaimAllocationNetwork` for the same workload is unaffected.
- **View prune (D9).** At the start of the computation of `next_view`, `restart_counts`, `last_failure_seen_at`, `issued_generation`, `reclaim_attempts` and `reclaim_emitted_at` drop every key not in `actual.allocations`; the tick's own issuance inserts follow, so a successor issued this tick keeps its entries. An empty `actual.allocations` prunes everything. A `reconcile` call is the fact that the listing is complete: `hydrate_desired`/`hydrate_actual` propagate every read failure and a failure ends the evaluation with no View write and no dispatch (`reconciler_runtime.rs:1612-1613`, `HydrateError`). An entry for an issued id that never got a row is dropped at the next evaluation; the predecessor row (still held and current) carries the budget under its own key (ADR-0104 writes both keys).
- **Teardown stage (D10).** `TeardownStage` gains `RetiringAllocations`, ordered after `ReleasingAddresses`. The stage is remaining while `actual.allocations` holds any row of the workload; `plan_teardown` emits one `RetireAllocations` naming every held id; `Action::CompleteWorkloadDeletion` is emitted only when no stage remains (existing rule, `workload_lifecycle.rs:~2335`). Preconditions hold by stage order: `EndingAllocations` made every row terminal, `ReleasingAddresses` released the leases. Whether `TeardownStage` is persisted anywhere (a persisted variant needs an envelope bump) was not read in this design: it is hydrated as `Deletion` (`workload_lifecycle.rs:2207`) and `plan_teardown` derives the stages; DELIVER confirms, and a persisted stage routes back here.
- **Wakeup.** Row-backed: `interests() -> [AllocStatus]` wakes on an accepted `alloc_status` change. The periodic backstop is the resync pass over `managed_targets` (`RESYNC_PASS_PERIOD` 30 s, `convergence_scheduler.rs:49`; `resync_reconciler`, `reconciler_runtime.rs:1481-1510`). The interest router has no periodic relist at HEAD (boot list and relist on `Lagged` only, `lib.rs:5576-5680`). A lease released after the terminal write changes no `alloc_status` row, so it is retired at the next resync pass at the latest. An orphaned workload (no intent) is enumerated by `managed_targets` unless its head is `Deleted` (`workload_lifecycle.rs:222-248`); its hydration succeeds without intent (carried from the previous round: `read_job`, not re-read at HEAD, DELIVER confirms).

### 3.4 `overdrive-reconcilers`: `ServiceLifecycle` (D9)

- `pub enum AllocationListing { Complete, Unread }` (`Default` is `Unread`), and `ServiceLifecycleState` (`service_lifecycle.rs:312`: `allocs`, `service_dataplane`, `observed_backend_rows`) gains `pub listing: AllocationListing`. `hydrate_service_lifecycle_actual` sets `Complete` exactly when the Service spec was read and every observation read succeeded; the early return for an absent spec or a non-Service variant sets `Unread`.
- With `Complete`: `observed`, `terminal_announced`, `liveness_last_acted_run`, `startup_last_acted_run` retain only keys whose allocation id is in `actual.allocs`, at the end of `reconcile` after every dedup read; an empty `allocs` prunes everything. With `Unread`: `reconcile` emits nothing new and returns the View unchanged.
- No change to `compute_backend_healthy`.

### 3.5 Retention and exposure bounds

Rows per workload after convergence: at most `TERMINAL_ALLOC_RETENTION + 1` plus the non-terminal or leased rows older than the window. A blocker pins only itself: a lease is reclaimed with backoff, a non-terminal allocation ends; a blocker that never ends is retained indefinitely and is surfaced by its own state. Retirement emits no subscription event; the existing consumers of `subscribe_all_events` keep no allocation-status cache (V-1, carried), and a future consumer that caches per-allocation state must re-list, as the interest router does, because retirement never tells it.

## 4. Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| `AllocStatusRow.state` terminal | action shim / exit observer | the allocation's driver-side work ended | driver stop, exit | retirement of other allocations |
| Row existence of an allocation | `ObservationStore` (arbiter), proposed by `WorkloadLifecycle` | a retired id has no row and no later write recreates one | terminal state of the row, window rank, lease | `Running`, `Stable`, readiness, restart decisions of retained allocations |
| `AllocationListing` | `ServiceLifecycle` hydration | the allocation listing was read in full | spec present, every read succeeded | backend eligibility, restart, emission |
| `TeardownStage::RetiringAllocations` | `WorkloadLifecycle` teardown plan | the workload holds no allocation row | `EndingAllocations` and `ReleasingAddresses` done | `Running`/`Stable` of any workload, the head `Declared` phase |
| `CompleteWorkloadDeletion` | `WorkloadLifecycle` | every stage is done | no remaining stage | unrelated workloads |

### Gate G-1: retirement eligibility

- **Existing evidence:** ADR-0087, ADR-0079, `workload_lifecycle.rs:427-481` (lease reclaim reads finished rows), `vm_reclamation.rs:155-196` (a VM allocation with no row is handled; carried from the previous round). Path: exit observer or shim writes the terminal row, the `alloc_status` interest or the resync pass wakes `WorkloadLifecycle`, `reconcile` emits the action, `dispatch_single` executes it.
- **Owner:** `WorkloadLifecycle` proposes; the store arbitrates the terminal precondition.
- **Promise:** every named allocation is terminal, outside the window of six newest ordinals, and holds no guest-network lease.
- **Affected state:** only the existence of the named allocations' rows.
- **Failure projection:** store `Io`: dispatch error, recomputed next tick. `RetirementRefused`: dispatch error naming the id; the planner and the store disagree, next tick recomputes. Duplicate: idempotent. Cancelled tick: nothing changed (atomic). Late success: a later write for a retired id is a no-op (probe) or reaches no in-flight updater (3.1).
- **Explicitly unaffected:** `Running`, `Stable`, readiness or liveness of any allocation; restart budget and decisions; the current allocation's row; the VIP release gate.
- **Ordering:** after the terminal write and after any `ReclaimAllocationNetwork` completes (lease absent). No new timeout; it consumes the existing tick.
- **Counterexample (why not broader):** retiring a leased row orphans the lease, because lease reclaim reads the row; retiring the current row regresses the ordinal the next issue is derived from (sibling ADR-0413).
- **Evidence lane:** pure/unit (planner), seeded `overdrive-sim` (crash, late probe write, prune ordering, orphan via resync), Quint conformance, LWW harness on both adapters. Tier 3 not required (no kernel behaviour).

### Gate G-2: View prune requires a complete listing

- **Existing evidence:** `reconciler_runtime.rs:1612-1613` (hydrate failure ends the evaluation), `service_lifecycle.rs` early return for an absent spec, RCA section 4.3.
- **Owner:** each reconciler's `hydrate_actual` establishes the fact; the pure `reconcile` consumes it.
- **Promise:** the hydrated set is the full set of held in-scope allocations, so a key absent from it names a retired or never-rowed allocation.
- **Affected state:** that reconciler's per-allocation View collections only.
- **Failure projection:** read failure: no tick, View untouched; `Unread`: View untouched; cancelled tick: write-through not performed.
- **Explicitly unaffected:** emission of terminal actions, backend eligibility, ordinal issue, the current allocation.
- **Ordering:** `WorkloadLifecycle`: prune before the tick's issuance inserts. `ServiceLifecycle`: prune after all dedup reads. Rows are retired before hydration omits them, never after.
- **Counterexample:** pruning on `Unread` wipes dedup memory; the next `Complete` listing re-emits `FinalizeFailed` for every still-held terminal row.
- **Evidence lane:** pure/unit, Quint (`NoReEmit`, hazard `bugPruneUngated`), seeded sim intent-flap scenario.

### Gate G-3: deletion completes only after the rows are retired

- **Existing evidence:** `TeardownStage` list and `plan_teardown` emitting `CompleteWorkloadDeletion` when no stage remains (`workload_lifecycle.rs:~2335`); executor `action_shim/mod.rs:3645` requires a `Deleting` head, then writes `Deleted`; `managed_targets` drops `Deleted` heads from its rows-derived half (`:236-248`), so nothing retires rows after `Deleted`.
- **Owner:** `WorkloadLifecycle`.
- **Promise:** at `Deleted`, no allocation row, occurrence or probe row of the workload exists.
- **Affected state:** only whether `CompleteWorkloadDeletion` is emitted.
- **Failure projection:** retire error: the stage stays remaining, the head stays `Deleting`, next tick retries. A stuck non-terminal row keeps deletion pending (as `EndingAllocations` already does).
- **Explicitly unaffected:** other workloads, the `Declared` head, service purge, address release, volume erase ordering.
- **Ordering:** `EndingAllocations`, `PurgingService`, `ReleasingAddresses`, `RetiringAllocations`, then `CompleteWorkloadDeletion`; `ErasingVolume` keeps its existing position (not read).
- **Counterexample:** completing first strands rows of a `Deleted` workload that no reconciler enumerates again (a leak per deletion), and a same-id redeploy sees them.
- **Evidence lane:** pure/unit, seeded sim deletion scenario, Quint (`DeletedHoldsNoRows`, hazard `bugCompleteBeforeRetire`).

## Required boundary scenarios (executable obligations for DISTILL)

1. Gate available: a crash loop past the window retires the oldest terminal rows; retained allocations unaffected; View keys of retired ids pruned.
2. Unavailable or error: a store error retains the rows and retries; a hydration error runs no tick; `Unread` leaves the View as it was.
3. Unrelated states: current and in-window allocations keep rows and stay eligible; a leased old row stays without blocking a newer eligible row.
4. Late success: a late probe write for a retired id leaves no row and emits no event; a late probe write for a held allocation is accepted.
5. Disconnect/restart: a restart between retire and prune re-emits no `FinalizeFailed`; a plan emitted before a crash is recomputed.
6. Feature disabled: a workload with at most six held rows emits no `RetireAllocations`.
7. Orphan: a withdrawn workload with rows beyond the window is retired at a resync pass with no intent present.
8. Deletion: `workload delete` retires every row before the head is `Deleted`; a same-id redeploy starts with no rows and ordinal 1.

## 5. Contract shape classification (effect isolation)

| Component | Shape | Mutation universe | Assertion mechanism |
|---|---|---|---|
| retire planner, View prune, teardown stage predicate | pure-function | none | proptest over `(rows, leases, view, listing)`; mutation target |
| `retire_allocations` | bounded-change | rows, occurrences, probe rows and svid-issue-status row of the named ids | LWW harness state-delta on both adapters; no other allocation changes |
| `write_probe_result` | bounded-change | one probe row, only when the allocation row exists | harness case |
| `Action::RetireAllocations` executor | bounded-change | one store call | `SimObservationStore` call recording |
| read accessors | pure read | none | accessors expose no write path |

## 6. Reuse analysis

Reused: `reclaim_attempts.retain` as the prune template (`workload_lifecycle.rs:466-469`), `in_scope_alloc_rows`, the teardown stage machinery, `guest_attachments.leases`, ADR-0048 (no layout change here), the LWW harness. New only where nothing exists: one store operation (no delete exists), one Action variant, one teardown stage, one completeness enum (the Service state cannot say "not read" today). Ruled out as the same root cause: `SvidLifecycle.retry` (pruned against the desired set, `svid_lifecycle.rs:526`, carried), `BackendDiscoveryBridge` (field-less View). Not addressed: `ViewStore` rows of deleted workloads remain as empty maps (`ViewStore::delete` has no production caller): a different root (per target, not per allocation).

## 7. Formal protocol model

Subsystem `specs/quint/terminal-alloc-retirement/` (rewritten). Abstraction and execution model are in its `README.md`; the owner's unit of work is one `Evaluate(target)` (hydrate, plan retire, prune, persist View, dispatch every action). Environment: control-plane crash, terminal write, late probe write, lease acquire and release, withdraw, delete and redeploy, listing flip. Fairness only on Overdrive actions (`Evaluate` via the resync pass). Invariants: `RetireOnlyTerminal`, `LeaseSafety`, `CurrentAlwaysHeld` (while the head is `Declared`), `Bounded` (D6-D8); `NoResurrection` (D6); `NoReEmit`, `ViewWithinHeld` (D9); `DeletedHoldsNoRows` (D10). Hazards, one per decision: D6 `bugLateProbeCreatesRow`, D7 `bugRetireIgnoresLease`, D8 `bugWindowTooLarge`, D9 `bugPruneUngated`, D10 `bugCompleteBeforeRetire` (D11 rests on D10's hazard). Named runs: `RetireOldestBeyondWindow`, `LateProbeWriteDropped`, `LeaseHolderStaysThenRetires`, `CrashBetweenRetireAndPrune`, `UnreadListingPrunesNothing`, `StoreRefusesNonTerminal`, `OrphanRetiredAtResync`, `DeleteRetiresBeforeDeleted`, `RedeployStartsEmpty`. Check results: section 9.

Pinned observable projection (model variable to production accessor):

| Model variable | Accessor |
|---|---|
| held rows, states, ordinals | `ObservationStore::alloc_status_rows()` filtered to the workload |
| held probe rows (model-only count) | `ObservationStore::list_probe_results_for_alloc(&AllocationId)` |
| leases | `GuestAttachmentView::observe(&[AllocationId])` leases map |
| Service View `ann` | `terminal_announced` of the returned `ServiceLifecycleView` |
| listing flag | `ServiceLifecycleState.listing` |
| WorkloadLifecycle View keys | public `restart_counts` of the returned `WorkloadLifecycleView` |
| retire request | the `Action::RetireAllocations` in the actions returned by `reconcile` |
| terminal emissions | the `FinalizeFailed` actions returned by `ServiceLifecycleReconciler::reconcile` |
| head phase | `WorkloadHeadV1.phase` through the existing head read |
| ever-minted count, late-write source | model-only (not projected) |

Driving ports: `reconcile` of both reconcilers (pure), `action_shim::dispatch` for `RetireAllocations`, the store write paths and `retire_allocations`. No `Sim*` adapter feeds a projected variable except `SimObservationStore` as the store under test, exercised through `LocalObservationStore` in the equivalence harness. Assumptions: A1 a probe task can write after the terminal row (`probe_runner/mod.rs:748`); A2 a lease exists only while the row is held (ADR-0134); A3 a terminal row never returns to non-terminal at its key, because ids are fresh (sibling D1); A4 the View is persisted before its actions dispatch (`WriteThroughOrdering` invariant, `reconciler_runtime.rs:1652-1667`); A5 `managed_targets` enumerates a workload holding rows unless its head is `Deleted` (`workload_lifecycle.rs:222-248`); A6 the model is single-node and gossip merge is not modelled (S1, #337). Scope limits: `observed`, `liveness_last_acted_run` and `startup_last_acted_run` prune under the same rule as the modelled `terminal_announced` and are not modelled separately.

## 8. Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | no subscriber to `subscribe_all_events` keeps an alloc-status cache needing eviction | contract-shaping | **Held in the previous round** (interest router, mTLS resolve index, DNS name index, sim invariants); not re-read at HEAD |
| V-2 | a probe row can arrive after the terminal row | contract-shaping (D6) | **Held** at HEAD: `probe_runner/mod.rs:748` does not read the allocation row and the store upserts (`sim/.../observation_store.rs:515-529`) |
| V-3 | no consumer scans a superseded terminal row to finish cleanup other than lease reclaim and `vm_reclamation` | contract-shaping | **Held in the previous round**; `vm_reclamation.rs:155-196` handles a missing row; not re-read at HEAD |
| V-4 | `TeardownStage` is not persisted | contract-shaping (D10) | **Not read**: hydrated `Deletion` at `workload_lifecycle.rs:2207`. Falsification adds an envelope bump and returns to this design; carried as a risk, not as an open row for DISTILL |
| V-5 | orphaned workloads hydrate without intent | contract-shaping (D7) | **Carried**, not re-read at HEAD |
| V-6 | `restart_budget_from_rows` display after retirement | user decision | in ADR-0417 consequences |

No kernel behaviour is claimed; no `vendors/linux` citation applies.

## 9. Check status

`cargo xtask quint typecheck` passed. `quint check --subsystem specs/quint/terminal-alloc-retirement --record` ran **23 of 23 checks and every outcome met its `expect`**: 18 `holds` (8 invariant checks on the main, 1 liveness check `rowsBoundedEventually` under `weakFair` of the resync `Evaluate` only, 9 named evaluator runs) and 5 `violation` (one hazard per decision D6-D10). 22 of 23 are `ci = true`; the liveness check is not (202 s). Tools: quint 0.32.0, apalache 0.56.1 (installed, unused), openjdk 21.0.12.1, kernel 7.0.0-48. `quint verify-evidence` passed; the old watermark model and its 38-check evidence were deleted first. No counterexample against a main invariant. The `summary.json` lists 23 checks across three `--record` runs (checks whose `checks.toml` fields changed were re-run); recorded on a dirty tree.

| Decision | Hazard | Invariant violated |
|---|---|---|
| D6 | `bugLateProbeCreatesRow` | `NoResurrection` |
| D7 | `bugRetireIgnoresLease` | `LeaseSafety` |
| D8 | `bugWindowTooLarge` | `Bounded` |
| D9 | `bugPruneUngated` | `NoReEmit` |
| D10 | `bugCompleteBeforeRetire` | `DeletedHoldsNoRows` (trace read: delete, then `Deleted` while a terminal row is held) |

Model choices that are now contract: the window is parameterised (the model uses a window of three, production six); `CurrentAlwaysHeld` is stated for a `Declared` head, because teardown legitimately retires the current row of a `Deleting` workload (ADR-0419); the model derives the ordinal as rank among held rows because production issues highest-held plus one and never retires the highest while `Declared`; `Bounded` is a plan-time property (after the plan no eligible row beyond the window is left unnamed; a successor issued in the same evaluation is outside the bound). Not modelled: the position of `ErasingVolume` relative to `RetiringAllocations`; `observed`, `liveness_last_acted_run`, `startup_last_acted_run` (same rule as `terminal_announced`); the WorkloadLifecycle-side `ViewWithinHeld` holds by construction, so its only hazard tooth is the ServiceLifecycle one. A6 (gossip) has no discharging item by design (S1, GH #337).

## 10. Open risks and decisions

- D6-D11 and S1, S2 await approval.
- **D11 is outcome-changing:** it removes a mechanism (and a head envelope bump to `WorkloadHeadV2`, about ten reader sites losing the floor predicate) in exchange for a simpler deletion model; D4 of the sibling feature is the interim form.
- **V-4, V-5, V-1, V-3** were carried and not re-read at HEAD; each falsification would return to DESIGN.
- **Display:** `restart_budget_from_rows` reads the newest row with an exhausting claim; after more than five later restarts that row can be retired and the display shows no exhaustion (ADR-0417).
- **R5:** retirement is silent; a future subscriber that caches per-allocation state must re-list.
- The new required trait method touches all 19 implementers.
- **Probe (Earned Trust):** `retire_allocations` is an adapter operation against the real redb file; its adapter probe is the LWW-harness retirement case run against `LocalObservationStore`, and boot adds nothing (no environment lie is reachable: the operation is one transaction on the node's own file).
- Cost budget: runtime, one scan of `actual.allocations` (at most about ten rows) per evaluation, one extra redb write transaction only when a row leaves the window; hydration gets cheaper (fewer rows). Validation, `README`-listed checks, TLC and evaluator only.

## 11. Handoff to DISTILL

Pinned: sections 3 and 7. DISTILL authors the conformance driver (`quint-connect`, `#[quint_test]` per named run and `#[quint_run]`), the LWW-harness retirement and update-only cases for both adapters, the planner, prune and teardown proptests, and the seeded `overdrive-sim` invariants `assert_always!(no duplicate FinalizeFailed per allocation)`, `assert_always!(deleted workload holds no row)`, `assert_eventually!(rows <= window + blockers)`. End-to-end through `overdrive serve`, `overdrive deploy`, repeated `workload restart`, `workload delete`, redeploy is the production-path proof. No external integrations are involved.
