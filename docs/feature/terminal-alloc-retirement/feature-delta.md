# Feature delta: terminal allocation retirement (GH #320)

Wave: DESIGN, propose mode. Status: **PROPOSED, nothing accepted.** Decisions D1 to D11 await the user (`.claude/rules/design.md`). D5 carries an open ruling (K or R, section 2a), D8 is coupled to it, and D10 cannot be accepted in its recommended form before one spike is run (section 10, S-1). Review round 1 (`design/review-round-1.md`, with its Resolution section) revised this document: the host read of the retention guard, the store-side refusal, the probe clause's ADR, the D5 premise, the Quint model and the coupling of D5 and D8. Probes P-1 and P-2 ran on native metal, kernel 7.0.0-48 (`spike/findings-p1-deletion-lease-reclaim.md`, `spike/findings-p2-late-writers.md`). Code anchors are HEAD of `main` at 2026-12-31; names are the stable anchor, line numbers drift.

Builds on: `docs/feature/random-allocation-identity/feature-delta.md` (landed: ADR-0411 to ADR-0414). Interacts with `docs/feature/restart-history-across-replacement/feature-delta.md` (section 12 states exactly what this design takes from it and under which outcome of each ruling). Evidence: `docs/analysis/root-cause-analysis-service-lifecycle-view-unbounded-growth.md` (older HEAD, re-verified below), `docs/research/orchestration/terminal-allocation-garbage-collection-comprehensive-research.md`.

ADRs (one decision each, all Proposed): ADR-0415 (D4), ADR-0416 (D3 and D10), ADR-0417 (D2), ADR-0418 (D6), ADR-0419 (D7), ADR-0420 (D8), ADR-0434 (D5), ADR-0447 (D9), ADR-0448 (D11, split out of ADR-0415 by review finding m1). D1 is a sequencing decision with no ADR.

## 1. Premise (ground it)

Production path: `overdrive serve` running a Service or Job, `overdrive deploy <SPEC>`, then any of: a crash loop (`RestartAllocation` by `WorkloadLifecycle`), a liveness kill (`ServiceLifecycle` emits `StopAllocation`), `overdrive workload restart <id>`, VM platform reclamation (both exempt from `RESTART_BACKOFF_CEILING`), and `overdrive workload delete`. Each replacement issues a successor with a fresh random id and the next ordinal and leaves the predecessor's rows.

What grows at HEAD (every item re-read):

| State | Growth | Owner of end of life today |
|---|---|---|
| `alloc_status` row, `alloc_lifecycle_occurrences` (64 per allocation), probe-result rows, `workload_svid_issue_status` row | one set per allocation ever issued; `ObservationStore` has no delete (the only `remove` on any observation table is the per-allocation occurrence eviction in `write_alloc_lifecycle`) | none |
| `WorkloadLifecycleView.restart_counts`, `issued_generation` | one key per issued id, inserted at issuance **before** a row exists (View fsync precedes dispatch); never removed. A dispatch lost after the fsync leaves a key with no row, ever | none |
| `WorkloadLifecycleView.last_failure_seen_at` | partially removed (Running, natural exit, stop and GC clear) | partial |
| `WorkloadLifecycleView.reclaim_attempts`, `reclaim_emitted_at` | pruned each tick to ids holding a lease | done |
| `ServiceLifecycleView.observed`, `terminal_announced`, `startup_last_acted_run`, `liveness_last_acted_run` | insert-only except one `terminal_announced.remove` on the Stable path; `observed` has no remover | none |
| `SvidLifecycleView.retry`, `IdentityMgr.held`, probe-runner supervisors, `AllocDriverIndex`, guest pool leases | pruned on their own paths | done |
| per-deleted-workload residue | a `Deleted` workload is never evaluated again (`managed_targets` drops it); its rows and persisted Views stay (`ViewStore::delete` has no production caller) | none |

Corrections to the RCA and to GH #320 at HEAD: `stable_announced` no longer exists; `compute_backend_healthy` reads no View field; a terminal row emits nothing in `ServiceLifecycle`, so the RCA's section 4.1 re-emission hazard for terminal rows does not exist; the dedup markers that still gate emission are `startup_last_acted_run` and `liveness_last_acted_run` for **live** allocations. The user corrects the issue body.

Severity: slow, steady growth in rows, CBOR View size and per-evaluation reads; crash and liveness loops stop at the ceiling, unbounded growth needs operator restarts, reclamations or a very long lifetime.

## 2. Decisions for approval

| Id | Decision | ADR | Amends (operative decisions) | Depends on |
|---|---|---|---|---|
| D1 | Sequencing: retirement lands after the termination-record and incarnation slices of `restart-history-across-replacement`, enforced by the gate of section 12.1 | none | none | restart-history D1, D2, D4, D5 (accepted 2026-12-30; none is in R14 to R28) |
| D2 | Retention: a workload keeps only the rows its decisions and its holders read; every other terminal row is retired at once; no window, no constant | 0417 | none | D1 |
| D3 | Owner and guards: `WorkloadLifecycle` retires, through `Action::RetireAllocations`, naming only rows with no lease and no scope | 0416 | none | D10 |
| D4 | Store contract: one atomic `retire_allocations`, no store-side refusal | 0415 | none | none |
| D5 | Write basis: `write_alloc_lifecycle` takes `Create` or `Supersede`; `Supersede` over an absent row is a no-op. **Open ruling K (keep) or R (remove), section 2a** | 0434 | none | the premise's strength depends on restart-history R14 and R27 (section 2a); the recommendation does not |
| D6 | Every per-allocation View collection is pruned to the hydrated set; no listing-completeness flag | 0418 | none (the ledger role was already ended by ADR-0411 to ADR-0413) | none |
| D7 | Teardown gains `RetiringAllocations`: a deleted workload holds no row, and deletion waits for the leases of its rows | 0419 | the teardown contract of the workload-deletion feature (quoted in section 4) | D3 |
| D8 | **Recommended, outcome-changing, coupled to D5:** remove the incarnation floor | 0420 | ADR-0384, ADR-0414 (quoted in section 4) | **D5 = K**, D7 |
| D9 | **User choice:** the API reports each allocation's ordinal and the Job Attempt column shows it | 0447 | random-allocation-identity section 3.6 (Shape B) | none |
| D10 | How the scope guard reads the host: **options A, B, C (section 2b)**; B recommended, not acceptable before spike S-1 | 0416 | none | D3 |
| D11 | A probe write for an allocation with no row is a no-op | 0448 | none | none |

Scope limitations and proposed tracking issues: section 11. Nothing here is accepted.

### 2a. Rulings, their coupling and the restart-history dependency (user decision, self-contained)

**D5 context.** `write_alloc_lifecycle` is how every allocation row reaches the store. Every writer except the exit observer runs inside an awaited dispatch of the workload's target (V-3), so none can write after a retirement. The exit observer reads the allocation's row, then writes over it in a second step (`exit_observer.rs:506` read, `:592` write; a retry re-runs the whole attempt, `run_with_retry`, `:362`).

**D5 problem, re-traced at HEAD (review finding S-H2).** The previous text said the delete path reaches the window: retirement follows the stop's terminal write, with an exit event processed in the same milliseconds. That is wrong at HEAD. `VmDriver::stop` moves the allocation's supervision entry to `EndingInFlight` (`vm_driver.rs:2157`); the exit watcher sends an `ExitEvent` only when `try_begin_ending` still finds that entry `Live` (`:2725`), and the only `ExitEvent` send in the driver is `:2750`. **An operator stop or a delete emits no `ExitEvent`**, so on the delete path no observer write exists. This is why the observer wrote nothing in 54 real stops. The observer writes only for a natural exit (a guest or VMM death while the entry is `Live`), whose row is `Running` and cannot be named by a retirement until some writer makes it terminal. The one interleaving left: a natural exit races a delete or a replacement, the observer reads the row, the stop or finalise arm writes a terminal row, a whole evaluation (hydrate with a node-wide `alloc_status` scan, plan, retire transaction) completes, and only then the observer writes. **No guard orders retirement after the observer's read**: the watcher removes the scope and run directory (`cleanup_driver_artifacts`, `:2730`) **before** it sends the event (`:2750`), so the scope guard is already satisfied when the observer starts, and the lease is released as soon as the scope is absent. What excludes the overlap is only timing: the observer's read-to-write interval (one point read, one redb write transaction, milliseconds) against a terminal write plus one full evaluation (at least two fsyncs and a node-wide scan). It needs the observer task to stall inside one attempt, behind the single redb writer or a saturated blocking pool, for longer than that. Reachable by code, narrow, unmeasured.

**Under restart-history R14 and R27 as that artifact records them** the window widens. D13 makes the observer the writer of every end including a stop's, and the observer retains an exit and retries the row write until it is durable, holding the claim, on the teardown schedule. A retained write can then be pending across a store outage while another writer (finalise, reclaim, boot closer) ended the row and a retirement commits once the store answers again; the retry then writes over an absent row. Under `Create`-by-default semantics that recreates the row and, with ADR-0427, appends a second termination record for the allocation (violating that feature's R3: no duplicate). The window is then the outage duration, not milliseconds.

**D5 options.**
- **K, keep** (ADR-0434): `Supersede`/`Create` on every caller, about twelve production call sites, two adapters and the harness. No violation under either observer behaviour. Cost: a required parameter on the one write route.
- **R, remove**: no basis parameter. Violates "a `Deleted` workload holds no rows" (G-3) and, under restart-history R27, "no duplicate termination record" (R3 of that feature), in the window above; on a live workload the recreated row is retired one evaluation later. Removes `bugSupersedeCreatesRow`, the two model-only observer actions and the `LateObserverWriteDropped` run; ADR-0434 is withdrawn.

**Recommendation: K.** It is the only option with no violation under every outcome of R14 and R27. R is the user's alternative if a recreated orphan on a crash-versus-delete race is judged below the cost of a required parameter, and only if restart-history R14/R27 are not accepted as recorded.

**D5 and D8 are coupled; these are the combinations.** D8 rests on "a late writer cannot recreate a row of a deleted workload, so no row survives deletion". The floor does not protect against a recreated row: completion raises the floor from the rows that survive, none survive at completion, so a row recreated afterwards sits above the floor.

| D5 | D8 | Verdict |
|---|---|---|
| K | remove (recommended) | Correct. A redeclared id issues ordinal 1 and sees no row. |
| K | keep the floor | Correct; the floor stays permanently at its initial value in production. |
| R | remove | Violates G-3, and a same-id redeploy sees a recreated terminal row in scope: it fences or vetoes (`job_attempt_fenced`, `operator_stop_vetoes` read the highest ordinal), a Job can look already finished, the next ordinal is not 1. |
| R | keep the floor | Violates G-3, and the redeploy exposure is the same (the recreated row is above the floor). |

D8 is offered only with D5 = K. The user answers D5 first.

**Dependency on restart-history rulings R14 to R28.** The artifact at HEAD records D13 to D20 and R14 to R28 as accepted on 2026-12-31 under a standing ruling; the user's position given to this design is that they are open. This design is correct under every outcome of each ruling it touches:
- The termination records, their keys and their bounds come from D1, D2, D3, D4 and D5 of restart-history, accepted on 2026-12-30 by explicit rulings 1 to 13. None is an R14 to R28 ruling; R23 only adds fields to the record and the row. D1 and D2 of this design depend on those and on nothing in R14 to R28.
- **R24** (the end a failing launch site intended): outcome (b), the intended end is the durable stop intent in the intent store and the process-local index is deleted, needs nothing from retirement. Outcome (a), the process-local intended-end index kept in the shim, adds one in-memory step to the retire executor (section 3.3); it is not a fifth effect of the store operation, whose contract is unchanged. Retirement names only terminal rows; an index entry is for an allocation whose end write failed, that is a `Pending` row, so retirement never names a row whose entry is live. The step is a hygiene removal.
- **R16 / D19** (the intent's lifetime): retirement touches no intent key. A key orphaned by a failed clear is swept by restart-history's boot and completion sweeps and is inert in the meantime (it names an allocation with no row). If R16 were ruled so that retirement becomes the clearer of an intent, this design would have to wait for it; no outcome recorded or offered to this design does that.
- **R14 and R27** change the strength of the D5 premise, not the recommendation (above).
- R15, R17 to R23, R25, R26, R28 add no retirement obligation: the rows retired are terminal, the intent is a different store, and the record content is not read by retirement.

### 2b. D10 ruling request: how the scope guard reads the host

**Context.** `WorkloadLifecycle` retires a terminal row only if no guest-network lease and no host artifact holds it (ADR-0416). Draft 1 read `VmHostState::observe()` once per evaluation that had a candidate. `observe()` reads the whole node: one `cgroup.procs` read per scope under `overdrive.slice/workloads.slice/` (up to `MAX_GUEST_NETWORK_ATTACHMENTS` = 16,384 scopes), a directory listing of the run root, and a listing plus a `read_link` per clone (`overdrive-host/src/vm_host_state.rs:117-194`). The retirement needs to learn about at most about six allocation ids.

**What the guard must cover (review finding S-1, verified).** Only a cgroup scope needs a row. `plan_reclamation` (`vm_reclamation.rs:164-191`) emits `DiscardStrandedArtifacts` for a terminal row with a run directory or clone and for a **row-less** run directory or clone alike, both gated on `reclamation_authorised` (the supervision claim, not the row), and its executor kills the scope and removes the run directory and clone (`action_shim/reclamation.rs:441-443`). A scope with no row and no run directory or clone is left alone (row 6), so only a scope pins a row. The lease already encodes the same fact in production: `teardown_guest_network` (`action_shim/mod.rs:1514-1544`) releases a lease only once the scope is observed absent, the pool is composed unconditionally in `run_server` (`AppState.guest_pool`, not optional), and `provision_and_inject_netns` assigns a lease before any VMM exists (V-12).

**Options.**
- **A, drop the scope guard (rely on the lease).** Cost zero. Violates "a row is retained while its scope stands" in a state `serve` plus `deploy` does not produce (a VM launched with no guest lease, or a boot-reserved scope whose row recorded no address: only a composition with no guest transport) and rests on a five-step chain (V-12); it strands a scope for good if that chain ever breaks.
- **B, a per-candidate scope probe on `VmHostState` (recommended).** One lookup per candidate id, independent of node occupancy. No violation. New port method (section 3.4a), six implementers (two adapters, four test doubles). **Not acceptable until spike S-1 (section 10) shows the cost difference against C**, per `design.md` "Benchmark competing approaches with a spike".
- **C, keep `observe()`, narrowed to its `scopes` field.** No violation, no port change. Cost per candidate evaluation is proportional to node occupancy (up to 16,384 `cgroup.procs` reads), where the lease-release path already calls `observe()` per attempt (`action_shim/mod.rs:1524`). Violates the stated cost requirement (cost proportional to what is learned) if S-1 shows a material gap.

**Recommendation: B**, because it is the only option with no violation and the cost proportional to the need; C stays if S-1 shows no material difference at production occupancy; A is the user's choice if the user rules that a state no production composition produces needs no guard.

## 3. Interface contracts

### 3.1 `overdrive-core`: `ObservationStore` (D4)

One new required method (no default; every implementer forwards or implements it):

```
async fn retire_allocations(&self, alloc_ids: &BTreeSet<AllocationId>)
    -> Result<(), ObservationStoreError>;
```

No new error variant (the draft's `RetirementRefused` is removed: review finding S-2). Contract, for the trait rustdoc:

- **Precondition (caller's, the planner's promise, G-1):** every named id's row, if held, is terminal. The store does not check it. Exposure, stated: a planner defect that names a non-terminal row removes a live allocation's row and orphans its VM or lease; the gate against it is the planner's proptest (named set is a subset of terminal rows, DISTILL), because mutation testing is disabled in this repository. The check was removed because no writer produces a terminal-to-non-terminal transition, so the store check defends only a planner defect (`design.md` "Correct, and no more than correct"); the alternative of keeping it is recorded in ADR-0415.
- **Postcondition on `Ok`:** for every named id the `alloc_status` row, every `alloc_lifecycle_occurrences` entry, every probe-result row (all roles and indices) and the `workload_svid_issue_status` row are absent. One atomic mutation (all four tables live in the one redb database of `LocalObservationStore`, one write transaction); on `Err` nothing changed. Other allocations' rows are unchanged. The empty set is `Ok` and opens no transaction.
- **Idempotent.** Retiring an id with no row is `Ok` with no mutation.
- **No subscription event.** The change is durable across restart.
- **Probe writes** follow the allocation row: section 3.1a.
- **Implementers:** 20 `impl ObservationStore for` at HEAD (counted, 18 files): `LocalObservationStore` (`overdrive-store-local`), `SimObservationStore` (`overdrive-sim`, equal semantics, `BTreeMap` iteration), and 18 forwarding or test stores (the list is DELIVER's grep). The LWW trait-conformance harness (`overdrive_core::testing::observation_store`) gains the retirement, atomicity and idempotence cases and runs against both adapters.
- No persisted-layout change. Pinned read accessors (existing, read-only): `alloc_status_rows`, `alloc_status_row`, `list_probe_results_for_alloc`, `alloc_lifecycle_occurrences`, `workload_svid_issue_status_row`.

### 3.1a `overdrive-core`: probe write follows the row (D11, ADR-0448)

`write_probe_result` for an allocation with no `alloc_status` row returns `Ok(())` with no mutation and no event, the shape of a last-write-wins loser, decided in the same transaction as the write. A probe write for an allocation that holds a row is unchanged. The two interleavings: retire then probe (the probe finds no row, writes nothing); probe then retire (the retire removes the probe row).

**Premise, traced on the production path.** `supervised_probe_loop` races only its sleep against the cancel token; a tick that won the race runs `probe_tick` to completion, bounded by the probe's `timeout_seconds` (default 5, ADR-0057), then writes. `stop_alloc` runs after the terminal row is durable and cancels no running tick. On `overdrive workload delete` of a Service whose guest has stopped answering, a tick begun while the allocation ran can still be inside its prober call when the stop finishes; the delete path retires the row in the next evaluation (section 3.4, no wait), seconds before the tick's deadline; the tick then writes a probe row for an allocation with no row. Nothing retires it (the workload is `Deleted`, no reconciler evaluates it, `retire_allocations` skips an id with no `alloc_status` row), so it is a permanent leak and breaks G-3. Probe tasks start strictly after the `Running` row (`on_alloc_running`), so a conditional write loses no legitimate write. **Reachable by code, not observed:** 0 late probe rows in 54 real stops against a guest that answered at once; no wedged prober was constructed, so the rate is unmeasured (`spike/findings-p2-late-writers.md`, V-2). Cost: one `alloc_status` point read inside the write transaction that already exists, per probe tick per allocation, no extra fsync.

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

The exit observer maps `Ok(None)` to its existing lost-race retry, which re-reads and finds the row absent and stops (`run_with_retry`: `LostRace` re-runs `handle_exit_event`, `find_prior_row` returns `None`, `Ok(None)`: no write). Reachability and the premise are in section 2a (re-traced); the writers other than the observer are serialised by V-3 (`vm-reclamation` and the stop arm both take the VM supervision slot, `ReclamationLease::try_acquire`, `reclamation.rs:431`). The conformance projection of this clause is the store itself (`write_alloc_lifecycle` is a driving port of the store): the LWW harness case on both adapters. The observer-level interleaving is a test double at the driven port (DISTILL's), not a conformance action.

### 3.3 `overdrive-core`: `Action` (D3)

`Action::RetireAllocations { alloc_ids: BTreeSet<AllocationId> }`, non-empty when emitted. Requests the operation of 3.1. Emitted only by `WorkloadLifecycle`. Executor: a new arm in `action_shim::dispatch_single` calling `retire_allocations`; an error is the existing `ShimError::Observation` for that action; it writes no row and calls no driver. It is not an allocation-mutating action (`is_alloc_mutating_action` is a `matches!` and needs no edit, so a retire-only tick enqueues no other reconciler). `validate_reconcile_output` needs no rule: the planner's named set is disjoint from every id another action of the same tick names (a named row is terminal, so no `StopAllocation`; unleased, so no `ReclaimAllocationNetwork`; neither current nor count basis, so no `Restart`/`FinalizeFailed`).

**Under restart-history R24 outcome (a) only:** after `Ok`, the arm removes each named id from the process-local intended-end index, an in-memory operation owned by that feature with no failure mode and no durability (a process death loses it anyway). Under outcome (b) the arm does nothing beyond the store call. The arm touches no intent-store key under either outcome.

### 3.4 `overdrive-reconcilers`: `WorkloadLifecycle` (D2, D3, D6, D7)

- `WorkloadLifecycleState` gains `pub scoped_allocations: BTreeSet<AllocationId>` (actual side only; empty on the desired side): the candidate ids whose cgroup scope exists. **Lazy read:** `hydrate_actual` reads it only when at least one in-scope row is a retirement candidate (terminal, not retained by (a) to (e) below, decided from the rows alone); the read names exactly the candidate ids (section 3.4a). Otherwise the set is empty and no read is made. A failed host read is a `HydrateError` (the evaluation ends; the next resync retries). **This field is the D10 option B shape; under C its type is the same and its source is `VmHostState::observe().scopes`; under A it does not exist.**
- **Retention rule (D2, behaviour; names and shape are the crafter's).** Over the in-scope rows, a row is **retained** iff any of: (a) it is not terminal; (b) it is the current allocation (`current_alloc`, greatest ordinal); (c) it is the **settled count basis**: the greatest-ordinal row that is neither an abandoned launch (`is_launch_abandoned`) nor `Pending` (the count basis proper, `last_ran_alloc`, excludes only abandoned launches, so a `Pending` successor is the basis the moment it is issued; `close_lost_launches` ends a `Pending` row at boot as an abandoned launch and the basis falls back to the row below, which must still be held or the budget resets: the Quint model's first counterexample, ADR-0417); (d) the workload is a Job and it is the highest-ordinal row for which `is_natural_exit` holds; (e) it holds a guest-network lease (`guest_attachments.leases`); (f) its cgroup scope exists (`scoped_allocations`; D10). Every other row is **named**. The planner appends one `Action::RetireAllocations` naming all named rows, or nothing, after `append_reclaim_actions`. It is appended on every branch of `reconcile` outside the deletion path, uniformly (the branch for an absent intent is not special-cased; its state is unreachable on the production path, V-5, and no scenario defends it). A named row never blocks another and a retained row pins only itself. Run directories and rootfs clones are **not** guards (S-1).
- **Behaviour-preservation obligation.** For arbitrary row sets, `launch_decision`, `pending_restart_owner`, `reclaimable_allocations`, `restart_after_failure`, `start_blocked_only_by_capacity`, `start_withheld_by_exhausted_ordinals`, `issued_ordinal` and the teardown stage predicates return the same answer over the retained rows as over all rows, **and over every set reached from either by resolving any subset of the `Pending` rows to an abandoned launch, a failure or `Running`** (proptest, DISTILL). Rows (a) to (d) are the only rows `start_rules` reads: `last_ran_alloc`, `current_alloc`, `active.find(Running)`, `find(is_natural_exit)` for a Job (the highest-ordinal match decides), `job_attempt_fenced(ran)`, `operator_stop_vetoes(ran)`, `basis_attempts(view, ran)`, `generation_replacement_pending(view, ran)`. The named set is a subset of the terminal rows (the planner's promise that the store no longer checks).
- **View prune (D6).** At the start of the computation of `next_view`, every collection keyed by `AllocationId` drops each key not in `actual.allocations`: at HEAD `restart_counts`, `last_failure_seen_at`, `issued_generation` (`reclaim_attempts`/`reclaim_emitted_at` are already pruned to leases). The tick's own issuance inserts follow, so a successor issued this tick keeps its entries; the predecessor, still current, carries the budget under its own key. An issued id that never got a row is dropped at the next evaluation. `paced_emissions` is keyed by `CorrelationKey` and has its own prune. The prune applies on the deletion path: the completion tick hydrates no row, so its prune empties the maps before it persists (G-2). `actual.allocations` is complete by construction: a hydration failure ends the evaluation with no View write.
- **Teardown stage (D7).** `TeardownStage` gains `RetiringAllocations`, last in `DECIDED_STAGES`. It is remaining while `actual.allocations` holds any row. While it is remaining and `EndingAllocations` is satisfied, `plan_teardown` emits one `Action::RetireAllocations` naming every held row not in `guest_attachments.leases` and not in `scoped_allocations`; leased rows are reclaimed by the unconditional `append_reclaim_actions` (already running under a `Deleting` head) and named by a later evaluation. `CompleteWorkloadDeletion` is emitted only when no stage remains. A row the stage waits on pins deletion exactly as a `Running` row pins `EndingAllocations`. **The stage withholds; it never parks**: while a row is held the planner emits no completion and leaves no action of the deleting evaluation in flight, because one evaluation per target runs at a time (V-1) and a parked action would stop the lease-reclaim retry on `workload/<id>` (`spike/findings-p1-deletion-lease-reclaim.md`, V-11). The stage is decided from `actual` each tick (V-7).
- **Wakeup, step by step (interfaces unchanged: `interests() = [AllocStatus]`, the 30 s resync pass, `next_evaluation_at`).** The runtime re-enqueues a target `Immediate` after any tick that emitted a non-`Noop` action, otherwise it consults `next_evaluation_at`.

  | Step | What wakes `workload/<id>` | Wait |
  |---|---|---|
  | `EndingAllocations`: `StopAllocation` per `Running` row | the delete's own evaluation, then `Immediate` requeue after each tick that emits a stop; the terminal `alloc_status` write wakes it through `interests()` | none |
  | A row is terminal, no lease, no scope | the tick that finds it emits `RetireAllocations` (non-`Noop`), `Immediate` requeue; the next tick sees no row, the stage satisfied, emits `CompleteWorkloadDeletion` (again `Immediate`) | none |
  | A row is terminal and holds a lease, its scope present | the lease reclaim, `ReclaimAllocationNetwork` paced by `backoff_for_attempt` (1 s); a tick inside the pace emits nothing and `next_evaluation_at` returns `next_reclaim_evaluation_at`. The scope is removed by `vm-reclamation` on `node/<id>`, only triggered by the 30 s resync pass | at most one `VM_RECLAMATION_SWEEP_INTERVAL` (30 s) plus one reclaim pace (about 1 s); observed 17.7 s |
  | The last lease releases | the reclaim dispatch releases it inside the tick that emitted `ReclaimAllocationNetwork` (a non-`Noop` tick, `Immediate` requeue); the next evaluation hydrates the row without the lease and names it | none |
  | A row is terminal, no lease, scope present (no production composition produces this; section 2b) | nothing: no action, no deadline; the resync pass finds it after `vm-reclamation` removes the scope | at most 30 s plus one sweep |
  | A holder that never releases | the polling above continues; deletion stays pinned and `Remaining` lists `RetiringAllocations` | unbounded by design; node-wide at most `MAX_GUEST_NETWORK_ATTACHMENTS` (16,384) pinned rows, because a Retiring lease still counts toward the admission cap (`action_shim/mod.rs:1507`) and a full pool refuses new launches (section 12) |

  A run directory or clone left behind is not a row's concern: `vm-reclamation` discards it with or without a row. This removes the 60 s worst case of draft 1.

### 3.4a `overdrive-core`: `VmHostState::scopes_present` (D10 option B; pinned if B is accepted)

```
async fn scopes_present(&self, allocs: &BTreeSet<AllocationId>)
    -> std::io::Result<BTreeSet<AllocationId>>;
```

New required method on `VmHostState` (no default). `HydrationContext.vm_host_state` already carries the port; the bundle does not change. Contract, for the trait rustdoc:
- **Postcondition on `Ok`:** the returned set is the subset of `allocs` whose cgroup scope directory (`overdrive.slice/workloads.slice/<alloc>.scope`) exists. It equals `observe().scopes.keys() ∩ allocs` whenever nothing changes concurrently. A scope whose `cgroup.procs` is empty or unreadable counts as present (existence is the directory).
- **Per-id, not a snapshot:** each id is checked at its own instant. That is sufficient because a terminal allocation's scope is never created again (ids are never reused, ADR-0411, and its launch has ended), so absence is stable once observed.
- **Edge cases:** the empty set returns `Ok(empty)` with no filesystem access; an absent workloads root returns the empty set (as `observe`'s tolerance); a non-`NotFound` error is returned, never absorbed into "absent".
- **Cost:** one directory lookup per id in `allocs`, independent of how many scopes the node holds.
- **Implementers:** `RealVmHostState`, `SimVmHostState`, and the four test doubles at HEAD (`HoldsScopeKill`, `SimVmmHost`, `RecordingHost`, `CoupledHost`). `vm_host_state_equivalence` gains the case that `scopes_present(S)` equals `observe().scopes` restricted to `S` on both adapters (the Tier-3 pairing of the Sim arbiter).

### 3.5 `overdrive-reconcilers`: `ServiceLifecycle` (D6)

`reconcile` ends with a retain of every collection keyed by `AllocationId` (at HEAD `observed`, `terminal_announced`, and the keys `.0` of `startup_last_acted_run` and `liveness_last_acted_run`) to the ids in `actual.allocs`, after every dedup read of the tick. `ServiceLifecycleState` is unchanged: no completeness flag. ADR-0418 records why none is needed: an empty listing with live View entries is not reachable (V-5, re-traced for review finding M4). When `restart-history-across-replacement` lands, its `probe_kill_emissions` is rebuilt each evaluation from the planned set and needs no prune; an evaluation that returns early with the View unchanged does not rebuild it.

### 3.6 `overdrive-core` and `overdrive-control-plane`: floor removal (D8, recommended, only with D5 = K)

`WorkloadHeadV1` loses `alloc_floor` (changed in place, greenfield single cut: fixtures regenerated, redb files discarded; the head keeps `incarnation` if `restart-history-across-replacement` has landed). `AllocFloor`, `AllocFloor::owns/raised_above`, `WorkloadLifecycleState.ordinal_floor`, the `ordinal_floor` parameter of `start_blocked_only_by_capacity`, `start_withheld_by_exhausted_ordinals`, `launch_decision`, `start_decision`, `issued_ordinal` and the floor term of the ordinal rule are deleted. `in_scope_alloc_rows(head, workload, rows)` filters by `workload_id` only. A redeclared id issues ordinal 1. `CompleteWorkloadDeletion` no longer computes a floor. `ordinals_exhausted` is computed from the current allocation's ordinal. If the user keeps the floor (D8 keep) or rules D5 = R, this section and ADR-0420 are dropped.

### 3.7 API and CLI (D9; recommended option, user choice)

`AllocStatusRowBody` gains `ordinal: u32` (the allocation's ordinal, 1-based within the workload's incarnation, never reused or renumbered while the workload exists). `api/openapi.yaml` is regenerated. `overdrive workload describe` renders the Job attempts table's `Attempt` column from `ordinal`, not `i + 1`. `GET /v1/allocs?job=<id>` still sorts rows by ordinal ascending. `restart_budget_from_rows` keeps reading the retained rows; its result changes only where a row it read at HEAD is retired (section 5, scenario 6). `TeardownStage` gains a variant on the wire (`Progress.remaining`, the 409 `remaining`, the `describe` `Remaining` line); `api/openapi.yaml` regenerates, the delete how-to and CLI reference pages name the stage.

### 3.8 Effects on consumers of superseded terminal rows (census at HEAD)

| Consumer | Reads superseded terminal rows? | After retirement |
|---|---|---|
| `WorkloadLifecycle` hydrate and decisions | only rows (a) to (d) (3.4) | unchanged by the behaviour-preservation obligation |
| `ServiceLifecycle` hydrate and `reconcile` | every in-scope row plus one `list_probe_results_for_alloc` per row; a terminal row emits nothing | fewer reads; no emission is lost |
| `SvidLifecycle` | `Running` rows only; `DropSvid` is `held and not running`, row-independent | unchanged |
| `vm-reclamation` | a terminal row with a run dir, clone or scope (`DiscardStrandedArtifacts`); **no row plus run dir or clone is still discarded; no row plus scope only is never reclaimed** | the scope guard (f) and the lease guard (e) keep the row while a scope stands; run dirs and clones need no row |
| `vm_reclamation_boot` | `Pending` rows (`close_lost_launches`); `reserve_busy_scope` reads the row's `workload_addr` of a busy scope (`vm_reclamation_boot.rs:217`) | unaffected: a busy scope is reserved a lease, so its row is retained |
| `alloc_lifecycle_occurrences` | **no production reader**: the accessor is read only by tests and the sim invariant `terminal_contention` (grep at HEAD) | removing a row's occurrences changes no production behaviour |
| `GET /v1/allocs`, `workload describe` | every in-scope row, per-row probe results, per-row SVID failures, `restart_budget_from_rows` | rows of retired allocations disappear (D2 consequences) |
| streaming (`streaming.rs`) | `current_alloc`, `last_ran_alloc` through `restart_status_for_alloc` and `restart_after_failure`; `workload_event_from_terminal` point-reads the event's allocation row for `stderr_tail` | unchanged for the first two; the point read finds no row if the allocation was already retired (DELIVER confirms the absent case renders no tail, V-6) |
| interest router | `list_and_route` and `Lagged` relist route every row; a `ProbeResult` for an allocation with no row is dropped | fewer rows; consistent |
| exit observer, action shim writers | read the prior row, write over it | closed by D5 (K) |
| `complete_workload_deletion` | reads all rows to raise the floor | stage retires first; with D8 it raises nothing |

## 4. Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| terminal `AllocStatusRow.state` | action shim, exit observer | the allocation's driver-side work ended; resources may remain until cleanup finishes | driver stop, exit | retirement of other allocations |
| existence of an allocation's rows | `ObservationStore` (arbiter), proposed by `WorkloadLifecycle` | a retired id has no row and nothing recreates one (under D5 = K) | terminal state, retention rule, lease, scope | `Running`, `Stable`, readiness, restart and budget decisions of retained allocations |
| `TeardownStage::RetiringAllocations` | `WorkloadLifecycle` teardown plan | the workload holds no allocation row | `EndingAllocations` satisfied; leases and scopes released | `Running`/`Stable` of any workload, the head `Declared` phase |
| `CompleteWorkloadDeletion` | `WorkloadLifecycle` | every stage is satisfied | no remaining stage | unrelated workloads |

### Changed assumptions

Each superseded clause is quoted verbatim from the operative ADR.

1. **ADR-0384, Consequences:** "Positive: no schema change to any row; no row deleted (D15). Negative: the scope rests on the allocation-id grammar (the same coupling as `current_alloc`); a row whose suffix does not parse is out of scope; terminal rows of deleted incarnations remain until #320." Under D7 deletion deletes every row of the workload; "no row deleted" and "terminal rows of deleted incarnations remain until #320" cease to hold when D7 lands. (ADR-0384 does not state that deletion completes while a terminal row holds a lease; draft 1 paraphrased a clause that is not there. What it does state is the floor's rule, below.)
2. **ADR-0384, Decision (as amended by ADR-0414), superseded only by D8:** "A row belongs to the current incarnation iff its allocation index is at or above the floor; every reader that selects rows by workload id goes through one scoped accessor that applies that predicate. Completion raises the floor above every row of the deleted incarnation; the next create copies the head's floor." and ADR-0414: "`owns(row)` is `row.ordinal >= floor`. Completion raises the floor to one above the highest ordinal of the rows it reads, as today. ... after a redeclare ordinals continue from the floor, not from 1."
3. **ADR-0414, Consequences:** "Negative: an incarnation's rows remain after the incarnation ends (as today)." Under D7 they do not.
4. **ADR-0414, Alternatives, re-tested (`design.md` "Re-test an inherited deferral"):** "**Remove the old incarnation's rows at deletion and drop the floor.** Rejected here: it needs a row-removal operation and a teardown stage that this decision does not introduce, and this decision changes only the floor's unit." The rejection rested on the absence of a row-removal operation and a teardown stage; D4 and D7 introduce both, so the premise no longer holds. The same alternative is correct only with D5 = K (section 2a).
5. **ADR-0104, Status note (already operative since ADR-0411 to ADR-0413):** "the View no longer reserves identity." ADR-0418 therefore narrows nothing that is still operative; draft 1's claim that it narrows the issued-id ledger role of ADR-0104 and ADR-0108 is removed. (ADR-0104 D3's "key presence means `WorkloadLifecycle` has issued that physical VM `AllocationId`" is the clause the note ended.)
6. **ADR-0385, Decision:** "emit `CompleteWorkloadDeletion` when every applicable stage is satisfied". Unchanged: D7 adds one stage to the set it ranges over.

### Gate G-1: retirement eligibility

- **Existing evidence:** ADR-0087, ADR-0079, `append_reclaim_actions` / `reclaimable_allocations`, `plan_reclamation` (`vm_reclamation.rs:164-191`: the table of 3.8). Path: exit observer or shim writes the terminal row, the `alloc_status` interest or the resync pass wakes `WorkloadLifecycle`, `reconcile` emits the action, `dispatch_single` executes it, all under one `workload/<id>` target held from admit through dispatch.
- **Owner:** `WorkloadLifecycle`; the store applies it.
- **Promise:** every named allocation is terminal, is neither the current allocation, the settled count basis nor a Job's natural-exit row, holds no lease and no scope.
- **Affected state:** the existence of the named allocations' rows only.
- **Failure projection:** store `Io`: `ShimError::Observation`, recomputed next evaluation. Duplicate: idempotent. Cancelled evaluation: nothing changed (atomic). Late success (probe tick, observer write): a no-op (D11, D5 = K). Host read failure: the evaluation ends, retried by the resync pass. Disconnect and restart: level-triggered, the plan is recomputed from rows.
- **Explicitly unaffected:** `Running`, `Stable`, readiness or liveness of any allocation; restart budget and decisions; the current allocation's row; the VIP release gate; SVID hold (row-independent).
- **Ordering:** after the terminal write and after the lease reclaim completes. It consumes the existing tick; no new timeout.
- **Counterexample (why not broader):** retiring a leased row orphans the lease (the reclaim reads rows); retiring a row with a stranded scope strands the scope for good (`plan_reclamation` ignores scope-only with no row); retiring the predecessor while a `Pending` successor stands resets the restart budget when boot abandons that successor; retiring the current row regresses the next ordinal.
- **Evidence lane:** pure/unit (planner proptest, decision equivalence, named set subset of terminal rows), seeded `overdrive-sim` (crash, late probe, orphan key, blocker release), Quint conformance, the LWW harness on both adapters. No kernel claim beyond the cited cgroup and lease behaviour, which is this repository's code, not kernel behaviour.

### Gate G-2: View prune to the hydrated set

- **Existing evidence:** `reconciler_runtime.rs` evaluation order (hydrate, `reconcile`, `persist_view` fsync, dispatch; a hydrate or persist error ends the evaluation with no dispatch), `ServiceLifecycle.reconcile` loop (`continue` on terminal rows), `hydrate_service_lifecycle_actual` (`service_lifecycle.rs:1007`: absent spec returns empty).
- **Owner:** each reconciler's pure `reconcile` over its own hydrated set.
- **Promise:** a key absent from the hydrated set names a retired or never-rowed allocation.
- **Affected state:** that reconciler's per-allocation View collections only.
- **Failure projection:** read failure: no tick, View untouched. Cancelled tick: no write-through.
- **Explicitly unaffected:** emission of any action, backend eligibility, ordinal issue, the current allocation.
- **Ordering:** `WorkloadLifecycle` prunes before the tick's issuance inserts; `ServiceLifecycle` prunes after every dedup read. A row is retired before hydration omits it; the View entry follows.
- **Counterexample:** pruning a key whose row is still hydrated for a live allocation re-emits its startup or liveness `StopAllocation`; pruning after the issuance inserts drops the successor's budget key. An empty `ServiceLifecycle` listing while a live row holds a marker would prune that marker: unreachable (V-5).
- **Evidence lane:** pure/unit and proptest (fixed point, keys subset), Quint (`ViewWithinHeld`, `DedupHeldWhileHydrated`), seeded sim.

### Gate G-3: deletion completes only after the rows are retired

- **Existing evidence:** `TeardownStage`, `DECIDED_STAGES`, `plan_teardown`; executor `complete_workload_deletion::dispatch` (requires a `Deleting` head, writes `Deleted`, deletes the body); `managed_targets` drops `Deleted` heads. Stages are not persisted (V-7).
- **Owner:** `WorkloadLifecycle`.
- **Promise:** at `Deleted` no allocation, occurrence, probe or SVID-status row of the workload exists, and the workload's per-allocation reconciler state carries no key of a row it held (the completion tick prunes, section 3.4).
- **Affected state:** whether `CompleteWorkloadDeletion` is emitted.
- **Failure projection:** retire error: stage stays remaining, next evaluation retries. A leased or scoped row keeps the stage remaining until its holder releases; a holder that never releases pins deletion, as a stuck `Running` row pins `EndingAllocations`. **Proven (V-8, kernel 7.0.0-48):** a terminal row whose scope survived the stop has its scope removed by `vm-reclamation` and its lease released by the reclaim retry while the head stays `Deleting`; 17.7 s after the blocker cleared. Today's code completes the same delete in 245 ms and leaks the lease and scope for good. **Exposure of a holder that never releases (X-H1):** deletion of that workload stays pinned and visible (`Remaining` lists the stage); today the same fault completes the delete and leaks silently. Pinned rows are bounded node-wide by the 16,384 admission cap because a Retiring lease still counts toward it. Whether a guest can cause a VMM that survives `cgroup.kill` (a task in an uninterruptible state under the VMM's scope) is not proven; the trigger is the same one that leaks the lease and scope today.
- **Explicitly unaffected:** other workloads, the `Declared` head, service purge, address release, volume erase.
- **Ordering:** `EndingAllocations` first; leases released by the existing reclaim; `RetiringAllocations`; then completion. `ErasingVolume` keeps its place.
- **Counterexample:** completing first strands rows of a `Deleted` workload that no reconciler enumerates again, and a same-id redeploy sees them (floor removed).
- **Evidence lane:** pure/unit, seeded sim deletion scenario, Quint (`DeletedHoldsNoRows`, `OrdinalNeverRegresses` hazard).

### Gate G-4: a supersede write over an absent row (exists only under ruling K, section 2a)

- **Existing evidence:** exit observer `handle_exit_event` (read `:506`, write `:592`), `run_with_retry` (`:362`), `write_alloc_lifecycle_transaction` single redb transaction, the VM driver's single `ExitEvent` send (`vm_driver.rs:2750`).
- **Owner:** the store, deciding in the write's own transaction.
- **Promise:** a write that supersedes a row never creates one.
- **Failure projection:** `Ok(None)`; the observer retries once more reading the absent row and stops.
- **Counterexample:** a natural exit races a delete: the observer reads the row, a terminal write and a whole retiring evaluation land, the observer writes: the row returns; on a `Declared` workload a later evaluation names it again, on a `Deleted` workload nothing does (a permanent orphan). Under restart-history R27 the same happens across a store outage and appends a second termination record.
- **Evidence lane:** LWW harness both adapters; Quint (`NoResurrection`, hazard; the observer interleaving is model-only).

## 5. Required boundary scenarios (executable obligations for DISTILL)

1. Gate available: a crash loop, operator restarts and reclamations retire every superseded terminal row; the current allocation, the count basis and live rows stay; View keys of retired ids are pruned.
2. Unavailable or error: a store error retains the rows and retries; a hydrate (including host read) error runs no tick; a persist error dispatches nothing.
3. Unrelated states: a leased old row stays, retires after the lease releases, and never blocks a newer eligible row; a Running predecessor under stop is untouched.
4. Late success: a probe tick after the terminal row and after retirement leaves no probe row and no event; an observer write over a retired Service row leaves no row (store-level case and a decorated-store case); a probe write for a held allocation is accepted.
5. Disconnect and restart: a crash after the View fsync and before the first row leaves an orphan key that the next evaluation prunes; a crash between retire and prune re-emits no stop for a live allocation; a plan emitted before the crash is recomputed.
6. Display: after `workload restart` of a Service that exhausted its budget, `restart_budget` no longer reports the retired row's exhausting claim (at HEAD the display stays "exhausted" after a successful restart); a Job's attempts table lists the retained rows with their ordinals (D9).
7. Feature disabled: a workload whose rows are all retained emits no `RetireAllocations`.
8. *Removed.* "A workload with intent withdrawn and superseded terminal rows is retired at a resync pass" defended a state no production path produces (V-5: the intent body is deleted only in the completion transaction, which needs no live row). The planner appends retirement uniformly on every branch, but no scenario or claim rests on the withdrawn-intent branch.
9. Deletion: `workload delete` retires every row before the head is `Deleted`; a leased terminal row delays completion until the lease is reclaimed; a same-id redeploy starts at ordinal 1 with no rows (with D8).
10. Ordinal: after retiring every superseded row the next issued ordinal is the current's plus one.
11. **Delivery-order gate (D1).** After a crash loop of N restarts and the retirement of every superseded row, `describe` reads the termination count N exactly and the causes of the newest records from the termination-record family of restart-history. The scenario reads that family through restart-history's accessors, so it cannot compile or pass before the record slice has landed (section 12.1).

## 6. Contract shape classification (effect isolation)

| Component | Shape | Universe | Assertion mechanism |
|---|---|---|---|
| retention planner, View prunes, stage predicate | pure-function | none | proptests over `(rows, leases, scoped_allocations, view)`; named set subset of terminal rows |
| `retire_allocations` | bounded-change | rows, occurrences, probe rows and SVID-status row of the named ids | LWW harness state delta on both adapters; no other allocation changes |
| `write_probe_result` | bounded-change | one probe row, only when the allocation row exists | harness case |
| `write_alloc_lifecycle` with `Supersede` | bounded-change | one row and its occurrence, only when the row exists | harness case |
| `Action::RetireAllocations` executor | bounded-change | one store call (and under R24 (a) one in-memory index removal) | store call recording |
| `VmHostState::scopes_present` | pure read | none | `vm_host_state_equivalence` |

## 7. Reuse analysis

Reused: `append_reclaim_actions` and `reclaimable_allocations` (lease reclaim keeps running under a `Deleting` head); `current_alloc`, `last_ran_alloc`, `is_natural_exit`; `in_scope_alloc_rows`; the teardown stage machinery and `pace_teardown`; `HydrationContext.vm_host_state`, `GuestAttachmentView`; the `LocalObservationStore` single-transaction write pattern; ADR-0048 (no layout change); the LWW harness; the lease's own scope gate (`teardown_guest_network`). New only where nothing exists: one store operation (no delete exists), one `WriteBasis` parameter (the write route has no create/update distinction), one Action variant, one teardown stage, one hydrated set (`scoped_allocations`) and, under D10 B, one per-id read on an existing port (no per-id host fact reaches `WorkloadLifecycle` today). Not new: no reconciler, no table, no envelope, no retention constant, no listing flag. Ruled out as the same root: `SvidLifecycle.retry`, `BackendDiscoveryBridge`. Different roots, section 11.

## 8. Formal protocol model

Subsystem `specs/quint/terminal-alloc-retirement/` (updated by the `quint-modeler` after review round 1). The design changes a concurrent, crash-sensitive, multi-owner protocol: retirement versus launch, stop, the exit observer, the probe runner, lease and scope release, deletion, and two reconcilers' Views.

**Execution model (assumption, in the spec README).** One atomic step of the owner is one `Evaluate(reconciler, target)`: hydrate, plan, persist the View, dispatch every action, awaited; the scheduler admits at most one evaluation per target string across reconcilers and holds it from admit through dispatch completion, so `workload-lifecycle` and `service-lifecycle` on one workload never overlap. Asynchronous and environment actions: a launch outcome, a workload exit, a probe tick's write after cancellation, scope removal by `vm-reclamation`, operator restart, delete, redeclare, boot; model-only: the exit observer's read and write as two actions and the crash between persist and dispatch. Fairness only on Overdrive's own actions (`Evaluate` through the resync pass); a bounded fault budget is stated in the README.

Invariants (conjunction `Safety`, one exhaustive check, **nine** after removing `RetireOnlyTerminal` and `ArtifactSafety`): `LeaseSafety`, `DecisionPreserved`, `CurrentAlwaysHeld`, `OrdinalNeverRegresses`, `NoResurrection`, `ViewWithinHeld`, `DedupHeldWhileHydrated`, `DeletedHoldsNoRows`, `BoundedRows`; liveness `rowsBoundedEventually`. Hazard variants, **one per decision**: D4/D11 `bugLateProbeCreatesRow`, D5 `bugSupersedeCreatesRow`, D3 `bugRetireIgnoresHolder`, D2 `bugRetireCountBasis`, D6 `bugPruneHydratedKey`, D7 `bugCompleteBeforeRetire`, and D8 (new, review finding m3) the same main `tar_bugCompleteBeforeRetire` checked against `OrdinalNeverRegresses` (no completion stage lets a redeploy see rows of the deleted incarnation). Named runs on the conformance main, one per critical scenario: `CrashLoopRetiresSuperseded`, `LateProbeWriteDropped`, `LeaseHolderStaysThenRetires`, `CrashAfterPersistOrphanKeyPruned` (model-only), `LateObserverWriteDropped` (model-only), `ServiceViewPrunedAfterRetire`, `DeleteRetiresBeforeDeleted`, `DeleteWaitsForLease`, `RedeployStartsAtOrdinalOne`, `CountBasisRetained`. `HostArtifactHolderStaysThenRetires` was deleted: under the model's coupling (a lease is released only once its scope is absent) "scope held, no lease" is unreachable and the run's trace equalled the lease run. Scenarios 2, 6, 7 of section 5 have no run (store or planner behaviour, or a display); 8 was removed; 11 is a test over restart-history's accessors.

**Model-only actions (review finding M2).** `ObserverRead`/`ObserverWrite` model the two steps of one unit of work of the exit observer (`handle_exit_event` is private; no driving port can split it) and `CrashAfterPersist` models a crash between View persist and dispatch (the runtime has no such fault port). They remain in the safety, hazard and liveness mains, where they give D5 and the orphan-key rule their teeth, and are **excluded from the conformance main**; the two runs that need them run on `tar_main` and the conformance driver does not pin them. The D5 clause is conformance-tested at the store (`write_alloc_lifecycle` is a driving port of the store); the observer interleaving is DISTILL's decorated-store test; the orphan key is a seeded-simulation case with `Boot` after an evaluation whose dispatch is lost.

Action to driving-port mapping (conformance main): `EvaluateWL`/`EvaluateSL` run `run_convergence_tick(reconciler, target)`; `Boot` rebuilds the runtime over the same stores plus the boot reclamation pass (`quint_restart_generation.rs`); `LaunchOutcome` is the scripted start outcome of `SimDriver` at the `Driver` driven port; `WorkloadExit` is a `SimDriver` exit event delivered through `take_exit_receiver` to the production exit observer; `ProbeTick` is `ObservationStore::write_probe_result`; `ScopeRemoval` is the environment script of `SimVmHostState` (named arbiter); `OperatorRestart`, `Delete`, `Redeclare` are the restart, delete and submit handlers as in `random-allocation-identity` section 3.7.

Pinned observable projection (model variable to production owner accessor):

| Model variable | Accessor |
|---|---|
| held rows, state class, ordinal | `ObservationStore::alloc_status_rows()` filtered to the workload |
| held probe rows (count per allocation) | `ObservationStore::list_probe_results_for_alloc(&AllocationId)` |
| SVID-status row presence | `ObservationStore::workload_svid_issue_status_row(&AllocationId)` |
| occurrences presence | `ObservationStore::alloc_lifecycle_occurrences(&AllocationId)` |
| leases | `GuestAttachmentView::observe(&[AllocationId])` (`leases` map) |
| scopes | `VmHostState::scopes_present(&BTreeSet<AllocationId>)` (D10 B; `VmHostState::observe().scopes` under C); `SimVmHostState` is the named arbiter of this driven-port fact (the owner holds none), paired with the Tier-3 `vm_host_state_equivalence` case of 3.4a |
| `WorkloadLifecycleView` keys | persisted View through `ViewStoreExt::bulk_load::<WorkloadLifecycleView>("workload-lifecycle")`: keys of `restart_counts`, `issued_generation`, `last_failure_seen_at`; never `reconcile`'s return value |
| `ServiceLifecycleView` keys | the same accessor for `service-lifecycle`: `observed`, `terminal_announced`, `.0` of the two run markers |
| head phase | `handlers::read_head` (`HeadRead.head.phase`) |
| ghosts (`retired`, all-rows set, flags, emission counters, `maxOrd`, `incStart`, `nextId`, observer read, `down`, `conf_step`) | model-only, not projected. Retirement is observed through its postcondition on `alloc_status_rows()`, not through a recorded action |

Assumptions, each discharged by a validation item: A1 a probe write can follow the terminal row and the retirement (V-2: reachable by code, not observed); A2 the exit observer can write over a row after a retirement (V-4: reachable by code only for a natural exit racing a delete at HEAD, and for a store outage under restart-history R27; the model keeps the over-approximation); A3 evaluation of a target is serialised across reconcilers (V-1); A4 a lease is released once its scope is gone, under a `Deleting` head (V-8: Held), which is why the scope guard is outside the model's reach; A5 a scope exists only while its lease is held on the production composition (V-12); A6 `scopes_present` equals `observe().scopes` restricted to the ids (the equivalence case). Out of the model: replicated merge (GH #337), kernel behaviour, run directories and clones (they pin no row, S-1).

## 9. Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | one evaluation per target string at a time across reconcilers, held from admit through dispatch | contract-shaping (D2, D6) | **Held**: `ConvergenceScheduler.active_targets` and `in_flight` keyed by target alone, `drain_pending` excludes active targets, `record_completion` releases after dispatch |
| V-2 | a probe row can be written after the allocation's terminal row and after `stop_alloc` | not contract-shaping (premise grounding, D11) | **Reachable by code, not observed in 54 stops** (kernel 7.0.0-48, VM driver): the tick that won the sleep race runs to `timeout_seconds` (default 5) then writes; 0 late rows against a guest that answered at once; no wedged prober constructed, rate unmeasured. Kept |
| V-3 | every writer of an allocation-keyed row other than the exit observer, the probe runner and `vm-reclamation` runs inside an awaited dispatch of the workload target; `vm-reclamation` takes the same VM supervision slot as the stop arm | contract-shaping (D4, D5) | **Held**: `record_workload_svid_issue_failure` only from `dispatch_issue`; boot closers run before the loop; the workflow emit drain is inert; `ReclamationLease::try_acquire` (`reclamation.rs:431`) excludes the stop arm for the same allocation |
| V-4 | which exit events can follow a terminal write | not contract-shaping (premise grounding, D5) | **Re-traced (S-H2).** At HEAD an operator stop or delete emits no `ExitEvent` (`vm_driver.rs:2157`, `:2725`, single send `:2750` after `cleanup_driver_artifacts` `:2730`), so the observer writes only for a natural exit. The overlap with a retirement needs the observer to stall inside one attempt longer than a terminal write plus a full evaluation; no guard orders them (the scope is already gone and the lease released when the event is sent). 0 of 54 stops (the stop path emits no event). Under restart-history R14/R27 as recorded the window is a store outage. **D5 awaits the user's ruling (section 2a)** |
| V-5 | an empty `ServiceLifecycle` listing with live View entries is unreachable | contract-shaping (D6) | **Held, with the trace.** `hydrate_service_lifecycle_actual` returns an empty listing only when `service_spec_from_intent` finds no spec (`service_lifecycle.rs:1011`). The intent body is deleted only by `complete_workload_deletion`, whose stages require no `Running`/`Pending`/`Draining` row, and `ServiceLifecycle` is not evaluated after `Deleted`. The `WorkloadLifecycle` branch for an absent intent that stops `Running` rows (`workload_lifecycle.rs:1076-1119`: "hard-delete, multi-node drain, crash-recovery surgery") has no production producer; scenario 8, which assumed one, is removed. A kind change of a declared id is a 409 (`decide_submit`) |
| V-6 | a consumer that point-reads a retired allocation's row degrades (no row, no tail) | not contract-shaping | open for DELIVER: `streaming.rs` `workload_event_from_terminal`, `list_and_route` `Lagged` |
| V-7 | `TeardownStage` is not persisted | contract-shaping (D7) | **Held**: `stage_satisfied` recomputes each tick |
| V-8 | a terminal row's lease is released while the head is `Deleting`, so `RetiringAllocations` completes | contract-shaping (D7) | **Held** (kernel 7.0.0-48, native metal, `spike/findings-p1-deletion-lease-reclaim.md`): 17.69 s after the blocker cleared (stop-only control 17.70 s). Today's code completes in 245 ms and leaks. Unmeasured: the unblocked path, a blocker other than a child cgroup, a VMM that survives `cgroup.kill` |
| V-9 | the host read of the scope guard costs in proportion to its candidates, and the cost gap to `observe()` is material | **contract-shaping (D10 B changes the `VmHostState` port)** | **Open. Not run (instruction). Spike S-1, section 10. D10 B cannot be accepted before it; A and C do not need it.** |
| V-10 | `complete_workload_deletion` reaches `Deleted` only after the stage in every order of hydration | not contract-shaping | covered by Quint `DeletedHoldsNoRows` |
| V-11 | the teardown stage must withhold completion and park no action | contract-shaping (D7) | **Held** (P-1) |
| V-12 | on the production composition every VM launch holds a guest-address lease from before its VMM until its scope is observed absent, so a terminal row without a lease has no scope | contract-shaping for D10 A (falsification would force a guard) | **Held (code reading; DELIVER re-confirms at the then-HEAD):** `AppState.guest_pool` is not optional and is composed in `run_server`; `provision_and_inject_netns` assigns the lease before any VMM exists (`action_shim/mod.rs:1472-1477`); `teardown_guest_network` releases only once `observe().scopes` lacks the id (`:1524-1537`, "the one site that releases a guest-address lease"); boot reclaims every non-busy scope before the loop and `reserve_busy_scope` reserves a lease for a busy one from the row's recorded address (`vm_reclamation_boot.rs:217`). The state "scope present, no lease" arises only with no guest transport composed |

## 10. Probes (P-1 and P-2 ran; S-1 requested)

**Results.** P-1: WORKS, V-8 Held, PROMOTE D7. P-2: neither late writer observed in 54 stops; both reachable by code (probe write) or by a narrow race (observer, section 2a). Both on kernel 7.0.0-48, native metal.

**S-1 (V-9, contract-shaping for D10 B; not run, awaiting the user).** Spike every serious candidate on the same host and load (`design.md` "Benchmark competing approaches with a spike").
- **Hypothesis:** a per-candidate scope probe (B) costs time proportional to the number of candidates k and independent of node occupancy N, while `VmHostState::observe()` (C) costs time proportional to N.
- **Candidates:** C `RealVmHostState::observe()` reading the `scopes` field; B one `metadata` lookup per candidate id on `<workloads.slice>/<alloc>.scope` (a prototype in the spike; no production edit). Both against the same scope trees on one host.
- **Load:** N in {0, 200, 1000, 5000} empty child cgroups under a per-run delegated cgroup (each with a `cgroup.procs`), k in {1, 6} candidates of which none and all present. Interleave the candidates, 1,000 iterations each.
- **Measured:** wall time median and p99, syscalls per call (`strace -c`), and thread CPU (`getrusage(RUSAGE_THREAD)`), plus `uname -r`.
- **Prediction:** C grows linearly with N, at least 1 ms at N = 1000 and 5 ms at N = 5000 (one open, read and close of `cgroup.procs` per scope plus two directory listings); B at k = 6 stays below 50 microseconds and flat in N.
- **Falsification:** C at N = 1000 below 200 microseconds, or B at k = 6 within 3x of C at N = 200: the gap is not material at production occupancy, and C (no port change) is kept.
- **Budget it decides:** at most 1 ms of host read per evaluation at N = 1000.
- **Run form:** an ordinary `cargo xtask metal run -- spike-scratch/<dir>/<name>.sh` run (the spike-script grammar), not an exclusive benchmark; syscall counts and the same-host interleaving carry the comparison, so exclusive admission is not needed unless the user wants report-grade numbers (a user decision; `testing.md` "Classify external execution").

## 11. Scope limitations and proposed tracking issues (none created)

Searches run: `gh issue list --state all` for retention, retire, garbage collection, tombstone, history limit, ViewStore delete, terminal allocation, restart history. Existing open issues that bear on this design: **#320** (this feature), **#337** (spike: row pruning under CR-SQLite gossip; its body still describes a dropped watermark design and cites the wrong ADR number: the user decides whether to comment that retirement is now delete-by-id of never-reused ids), **#69** (Corrosion schema), **#429** (termination-history bounds), **#335** (restart_count never populated, answered by restart-history). No open issue covers the three items below.

This design adds no cardinality cap and no hardcoded retention constant. What it leaves out, with a proposed issue for each:

1. **Per-allocation in-process state in the mTLS intercept worker.** `completed_stops` is inserted when a stop completes and removed only when the same id starts again or on certain stop paths (`mtls_intercept_worker.rs`; DELIVER re-reads it). Ids are never reused (ADR-0411), so an entry for a retired allocation is never removed: one entry per stopped allocation per process lifetime. Proposed title: "Bound the mTLS intercept worker's per-allocation stop memory". Body: `completed_stops` keeps one entry for every allocation whose stop completed and was not restarted; with random never-reused ids it grows with the number of allocations the process has stopped. Not covered by #320 (rows and reconciler Views). Direction: remove the entry when the allocation's stop is reconciled or bound it by the live set.
2. **`issued_certificates` audit rows.** One append-only row per issued SVID plus `issuance_ordinal_counter`; `ever_issued` in `SvidLifecycle` reads it. Rows grow with allocations. Deleting them loses an audit trail and interacts with the issuance ordinal. Proposed title: "Retire issued_certificates rows of allocations that no longer exist". Not covered: different table, audit semantics, a distinct consumer.
3. **`ViewStore` rows of deleted workloads.** `ViewStore::delete` has no production caller; a deleted workload's persisted View of every reconciler stays in `memory.redb` (the `WorkloadLifecycle` maps are empty after the completion tick; the `ServiceLifecycle` keys of retired ids stay, inert because ids never recur). Proposed title: "Delete the persisted reconciler Views of a deleted workload". Not covered: a per-target, not per-allocation, root.

Also surfaced, not proposed as issues: replicated retirement (#337, single-node today); a per-workload read of `alloc_status` in place of the node-wide scan (section 12, not requested).

## 12. Interaction with restart-history-across-replacement, budgets and check status

### 12.1 Delivery order (D1) and what enforces it

Retirement loses an occurrence-bearing fact unless the termination records exist: a retired row's end cause and its count survive only in the records (restart-history D1 ADR-0427, D2 ADR-0428, D5 ADR-0432, accepted 2026-12-30), appended by the same mutation as the row's first terminal write. Bounds: the newest 10 records per workload incarnation and 4096 bytes per text (GH #429); the count is exact beyond the window.

Enforcement, in this feature's plan (restart-history's artifacts are not edited):
1. **Roadmap dependency.** The DELIVER roadmap of this feature declares the termination-record slice and the incarnation-identity slice of restart-history as a precondition of its first step that removes a row. DELIVER checks it before that step.
2. **Scenario 11 is the gate.** It reads the record family through restart-history's accessors, so the acceptance test cannot compile or pass before that slice exists; the step that wires `Action::RetireAllocations` into the planner activates it first (RED until the records exist).
3. **No production-code gate**, and the one considered is rejected: a store precondition "a record is held for the named row" would block the retirement of a lease-pinned old row whose record has aged out of the newest-10 window, a violation.
This design does not wait for any ruling in R14 to R28 for D1 or D2 (section 2a).

### 12.2 Hot path and validation budgets (before and after)

Per `WorkloadLifecycle` evaluation, code at HEAD: hydration is a **node-wide** `alloc_status_rows()` scan and decode (`observation_backend.rs`, one pass over every row of every workload on the node), filtered to the workload; the resync pass runs one evaluation per managed workload W every 30 s, so one pass decodes W x R_node rows.
- **Before retirement:** R_node is every allocation ever issued on the node that still has a row; it grows by one per restart cycle forever.
- **After retirement:** R_node is at most the retained rows (about six per workload: current, settled basis, at most one Job natural-exit row, the non-terminal rows) plus pinned rows, and pinned rows are at most 16,384 node-wide (one per counted lease).
- **Added by this design:** the planner pass over one workload's rows (about six); under D10 B one `scopes_present` call per evaluation that has a candidate, at most six lookups (under C one `observe()`, proportional to node scopes; under A nothing); one redb write transaction (one fsync) per retirement, i.e. per restart cycle, paced by the restart backoff (at least 1 s); `write_probe_result` gains one `alloc_status` point read inside its existing write transaction (per probe tick per allocation, no extra fsync). `ServiceLifecycle` hydration shrinks (one `list_probe_results_for_alloc` per retained row).
- **Ordinary delete latency (P-H1):** two more evaluations than HEAD (the retiring one and the completing one), each `Immediate`; each costs one node-wide scan, one View fsync and (the first) one retire fsync. No timer is involved on the unblocked path. Unmeasured; no budget claim beyond "two evaluations".
- A per-workload read in place of the node-wide scan would remove the W x R_node factor; it is not part of #320 and is not requested.
- **Validation:** the Quint subsystem has 19 checks (nine TLC, ten evaluator runs); recorded serial time about 210 s (171 s TLC plus 38 s runs); no check above 41 s, no main above 584,456 distinct states (ceilings: 120 s, 1,000,000 states, 12 minutes). Draft 1 recorded "about 2.5 minutes"; the sum of its own recorded times was about 3.3 minutes.

### 12.3 Check status

**Recorded on the metal host (native substrate), run `327183-1798734810.315`; `cargo xtask quint verify-evidence` passes ("evidence matches the specs").** 19 of 19 checks met their `expect`: `tar-safety` holds (584,456 distinct states, 40.5 s), `tar-live-rows-bounded-eventually` holds (14,964 states, 16.6 s), seven hazard checks produce a violation (one per decision, plus the D8 check on `OrdinalNeverRegresses`; 15.6 to 16.9 s each, 113 to 12,916 states), ten evaluator runs hold (3.4 to 4.2 s). The model changes of review round 1 changed no verdict. One counterexample against the first form of the design (ADR-0417 rule (c), a `Pending` successor as the count basis) was found earlier and the design corrected; `bugRetireCountBasis` reproduces it. No counterexample against the current design is open. Evidence: `specs/quint/terminal-alloc-retirement/evidence/`.

## 13. Handoff to DISTILL

Pinned: sections 3 and 8. DISTILL authors the conformance driver (`quint-connect`, `#[quint_test]` per conformance named run, `#[quint_run]`; the two model-only runs are not pinned), the LWW-harness retirement, atomicity and conditional-write cases for both adapters, the planner and prune proptests including decision equivalence and the subset-of-terminal property, the teardown-stage proptest, the `scopes_present` equivalence case (D10 B), scenario 11, and the seeded `overdrive-sim` invariants (`assert_always!` no resurrection, deleted workload holds no row, no stop re-emission for a live allocation; `assert_eventually!` rows bounded by retained plus blockers). End to end through `overdrive serve`, `overdrive deploy`, repeated `workload restart`, `workload delete`, redeploy is the production-path proof. No external integrations. **DISTILL starts only after the user rules D1 to D11, the user runs or waives S-1, and the design review round 2 is clean.**
