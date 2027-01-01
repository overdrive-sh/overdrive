# Feature delta: terminal allocation retirement (GH #320)

Wave: DESIGN, propose mode. Status: **ACCEPTED 2026-12-31: the user approved D1 to D12 as recommended (Approvals below).** D5 executes an obligation that restart-history ruling 5 already assigned to this feature (section 2a); D8 rests on D5 = K. Probes P-1 and P-2 and spike S-1 ran on native metal, kernel 7.0.0-48 (`spike/findings-p1-deletion-lease-reclaim.md`, `spike/findings-p2-late-writers.md`, `spike/findings-s1-scope-presence-read.md`). Review history is in `design/review-round-*.md`. Code anchors are HEAD of `main` at 2026-12-31; names are the stable anchor, line numbers drift.

Builds on: `docs/feature/random-allocation-identity/feature-delta.md` (landed: ADR-0411 to ADR-0414). Interacts with `docs/feature/restart-history-across-replacement/feature-delta.md` (section 12 states exactly what this design takes from it and under which outcome of each ruling). Evidence: `docs/analysis/root-cause-analysis-service-lifecycle-view-unbounded-growth.md` (older HEAD, re-verified below), `docs/research/orchestration/terminal-allocation-garbage-collection-comprehensive-research.md`.

ADRs (one decision each, all Accepted 2026-12-31): ADR-0415 (D4), ADR-0416 (D3), ADR-0417 (D2), ADR-0418 (D6), ADR-0419 (D7), ADR-0420 (D8), ADR-0434 (D5), ADR-0447 (D9), ADR-0448 (D11), ADR-0449 (D12). D1 is a sequencing decision with no ADR. D10 (no scope guard, ruled A) is recorded as rejected alternatives in ADR-0416 and has no ADR and no interface contract of its own.

## Approvals

The user approved every decision below on **2026-12-31**, each as recommended in section 2. Each ADR's status is Accepted 2026-12-31.

| Id | Ruling |
|---|---|
| D1 | Delivery order: after restart-history's termination-record and incarnation slices (gate of 12.1) |
| D2 | Retention rule (ADR-0417) |
| D3 | `WorkloadLifecycle` retires through `Action::RetireAllocations` (ADR-0416) |
| D4 | One atomic `retire_allocations`, no store-side terminal check (ADR-0415) |
| D5 | Option K: the write basis on every caller (ADR-0434) |
| D6 | Prune every per-allocation View collection to the hydrated set (ADR-0418) |
| D7 | Teardown stage `RetiringAllocations` (ADR-0419) |
| D8 | The incarnation floor is removed (ADR-0420) |
| D9 | The ordinal is on the wire and the Attempt column shows it (ADR-0447) |
| D10 | Option A: no scope guard, the lease is the only guard (B and C are rejected alternatives, ADR-0416) |
| D11 | A probe write for an absent row is a no-op (ADR-0448) |
| D12 | Option O3: fold retired allocations' identity-issue failure counts into a bounded per-workload total written by the same retire mutation (ADR-0449; contract in section 3.1b) |

The details that work these decisions out (signatures, names, grammar, record layout) are within the approved scope and are not re-presented.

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
| D3 | Owner and guard: `WorkloadLifecycle` retires, through `Action::RetireAllocations`, naming only rows that hold no guest-network lease | 0416 | none | none |
| D4 | Store contract: one atomic `retire_allocations`, no store-side refusal | 0415 | none | none |
| D5 | Write basis: `write_alloc_lifecycle` takes `Create` or `Supersede` on every caller; `Supersede` over an absent row is a no-op. **Executes restart-history ruling 5 (Y2, accepted 2026-12-30); R below reverses that ruling (section 2a)** | 0434 | none | restart-history ruling 5; the recommendation holds under every outcome of R14 and R27 |
| D6 | Every per-allocation View collection is pruned to the hydrated set; no listing-completeness flag | 0418 | none (the ledger role was already ended by ADR-0411 to ADR-0413) | none |
| D7 | Teardown gains `RetiringAllocations`: a deleted workload holds no row, and deletion waits for the leases of its rows | 0419 | the teardown contract of the workload-deletion feature (quoted in section 4) | D3 |
| D8 | Remove the incarnation floor (coupled to D5 = K) | 0420 | ADR-0384, ADR-0414 (quoted in section 4) | **D5 = K**, D7 |
| D9 | The API reports each allocation's ordinal and the Job Attempt column shows it | 0447 | random-allocation-identity section 3.6 (Shape B) | none |
| D10 | **A, no scope guard; the lease is the only guard** (B and C are rejected alternatives, section 2b) | 0416 (rejected alternatives) | none | D3 |
| D11 | A probe write for an allocation with no row is a no-op | 0448 | none | none |
| D12 | **O3:** retirement folds the SVID issue-failure counts of the retired allocations into a bounded per-workload total in the same mutation; the lifecycle-occurrence ring is discarded (section 2c) | 0449 | none | D1, D2, D4, D7 |

Scope limitations and proposed tracking issues: section 11.

### 2a. Rulings, their coupling and the restart-history dependency (user decision, self-contained)

**D5 context.** `write_alloc_lifecycle` is how every allocation row reaches the store. Every writer except the exit observer runs inside an awaited dispatch of the workload's target (V-3), so none can write after a retirement. The exit observer reads the allocation's row, then writes over it in a second step (`exit_observer.rs:506` read, `:592` write; a retry re-runs the whole attempt, `run_with_retry`, `:362`).

**D5 problem, traced at HEAD.** The delete path does not reach the window. `VmDriver::stop` moves the allocation's supervision entry to `EndingInFlight` (`vm_driver.rs:2157`); the exit watcher sends an `ExitEvent` only when `try_begin_ending` still finds that entry `Live` (`:2725`), and the only `ExitEvent` send in the driver is `:2750`. **An operator stop or a delete emits no `ExitEvent`**, so on the delete path no observer write exists. This is why the observer wrote nothing in 54 real stops. The observer writes only for a natural exit (a guest or VMM death while the entry is `Live`), whose row is `Running` and cannot be named by a retirement until some writer makes it terminal. The one interleaving left: a natural exit races a delete or a replacement, the observer reads the row, the stop or finalise arm writes a terminal row, a whole evaluation (hydrate with a node-wide `alloc_status` scan, plan, retire transaction) completes, and only then the observer writes. **No guard orders retirement after the observer's read**: the watcher removes the scope and run directory (`cleanup_driver_artifacts`, `:2730`) **before** it sends the event (`:2750`), so the lease guard is already satisfied when the observer starts, and the lease is released as soon as the scope is absent. What excludes the overlap is only timing: the observer's read-to-write interval (one point read, one redb write transaction, milliseconds) against a terminal write plus one full evaluation (at least two fsyncs and a node-wide scan). It needs the observer task to stall inside one attempt, behind the single redb writer or a saturated blocking pool, for longer than that. Reachable by code, narrow, unmeasured.

**Under restart-history R14 and R27 as that artifact records them** the window widens. D13 makes the observer the writer of every end including a stop's, and the observer retains an exit and retries the row write until it is durable, holding the claim, on the teardown schedule. A retained write can then be pending across a store outage while another writer (finalise, reclaim, boot closer) ended the row and a retirement commits once the store answers again; the retry then writes over an absent row. Under `Create`-by-default semantics that recreates the row and, with ADR-0427, appends a second termination record for the allocation (violating that feature's R3: no duplicate). The window is then the outage duration, not milliseconds.

**Restart-history ruling 5 (Y2, accepted 2026-12-30, not among R14 to R28).** `docs/feature/restart-history-across-replacement/feature-delta.md` records the write basis (its D9, ADR-0434) as "moved out of this feature; terminal-alloc-retirement must land the basis before its first row deletion; ADR-0434 stays a Proposed ADR owned by that feature" (its Approvals table, ruling 5; its D9 and Interaction sections). That feature's own rule reads an absent superseded row as a first write, "exact while no row is deleted". So the obligation to land a write basis before the first retirement is an accepted ruling that this feature carries out; the signature, the assignment per caller and ADR-0434 itself were approved by the user on 2026-12-31 (D5 = K).

**D5 options (K ruled 2026-12-31; K-narrow and R are rejected alternatives).**
- **K, keep, on every caller** (ADR-0434; ruled): `Supersede`/`Create` is a required parameter of the one write route, about twelve production call sites, two adapters and the harness. No violation under either observer behaviour. The type makes a writer that forgets the question unrepresentable, so a writer added later cannot reintroduce the late recreation. Cost: a required parameter.
- **K-narrow, conditional only on the exit observer's write:** the other writers keep the unparameterised write; the observer calls a conditional form. Correct today because every other writer runs inside an awaited dispatch of the workload's target (V-3), which the scheduler serialises with the retiring evaluation. Violates the requirement for every writer, not only today's: its correctness rests on a per-writer exclusion proof (V-3) that must be repeated for each future writer and that no type enforces, and a second route is exactly what ADR-0434 rejects ("a second write method"; restart-history D13/R27 make the observer the writer of every end, which is why the single route lets each terminal row be shown to carry its record). Saves the parameter on about eleven call sites.
- **R, remove**: no basis parameter. **Reverses restart-history ruling 5.** Violates "a `Deleted` workload holds no rows" (G-3) and, under restart-history R27, "no duplicate termination record" (R3 of that feature), in the window above; on a live workload the recreated row is retired one evaluation later. Removes `bugSupersedeCreatesRow`, the two model-only observer actions and the `LateObserverWriteDropped` run; ADR-0434 is withdrawn.

**Ruling: K on every caller.** It is the only option with no violation under every outcome of R14 and R27 and for every future writer, and it carries out ruling 5 as written.

**D8 depends on D5 = K.** D8 rests on "a late writer cannot recreate a row of a deleted workload, so no row survives deletion". With the floor kept the floor would not protect against a recreated row either: completion raises it from the rows that survive, none survive at completion, so a recreated row sits above it. A redeclared id would then see the recreated row (it fences or vetoes through `job_attempt_fenced` and `operator_stop_vetoes`, a Job can look already finished, the next ordinal is not 1). D8 is therefore valid only with D5 = K, which is the ruling.

**Dependency on restart-history rulings R14 to R28.** The artifact at HEAD records D13 to D20 and R14 to R28 as accepted on 2026-12-31. This design is correct under every outcome of each ruling it touches:
- The termination records, their keys and their bounds come from D1, D2, D3, D4 and D5 of restart-history, accepted on 2026-12-30 by explicit rulings 1 to 13. None is an R14 to R28 ruling; R23 only adds fields to the record and the row. D1 and D2 of this design depend on those and on nothing in R14 to R28.
- **R24** (the end a failing launch site intended): under either outcome retirement needs nothing from it and touches neither the durable stop intent nor the process-local intended-end index. An index entry is for an allocation whose end write failed, that is a `Pending` row, which retirement never names; the index's lifetime is restart-history's.
- **R16 / D19** (the intent's lifetime): retirement touches no intent key. A key orphaned by a failed clear is swept by restart-history's boot and completion sweeps and is inert in the meantime (it names an allocation with no row). If R16 were ruled so that retirement becomes the clearer of an intent, this design would have to wait for it; no outcome recorded or offered to this design does that.
- **R14 and R27** change the strength of the D5 premise, not the recommendation (above).
- R15, R17 to R23, R25, R26, R28 add no retirement obligation: the rows retired are terminal, the intent is a different store, and the record content is not read by retirement.

### 2b. D10 (ruled A 2026-12-31): retirement does not guard on a cgroup scope

**Context.** `WorkloadLifecycle` retires a terminal row only if nothing still reads it. Two things read a terminal row after its terminal write: the guest-network lease reclaim (`reclaimable_allocations`) and `vm-reclamation` for a stranded cgroup scope. The planner does not test for a scope itself: the lease test already implies it (grounding below).

**What the guard must cover.** Only a cgroup scope needs a row. `plan_reclamation` (`vm_reclamation.rs:164-191`) emits `DiscardStrandedArtifacts` for a terminal row with a run directory or clone and for a **row-less** run directory or clone alike, both gated on `reclamation_authorised` (the supervision claim, not the row), and its executor kills the scope and removes the run directory and clone (`action_shim/reclamation.rs:441-443`). A scope with no row and no run directory or clone is left alone (row 6), so only a scope pins a row. The lease already encodes the same fact in production: `teardown_guest_network` (`action_shim/mod.rs:1514-1544`) releases a lease only once the scope is observed absent, the pool is composed unconditionally in `run_server` (`AppState.guest_pool`, not optional), and `provision_and_inject_netns` assigns a lease before any VMM exists (V-12).

**Grounding (V-12, re-read at HEAD).** The state the guard defends is "terminal row, scope present, no lease". It has no production producer:
1. The only code that creates a workload scope is `VmDriver` (`create_workload_scope`, sole call site `overdrive-worker/src/vm_driver.rs:1565`); `VmDriver` is the only production `Driver` impl at HEAD. `cgroup_manager.rs` creates only the `workloads.slice` parent and, for `VmDriver`, the per-allocation scope. The `VmHostState` rustdoc remark that exec allocations also live under `workloads.slice` describes no driver in the tree.
2. Every launch passes `provision_and_inject_netns`, which assigns a guest-address lease before any VMM exists and fails closed with no guest-network owner composed (`action_shim/mod.rs:1468-1488`; `AppState.guest_pool` is not optional).
3. A lease is released only once the scope is observed absent; while the scope stands, `teardown_guest_network` keeps the lease as Retiring and counted (`:1514-1544`).
4. After a restart, boot reclaims every non-busy scope before the loop and reserves a lease for a busy one from the row's recorded address (`vm_reclamation_boot.rs:217-229`); a busy scope means a VMM ran, and the address is recorded before the VMM exists. A row with no address and a busy scope has no producer.
So on the production composition a scope exists only while its lease is held, and the lease test names the same rows the scope test would.

**Ruling: A, no scope guard; the lease is the only guard.** No unreachable mechanism: no port method, no host read, no hydration failure mode, no extra state. The requirement "a row is retained while its scope stands" is violated only in the state above, which no production composition produces. Exposure, stated: if a future driver creates scopes under `workloads.slice` without a lease, a scope-only terminal row would be retired and `plan_reclamation` would then leave the scope for good (a scope with no row and no run directory or clone is left alone). The trigger to re-ground this decision is any new `Driver` that creates a scope; it then holds a lease or the guard returns (as a per-candidate probe, its own ADR).

**Rejected alternatives (no interface contract is kept for either; ADR-0416 records them with the measured evidence).**
- **B, a per-candidate scope probe on `VmHostState`.** A new required port method with six implementers, a hydrated set and a host-read failure mode, for a state with no production producer.
- **C, `VmHostState::observe()` narrowed to its `scopes` field.** One `cgroup.procs` read per node scope on every candidate evaluation, against a need of about six ids.

### 2c. D12 (ruled O3 2026-12-31): what retirement discards that is occurrence-bearing

**Context.** Retirement removes four row families of a superseded allocation (section 3.1). Per `development.md` "A convergent record cannot answer did it happen", each is classified by whether anything depends on knowing it occurred.

| Family | Class | What survives |
|---|---|---|
| `alloc_status` row | the end of the allocation and its count are occurrence-bearing; the row is the convergent current record | the termination record and exact count of restart-history D1/D2/D5 (the D1 gate, section 12.1) |
| probe-result rows (last result per role and index, replaced on each probe) | convergent current state, not an occurrence record; the occurrence a probe failure causes (a liveness kill, a startup failure) is the allocation's end | the termination record's cause |
| `alloc_lifecycle_occurrences` (ring of 64 transitions per allocation) | occurrence-bearing in kind (the transitions an allocation went through) but **no production reader**: the accessor is read only by tests and the sim invariant `terminal_contention` | nothing; its loss changes no production surface |
| `workload_svid_issue_status` row | **occurrence-bearing and operator-visible.** `issue_failures` is a monotone count of failed issuances, "never cleared by a success" (`observation_store.rs:1225`); `workload describe` renders it per allocation row (`handlers.rs:2173-2175`) | the count only, in the per-workload, per-incarnation retired-failures total (section 3.1b, ADR-0449); the termination record carries an end cause, not the number of SVID failures an allocation saw. The latest-failure snapshot (cause, instant) of a retired allocation is discarded |
| `network_cleanup_pending` | not stored: computed per request from the lease and the row state (`handlers.rs:2166`); a retired row holds no lease | not applicable |

**Problem.** After retirement `describe` would no longer show that a superseded allocation failed to obtain its identity N times, and nothing else records it. An operator debugging a CA outage that spanned a restart would lose the count for every allocation that is not current or the settled basis.

**Ruling: O3**, the only option with no violation: fold the retired allocations' failure counts into a bounded per-workload total written by the same retirement mutation (the shape restart-history ruling 1 chose for refused placements: a per-node, per-incarnation tally cell), gone with the workload (D7): the cell carries the incarnation of the rows it folds, so deletion's incarnation advance hides it and restart-history's reclaim removes it. The exact contract is section 3.1b and ADR-0449. The ring of 64 transitions is discarded because nothing reads it.

**Rejected alternatives.**
- **O1, accept the loss.** Violates "an operator-visible occurrence survives" for superseded allocations.
- **O2, exempt rows with `issue_failures > 0` from retirement.** Violates the bound: under a persistent CA failure every allocation of a crash loop carries a row, so the growth #320 removes returns for exactly the workloads in trouble.

## 3. Interface contracts

### 3.1 `overdrive-core`: `ObservationStore` (D4)

One new required method (no default; every implementer forwards or implements it):

```
async fn retire_allocations(&self, alloc_ids: &BTreeSet<AllocationId>)
    -> Result<(), ObservationStoreError>;
```

No new error variant. Contract, for the trait rustdoc:

- **Precondition (caller's, the planner's promise, G-1):** every named id's row, if held, is terminal. The store does not check it. Exposure, stated: a planner defect that names a non-terminal row removes a live allocation's row and orphans its VM or lease; the gate against it is the planner's proptest (named set is a subset of terminal rows, DISTILL), because mutation testing is disabled in this repository. The check was removed because no writer produces a terminal-to-non-terminal transition, so the store check defends only a planner defect (`design.md` "Correct, and no more than correct"); the alternative of keeping it is recorded in ADR-0415.
- **Postcondition on `Ok`:** for every named id that held an `alloc_status` row, the `alloc_status` row, every `alloc_lifecycle_occurrences` entry, every probe-result row (all roles and indices) and the `workload_svid_issue_status` row are absent, **and the `workload_svid_issue_status` row's `issue_failures` is added (saturating) to the retired-failures cell of that allocation row's workload, incarnation and node (section 3.1b)**. One atomic mutation (all the tables live in the one redb database of `LocalObservationStore`, one write transaction); on `Err` nothing changed, including the cell. Other allocations' rows are unchanged. The empty set is `Ok` and opens no transaction.
- **Occurrence-bearing content discarded:** the occurrence ring, and the latest-failure snapshot (cause, instant) of the `workload_svid_issue_status` row; section 2c (D12). The failure count is not discarded: it is folded.
- **Idempotent.** Retiring an id with no `alloc_status` row is `Ok` with no mutation and folds nothing; a repeated call can never fold a count twice, because the fold happens only in the transaction that removes the row.
- **No subscription event.** The change is durable across restart.
- **Probe writes** follow the allocation row: section 3.1a.
- **Implementers:** 20 `impl ObservationStore for` at HEAD (counted, 18 files): `LocalObservationStore` (`overdrive-store-local`), `SimObservationStore` (`overdrive-sim`, equal semantics, `BTreeMap` iteration), and 18 forwarding or test stores (the list is DELIVER's grep). The LWW trait-conformance harness (`overdrive_core::testing::observation_store`) gains the retirement, atomicity and idempotence cases and runs against both adapters.
- No change to an existing persisted layout; one new row family (section 3.1b). Pinned read accessors (read-only): existing `alloc_status_rows`, `alloc_status_row`, `list_probe_results_for_alloc`, `alloc_lifecycle_occurrences`, `workload_svid_issue_status_row`; new `retired_svid_issue_failures` (section 3.1b).
### 3.1b `overdrive-core`: the retired SVID issue-failure total (D12, ADR-0449)

**What it is.** `workload_svid_issue_status.issue_failures` is a monotone per-allocation count of failed workload SVID issuances, rendered by `workload describe` per allocation row. Retiring the allocation must not lose it. Each retirement folds the count into a per-workload, per-incarnation total that outlives the allocation row.

**Why the cell is keyed by incarnation.** Every allocation row carries the `incarnation` of the workload incarnation that issued it (restart-history D11, ADR-0437, accepted 2026-12-30; the incarnation slice is already a precondition of the first retirement, section 12.1), and `retire_allocations` reads that row inside its own transaction (it already reads it for `workload_id` and `node_id`). So the retire path learns the incarnation from the row it removes, with no extra read or input. Visibility follows the head's incarnation exactly as restart-history's records and tally cells do: deletion's completion advances the head's incarnation in its head transaction (restart-history D4), so the finished incarnation's cell is invisible from that transaction on, and restart-history's reclaim (`retire_workload_history`) removes it. No executor change, no delete method, no ordering argument.

**Row family (one new observation row family).** Table `observation_workload_retired_svid_issue_failures`, one cell per `(workload_id, incarnation, node_id)`: the node that authored the retired allocation's row owns the cell, so replicated merge needs no arithmetic across nodes (each node writes only its own cell; single-node today, GH #337 covers replicated retirement). Persisted as a versioned envelope per `development.md` "rkyv schema evolution" (new type, so `V1` only; the alias-to-payload shape):

```
pub enum RetiredSvidIssueFailuresRowEnvelope { V1(RetiredSvidIssueFailuresRowV1) }
pub struct RetiredSvidIssueFailuresRowV1 {
    pub workload_id: WorkloadId,
    pub incarnation: IncarnationId,
    pub node_id: NodeId,
    /// Sum of `issue_failures` of every retired allocation of this workload incarnation authored on `node_id`.
    pub total: u64,
    pub updated_at: LogicalTimestamp,
}
pub type RetiredSvidIssueFailuresRow = RetiredSvidIssueFailuresRowV1;
```

Key layout, the same shape as restart-history's placement-refusal tally cell: `workload_id bytes ‖ 0x00 ‖ incarnation (u64 BE) ‖ node_id bytes ‖ 0x00`. The workload prefix is `workload_id ‖ 0x00`, so one workload's cells, one incarnation's cells, and "every incarnation below `n`" are range scans (the reclaim and the read never scan the table). `VersionedEnvelope` (`Latest` = V1), `archive_for_store` and `from_store_bytes` follow `WorkloadSvidIssueStatusRowV1` exactly. The table is created at store open beside the other observation tables. A golden-bytes `FIXTURE_V1` is added under `crates/overdrive-core/tests/schema_evolution/` (testing.md "Archive schema-evolution roundtrip"). No existing row type changes.

**The fold (inside `retire_allocations`, section 3.1).** In the one write transaction, for each named id: read the `alloc_status` row (absent or undecodable: skip the id, the existing log-and-skip warning applies, nothing folded); read the `workload_svid_issue_status` row (absent or undecodable: contributes 0); remove the families; accumulate `issue_failures` per `(row.workload_id, row.incarnation, row.node_id)`. After the loop, for each key with a non-zero sum, upsert the cell: `total = prior.total.saturating_add(sum)` (`updated_at` dominates the prior cell's, as `record_failure_in_table` does for the status row). A cell is written only when the sum is non-zero, so a workload incarnation that never failed to obtain an identity has no cell. No new error variant: a read or write failure is the existing `Io`, and the whole transaction rolls back. The sim adapter has equal semantics (`BTreeMap`).

**Bound.** One cell per `(workload, incarnation, node)` that retired an allocation with at least one failure; fixed size (one `u64`, two ids, one incarnation, one timestamp); `total` saturates at `u64::MAX` (an unreachable value, stated). It never grows with the number of allocations or failures beyond the one `u64`. Cells of a finished incarnation are reclaimed with the rest of that incarnation's history (below), so the cells on a node are bounded by the failed workloads on it plus the finished incarnations whose reclaim has not yet run.

**Read accessor (new, required, no default; every `ObservationStore` implementer gains it):**

```
async fn retired_svid_issue_failures(&self, workload_id: &WorkloadId, incarnation: IncarnationId)
    -> Result<u64, ObservationStoreError>;
```

Contract: the saturating sum of `total` over every cell of `(workload_id, incarnation)` (every node), `0` when there is none. A cell of any other incarnation is never counted. An undecodable cell reads as absent with one `observation.row.skipped` warning (the convention of every sibling accessor). It reads no allocation row. It is the one source `workload describe` uses (with the head's incarnation) and the conformance driver's projection of the model variable `tally`.

**Reclamation (a clause on the method restart-history introduces).** `retire_workload_history(workload_id, below)` (restart-history § 3.1, called by the completion executor after its head transaction and by the boot step) removes, in its one mutation, every retired-failures cell of the workload whose incarnation is below `below`, as it removes the termination records and refusal tally cells. This feature pins that clause on the method's postcondition; the method is delivered by restart-history, which this feature's gate (section 12.1) already requires to land first, so DELIVER adds the third family to it in the step that adds the cell table. Until the reclaim runs the cell is inert: it names an incarnation below every reader's head.

**Interleaving with deletion (can a retire run after completion?).** No. `RetireAllocations` is emitted only by an evaluation of `workload/<id>` and executed inside that evaluation's awaited dispatch (V-1, Held); `CompleteWorkloadDeletion` is emitted only when no row is held (the stage `RetiringAllocations` is satisfied), so the retire and the completion are in different ticks of one serialised target, and nothing evaluates a `Deleted` workload again (`managed_targets` drops it). A retire that did run cannot name a row of a `Deleted` workload (it holds none, and D5 = K and D11 keep a late writer from recreating one); and any cell it wrote would carry the finished incarnation, below the head's, so it is invisible and reclaimed. The completion's head transaction is the single point at which the visible total becomes `0`.

**Conservation (the property the model checks).** While the workload is not `Deleted`: the sum of `issue_failures` over its held rows plus `retired_svid_issue_failures(workload, head incarnation)` equals the number of failed issuances ever recorded for it in the incarnation (`SvidFailuresConserved`). At `Deleted` the visible total is `0` (the incarnation advanced in the same transaction); a redeclared id starts at `0`. The model abstracts this as one atomic step of `CompleteWorkloadDeletion`, which is what the head transaction is; there is no interim state to model.

**Writers.** `record_workload_svid_issue_failure` runs only inside an awaited dispatch of the workload's target (V-3, Held), which the scheduler serialises with the retiring evaluation, and `SvidLifecycle` issues only for `Running` rows, which retirement never names. So no failure is recorded for an allocation after its row is retired, and no conditional-write rule is added for it (the D11 and D5 situations have an asynchronous writer; this one has none). The retirement of a single node's rows writes only that node's cell; one writer per cell holds until replicated retirement exists (GH #337), which is the stated single-node limit.

**Wire and presentation (D12, within D9's surface).** `AllocStatusResponse` (`crates/overdrive-control-plane/src/api.rs`) gains a workload-level field:

```
/// Failed SVID issuances of allocations that retirement has removed from this workload; 0 when none.
#[serde(default, skip_serializing_if = "is_zero_u64")]
pub retired_svid_issue_failures: u64,
```

Additive: absent reads as `0`; not a required property in `api/openapi.yaml`, which regenerates (`cargo openapi-gen`). The `GET /v1/allocs?job=<id>` handler (`handlers.rs`, beside the per-row `workload_svid_issue_status_row` reads at about `:2097`) makes one `retired_svid_issue_failures(&workload_id, head_incarnation)` read per request (the incarnation comes from the head the handler already decodes from its one point-in-time scan, `handlers.rs:1927-1929`, so the read and the lifecycle answer rest on one head); a read error is the handler's error, never a zero. The per-allocation `svid_issue_failures` and `last_svid_issue_failure` fields on `AllocStatusRowBody` are unchanged and describe the rows still held. `overdrive workload describe` (`render::workload_describe`, shared section helper beside `render_svid_issue_failure_detail`) renders, presence-guarded (omitted when `0`), one line below the allocation table for every kind: `svid issuance failures of retired allocations: <N>`. Rows' own `svid issuance failures:` detail lines are unchanged. The line is a count only: it names no allocation, cause or instant (those are discarded with the row, section 2c).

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

The exit observer maps `Ok(None)` to its existing lost-race retry, which re-reads and finds the row absent and stops (`run_with_retry`: `LostRace` re-runs `handle_exit_event`, `find_prior_row` returns `None`, `Ok(None)`: no write). Reachability and the premise are in section 2a; the writers other than the observer are serialised by V-3 (`vm-reclamation` and the stop arm both take the VM supervision slot, `ReclamationLease::try_acquire`, `reclamation.rs:431`). The conformance projection of this clause is the store itself (`write_alloc_lifecycle` is a driving port of the store): the LWW harness case on both adapters. The observer-level interleaving is a test double at the driven port (DISTILL's), not a conformance action.

### 3.3 `overdrive-core`: `Action` (D3)

`Action::RetireAllocations { alloc_ids: BTreeSet<AllocationId> }`, non-empty when emitted. Requests the operation of 3.1. Emitted only by `WorkloadLifecycle`. Executor: a new arm in `action_shim::dispatch_single` calling `retire_allocations`; an error is the existing `ShimError::Observation` for that action; it writes no row and calls no driver. It is not an allocation-mutating action (`is_alloc_mutating_action` is a `matches!` and needs no edit, so a retire-only tick enqueues no other reconciler). `validate_reconcile_output` needs no rule: the planner's named set is disjoint from every id another action of the same tick names (a named row is terminal, so no `StopAllocation`; unleased, so no `ReclaimAllocationNetwork`; neither current nor count basis, so no `Restart`/`FinalizeFailed`).

The arm touches no intent-store key and no process-local index.

### 3.4 `overdrive-reconcilers`: `WorkloadLifecycle` (D2, D3, D6, D7)

- `WorkloadLifecycleState` and `hydrate_*` are unchanged by retirement: the planner decides from the rows and the lease facts the state already carries (`guest_attachments`). No new hydration input, no new read port, no new failure mode of hydration.
- **Retention rule (D2, behaviour; names and shape are the crafter's).** Over the in-scope rows, a row is **retained** iff any of: (a) it is not terminal; (b) it is the current allocation (`current_alloc`, greatest ordinal); (c) it is the **settled count basis**: the greatest-ordinal row that is neither an abandoned launch (`is_launch_abandoned`) nor `Pending` (the count basis proper, `last_ran_alloc`, excludes only abandoned launches, so a `Pending` successor is the basis the moment it is issued; `close_lost_launches` ends a `Pending` row at boot as an abandoned launch and the basis falls back to the row below, which must still be held or the budget resets: the Quint model's first counterexample, ADR-0417); (d) the workload is a Job and it is the highest-ordinal row for which `is_natural_exit` holds; (e) it holds a guest-network lease (`guest_attachments.leases`). Every other row is **named**. The planner appends one `Action::RetireAllocations` naming all named rows, or nothing, in `reconcile` itself, after `reconcile_inner` returns and beside `append_reclaim_actions`, so it applies uniformly to every branch of `reconcile_inner` outside the deletion path, including the stop, absent-intent and withheld branches that return the View untouched (the branch for an absent intent is not special-cased; its state is unreachable on the production path, V-5, and no scenario defends it). A named row never blocks another and a retained row pins only itself. A scope is not a separate guard (D10 A; a scope stands only while its lease is held, V-12), and run directories and rootfs clones are not guards (`vm-reclamation` discards them with or without a row).
- **Behaviour-preservation obligation.** For arbitrary row sets, `launch_decision`, `pending_restart_owner`, `reclaimable_allocations`, `restart_after_failure`, `start_blocked_only_by_capacity`, `start_withheld_by_exhausted_ordinals`, `issued_ordinal` and the teardown stage predicates return the same answer over the retained rows as over all rows, **and over every set reached from either by resolving any subset of the `Pending` rows to an abandoned launch, a failure or `Running`** (proptest, DISTILL). The two sets resolve the same rows the same way: a `Pending` row's resolution is a function of its ordinal, never of its position in a set. The answer includes the emitted actions: `RestartAllocation` names only the current allocation (`Restart.failed`, rule (b)), and the restarting tick reads the View only at the count basis, which after any resolution is a row that was `Pending` (rule (a)) or the settled basis (rule (c)). Rows (a) to (d) are the only rows `start_rules` reads: `last_ran_alloc`, `current_alloc`, `active.find(Running)`, `find(is_natural_exit)` for a Job (the highest-ordinal match decides), `job_attempt_fenced(ran)`, `operator_stop_vetoes(ran)`, `basis_attempts(view, ran)`, `generation_replacement_pending(view, ran)`. The named set is a subset of the terminal rows (the planner's promise that the store no longer checks).
- **View prune (D6).** Every collection keyed by `AllocationId` in the returned `next_view` drops each key that is neither in `actual.allocations` nor issued by this tick: at HEAD `restart_counts`, `last_failure_seen_at`, `issued_generation` (`reclaim_attempts`/`reclaim_emitted_at` are already pruned to leases). A successor issued this tick keeps its entries; the predecessor, still current, carries the budget under its own key. An issued id that never got a row is dropped at the next evaluation. The prune runs in `reconcile` over whatever `reconcile_inner` returned, so the stop, absent-intent and withheld branches that return the View unchanged are pruned too, and its behaviour does not depend on where in the tick the issuance inserts happen. `paced_emissions` is keyed by `CorrelationKey` and has its own prune. The prune applies on the deletion path: the completion tick hydrates no row, so its prune empties the maps before it persists (G-2). `actual.allocations` is complete by construction: a hydration failure ends the evaluation with no View write.
- **Teardown stage (D7).** `TeardownStage` gains `RetiringAllocations`, last in `DECIDED_STAGES`. It is remaining while `actual.allocations` holds any row. While it is remaining and `EndingAllocations` is satisfied, `plan_teardown` emits one `Action::RetireAllocations` naming every held row not in `guest_attachments.leases`; leased rows are reclaimed by the unconditional `append_reclaim_actions` (already running under a `Deleting` head) and named by a later evaluation. `CompleteWorkloadDeletion` is emitted only when no stage remains. A row the stage waits on pins deletion exactly as a `Running` row pins `EndingAllocations`. **The stage withholds; it never parks**: while a row is held the planner emits no completion and leaves no action of the deleting evaluation in flight, because one evaluation per target runs at a time (V-1) and a parked action would stop the lease-reclaim retry on `workload/<id>` (`spike/findings-p1-deletion-lease-reclaim.md`, V-11). The stage is decided from `actual` each tick (V-7).
- **Wakeup, step by step (interfaces unchanged: `interests() = [AllocStatus]`, the 30 s resync pass, `next_evaluation_at`).** The runtime re-enqueues a target `Immediate` after any tick that emitted a non-`Noop` action, otherwise it consults `next_evaluation_at`.

  | Step | What wakes `workload/<id>` | Wait |
  |---|---|---|
  | `EndingAllocations`: `StopAllocation` per `Running` row | the delete's own evaluation, then `Immediate` requeue after each tick that emits a stop; the terminal `alloc_status` write wakes it through `interests()` | none |
  | A row is terminal, no lease | the tick that finds it emits `RetireAllocations` (non-`Noop`), `Immediate` requeue; the next tick sees no row, the stage satisfied, emits `CompleteWorkloadDeletion` (again `Immediate`) | none |
  | A row is terminal and holds a lease, its scope present | the lease reclaim, `ReclaimAllocationNetwork` paced by `backoff_for_attempt` (1 s); a tick inside the pace emits nothing and `next_evaluation_at` returns `next_reclaim_evaluation_at`. The scope is removed by `vm-reclamation` on `node/<id>`, only triggered by the 30 s resync pass | at most one `VM_RECLAMATION_SWEEP_INTERVAL` (30 s) plus one reclaim pace (about 1 s); observed 17.7 s |
  | The last lease releases | the reclaim dispatch releases it inside the tick that emitted `ReclaimAllocationNetwork` (a non-`Noop` tick, `Immediate` requeue); the next evaluation hydrates the row without the lease and names it | none |
  | A holder that never releases | the polling above continues; deletion stays pinned and `Remaining` lists `RetiringAllocations` | unbounded by design; node-wide at most `MAX_GUEST_NETWORK_ATTACHMENTS` (16,384) pinned rows, because a Retiring lease still counts toward the admission cap (`action_shim/mod.rs:1507`) and a full pool refuses new launches (section 12) |

  A run directory or clone left behind is not a row's concern: `vm-reclamation` discards it with or without a row.

### 3.5 `overdrive-reconcilers`: `ServiceLifecycle` (D6)

`reconcile` ends with a retain of every collection keyed by `AllocationId` (at HEAD `observed`, `terminal_announced`, and the keys `.0` of `startup_last_acted_run` and `liveness_last_acted_run`) to the ids in `actual.allocs`, after every dedup read of the tick. `ServiceLifecycleState` is unchanged: no completeness flag. ADR-0418 records why none is needed: an empty listing with live View entries is not reachable (V-5). When `restart-history-across-replacement` lands, its `probe_kill_emissions` is rebuilt each evaluation from the planned set and needs no prune; an evaluation that returns early with the View unchanged does not rebuild it.

### 3.6 `overdrive-core` and `overdrive-control-plane`: floor removal (D8, with D5 = K)

`WorkloadHeadV1` loses `alloc_floor` (changed in place, greenfield single cut: fixtures regenerated, redb files discarded; the head keeps `incarnation` if `restart-history-across-replacement` has landed). `AllocFloor`, `AllocFloor::owns/raised_above`, `WorkloadLifecycleState.ordinal_floor`, the `ordinal_floor` parameter of `start_blocked_only_by_capacity`, `start_withheld_by_exhausted_ordinals`, `launch_decision`, `start_decision`, `issued_ordinal` and the floor term of the ordinal rule are deleted. `in_scope_alloc_rows(head, workload, rows)` filters by `workload_id` only. A redeclared id issues ordinal 1. `CompleteWorkloadDeletion` no longer computes a floor. `ordinals_exhausted` is computed from the current allocation's ordinal. `CompleteWorkloadDeletion`'s executor reads no row any more and gains no other step.

### 3.7 API and CLI (D9, D12)

`AllocStatusRowBody` gains `ordinal: u32` (the allocation's ordinal, 1-based within the workload's incarnation, never reused or renumbered while the workload exists); `AllocStatusResponse` gains `retired_svid_issue_failures: u64` (section 3.1b, D12). `api/openapi.yaml` is regenerated. `overdrive workload describe` renders the Job attempts table's `Attempt` column from `ordinal`, not `i + 1`. `GET /v1/allocs?job=<id>` still sorts rows by ordinal ascending. `restart_budget_from_rows` keeps reading the retained rows; its result changes only where a row it read at HEAD is retired (section 5, scenario 6). `TeardownStage` gains a variant on the wire (`Progress.remaining`, the 409 `remaining`, the `describe` `Remaining` line); `api/openapi.yaml` regenerates, the delete how-to and CLI reference pages name the stage.

### 3.8 Effects on consumers of superseded terminal rows (census at HEAD)

| Consumer | Reads superseded terminal rows? | After retirement |
|---|---|---|
| `WorkloadLifecycle` hydrate and decisions | only rows (a) to (d) (3.4) | unchanged by the behaviour-preservation obligation |
| `ServiceLifecycle` hydrate and `reconcile` | every in-scope row plus one `list_probe_results_for_alloc` per row; a terminal row emits nothing | fewer reads; no emission is lost |
| `SvidLifecycle` | `Running` rows only; `DropSvid` is `held and not running`, row-independent | unchanged |
| `vm-reclamation` | a terminal row with a run dir, clone or scope (`DiscardStrandedArtifacts`); **no row plus run dir or clone is still discarded; no row plus scope only is never reclaimed** | the lease guard (e) keeps the row while a scope stands (a scope stands only while its lease is held, V-12); run dirs and clones need no row |
| `vm_reclamation_boot` | `Pending` rows (`close_lost_launches`); `reserve_busy_scope` reads the row's `workload_addr` of a busy scope (`vm_reclamation_boot.rs:217`) | unaffected: a busy scope is reserved a lease, so its row is retained |
| `alloc_lifecycle_occurrences` | **no production reader**: the accessor is read only by tests and the sim invariant `terminal_contention` (grep at HEAD) | removing a row's occurrences changes no production behaviour |
| `GET /v1/allocs`, `workload describe` | every in-scope row, per-row probe results, per-row SVID failures, `restart_budget_from_rows` | rows of retired allocations disappear (D2 consequences); their SVID failure counts reappear as the workload-level `retired_svid_issue_failures` (section 3.1b); one more point read per request |
| streaming (`streaming.rs`) | `current_alloc`, `last_ran_alloc` through `restart_status_for_alloc` and `restart_after_failure`; `workload_event_from_terminal` point-reads the event's allocation row for `stderr_tail` | unchanged for the first two; the point read finds no row if the allocation was already retired (DELIVER confirms the absent case renders no tail, V-6) |
| interest router | `list_and_route` and `Lagged` relist route every row; a `ProbeResult` for an allocation with no row is dropped | fewer rows; consistent |
| exit observer, action shim writers | read the prior row, write over it | closed by D5 (K) |
| `complete_workload_deletion` | reads all rows to raise the floor | stage retires first; with D8 it raises nothing |

## 4. Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| terminal `AllocStatusRow.state` | action shim, exit observer | the allocation's driver-side work ended; resources may remain until cleanup finishes | driver stop, exit | retirement of other allocations |
| existence of an allocation's rows | `ObservationStore` (arbiter), proposed by `WorkloadLifecycle` | a retired id has no row and nothing recreates one (under D5 = K) | terminal state, retention rule, lease | `Running`, `Stable`, readiness, restart and budget decisions of retained allocations |
| `TeardownStage::RetiringAllocations` | `WorkloadLifecycle` teardown plan | the workload holds no allocation row | `EndingAllocations` satisfied; leases released | `Running`/`Stable` of any workload, the head `Declared` phase |
| `CompleteWorkloadDeletion` | `WorkloadLifecycle` | every stage is satisfied | no remaining stage | unrelated workloads |
| the retired-failures total of a workload incarnation | `ObservationStore` (arbiter); written only by `retire_allocations`, hidden by the head's incarnation advance in the completion transaction, reclaimed by restart-history's `retire_workload_history` | the SVID failures of every retired allocation of the incarnation are counted once; a `Deleted` workload's visible total is `0` | the retire mutation that removes a row; the head's incarnation | `Running`, `Stable`, readiness, any restart or budget decision, the teardown stage set (no stage waits on it) |
| cgroup scope of a terminal allocation (D10 A) | `vm-reclamation` (removal), guest-network lease (holder) | a scope stands only while its lease is held on the production composition (V-12) | not a retirement input: the planner reads the lease only | retention, teardown stages, restart decisions |

### Changed assumptions

Each superseded clause is quoted verbatim from the operative ADR.

1. **ADR-0384, Consequences:** "Positive: no schema change to any row; no row deleted (D15). Negative: the scope rests on the allocation-id grammar (the same coupling as `current_alloc`); a row whose suffix does not parse is out of scope; terminal rows of deleted incarnations remain until #320." Under D7 deletion deletes every row of the workload; "no row deleted" and "terminal rows of deleted incarnations remain until #320" cease to hold when D7 lands. (ADR-0384 does not state that deletion completes while a terminal row holds a lease; what it states is the floor's rule, below.)
2. **ADR-0384, Decision (as amended by ADR-0414), superseded only by D8:** "A row belongs to the current incarnation iff its allocation index is at or above the floor; every reader that selects rows by workload id goes through one scoped accessor that applies that predicate. Completion raises the floor above every row of the deleted incarnation; the next create copies the head's floor." and ADR-0414: "`owns(row)` is `row.ordinal >= floor`. Completion raises the floor to one above the highest ordinal of the rows it reads, as today. ... after a redeclare ordinals continue from the floor, not from 1."
3. **ADR-0414, Consequences:** "Negative: an incarnation's rows remain after the incarnation ends (as today)." Under D7 they do not.
4. **ADR-0414, Alternatives, re-tested (`design.md` "Re-test an inherited deferral"):** "**Remove the old incarnation's rows at deletion and drop the floor.** Rejected here: it needs a row-removal operation and a teardown stage that this decision does not introduce, and this decision changes only the floor's unit." The rejection rested on the absence of a row-removal operation and a teardown stage; D4 and D7 introduce both, so the premise no longer holds. The same alternative is correct only with D5 = K (section 2a).
5. **ADR-0104, Status note (already operative since ADR-0411 to ADR-0413):** "the View no longer reserves identity." ADR-0418 therefore narrows nothing that is still operative. (ADR-0104 D3's "key presence means `WorkloadLifecycle` has issued that physical VM `AllocationId`" is the clause the note ended.)
6. **ADR-0385, Decision:** "emit `CompleteWorkloadDeletion` when every applicable stage is satisfied". Unchanged: D7 adds one stage to the set it ranges over.

### Gate G-1: retirement eligibility

- **Existing evidence:** ADR-0087, ADR-0079, `append_reclaim_actions` / `reclaimable_allocations`, `plan_reclamation` (`vm_reclamation.rs:164-191`: the table of 3.8). Path: exit observer or shim writes the terminal row, the `alloc_status` interest or the resync pass wakes `WorkloadLifecycle`, `reconcile` emits the action, `dispatch_single` executes it, all under one `workload/<id>` target held from admit through dispatch.
- **Owner:** `WorkloadLifecycle`; the store applies it.
- **Promise:** every named allocation is terminal, is neither the current allocation, the settled count basis nor a Job's natural-exit row, holds no lease. No scope test: a scope stands only while its lease is held (D10 A, V-12).
- **Affected state:** the existence of the named allocations' rows, and the retired-failures total of the rows' workload incarnation (increased by exactly the removed rows' failure counts, same mutation).
- **Failure projection:** store `Io`: `ShimError::Observation`, recomputed next evaluation; the fold rolls back with the removal, so a count is never lost or doubled. Duplicate: idempotent. Cancelled evaluation: nothing changed (atomic). Late success (probe tick, observer write): a no-op (D11, D5 = K). No host read is made, so no host-read failure can stop the workload's evaluation (restart, launch, finalise, teardown decisions are unaffected by retirement). Disconnect and restart: level-triggered, the plan is recomputed from rows.
- **Explicitly unaffected:** `Running`, `Stable`, readiness or liveness of any allocation; restart budget and decisions; the current allocation's row; the VIP release gate; SVID hold (row-independent).
- **Ordering:** after the terminal write and after the lease reclaim completes. It consumes the existing tick; no new timeout.
- **Counterexample (why not broader):** retiring a leased row orphans the lease (the reclaim reads rows); retiring a row whose scope stood with no lease would strand the scope for good (`plan_reclamation` ignores scope-only with no row), a state with no production producer (V-12; the exposure and its re-test trigger are in section 2b); retiring the predecessor while a `Pending` successor stands resets the restart budget when boot abandons that successor; retiring the current row regresses the next ordinal.
- **Evidence lane:** pure/unit (planner proptest, decision equivalence, named set subset of terminal rows), seeded `overdrive-sim` (crash, late probe, orphan key, blocker release), Quint conformance (incl. `SvidFailuresConserved`), the LWW harness on both adapters (retirement folds the count atomically, repeats fold nothing, `retired_svid_issue_failures` incarnation-selection and `retire_workload_history` reclaim cases). No kernel claim beyond the cited cgroup and lease behaviour, which is this repository's code, not kernel behaviour.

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
- **Promise:** at `Deleted` no allocation, occurrence, probe or SVID-status row of the workload exists, its visible retired-failures total is `0` (the completion's head transaction advances the incarnation, section 3.1b), and the workload's per-allocation reconciler state carries no key of a row it held (the completion tick prunes, section 3.4).
- **Affected state:** whether `CompleteWorkloadDeletion` is emitted.
- **Failure projection:** retire error: stage stays remaining, next evaluation retries. A leased or scoped row keeps the stage remaining until its holder releases; a holder that never releases pins deletion, as a stuck `Running` row pins `EndingAllocations`. **Proven (V-8, kernel 7.0.0-48):** a terminal row whose scope survived the stop has its scope removed by `vm-reclamation` and its lease released by the reclaim retry while the head stays `Deleting`; 17.7 s after the blocker cleared. Today's code completes the same delete in 245 ms and leaks the lease and scope for good. **Exposure of a holder that never releases:** deletion of that workload stays pinned and visible (`Remaining` lists the stage); today the same fault completes the delete and leaks silently. Pinned rows are bounded node-wide by the 16,384 admission cap because a Retiring lease still counts toward it. Whether a guest can cause a VMM that survives `cgroup.kill` (a task in an uninterruptible state under the VMM's scope) is not proven; the trigger is the same one that leaks the lease and scope today.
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
2. Unavailable or error: a store error retains the rows and retries; a hydrate error runs no tick; a persist error dispatches nothing.
3. Unrelated states: a leased old row stays, retires after the lease releases, and never blocks a newer eligible row; a Running predecessor under stop is untouched.
4. Late success: a probe tick after the terminal row and after retirement leaves no probe row and no event; an observer write over a retired Service row leaves no row (store-level case and a decorated-store case); a probe write for a held allocation is accepted.
5. Disconnect and restart: a crash after the View fsync and before the first row leaves an orphan key that the next evaluation prunes; a crash between retire and prune re-emits no stop for a live allocation; a plan emitted before the crash is recomputed.
6. Display: after `workload restart` of a Service that exhausted its budget, `restart_budget` no longer reports the retired row's exhausting claim (at HEAD the display stays "exhausted" after a successful restart); a Job's attempts table lists the retained rows with their ordinals (D9).
7. Feature disabled: a workload whose rows are all retained emits no `RetireAllocations`.
8. *Not used.* The withdrawn-intent branch has no production producer (V-5) and no scenario defends it.
9. Deletion: `workload delete` retires every row before the head is `Deleted`; a leased terminal row delays completion until the lease is reclaimed; a same-id redeploy starts at ordinal 1 with no rows (with D8).
10. Ordinal: after retiring every superseded row the next issued ordinal is the current's plus one.
11. **Delivery-order gate (D1).** After a crash loop of N restarts and the retirement of every superseded row, `describe` reads the termination count N exactly and the causes of the newest records from the termination-record family of restart-history. The scenario reads that family through restart-history's accessors, so it cannot compile or pass before the record slice has landed (section 12.1).

12. **SVID failures survive retirement (D12).** A crash loop whose allocations fail SVID issuance: after every superseded row is retired, `describe` reports `retired_svid_issue_failures` equal to the sum of the failures recorded for the retired allocations, plus the held rows' own counts equals everything recorded; a repeated or retried retirement (store error then success, duplicate action) counts nothing twice; a store error on the retire mutation changes neither the rows nor the total; `workload delete` leaves no visible total and a redeclared id reports `0`; a workload with no failure has no cell and `describe` prints no line.

## 6. Contract shape classification (effect isolation)

| Component | Shape | Universe | Assertion mechanism |
|---|---|---|---|
| retention planner, View prunes, stage predicate | pure-function | none | proptests over `(rows, leases, view)`; named set subset of terminal rows |
| `retire_allocations` | bounded-change | rows, occurrences, probe rows and SVID-status row of the named ids, plus the retired-failures cell of each removed row's workload, incarnation and node | LWW harness state delta on both adapters; no other allocation or cell changes; conservation of the failure sum |
| `retired_svid_issue_failures` | pure-function (read) | none | read-only port; no write method on it |
| `write_probe_result` | bounded-change | one probe row, only when the allocation row exists | harness case |
| `write_alloc_lifecycle` with `Supersede` | bounded-change | one row and its occurrence, only when the row exists | harness case |
| `Action::RetireAllocations` executor | bounded-change | one store call | store call recording |
| `retire_workload_history` (restart-history's method, one clause added) | bounded-change | the termination records, refusal tally cells and retired-failures cells of the workload below `below` | LWW harness case: a cell of an incarnation at or above `below` is untouched |

## 7. Reuse analysis

Reused: `append_reclaim_actions` and `reclaimable_allocations` (lease reclaim keeps running under a `Deleting` head); `current_alloc`, `last_ran_alloc`, `is_natural_exit`; `in_scope_alloc_rows`; the teardown stage machinery and `pace_teardown`; `HydrationContext.vm_host_state`, `GuestAttachmentView`; the `LocalObservationStore` single-transaction write pattern; ADR-0048 (no layout change); the LWW harness; the lease's own scope gate (`teardown_guest_network`). New only where nothing exists: one store operation (no delete exists), one `WriteBasis` parameter (the write route has no create/update distinction), one Action variant, one teardown stage, and for D12 one row family with its envelope, one read accessor and one wire field (no existing row type carries a per-workload occurrence total; the status row dies with its allocation); its reclamation reuses restart-history's `retire_workload_history` and incarnation visibility. Not new (D10 A: no new port or hydrated set): no reconciler, no retention constant, no listing flag. The D12 pattern is the existing sibling `WorkloadSvidIssueStatusRowV1` (same envelope, same `LogicalTimestamp::dominating`, same skip-on-undecodable accessor). Ruled out as the same root: `SvidLifecycle.retry`, `BackendDiscoveryBridge`. Different roots, section 11.

## 8. Formal protocol model

Subsystem `specs/quint/terminal-alloc-retirement/`. The design changes a concurrent, crash-sensitive, multi-owner protocol: retirement versus launch, stop, the exit observer, the probe runner, lease and scope release, deletion, and two reconcilers' Views.

**Execution model (assumption, in the spec README).** One atomic step of the owner is one `Evaluate(reconciler, target)`: hydrate, plan, persist the View, dispatch every action, awaited; the scheduler admits at most one evaluation per target string across reconcilers and holds it from admit through dispatch completion, so `workload-lifecycle` and `service-lifecycle` on one workload never overlap. Asynchronous and environment actions: a launch outcome, a workload exit, a probe tick's write after cancellation, scope removal by `vm-reclamation`, operator restart, delete, redeclare, boot; model-only: the exit observer's read and write as two actions and the crash between persist and dispatch. Fairness only on Overdrive's own actions (`Evaluate` through the resync pass); a bounded fault budget is stated in the README.

Invariants (conjunction `Safety`, one exhaustive check, ten): `LeaseSafety`, `DecisionPreserved`, `CurrentAlwaysHeld`, `OrdinalNeverRegresses`, `NoResurrection`, `ViewWithinHeld`, `DedupHeldWhileHydrated`, `DeletedHoldsNoRows` (also: a `Deleted` workload's visible retired-failures total is zero, the model's one atomic step for the completion's incarnation advance), `BoundedRows`, and `SvidFailuresConserved` (D12: held rows' failure counts plus the total equal everything recorded in the incarnation); liveness `rowsBoundedEventually`. Hazard variants, **one per decision**: D4/D11 `bugLateProbeCreatesRow`, D5 `bugSupersedeCreatesRow`, D3 `bugRetireIgnoresHolder`, D2 `bugRetireCountBasis`, D6 `bugPruneHydratedKey`, D7 `bugCompleteBeforeRetire`, D12 `bugRetireDropsFailureCount` (retirement removes the row without folding its count). The total's invisibility at deletion is a clause of D7's invariant (the completion advances the incarnation), not a decision of its own, so it has no hazard. D10 A removes a mechanism the model never carried: the model has no scope guard and no D10 rule to weaken, so D10 has no hazard. **D8 has no hazard of its own:** it removes a mechanism and keeping the floor is equally correct (section 2a), so the model has no D8 rule to weaken; every weakening that makes `OrdinalNeverRegresses` fail is another decision's (retiring the current row is D2's rule, a redeploy that sees the deleted incarnation's rows is D7's), and D7's hazard covers the dependency. `OrdinalNeverRegresses` stays in `Safety` and is exercised by `RedeployStartsAtOrdinalOne`. `bugRetireIgnoresHolder` is the planner ignoring the lease. Named runs on the conformance main, one per critical scenario: `CrashLoopRetiresSuperseded`, `LateProbeWriteDropped`, `LeaseHolderStaysThenRetires`, `CrashAfterPersistOrphanKeyPruned` (model-only), `LateObserverWriteDropped` (model-only), `ServiceViewPrunedAfterRetire`, `DeleteRetiresBeforeDeleted`, `DeleteWaitsForLease`, `RedeployStartsAtOrdinalOne`, `CountBasisRetained`, `RetireFoldsFailureCount` (scenario 12). Under the model's coupling (a scope is created together with its lease and the lease is released only once the scope is absent) "scope held, no lease" is unreachable; the coupling is assumption A5. Scenarios 2, 6, 7 of section 5 have no run (store or planner behaviour, or a display); 11 is a test over restart-history's accessors.

**Model-only actions.** `ObserverRead`/`ObserverWrite` model the two steps of one unit of work of the exit observer (`handle_exit_event` is private; no driving port can split it) and `CrashAfterPersist` models a crash between View persist and dispatch (the runtime has no such fault port). They remain in the safety, hazard and liveness mains, where they give D5 and the orphan-key rule their teeth, and are **excluded from the conformance main**; the two runs that need them run on `tar_main` and the conformance driver does not pin them. The D5 clause is conformance-tested at the store (`write_alloc_lifecycle` is a driving port of the store); the observer interleaving is DISTILL's decorated-store test; the orphan key is a seeded-simulation case with `Boot` after an evaluation whose dispatch is lost.

Action to driving-port mapping (conformance main): `EvaluateWL`/`EvaluateSL` run `run_convergence_tick(reconciler, target)`; `Boot` rebuilds the runtime over the same stores plus the boot reclamation pass (`quint_restart_generation.rs`); `LaunchOutcome` is the scripted start outcome of `SimDriver` at the `Driver` driven port; `WorkloadExit` is a `SimDriver` exit event delivered through `take_exit_receiver` to the production exit observer; `ProbeTick` is `ObservationStore::write_probe_result`; `ScopeRemoval` is the environment script of `SimVmHostState` (named arbiter); `SvidIssueFails(id)` is `run_convergence_tick("svid-lifecycle", <the workload's target>)` with the `Ca` driven port scripted to fail issuance (the failure is recorded by the production issue path, never written by the driver; the model's per-allocation choice maps to a workload tick because `SvidLifecycle` issues only for `Running` rows and a workload holds at most one, README assumption); `OperatorRestart`, `Delete`, `Redeclare` are the restart, delete and submit handlers as in `random-allocation-identity` section 3.7.

Pinned observable projection (model variable to production owner accessor):

| Model variable | Accessor |
|---|---|
| held rows, state class, ordinal | `ObservationStore::alloc_status_rows()` filtered to the workload |
| held probe rows (count per allocation) | `ObservationStore::list_probe_results_for_alloc(&AllocationId)` |
| SVID-status row presence and failure count of a held row (`fails`) | `ObservationStore::workload_svid_issue_status_row(&AllocationId)` (`issue_failures`) |
| retired-failures total (`tally`) | `ObservationStore::retired_svid_issue_failures(&WorkloadId, IncarnationId)` with the head's incarnation (section 3.1b) |
| occurrences presence | `ObservationStore::alloc_lifecycle_occurrences(&AllocationId)` |
| leases | `GuestAttachmentView::observe(&[AllocationId])` (`leases` map) |
| scopes | `VmHostState::observe().scopes` (existing); `SimVmHostState` is the named arbiter of this driven-port fact (the owner holds none), paired with the existing Tier-3 `vm_host_state_equivalence` case. The planner does not read it (D10 A); the variable models vm-reclamation's environment and the lease-release coupling |
| `WorkloadLifecycleView` keys | persisted View through `ViewStoreExt::bulk_load::<WorkloadLifecycleView>("workload-lifecycle")`: keys of `restart_counts`, `issued_generation`, `last_failure_seen_at`; never `reconcile`'s return value |
| `ServiceLifecycleView` keys | the same accessor for `service-lifecycle`: `observed`, `terminal_announced`, `.0` of the two run markers |
| head phase | `handlers::read_head` (`HeadRead.head.phase`) |
| ghosts (`retired`, all-rows set, flags, emission counters, `maxOrd`, `incStart`, `nextId`, observer read, `down`, `conf_step`, `rec` the total of failures recorded in the incarnation) | model-only, not projected. Retirement is observed through its postcondition on `alloc_status_rows()`, not through a recorded action |

Assumptions, each discharged by a validation item: A1 a probe write can follow the terminal row and the retirement (V-2: reachable by code, not observed); A2 the exit observer can write over a row after a retirement (V-4: reachable by code only for a natural exit racing a delete at HEAD, and for a store outage under restart-history R27; the model keeps the over-approximation); A3 evaluation of a target is serialised across reconcilers (V-1); A4 a lease is released once its scope is gone, under a `Deleting` head (V-8: Held); A5 a scope exists only while its lease is held on the production composition (V-12): with D10 A this is the sole reason a row whose scope stands is never retired. A6 (D12) an SVID issue failure is recorded only inside an awaited dispatch of the workload's target, for a `Running` row (V-3, Held); the model's failure count is bounded at one per allocation (`FMAX = 1`, a bound for the state space, not a product limit; the fold is count-independent). Out of the model: replicated merge (GH #337), kernel behaviour, run directories and clones (they pin no row), boot's reservation of a lease for a busy scope (V-12 item 4; a boot case the model does not exercise).

## 9. Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | one evaluation per target string at a time across reconcilers, held from admit through dispatch | contract-shaping (D2, D6) | **Held**: `ConvergenceScheduler.active_targets` and `in_flight` keyed by target alone, `drain_pending` excludes active targets, `record_completion` releases after dispatch |
| V-2 | a probe row can be written after the allocation's terminal row and after `stop_alloc` | not contract-shaping (premise grounding, D11) | **Reachable by code, not observed in 54 stops** (kernel 7.0.0-48, VM driver): the tick that won the sleep race runs to `timeout_seconds` (default 5) then writes; 0 late rows against a guest that answered at once; no wedged prober constructed, rate unmeasured. Kept |
| V-3 | every writer of an allocation-keyed row other than the exit observer, the probe runner and `vm-reclamation` runs inside an awaited dispatch of the workload target; `vm-reclamation` takes the same VM supervision slot as the stop arm | contract-shaping (D4, D5) | **Held**: `record_workload_svid_issue_failure` only from `dispatch_issue`; boot closers run before the loop; the workflow emit drain is inert; `ReclamationLease::try_acquire` (`reclamation.rs:431`) excludes the stop arm for the same allocation |
| V-4 | which exit events can follow a terminal write | not contract-shaping (premise grounding, D5) | **Traced.** At HEAD an operator stop or delete emits no `ExitEvent` (`vm_driver.rs:2157`, `:2725`, single send `:2750` after `cleanup_driver_artifacts` `:2730`), so the observer writes only for a natural exit. The overlap with a retirement needs the observer to stall inside one attempt longer than a terminal write plus a full evaluation; no guard orders them (the scope is already gone and the lease released when the event is sent). 0 of 54 stops (the stop path emits no event). Under restart-history R14/R27 as recorded the window is a store outage. **D5 = K ruled 2026-12-31 (section 2a)** |
| V-5 | an empty `ServiceLifecycle` listing with live View entries is unreachable | contract-shaping (D6) | **Held, with the trace.** `hydrate_service_lifecycle_actual` returns an empty listing only when `service_spec_from_intent` finds no spec (`service_lifecycle.rs:1011`). The intent body is deleted only by `complete_workload_deletion`, whose stages require no `Running`/`Pending`/`Draining` row, and `ServiceLifecycle` is not evaluated after `Deleted`. The `WorkloadLifecycle` branch for an absent intent that stops `Running` rows (`workload_lifecycle.rs:1076-1119`: "hard-delete, multi-node drain, crash-recovery surgery") has no production producer and no scenario defends it. A kind change of a declared id is a 409 (`decide_submit`) |
| V-6 | a consumer that point-reads a retired allocation's row degrades (no row, no tail) | not contract-shaping | open for DELIVER: `streaming.rs` `workload_event_from_terminal`, `list_and_route` `Lagged` |
| V-7 | `TeardownStage` is not persisted | contract-shaping (D7) | **Held**: `stage_satisfied` recomputes each tick |
| V-8 | a terminal row's lease is released while the head is `Deleting`, so `RetiringAllocations` completes | contract-shaping (D7) | **Held** (kernel 7.0.0-48, native metal, `spike/findings-p1-deletion-lease-reclaim.md`): 17.69 s after the blocker cleared (stop-only control 17.70 s). Today's code completes in 245 ms and leaks. Unmeasured: the unblocked path, a blocker other than a child cgroup, a VMM that survives `cgroup.kill` |
| V-10 | `complete_workload_deletion` reaches `Deleted` only after the stage in every order of hydration | not contract-shaping | covered by Quint `DeletedHoldsNoRows` |
| V-11 | the teardown stage must withhold completion and park no action | contract-shaping (D7) | **Held** (P-1) |
| V-12 | on the production composition every VM launch holds a guest-address lease from before its VMM until its scope is observed absent, so a terminal row without a lease has no scope | contract-shaping for D10 A (falsification would force a guard) | **Held (code reading at HEAD; DELIVER re-confirms at the then-HEAD):** the sole creator of a workload scope is `VmDriver` (`create_workload_scope`, one call site, `vm_driver.rs:1565`) and `VmDriver` is the only production `Driver`; `provision_and_inject_netns` assigns the lease before any VMM exists and fails closed with no guest-network owner (`action_shim/mod.rs:1468-1488`; `AppState.guest_pool` is not optional); `teardown_guest_network` releases only once `observe().scopes` lacks the id (`:1514-1544`, "the one site that releases a guest-address lease"); boot reclaims every non-busy scope before the loop and `reserve_busy_scope` reserves a lease for a busy one from the row's recorded address, and a busy scope implies a VMM ran after the address was recorded (`vm_reclamation_boot.rs:213-229`). The state "scope present, no lease" has no production producer. The re-test trigger is a new `Driver` that creates a scope |

## 10. Probes (P-1, P-2 and S-1 ran)

**Results.** P-1: WORKS, V-8 Held, PROMOTE D7. P-2: neither late writer observed in 54 stops; both reachable by code (probe write) or by a narrow race (observer, section 2a). S-1: measured the rejected scope reads (evidence in ADR-0416, not a decision input under D10 A). All on kernel 7.0.0-48, native metal. Raw evidence under `spike-scratch/terminal-alloc-retirement-s1/evidence/`, deleted when the implementation lands.

**Measurement proposed, not run (user decision, requires exclusive admission):** ordinary `workload delete` latency before and after retirement (two more `Immediate` evaluations, section 12.2). A latency distribution is a benchmark (`testing.md` "Classify external execution before writing it"), so it runs as `cargo xtask metal run --benchmark <family>` under exclusive admission, after DELIVER, against an approved methodology. No design contract depends on it; the section 12.2 budget claims "two evaluations" and no latency figure. Cheaper alternative: none that yields a latency; the unmeasured state is stated.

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
2. **Scenario 11 is the gate for the termination count and causes only.** It reads the record family through restart-history's accessors, so the acceptance test cannot compile or pass before that slice exists; the step that wires `Action::RetireAllocations` into the planner activates it first (RED until the records exist). It does not gate D12's count: the SVID failure count survives in the retired-failures total written by the same retire mutation (section 3.1b), independent of the record family. D12 does read the incarnation slice (the cell's key and the reclaim clause), which is already part of this gate; only the occurrence ring and the latest-failure snapshot are discarded.
2a. **The write basis lands before the first retirement (restart-history ruling 5).** Scenario 4's store-level case (a `Supersede` write over a retired row leaves no row) names `WriteBasis`, so it cannot compile before the basis exists; the step that adds `WriteBasis` and its callers precedes the step that wires the retire action, and the roadmap states that order.
3. **No production-code gate**, and the one considered is rejected: a store precondition "a record is held for the named row" would block the retirement of a lease-pinned old row whose record has aged out of the newest-10 window, a violation.
This design does not wait for any ruling in R14 to R28 for D1 or D2 (section 2a).

### 12.2 Hot path and validation budgets (before and after)

Per `WorkloadLifecycle` evaluation, code at HEAD: hydration is a **node-wide** `alloc_status_rows()` scan and decode (`observation_backend.rs`, one pass over every row of every workload on the node), filtered to the workload; the resync pass runs one evaluation per managed workload W every 30 s, so one pass decodes W x R_node rows.
- **Before retirement:** R_node is every allocation ever issued on the node that still has a row; it grows by one per restart cycle forever.
- **After retirement:** R_node is at most the retained rows (about six per workload: current, settled basis, at most one Job natural-exit row, the non-terminal rows) plus pinned rows, and pinned rows are at most 16,384 node-wide (one per counted lease).
- **Added by this design:** the planner pass over one workload's rows (about six), with no host read (D10 A); one redb write transaction (one fsync) per retirement, i.e. per restart cycle, paced by the restart backoff (at least 1 s); **one follow-up evaluation per retirement**: the retire tick is non-`Noop`, so the runtime re-enqueues the target `Immediate`; that evaluation re-hydrates (one more node-wide `alloc_status` scan), prunes the View keys of the retired ids and persists the changed View (one more View fsync) and emits nothing; `write_probe_result` gains one `alloc_status` point read inside its existing write transaction (per probe tick per allocation, no extra fsync). `ServiceLifecycle` hydration shrinks (one `list_probe_results_for_alloc` per retained row). **D12 adds, inside the retire transaction that already exists and with no extra fsync:** per named id one point read of the status row (the removal returns it) and, only when a status row held a failure, one read and one write of the workload's cell (a few hundred bytes, at most one cell per workload and node); `workload describe` adds one cell-range read per request (a prefix range over `(workload, incarnation)`, cost proportional to the nodes holding a cell, one on a single node); `CompleteWorkloadDeletion` adds nothing (the cells are reclaimed by restart-history's existing `retire_workload_history` mutation, which gains one range delete and commits nothing when no cell qualifies). Retirement of N rows in one tick costs one fsync, as before.
- **Ordinary delete latency:** two more evaluations than HEAD (the retiring one and the completing one), each `Immediate`; each costs one node-wide scan, one View fsync and (the first) one retire fsync. No timer is involved on the unblocked path. Unmeasured (section 10); no budget claim beyond "two evaluations".
- A per-workload read in place of the node-wide scan would remove the W x R_node factor; it is not part of #320 and is not requested.
- **Validation:** the Quint subsystem has 20 checks (nine TLC: the safety check, the liveness check and seven hazards; eleven evaluator runs); recorded serial time 343.9 s (5.7 minutes), wall clock 145.0 s; `tar-safety` is the longest at 145.0 s (peak 2,232 MiB, above the 2 GiB default heap, so `checks.toml` declares `heap_mb = 4096` and `workers = 4` for it; inside its 900 s timeout, `ci = false`); every `ci = true` check is under 20 s (ceilings: 120 s per CI check, 12 minutes). The recorded summary carries times, not distinct-state counts, so a state-count ceiling is not stated: the time ceilings are the budget.

### 12.3 Check status

**Recorded on the metal host (native substrate), run `363257-1798759318.449`; `cargo xtask quint verify-evidence` passes.** 20 of 20 checks met their `expect`: `tar-safety` holds (ten invariants, 145.0 s), `tar-live-rows-bounded-eventually` holds (26.0 s), seven hazard checks produce a violation (one per decision D2, D3, D4/D11, D5, D6, D7, D12; 17.7 to 19.2 s each), eleven evaluator runs hold (3.9 to 4.4 s). The D12 hazard's counterexample (nine states): an allocation runs, an SVID failure is recorded, the workload is deleted, the row ends and its lease is reclaimed, and the retirement removes the row without folding its count, so held counts plus total no longer equal what was recorded. One counterexample against an earlier form of the design (ADR-0417 rule (c), a `Pending` successor as the count basis) shaped the current rule; `bugRetireCountBasis` reproduces it. No counterexample against the current design is open. Evidence: `specs/quint/terminal-alloc-retirement/evidence/`.

## 13. Handoff to DISTILL

Pinned: sections 3 and 8. DISTILL authors the conformance driver (`quint-connect`, `#[quint_test]` per conformance named run, `#[quint_run]`; the two model-only runs are not pinned), the LWW-harness retirement, atomicity, fold (conservation, idempotence, rollback), conditional-write and incarnation-selection cases for both adapters, the `RetiredSvidIssueFailuresRow` golden-bytes fixture, the planner and prune proptests including decision equivalence and the subset-of-terminal property, the teardown-stage proptest, the `retire_workload_history` case for the retired-failures family, the `describe` and OpenAPI cases for `retired_svid_issue_failures`, scenarios 11 and 12, and the seeded `overdrive-sim` invariants (`assert_always!` no resurrection, deleted workload holds no row, no stop re-emission for a live allocation; `assert_eventually!` rows bounded by retained plus blockers). End to end through `overdrive serve`, `overdrive deploy`, repeated `workload restart`, `workload delete`, redeploy is the production-path proof. No external integrations. **Contract-shaping validation items: none open** (V-1, V-3, V-5, V-7, V-8, V-11, V-12 Held; V-2, V-4, V-6, V-10 are not contract-shaping). D1 to D12 are approved (2026-12-31) and the D12 contract is pinned (section 3.1b). **DISTILL starts after an independent design review round on this revision raises no open finding** (four lenses, `design.md` "Every DESIGN review round runs four reviewers"; the incarnation-keyed D12 cell has not been through one).
