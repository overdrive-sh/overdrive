# Feature delta: terminal allocation retirement (GH #320)

Wave: DESIGN, propose mode. Status: **PROPOSED, nothing accepted.** Decisions D1 to D9 await the user (`.claude/rules/design.md`). This document is a full rewrite from current code and requirements; the 2026-12-26 proposal that preceded it was written before `random-allocation-identity` landed and is not an option set. Code anchors are HEAD of `main` at 2026-12-31 as read by the design investigation; names are the stable anchor, line numbers drift.

Builds on: `docs/feature/random-allocation-identity/feature-delta.md` (landed: ADR-0411 to ADR-0414; opaque ids, explicit `AllocationOrdinal`, ordinal floor). Interacts with `docs/feature/restart-history-across-replacement/feature-delta.md` (in DESIGN, not delivered; D1 to D8 and D10 to D12 accepted 2026-12-30, D13 to D19 proposed; ADR-0427 to ADR-0445). Evidence: `docs/analysis/root-cause-analysis-service-lifecycle-view-unbounded-growth.md` (older HEAD: re-verified below), `docs/research/orchestration/terminal-allocation-garbage-collection-comprehensive-research.md`.

ADRs (one decision each, all Proposed): ADR-0415 (D4), ADR-0416 (D3), ADR-0417 (D2), ADR-0418 (D6), ADR-0419 (D7), ADR-0420 (D8), ADR-0434 (D5), ADR-0446 (D9). D1 is a sequencing decision with no ADR.

## 1. Premise (ground it)

Production path: `overdrive serve` running a Service or Job, `overdrive deploy <SPEC>`, then any of: a crash loop (`RestartAllocation` by `WorkloadLifecycle`), a liveness kill (`ServiceLifecycle` emits `StopAllocation`, the same budget), `overdrive workload restart <id>` (generation replacement), VM platform reclamation (both exempt from `RESTART_BACKOFF_CEILING`, `restart_decision` in `workload_lifecycle.rs`: `attempts < 5 || platform_reclaimed || generation_replacement`), and `overdrive workload delete`. Each replacement issues a successor with a fresh random id and the next ordinal and leaves the predecessor's rows.

What grows at HEAD (every item re-read, not copied from the RCA):

| State | Growth | Owner of end of life today |
|---|---|---|
| `alloc_status` row, `alloc_lifecycle_occurrences` (64 per allocation), probe-result rows, `workload_svid_issue_status` row | one set per allocation ever issued; `ObservationStore` has no delete. The only `remove` on any observation table is the per-allocation occurrence eviction (`observation_backend.rs`, in `write_alloc_lifecycle`) | none |
| `WorkloadLifecycleView.restart_counts`, `issued_generation` | one key per issued id, inserted at issuance **before** a row exists (View fsync precedes dispatch); never removed. A dispatch lost after the fsync leaves a key with no row, ever | none |
| `WorkloadLifecycleView.last_failure_seen_at` | partially removed (Running, natural exit, stop and GC clear) | partial |
| `WorkloadLifecycleView.reclaim_attempts`, `reclaim_emitted_at` | pruned each tick to ids holding a lease | done |
| `ServiceLifecycleView.observed`, `terminal_announced`, `startup_last_acted_run`, `liveness_last_acted_run` | insert-only except one `terminal_announced.remove` on the Stable path; `observed` has no remover | none |
| `SvidLifecycleView.retry`, `IdentityMgr.held`, probe-runner supervisors, `AllocDriverIndex`, guest pool leases | pruned on their own paths (retained against `desired`, `DropSvid`, `stop_alloc`, release) | done |
| per-deleted-workload residue | a `Deleted` workload is never evaluated again (`managed_targets` drops it); its rows and its persisted Views stay (`ViewStore::delete` has no production caller) | none |

Corrections to the RCA and to GH #320, at HEAD: `stable_announced` no longer exists (Stable is read from the row's `terminal`); `compute_backend_healthy` reads no View field (`startup_probes_empty`, `stable_committed`, the readiness row); a terminal row emits nothing in `ServiceLifecycle` (the loop inserts it into `terminal_announced` and continues), so the RCA's section 4.1 re-emission hazard for terminal rows does not exist; the dedup markers that still gate emission are `startup_last_acted_run` and `liveness_last_acted_run` for **live** allocations. The user corrects the issue body.

Severity: slow, steady growth in rows, CBOR View size and per-tick reads; crash and liveness loops stop at the ceiling, unbounded growth needs operator restarts, reclamations or a very long lifetime.

## 2. Decisions for approval

| Id | Decision | ADR | Amends (operative decisions) |
|---|---|---|---|
| D1 | Sequencing: retirement is delivered after the termination-record and incarnation slices of `restart-history-across-replacement`; it loses no occurrence-bearing fact because that feature stores them elsewhere | none | none |
| D2 | Retention: a workload keeps only the rows its decisions and its holders read; every other terminal row is retired at once; no window, no constant | 0417 | none |
| D3 | Owner and guards: `WorkloadLifecycle` retires, through `Action::RetireAllocations`, naming only rows with no lease and no host artifact | 0416 | none |
| D4 | Store contract: one atomic `retire_allocations`; a probe write for an allocation with no row is a no-op | 0415 | none |
| D5 | Write basis: `write_alloc_lifecycle` takes `Create` or `Supersede`; `Supersede` over an absent row is a no-op | 0434 | none |
| D6 | Every per-allocation View collection is pruned to the hydrated set; no listing-completeness flag | 0418 | ADR-0104 and ADR-0108 issued-id ledger role |
| D7 | Teardown gains `RetiringAllocations`: a deleted workload holds no row, and deletion waits for the leases of its rows | 0419 | the workload-deletion teardown contract (ADR-0381 family) |
| D8 | **Recommended, outcome-changing:** remove the incarnation floor | 0420 | ADR-0384, ADR-0414 |
| D9 | **User choice:** the API reports each allocation's ordinal and the Job Attempt column shows it | 0446 | random-allocation-identity section 3.6 (Shape B) |

Surfaced scope items with proposed issue text: section 11. Nothing here is accepted.

## 3. Interface contracts

### 3.1 `overdrive-core`: `ObservationStore` (D4)

One new required method (no default; every implementer forwards or implements it):

```
async fn retire_allocations(&self, alloc_ids: &BTreeSet<AllocationId>)
    -> Result<(), ObservationStoreError>;
```

New error variant `ObservationStoreError::RetirementRefused { alloc_id: AllocationId }` with a constructor per `rust.md`. Contract, which belongs in the trait rustdoc:

- **Precondition, per id with a held `alloc_status` row:** `state.is_terminal()`. A held non-terminal row makes the whole call fail with `RetirementRefused` naming the lowest such id, and nothing changes. An id with no row is skipped.
- **Postcondition on `Ok`:** for every named id the `alloc_status` row, every `alloc_lifecycle_occurrences` entry, every probe-result row (all roles and indices) and the `workload_svid_issue_status` row are absent. One atomic mutation (all four tables live in the one redb database of `LocalObservationStore`, so one write transaction); on `Err` nothing changed. Other allocations' rows are unchanged. The empty set is `Ok` and opens no transaction.
- **Idempotent.** Retiring an absent id is `Ok` with no mutation.
- **No subscription event.** The change is durable across restart.
- **Probe writes follow the allocation row.** `write_probe_result` for an allocation with no `alloc_status` row returns `Ok(())` with no mutation and no event, the shape of a last-write-wins loser, decided in the same transaction as the write. A probe write for an allocation that holds a row is unchanged. The two interleavings: retire then probe (the probe finds no row, writes nothing); probe then retire (the retire removes the probe row).
- **`write_alloc_lifecycle` takes a write basis** (section 3.2). `record_workload_svid_issue_failure` is unchanged: its only caller runs inside an awaited dispatch of the allocation's workload target, which the scheduler serialises with the evaluation that retires (V-3).
- **Implementers:** 20 `impl ObservationStore for` at HEAD: `LocalObservationStore` (`overdrive-store-local`, one redb write transaction in `spawn_blocking`), `SimObservationStore` (`overdrive-sim`, equal semantics, `BTreeMap` iteration), and 18 forwarding or test stores (the list is DELIVER's grep; each forwards the new method). The LWW trait-conformance harness (`overdrive_core::testing::observation_store`) gains the retirement, atomicity, idempotence, refusal and probe-follows-row cases and runs against both adapters.
- No persisted-layout change: no table, no envelope. Pinned read accessors (existing, read-only): `alloc_status_rows`, `alloc_status_row`, `list_probe_results_for_alloc`, `alloc_lifecycle_occurrences`, `workload_svid_issue_status_row`.

### 3.2 `overdrive-core`: the write basis (D5)

```
pub enum WriteBasis { Create, Supersede }

async fn write_alloc_lifecycle(&self, current: AllocStatusRow, basis: WriteBasis,
    source: TransitionSource) -> Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError>;
```

`Supersede` means the writer read a row for this allocation id, or wrote one earlier in the same dispatch. `Create` means it holds none. Contract: a `Supersede` write over an absent row changes nothing (no row, occurrence, termination record or event) and returns `Ok(None)`; the check and the write are one store mutation. A `Create` write behaves as an allocation with no row does today. Assignment, one rule: **the basis is `Supersede` iff the writer holds a row**.

| Writer | Basis |
|---|---|
| `record_pending_launch` (Start and Restart arms) | `Create` |
| `fail_closed_on_netns_provision` | `Create` when it holds no prior, `Supersede` when it does |
| Start arm final `Running`/`Failed` row, Restart arm successor row | `Supersede` when the dispatch wrote the `Pending` row or read a prior, `Create` otherwise (no guest transport) |
| `ended_launch_row`, `abandoned_launch_row`, `close_lost_launches` | `Supersede` |
| mTLS-install and guest-activation fail-closed rows | `Supersede` |
| `FinalizeFailed`, `StopAllocation` (and its re-read), `execute_reclaim_allocation`, exit observer | `Supersede` |
| test fixtures | `Create` |

A writer whose own arm reads no prior (exit observer, `StopAllocation`, `FinalizeFailed`) already writes nothing for an absent row; the basis closes the window between its read and its write. The exit observer maps `Ok(None)` to its existing lost-race retry, which re-reads and finds the row absent. Reachability, not theory: the exit observer applies a late exit event over a **terminal Service row** (`allocation_attempt_transition` returns `NoChange` only for a finished Job), and a `StopAllocation`'s own exit may reach the observer after its terminal write (V-4).

### 3.3 `overdrive-core`: `Action` (D3)

`Action::RetireAllocations { alloc_ids: BTreeSet<AllocationId> }`, non-empty when emitted. Requests the operation of 3.1. Emitted only by `WorkloadLifecycle`. Executor: a new arm in `action_shim::dispatch_single` calling `retire_allocations`; an error is the existing `ShimError::Observation` for that action; it writes no row, calls no driver and is not an allocation-mutating action (`is_alloc_mutating_action` is a `matches!` and needs no edit, so a retire-only tick enqueues no other reconciler). `AnyReconciler` forwards nothing per action; `validate_reconcile_output` needs no rule (the planner's named set is disjoint from every id another action of the same tick names: a named row is terminal, so no `StopAllocation`; unleased, so no `ReclaimAllocationNetwork`; neither current nor count basis, so no `Restart`/`FinalizeFailed`).

### 3.4 `overdrive-reconcilers`: `WorkloadLifecycle` (D2, D3, D6, D7)

- `WorkloadLifecycleState` gains `pub host_artifacts: BTreeSet<AllocationId>` (actual side only; empty on the desired side): the in-scope allocation ids for which the host holds a cgroup scope, a VM run directory or a rootfs clone, read from the existing `VmHostState::observe` through `HydrationContext.vm_host_state` (already in the bundle). **Lazy read:** `hydrate_actual` reads it only when at least one in-scope row is a retirement candidate under the rule below, decided from the rows alone; otherwise the set is empty and the planner has no candidate to name. A failed host read is a `HydrateError` (the evaluation ends; the next resync retries).
- **Retention rule (D2, pinned as behaviour; names and shape are the crafter's).** Over the in-scope rows, a row is **retained** iff any of: (a) it is not terminal; (b) it is the current allocation (`current_alloc`, greatest ordinal); (c) it is the **settled count basis**: the greatest-ordinal row that is neither an abandoned launch (`is_launch_abandoned`) nor `Pending`. The count basis proper (`last_ran_alloc`) excludes only abandoned launches, so a `Pending` successor is the basis the moment it is issued; `close_lost_launches` then ends a `Pending` row at boot as an abandoned launch and the basis falls back to the row below it. That row must still be held, or the budget resets (the Quint model's first counterexample, ADR-0417); (d) the workload is a Job and it is the highest-ordinal row for which `is_natural_exit` holds; (e) it holds a guest-network lease (`guest_attachments.leases`); (f) it is in `host_artifacts`. Every other row is **named**. The planner appends one `Action::RetireAllocations` naming all named rows, or nothing. It runs on every branch of `reconcile` outside the deletion path, after `append_reclaim_actions` (the deletion path retires through the stage below). A named row never blocks another and a retained row pins only itself.
- **Behaviour-preservation obligation.** For arbitrary row sets, `launch_decision`, `pending_restart_owner`, `reclaimable_allocations`, `restart_after_failure`, `start_blocked_only_by_capacity`, `start_withheld_by_exhausted_ordinals`, `issued_ordinal` and the teardown stage predicates return the same answer over the retained rows as over all rows, **and over every set reached from either by resolving any subset of the `Pending` rows to an abandoned launch, a failure or `Running`** (proptest, DISTILL; the closure is what the settled basis of (c) defends). Rows (a) to (d) are the only rows `start_rules` reads: `last_ran_alloc`, `current_alloc`, `active.find(Running)`, `find(is_natural_exit)` for a Job (the highest-ordinal match decides, so lower matches never matter), `job_attempt_fenced(ran)`, `operator_stop_vetoes(ran)`, `basis_attempts(view, ran)`, `generation_replacement_pending(view, ran)`.
- **View prune (D6).** At the start of the computation of `next_view`, every collection keyed by `AllocationId` drops each key not in `actual.allocations`: at HEAD `restart_counts`, `last_failure_seen_at`, `issued_generation` (and `reclaim_attempts`/`reclaim_emitted_at`, already pruned to leases, are subsumed because a leased row is retained). The tick's own issuance inserts follow, so a successor issued this tick keeps its entries; the predecessor, still current, carries the budget under its own key (the restart arm writes both keys, ADR-0104). An issued id that never got a row (dispatch lost after the View fsync) is dropped at the next evaluation. `paced_emissions` is keyed by `CorrelationKey` and has its own prune. The prune applies on the deletion path as well. `actual.allocations` is complete by construction: a hydration failure ends the evaluation with no View write (`reconciler_runtime.rs`, `HydrateError`).
- **Teardown stage (D7).** `TeardownStage` gains `RetiringAllocations`, last in `DECIDED_STAGES`. It is remaining while `actual.allocations` holds any row. While it is remaining and `EndingAllocations` is satisfied, `plan_teardown` emits one `Action::RetireAllocations` naming every held row not in `guest_attachments.leases` and not in `host_artifacts`; the leased rows are reclaimed by the unconditional `append_reclaim_actions`, which already runs under a `Deleting` head, and are named by a later evaluation. `Action::CompleteWorkloadDeletion` is emitted only when no stage remains (existing rule). A row the stage waits on pins deletion exactly as a `Running` row pins `EndingAllocations`.
- **Wakeup.** Unchanged: `interests() = [AllocStatus]`, the resync pass (`RESYNC_PASS_PERIOD` 30 s) is the backstop. A lease or host artifact released after the terminal write changes no `alloc_status` row, so a blocked row is named by the next evaluation: the lease reclaim paces its own re-evaluation (`next_reclaim_evaluation_at`), a cleared host artifact is found by the next resync pass at the latest.

### 3.5 `overdrive-reconcilers`: `ServiceLifecycle` (D6)

`reconcile` ends with a retain of every collection keyed by `AllocationId` (at HEAD `observed`, `terminal_announced`, and the keys `.0` of `startup_last_acted_run` and `liveness_last_acted_run`) to the ids in `actual.allocs`, after every dedup read of the tick. `ServiceLifecycleState` is unchanged: no completeness flag (ADR-0418 records why none is needed: an empty listing with live View entries is not reachable, V-5). Rule when `restart-history-across-replacement` lands: its `probe_kill_emissions` is rebuilt each evaluation from the planned set and needs no prune; an evaluation that returns early with the View unchanged does not rebuild it.

### 3.6 `overdrive-core` and `overdrive-control-plane`: floor removal (D8, recommended)

`WorkloadHeadV1` loses `alloc_floor` (changed in place, greenfield single cut: fixtures regenerated, redb files discarded; the head keeps `incarnation` if `restart-history-across-replacement` has landed). `AllocFloor`, `AllocFloor::owns/raised_above`, `WorkloadLifecycleState.ordinal_floor`, the `ordinal_floor` parameter of `start_blocked_only_by_capacity`, `start_withheld_by_exhausted_ordinals`, `launch_decision`, `start_decision`, `issued_ordinal` and the floor term of the ordinal rule are deleted. `in_scope_alloc_rows(head, workload, rows)` filters by `workload_id` only (its head parameter is removed). A redeclared id issues ordinal 1. `CompleteWorkloadDeletion` no longer computes a floor. `ordinals_exhausted` is computed from the current allocation's ordinal. If the user keeps the floor (D8 option K), section 3.6 and ADR-0420 are dropped and the floor stays; it is then permanently at its initial value in production, because completion raises it from surviving rows and none survive (ADR-0420, Alternatives).

### 3.7 API and CLI (D9; recommended option, user choice)

`AllocStatusRowBody` gains `ordinal: u32` (the allocation's ordinal, 1-based within the workload's incarnation, never reused or renumbered while the workload exists). `api/openapi.yaml` is regenerated. `overdrive workload describe` renders the Job attempts table's `Attempt` column from `ordinal`, not `i + 1`. `GET /v1/allocs?job=<id>` still sorts rows by ordinal ascending, so `rows.last()` is still the greatest ordinal. `restart_budget_from_rows` keeps reading the retained rows; its result changes only where a row it read at HEAD is retired (section 5, scenario 6). `TeardownStage` gains a variant on the wire (`Progress.remaining`, the 409 `remaining`, the `describe` `Remaining` line); `api/openapi.yaml` regenerates, the delete how-to and CLI reference pages name the stage.

### 3.8 Effects on consumers of superseded terminal rows (census at HEAD)

| Consumer | Reads superseded terminal rows? | After retirement |
|---|---|---|
| `WorkloadLifecycle` hydrate and decisions | only rows (a) to (d) (3.4) | unchanged by the behaviour-preservation obligation |
| `ServiceLifecycle` hydrate and `reconcile` | every in-scope row plus one `list_probe_results_for_alloc` per row; a terminal row emits nothing | fewer reads; no emission is lost |
| `SvidLifecycle` | `Running` rows only; `DropSvid` is `held and not running`, row-independent | unchanged |
| `vm-reclamation` | a terminal row with a host artifact (`DiscardStrandedArtifacts`); no row plus run dir or clone is still discarded; **no row plus scope only is never reclaimed** | the host-artifact guard (f) keeps the row until the artifact is gone |
| `vm_reclamation_boot` | `Pending` rows (`close_lost_launches`); `reserve_busy_scope` reads the row's `workload_addr` of a busy scope | unaffected: a busy scope is a host artifact, retained |
| `GET /v1/allocs`, `workload describe` | every in-scope row, per-row probe results, per-row SVID failures, `restart_budget_from_rows` | rows of retired allocations disappear (D2 consequences) |
| streaming (`streaming.rs`) | `current_alloc`, `last_ran_alloc` through `restart_status_for_alloc` and `restart_after_failure`; `workload_event_from_terminal` point-reads the event's allocation row for `stderr_tail` | unchanged for the first two; the point read finds no row if the allocation was already retired (DELIVER confirms the absent case renders no tail, V-6) |
| interest router | `list_and_route` and `Lagged` relist route every row; a `ProbeResult` for an allocation with no row is dropped | fewer rows; consistent |
| exit observer, action shim writers | read the prior row, write over it | closed by D5 |
| `complete_workload_deletion` | reads all rows to raise the floor | stage retires first; with D8 it raises nothing |

## 4. Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| terminal `AllocStatusRow.state` | action shim, exit observer | the allocation's driver-side work ended; resources may remain until cleanup finishes | driver stop, exit | retirement of other allocations |
| existence of an allocation's rows | `ObservationStore` (arbiter), proposed by `WorkloadLifecycle` | a retired id has no row and nothing recreates one | terminal state, retention rule, lease, host artifact | `Running`, `Stable`, readiness, restart and budget decisions of retained allocations |
| `TeardownStage::RetiringAllocations` | `WorkloadLifecycle` teardown plan | the workload holds no allocation row | `EndingAllocations` satisfied; leases and host artifacts released | `Running`/`Stable` of any workload, the head `Declared` phase |
| `CompleteWorkloadDeletion` | `WorkloadLifecycle` | every stage is satisfied | no remaining stage | unrelated workloads |

**Changed assumptions.** (1) ADR-0384 and the workload-deletion teardown contract (ADR-0381 family; confirm the clause in DELIVER) state that deletion deletes no observation row and completes while a terminal row still holds a lease (the lease then leaks until restart: the row is below the floor, so `ReclaimAllocationNetwork` is never emitted for it again). Under D7 deletion deletes every row and waits for the leases. (2) ADR-0384/ADR-0414: the floor scopes a redeclared id's rows; D8 removes it because no row survives deletion.

### Gate G-1: retirement eligibility

- **Existing evidence:** ADR-0087 (single restart authority), ADR-0079, `append_reclaim_actions` / `reclaimable_allocations` (lease reclaim reads finished rows), `plan_reclamation` (`vm_reclamation.rs`: the host-artifact table of 3.8). Path: exit observer or shim writes the terminal row, the `alloc_status` interest or the resync pass wakes `WorkloadLifecycle`, `reconcile` emits the action, `dispatch_single` executes it, all under one `workload/<id>` target held from admit through dispatch.
- **Owner:** `WorkloadLifecycle` proposes; the store arbitrates the terminal precondition.
- **Promise:** every named allocation is terminal, is neither the current allocation, the settled count basis nor a Job's natural-exit row, holds no lease and no host artifact.
- **Affected state:** the existence of the named allocations' rows only.
- **Failure projection:** store `Io`: `ShimError::Observation`, recomputed next evaluation. `RetirementRefused`: the planner and store disagree, dispatch error naming the id, recomputed. Duplicate: idempotent. Cancelled evaluation: nothing changed (atomic). Late success (probe tick, observer write): a no-op (D4, D5). Host read failure: the evaluation ends, retried by the resync pass. Disconnect and restart: level-triggered, the plan is recomputed from rows.
- **Explicitly unaffected:** `Running`, `Stable`, readiness or liveness of any allocation; restart budget and decisions; the current allocation's row; the VIP release gate; SVID hold (row-independent).
- **Ordering:** after the terminal write and after the lease reclaim and host cleanup complete. It consumes the existing tick; no new timeout.
- **Counterexample (why not broader):** retiring a leased row orphans the lease (the reclaim reads rows); retiring a row with a stranded scope strands the scope for good (`plan_reclamation` ignores scope-only with no row); retiring the predecessor while a `Pending` successor stands resets the restart budget when boot abandons that successor (the basis falls back to a row that is gone); retiring the current row regresses the next ordinal.
- **Evidence lane:** pure/unit (planner proptest, decision equivalence), seeded `overdrive-sim` (crash, late probe, late observer write, orphan key, blocker release), Quint conformance, the LWW harness on both adapters. No kernel claim: no `vendors/linux` citation applies.

### Gate G-2: View prune to the hydrated set

- **Existing evidence:** `reconciler_runtime.rs` evaluation order (hydrate, `reconcile`, `persist_view` fsync, dispatch; a hydrate or persist error ends the evaluation with no dispatch), `ServiceLifecycle.reconcile` loop (`continue` on terminal rows), `hydrate_service_lifecycle_actual` (absent spec returns empty).
- **Owner:** each reconciler's pure `reconcile` over its own hydrated set.
- **Promise:** a key absent from the hydrated set names a retired or never-rowed allocation.
- **Affected state:** that reconciler's per-allocation View collections only.
- **Failure projection:** read failure: no tick, View untouched. Cancelled tick: no write-through.
- **Explicitly unaffected:** emission of any action, backend eligibility, ordinal issue, the current allocation.
- **Ordering:** `WorkloadLifecycle` prunes before the tick's issuance inserts; `ServiceLifecycle` prunes after every dedup read. A row is retired before hydration omits it; the View entry follows.
- **Counterexample:** pruning a key whose row is still hydrated for a live allocation re-emits its startup or liveness `StopAllocation`; pruning after the issuance inserts drops the successor's budget key.
- **Evidence lane:** pure/unit and proptest (fixed point, keys subset), Quint (`ViewWithinHeld`), seeded sim.

### Gate G-3: deletion completes only after the rows are retired

- **Existing evidence:** `TeardownStage`, `DECIDED_STAGES`, `plan_teardown` (completion emitted when no stage remains); executor `complete_workload_deletion::dispatch` (requires a `Deleting` head, writes `Deleted`, deletes the body); `managed_targets` drops `Deleted` heads from its rows-derived half. Stages are not persisted: `stage_satisfied` recomputes them each tick (V-7).
- **Owner:** `WorkloadLifecycle`.
- **Promise:** at `Deleted` no allocation, occurrence, probe or SVID-status row of the workload exists.
- **Affected state:** whether `CompleteWorkloadDeletion` is emitted.
- **Failure projection:** retire error: stage stays remaining, next evaluation retries. A leased or host-held row keeps the stage remaining until its holder releases; a holder that never releases pins deletion, as a stuck `Running` row pins `EndingAllocations`.
- **Explicitly unaffected:** other workloads, the `Declared` head, service purge, address release, volume erase.
- **Ordering:** `EndingAllocations` first; leases and artifacts released by the existing reclaim paths; `RetiringAllocations`; then completion. `ErasingVolume` keeps its place (not ordered against this stage).
- **Counterexample:** completing first strands rows of a `Deleted` workload that no reconciler enumerates again, and a same-id redeploy sees them (floor removed).
- **Evidence lane:** pure/unit, seeded sim deletion scenario, Quint (`DeletedHoldsNoRows`).

### Gate G-4: a supersede write over an absent row

- **Existing evidence:** exit observer matrix (`allocation_attempt_transition`: Service always applies), observer `find_prior_row` then `write_alloc_lifecycle`, `write_alloc_lifecycle_transaction` single redb transaction.
- **Owner:** the store, deciding in the write's own transaction.
- **Promise:** a write that supersedes a row never creates one.
- **Failure projection:** `Ok(None)`; observer retries once more reading the absent row and stops.
- **Counterexample:** observer reads a terminal Service row, the retire lands, the observer writes: the row returns and no one retires it again until a later evaluation names it (self-healing but a resurrected id), and a termination record (ADR-0427) is appended for a retired allocation.
- **Evidence lane:** LWW harness both adapters; Quint (`NoResurrection`, hazard).

## 5. Required boundary scenarios (executable obligations for DISTILL)

1. Gate available: a crash loop, operator restarts and reclamations retire every superseded terminal row; the current allocation, the count basis and live rows stay; View keys of retired ids are pruned.
2. Unavailable or error: a store error retains the rows and retries; a hydrate (including host read) error runs no tick; a persist error dispatches nothing.
3. Unrelated states: a leased old row stays, retires after the lease releases, and never blocks a newer eligible row; a Running predecessor under stop is untouched.
4. Late success: a probe tick after the terminal row and after retirement leaves no probe row and no event; an observer write over a retired Service row leaves no row; a probe write for a held allocation is accepted.
5. Disconnect and restart: a crash after the View fsync and before the first row leaves an orphan key that the next evaluation prunes; a crash between retire and prune re-emits no stop for a live allocation; a plan emitted before the crash is recomputed.
6. Display: after `workload restart` of a Service that exhausted its budget, `restart_budget` no longer reports the retired row's exhausting claim (at HEAD the display stays "exhausted" after a successful restart because the superseded row keeps its claim and `restart_budget_from_rows` reads every in-scope row); a Job's attempts table lists the retained rows with their ordinals (D9).
7. Feature disabled: a workload whose rows are all retained emits no `RetireAllocations`.
8. Orphan: a workload with intent withdrawn and superseded terminal rows is retired at a resync pass.
9. Deletion: `workload delete` retires every row before the head is `Deleted`; a leased terminal row delays completion until the lease is reclaimed; a same-id redeploy starts at ordinal 1 with no rows.
10. Ordinal: after retiring every superseded row the next issued ordinal is the current's plus one.

## 6. Contract shape classification (effect isolation)

| Component | Shape | Universe | Assertion mechanism |
|---|---|---|---|
| retention planner, View prunes, stage predicate | pure-function | none | proptests over `(rows, leases, host_artifacts, view)`; mutation target |
| `retire_allocations` | bounded-change | rows, occurrences, probe rows and SVID-status row of the named ids | LWW harness state delta on both adapters; no other allocation changes |
| `write_probe_result` | bounded-change | one probe row, only when the allocation row exists | harness case |
| `write_alloc_lifecycle` with `Supersede` | bounded-change | one row and its occurrence, only when the row exists | harness case |
| `Action::RetireAllocations` executor | bounded-change | one store call | store call recording |
| `VmHostState::observe` read in hydrate | pure read | none | existing `vm_host_state_equivalence` |

## 7. Reuse analysis

Reused: `append_reclaim_actions` and `reclaimable_allocations` (lease reclaim keeps running under a `Deleting` head); `current_alloc`, `last_ran_alloc`, `is_natural_exit`; `in_scope_alloc_rows`; the teardown stage machinery and `pace_teardown`; `HydrationContext.vm_host_state`, `GuestAttachmentView`; the `LocalObservationStore` single-transaction write pattern (`write_alloc_lifecycle_transaction`); ADR-0048 (no layout change); the LWW harness. New only where nothing exists: one store operation (no delete exists), one `WriteBasis` parameter (the write route has no create/update distinction), one Action variant, one teardown stage, one hydrated set (`host_artifacts`; no per-allocation host fact reaches `WorkloadLifecycle` today). Not new: no reconciler, no table, no envelope, no retention constant, no listing flag. Ruled out as the same root: `SvidLifecycle.retry` (pruned against `desired`), `BackendDiscoveryBridge` (no View). Different roots, section 11: the mTLS intercept worker's `completed_stops`, the `issued_certificates` audit rows, `ViewStore` rows of deleted workloads.

## 8. Formal protocol model

Subsystem `specs/quint/terminal-alloc-retirement/` (rewritten by the `quint-modeler`). The design changes a concurrent, crash-sensitive, multi-owner protocol: retirement versus launch, stop, the exit observer, the probe runner, lease and artifact release, deletion, and two reconcilers' Views.

**Execution model (assumption, in the spec README).** One atomic step of the owner is one `Evaluate(reconciler, target)`: hydrate, plan, persist the View, dispatch every action, awaited; the scheduler admits at most one evaluation per target string across reconcilers and holds it from admit through dispatch completion, so `workload-lifecycle` and `service-lifecycle` on one workload never overlap. Asynchronous and environment actions: crash points (after the View persist and before dispatch; control-plane boot), a launch outcome, a workload exit, the exit observer's read and write as two actions (the read-write window is the point), a probe tick's write after cancellation, lease release and host-artifact removal by their own cleanup, operator restart, delete, redeclare. Fairness only on Overdrive's own actions (`Evaluate` through the resync pass, the lease reclaim); a bounded fault budget is stated and justified in the README.

Invariants (conjunction `Safety`, one exhaustive check): `RetireOnlyTerminal`, `LeaseSafety`, `ArtifactSafety` (implied by `LeaseSafety` under the V-8 coupling; kept because the design names two guards and a host artifact can outlive a lease in production), `DecisionPreserved` (the start decision over held rows equals the one over a ghost set of all rows), `CurrentAlwaysHeld` while the head is `Declared`, `OrdinalNeverRegresses`, `NoResurrection`, `ViewWithinHeld`, `DedupHeldWhileHydrated`, `DeletedHoldsNoRows`, `BoundedRows` (plan-time); liveness `rowsBoundedEventually`. Hazard variants, one per decision: D4 `bugLateProbeCreatesRow`, D5 `bugSupersedeCreatesRow`, D3 `bugRetireIgnoresHolder`, D2 `bugRetireCountBasis`, D6 `bugPruneHydratedKey`, D7 `bugCompleteBeforeRetire` (D8's removal rests on it). Named runs on the conformance main, one per critical scenario: `CrashLoopRetiresSuperseded`, `LateProbeWriteDropped`, `LateObserverWriteDropped`, `LeaseHolderStaysThenRetires`, `HostArtifactHolderStaysThenRetires`, `CrashAfterPersistOrphanKeyPruned`, `ServiceViewPrunedAfterRetire`, `DeleteRetiresBeforeDeleted`, `DeleteWaitsForLease`, `RedeployStartsAtOrdinalOne`, `CountBasisRetained`. Scenarios 2, 6, 7, 8 of section 5 have no run (store or planner behaviour, a display, or covered by the resync-driven Evaluate of the crash-loop run; the README states why). Modelled actions the conformance driver maps: `EvaluateWL`, `EvaluateSL`, `CrashAfterPersist`, `Boot`, `LaunchOutcome`, `WorkloadExit`, `ObserverRead`, `ObserverWrite`, `ProbeTick`, `HostArtifactRemoval`, `OperatorRestart`, `Delete`, `Redeclare`. Model limits: one Service workload and 3 ordinals (the Job natural-exit rule (d) is not modelled; its coverage is the DISTILL decision-equivalence proptest), a lease is reclaimed by an action inside `EvaluateWL` (no separate release action), and `ServiceLifecycle` does not run on a `Deleted` head (so `ViewWithinHeld` is checked per Evaluate, not at `Deleted`; the residue is section 11 item 3).

Pinned observable projection (model variable to production owner accessor):

| Model variable | Accessor |
|---|---|
| held rows, state class, ordinal | `ObservationStore::alloc_status_rows()` filtered to the workload |
| held probe rows (count per allocation) | `ObservationStore::list_probe_results_for_alloc(&AllocationId)` |
| SVID-status row presence | `ObservationStore::workload_svid_issue_status_row(&AllocationId)` |
| occurrences presence | `ObservationStore::alloc_lifecycle_occurrences(&AllocationId)` |
| leases | `GuestAttachmentView::observe(&[AllocationId])` (`leases` map) |
| host artifacts | `VmHostState::observe()` (`scopes`, `run_dirs`, `clones`); `SimVmHostState` is the named arbiter of this driven-port fact (the owner holds none), paired with the Tier-3 `vm_host_state_equivalence` scenario |
| `WorkloadLifecycleView` keys | persisted View through `ViewStoreExt::bulk_load::<WorkloadLifecycleView>("workload-lifecycle")`, keys of `restart_counts`, `issued_generation`, `last_failure_seen_at`; never `reconcile`'s return value |
| `ServiceLifecycleView` keys | the same accessor for `service-lifecycle`: `observed`, `terminal_announced`, `.0` of the two run markers |
| head phase | `handlers::read_head` (`HeadRead.head.phase`) |
| retire request | the `Action::RetireAllocations` the dispatch records at the shim dispatch port the driver calls through `run_convergence_tick` |
| ghost: all-rows set, emission counters | model-only (not projected) |

Action to driving-port mapping: `Evaluate` runs `run_convergence_tick` for the reconciler and target; `ObserverRead`/`ObserverWrite` and `ProbeTick` call the production exit observer handler and `ProbeRunner` record path through their public entry points with `Sim*` driven ports; `Boot` rebuilds the runtime over the same stores as `quint_restart_generation.rs`; `Launch`, `Exit`, `Delete`, `Redeclare` as in `random-allocation-identity` section 3.7. Assumptions, each discharged by a validation item: A1 a probe write can follow the terminal row (V-2); A2 the exit observer can write over a terminal Service row (V-4); A3 the evaluation of a target is serialised across reconcilers (V-1); A4 a lease is held only while its row is held (V-8); A5 `VmHostState::observe` reports every scope, run dir and clone (existing equivalence test). Out of the model: replicated merge (GH #337), kernel behaviour.

## 9. Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | one evaluation per target string at a time across reconcilers, held from admit through dispatch | contract-shaping (D2, D6) | **Held**: `ConvergenceScheduler.active_targets` and `in_flight` keyed by target alone, `drain_pending` excludes active targets, `record_completion` releases after dispatch (`convergence_scheduler.rs`, `eval_broker.rs`); `workload-lifecycle` and `service-lifecycle` both use `workload/<id>` |
| V-2 | a probe row can be written after the allocation's terminal row and after `stop_alloc` | contract-shaping (D4) | **Held** by reading: `supervised_probe_loop` checks cancellation only in the `select!` race with the sleep; after the sleep arm wins the tick and `record_probe_status` run to completion; `write_probe_result` opens only the probe table. Probe tasks start strictly after the Running row (`on_alloc_running`), so a conditional write loses no legitimate write. Probe offered (section 10) |
| V-3 | every writer of an allocation-keyed row other than the exit observer, the probe runner and `vm-reclamation` runs inside an awaited dispatch of the workload target | contract-shaping (D4, D5) | **Held**: `record_workload_svid_issue_failure` only from `dispatch_issue` inside `dispatch_single`; boot closers run before the loop; the workflow emit drain is inert (no production workflow registered). `vm-reclamation` runs on `node/<id>` but writes only for non-terminal rows (`reclamation.rs` refuses a terminal row) |
| V-4 | the exit observer can apply a write over a terminal Service row, and an exit event for a stopped allocation can follow its terminal write | contract-shaping (D5) | **Held** by reading: `allocation_attempt_transition` is `NoChange` only for a finished Job. Probe offered (section 10) |
| V-5 | an empty `ServiceLifecycle` listing with live View entries is unreachable | contract-shaping (D6) | **Held**: kind change of a declared id is a 409 (`decide_submit`); the body is deleted only in the completion transaction that sets `Deleted`; completion needs no live row; Job and Schedule targets hydrate empty with an empty View |
| V-6 | a consumer that point-reads a retired allocation's row degrades (no row, no tail) | not contract-shaping | open for DELIVER: `streaming.rs` `workload_event_from_terminal`, `list_and_route` `Lagged` |
| V-7 | `TeardownStage` is not persisted | contract-shaping (D7) | **Held**: `stage_satisfied` recomputes each tick; the stage is hydrated, not stored |
| V-8 | a terminal row's lease is released while the head is `Deleting`, so `RetiringAllocations` completes | contract-shaping (D7) | **Open, probe required before approval** (section 10, P-1): `append_reclaim_actions` runs under `Deleting` (code), but `teardown_guest_network` releases a lease only after the scope is observed absent and relies on `vm-reclamation` to remove it |
| V-9 | the lazy `VmHostState::observe` read is cheap enough on the evaluation of a retirement candidate | not contract-shaping | unmeasured; measurement requested (P-3) |
| V-10 | `complete_workload_deletion` reaches `Deleted` only after the stage in every order of hydration | not contract-shaping | covered by Quint `DeletedHoldsNoRows` |

## 10. Probes for the user to dispatch (contract-shaping and measurement)

- **P-1 (V-8, contract-shaping, blocks acceptance of D7).** Hypothesis: under a `Deleting` head, a terminal Service row that holds a guest-network lease has its lease reclaimed by the production path and the workload reaches `Deleted` within the reclaim backoff. Prediction: after `overdrive workload delete`, the lease is released within one backoff step of the terminal write and `Remaining` lists `RetiringAllocations` until then, with the row retired and the head `Deleted` afterwards. Falsification: the lease persists with the row terminal (the reclaim never succeeds because `vm-reclamation` does not remove the scope of a `Deleting` workload), so deletion pins forever; D7 would then keep deletion independent of leases and change the guard. Exercises: `append_reclaim_actions`, `reclaim_guest_network`, `teardown_guest_network`, `plan_reclamation`. Where: real kernel on the metal host (a VM Service whose VMM is killed with cleanup failing), plus the seeded sim composition; `cargo xtask metal run --`, under `spike-scratch/`.
- **P-2 (V-2, V-4, ground-the-premise confirmation, not contract-shaping).** Hypothesis: both late writers occur on the production path. Prediction: with a probe interval of 1 s, a stop leaves a probe row dated after the terminal row's `updated_at`; and an exit event for a stopped Service allocation produces a second `write_alloc_lifecycle` over the Terminated row. Falsification: no probe row after the terminal row in N runs and the observer never writes a terminal row twice, in which case D4's probe clause and D5 defend an unreachable state and are removed. Exercises: `probe_runner/mod.rs`, `exit_observer.rs` on `serve` + `deploy` + `workload stop`.
- **P-3 (V-9, measurement request, needs exclusive admission).** `VmHostState::observe` on a node with 200, 1000 and 5000 cgroup scopes: wall time and file reads per call. Budget in section 12; a breach changes hydration latency, not a contract.

## 11. Scope limitations and proposed tracking issues (none created)

Searches run: `gh issue list --state all` for retention, retire, garbage collection, tombstone, history limit, ViewStore delete, terminal allocation, restart history. Existing open issues that bear on this design: **#320** (this feature), **#337** (spike: row pruning under CR-SQLite gossip; its body still describes a dropped watermark design and cites the wrong ADR number: the user decides whether to comment that retirement is now delete-by-id of never-reused ids), **#69** (Corrosion schema), **#429** (termination-history bounds), **#335** (restart_count never populated, answered by restart-history). No open issue covers the three items below.

This design adds no cardinality cap and no hardcoded retention constant (D2 retains by the decision rule, not by a count), so there is no limitation to track on that account. What the design leaves out, with the reason it is not part of #320 and a proposed issue for each:

1. **Per-allocation in-process state in the mTLS intercept worker.** `completed_stops` is inserted when a stop completes and removed only when the same id starts again or on certain stop paths (`mtls_intercept_worker.rs`, per the investigation; DELIVER re-reads it). Allocation ids are never reused (ADR-0411), so an entry for a retired allocation is never removed: one entry per stopped allocation per process lifetime. Proposed title: "Bound the mTLS intercept worker's per-allocation stop memory". Body: `completed_stops` keeps one entry for every allocation whose stop completed and was not restarted; with random never-reused ids it grows with the number of allocations the process has stopped. Not covered by #320 (rows and reconciler Views); owner and lifetime are a different component. Proposed fix direction: remove the entry when the allocation's stop is reconciled or bound it by the live set.
2. **`issued_certificates` audit rows.** One append-only row per issued SVID (`observation_issued_certificates`, keyed by serial) plus `issuance_ordinal_counter`; `ever_issued` in `SvidLifecycle` reads it. A restarted allocation issues a new SVID, so rows grow with allocations. Deleting them loses an audit trail and interacts with the issuance ordinal (closed #226 anticipated "when issued_certificates become deletable"). Proposed title: "Retire issued_certificates rows of allocations that no longer exist". Not covered: different table, audit semantics, a distinct consumer.
3. **`ViewStore` rows of deleted workloads.** `ViewStore::delete` has no production caller; a deleted workload's persisted View of every reconciler stays in `memory.redb` (small after D6's prune, never zero). The `ViewStore::delete` docstring calls it a Phase 1 deferral. Proposed title: "Delete the persisted reconciler Views of a deleted workload". Not covered: a per-target, not per-allocation, root.

Also surfaced, not proposed as issues: replicated retirement (#337, single-node today); the intended-end index and stop-intent hand-offs in section 12.

## 12. Interaction with restart-history-across-replacement, budgets and check status

**State of that feature (verified):** in DESIGN, not delivered. Accepted (2026-12-30): D1 to D8, D10 to D12 (ADR-0427, 0428, 0430, 0431, 0432, 0433, 0435, 0436, 0437, 0438). Proposed, awaiting rulings R14 to R28: D13 to D19 (ADR-0439 to ADR-0445). Its termination records (newest 10 per workload incarnation, keyed `(workload, incarnation, ordinal)`) and its `terminations`/`restarts` counts are what make D2 lossless: the end cause and the count of every retired allocation survive in the records, and `restart_count`/`last_terminated` leave the row (ADR-0432). **Retirement of a row whose termination is not in a record loses an occurrence-bearing fact**, which is why D1 sequences retirement after that slice. It owns hand-offs this design takes: ADR-0434 (D5, rewritten here in present tense), the prune lists naming `probe_kill_emissions` and `cleanup_emissions` (3.4, 3.5), the floor question (X3, D8 here), and the shim's intended-end index entry (its § 3.4a: "retirement's deletion of an allocation row must remove that allocation's entry in the same operation unless R24 replaces the index"): **an unresolved dependency on its ruling R24**, recorded as a conflict, not designed around. Its proposed ADR-0440/0445 stop intents are cleared by the writer of the first terminal row before the row is a candidate, so no retirement obligation arises. If `restart-history` lands second, the feature that lands second regenerates the head fixtures and edits the prune lists.

**Hot path and validation budgets.** Per `WorkloadLifecycle` evaluation: one pass over at most about six rows; `VmHostState::observe` only when a candidate exists (once per superseded allocation, or each evaluation while a blocker stands); one redb write transaction (one fsync) per retirement, i.e. per restart cycle, paced by the restart backoff (at least 1 s); `write_probe_result` gains one `alloc_status` point read inside its existing write transaction (per probe tick per allocation, no extra fsync); `ServiceLifecycle` hydration shrinks (one `list_probe_results_for_alloc` per retained row instead of per row ever). None measured; P-3 is requested. Validation: the Quint subsystem stays within the approved ceiling (no check above 120 s, no main above 1,000,000 distinct states, at most 12 minutes of check time in series); check count and times are recorded below.

**Check status (recorded on the metal host, native substrate, kernel 7.0.0-48; Quint 0.32.0, TLC, openjdk 21.0.12.1; run `227366-1798728665.262`; `cargo xtask quint verify-evidence --subsystem terminal-alloc-retirement` passes).** 19 of 19 checks met their `expect`: `tar-safety` holds (584,456 distinct states, 40.0 s), `tar-live-rows-bounded-eventually` holds (14,964 states, 16.6 s), six hazard checks produce a violation of the invariant named in section 8 (16 s each, 79 to 11,835 states), eleven named evaluator runs hold (about 4 s each). About 2.5 minutes in series; no check above 120 s, no main above 1,000,000 states. The two mains are not `ci = true`; the other 17 are. **One counterexample against the first form of this design** (ADR-0417 rule (c) retained "the count basis" = `last_ran_alloc`, which counts a `Pending` row): a predecessor retired while a `Pending` successor stands resets the restart budget when boot abandons the successor. The design is corrected (rule (c) is the settled basis, 3.4) and the hazard `bugRetireCountBasis` reproduces the trace when the correction is removed. No counterexample against the current design is open. Evidence: `specs/quint/terminal-alloc-retirement/evidence/`. Open: V-8 (the model encodes the coupling "a lease is reclaimed once its scope is gone"; falsifying it changes liveness of D7, not the safety invariants).

## 13. Handoff to DISTILL

Pinned: sections 3 and 8. DISTILL authors the conformance driver (`quint-connect`, `#[quint_test]` per named run, `#[quint_run]`), the LWW-harness retirement, atomicity, refusal and conditional-write cases for both adapters, the planner and prune proptests including decision equivalence, the teardown-stage proptest, and the seeded `overdrive-sim` invariants (`assert_always!` no resurrection, deleted workload holds no row, no stop re-emission for a live allocation; `assert_eventually!` rows bounded by retained plus blockers). End to end through `overdrive serve`, `overdrive deploy`, repeated `workload restart`, `workload delete`, redeploy is the production-path proof. No external integrations.
