# Feature delta: restart history across replacement

Wave: DESIGN, propose mode. Status: **PROPOSED, nothing accepted.** Decisions D1 to D7 await user approval (`.claude/rules/design.md`). The model check (§ Formal protocol model) and validation item V-1 have not run: the design is not ready for independent review until they do. Code anchors are read at HEAD `6d207ae52`; names are the stable anchor. Builds on `docs/feature/random-allocation-identity/feature-delta.md` (ACCEPTED, mid-DELIVER; none of its decisions is changed) and interacts with `docs/feature/terminal-alloc-retirement/feature-delta.md` (PROPOSED; § Interaction).

ADRs (one decision each): ADR-0427 (D1), ADR-0428 (D2), ADR-0430 (D3), ADR-0431 (D4), ADR-0432 (D5), ADR-0429 (D7, independent). D6 is a requirement reading with no ADR unless the user rules otherwise. On approval ADR-0078 receives a dated supersession note for the parts ADR-0432 supersedes.

## Wave: DESIGN / [REF] Requirements

R1 every termination of an allocation of an incarnation is observable (crash, probe kill, operator restart, platform reclamation, rejected or failed launch, launch abandoned by a control-plane crash), none hidden, filtered or uncounted. R2 `describe` shows the current incarnation's restart count and termination history (cause, exit code or signal, timestamps, stderr tail where the driver gives one) to an approved bound, the count exact beyond it. R3 the history survives terminal-alloc-retirement, control-plane restart and a crash at any point of the restart path, with no loss, duplicate or double count. R4 correct under whole-row last-write-wins and under gossip: no shape a concurrent merge can silently discard. R5 fixed per-incarnation storage; crash-loop growth bounded without losing the count or the how-often signal. R6 explicit incarnation semantics (reset at delete-and-redeploy; fate at deletion). R7 guest-controlled text bounded and rendered safely. R8 production-drivable through `overdrive serve` and `overdrive deploy`.

No requirement is contradictory. R1's wording "rejected launches" has one reading that needs a user ruling (D6).

## Wave: DESIGN / [REF] Premise (ground it)

Production path: `overdrive serve`, `overdrive deploy <SPEC>`, the allocation reaches `Running`, it ends (crash through the exit observer, probe kill and operator stop through `StopAllocation`, platform reclamation through `ReclaimAllocation`, driver rejection and fail-closed paths in the `StartAllocation` and `RestartAllocation` arms, boot `close_lost_launches` for a `Pending` row), `WorkloadLifecycle` emits `RestartAllocation` or `StartAllocation` with the next ordinal, and the shim writes the successor's rows.

Read at HEAD:

- Every terminal row reaches the store through `ObservationStore::write_alloc_lifecycle`, the documented sole authoring route (`ObservationWrite` has no allocation variant; both adapters `unreachable!` on the generic path). Non-test callers: `record_pending_launch`, `end_launch`, the three `fail_closed_*` helpers, the `FinalizeFailed`, `StartAllocation`, `RestartAllocation` and `StopAllocation` arms (`action_shim/mod.rs`), `action_shim/reclamation.rs`, `vm_reclamation_boot.rs` `close_lost_launches`, and `worker/exit_observer.rs` `handle_exit_event`.
- `write_alloc_lifecycle` already installs the last-write-wins row and appends an immutable occurrence in one atomic mutation, evicting beyond 64 per allocation. The occurrence is keyed by allocation, has a `LogicalTimestamp` and no `stderr_tail`, and is deleted with the allocation by retirement.
- `AllocStatusRow.last_terminated` and `restart_count` derive only from the superseded row at the same key (`CrashFacts::advance`). Allocation ids are never reused (ADR-0411), so a restart writes a new key with no prior row and the fields are never populated: `describe` shows `Restarts 0` and no `last terminated:` after a crash. No reconciler reads either field.
- A launch refused by the guest-network pool writes no row and charges nothing (ADR-0338, accepted).
- Wall clock: the shim has `tick.now_unix`; reclamation has an injected `clock`; the exit observer holds an injected `clock` only in its retry wrapper and passes none to `handle_exit_event`; `close_lost_launches` reads none (`state.clock` exists unused). VM crash rows carry `stderr_tail: None` (the VM exit watcher sets it so); that is a separate open problem and this design shows whatever the row holds.

The state is reachable in a real deploy (crash a deployed workload, then `describe`); no `Sim*`-only state is involved. Prior art: ADR-0078's research (bounded record plus scalar; Nomad's ring is per node and non-gossiped; a last-N blob in a merged row is disqualified; a bounded append-only table with eviction by the row's own writer is approved).

### Inherited deferral re-tested

ADR-0078 Alt-C rejected an append-only crash table "on cost and sequencing, not correctness", because "two additive fields close the gap with zero new primitives", and D7 item 1 set a revisit trigger. The premise is broken by ADR-0105 and ADR-0411 (the fields have no producer). The trigger is met by R2. The table is therefore taken, in the bounded form the research approved, as ADR-0427.

## Wave: DESIGN / [REF] Decisions (proposed)

The recommended option of every decision below has no requirement violation; the alternatives' violations are in each ADR. Build cost is stated there and decided nothing. D2's recommendation is conditional on V-1.

| Id | Decision | ADR |
|---|---|---|
| D1 | One immutable termination record per ended allocation, keyed (workload, ordinal), appended by the same store mutation that writes the allocation's first terminal row; the row gains `ended_at` | 0427 |
| D2 | Terminations of the incarnation are counted from the ordinals on read; nothing stored | 0428 |
| D3 | Keep the newest N records (proposed 10) and cap each record's `detail` and `stderr_tail` (proposed 4096 bytes each) | 0430 |
| D4 | History is per incarnation; a new teardown stage retires the records at workload deletion | 0431 |
| D5 | `AllocStatusRow` drops `last_terminated` and `restart_count`; one envelope version bump | 0432 |
| D6 | Reading of R1: the history covers every ended allocation; a placement refused at guest-network admission creates no allocation and is not in it (ADR-0338 stands) | none |
| D7 | The CLI neutralises control characters in workload- and driver-authored text where it renders it | 0429 |

### D1 to D5 in one view

Option set for where the history lives and how it is written, each against R1 to R8 (full text in ADR-0427): inherit two row fields at the first row of the replacement violates R1, R2, R4; derive at read from rows and occurrences violates R3 and exact count; one mutable per-workload row with counter and last N violates R4 and R3; records written by a separate call after the row violates R1 and R3; re-key the occurrence table violates R2, R3. Only immutable per-termination records appended in the row's own mutation have none. Count (ADR-0428): counter row violates R3, R4; stored sequence number violates R4; count of retained records violates R2 or R5; EventSeries run rows violate R4; derivation from ordinals has none given V-1. Retention (ADR-0430): EventSeries collapse violates R4; unbounded violates R5; last-1 violates R2; last-N immutable has none. Incarnation (ADR-0431): keep across redeploy violates R2 exactness and R6; leave at deletion violates R5 and R6; retire at deletion has none. Row fields (ADR-0432): keep both violates R2 (two sources, one a literal zero); remove has none.

### D6: a request for a ruling, not a recommendation to exclude

R1 says every termination of an allocation. ADR-0338 (accepted) decides that a placement the guest-network pool refuses writes no allocation row and charges no restart attempt, because it is a capacity race and no allocation exists. Options for the user:

| Option | What it does | Requirement violations | Build cost |
|---|---|---|---|
| X1 | Write a charged `Failed` row for a refusal, so it is a termination | Reverses ADR-0338: a persistently full node exhausts the budget and finalises `BackoffExhausted` for a sound spec (a reachable failure); the count's denseness is unaffected | reverse an accepted ADR, new reason use, flip acceptances |
| X2 | Record each refusal as its own non-allocation record beside the history, uncounted by ordinals | None against R1 read widely; adds a second record family, its bound and its retirement | a second family, a second bound, ADR-0338 amended in its consequences |
| X3 | An allocation that never existed has no termination; the refusal stays a log event | None under the reading "every allocation that existed"; violates R1 under the reading "every refused or ended launch" | none |

The design assumes X3, because R1's subject is "an allocation" and ADR-0338 records that nothing depends on a refusal's occurrence. This is the user's reading to confirm: if R1 includes refused placements, X2 is the option without violations and D6 becomes a decision with an ADR. Not filed, not deferred: it is scope the user rules on.

### D7

Unchanged in decision from the earlier proposal; its sink list now names the termination-history renderer in place of the `last terminated:` block (ADR-0429). Violations of not doing it: R7. Cost: one function and one render acceptance.

## Wave: DESIGN / [REF] Interface contracts

### 3.1 `overdrive-core`: records, row, accessor

Constants (`overdrive-core`, observation module): `TERMINATION_RECORDS_PER_WORKLOAD: usize = 10`; `TERMINATION_TEXT_MAX_BYTES: usize = 4096`. Both are proposed values for the user's approval.

`TerminationRecordV1` (public payload; `pub type TerminationRecord = TerminationRecordV1`; envelope `TerminationRecordEnvelope::V1` per ADR-0048, not re-exported from the crate root; archive and decode through `archive_for_store` and `from_store_bytes`):

| Field | Type | Meaning |
|---|---|---|
| `workload_id` | `WorkloadId` | owner; part of the key |
| `ordinal` | `AllocationOrdinal` | the ended allocation's ordinal; part of the key; not on the wire |
| `alloc_id` | `AllocationId` | the ended allocation |
| `node_id` | `NodeId` | the row's node |
| `state` | `AllocState` | `Failed` or `Terminated` only |
| `reason` | `Option<TransitionReason>` | the row's typed cause, verbatim |
| `detail` | `Option<String>` | the row's `detail`, end-kept, at most `TERMINATION_TEXT_MAX_BYTES` |
| `terminal` | `Option<TerminalCondition>` | the row's terminal claim at the first terminal write |
| `stderr_tail` | `Option<String>` | the row's `stderr_tail`, end-kept, at most `TERMINATION_TEXT_MAX_BYTES` |
| `text_truncated` | `bool` | true iff `detail` or `stderr_tail` was shortened |
| `started_at` | `Option<UnixInstant>` | the row's `started_at`; `None` when the allocation never reached `Running` |
| `ended_at` | `UnixInstant` | the row's `ended_at` |

`TerminationRecord::from_ended_row(row: &AllocStatusRow) -> Result<TerminationRecord, TerminationRecordError>`: pure, return-only. Precondition: `row.state.is_terminal()`. Postcondition: the fields above, text shortened as stated. Error: `NotTerminal`, `MissingEndTime`.

`AllocStatusRow` (ADR-0432): removes `last_terminated: Option<LastTerminated>` and `restart_count: u32`; adds `ended_at: Option<UnixInstant>`. One `AllocStatusRowEnvelope` version bump per ADR-0048's procedure; the previous version converts with `ended_at = None`. `LastTerminated`, `CrashFacts` and the snapshot constructor are deleted. `AllocState::is_terminal` stays.

`ObservationStore` gains two methods (required, no default; every implementer is touched, about twenty):

- `async fn workload_terminations(&self, workload_id: &WorkloadId) -> Result<Vec<TerminationRecord>, ObservationStoreError>`. Read-only. Returns the workload's retained records ordered by ordinal ascending, at most `TERMINATION_RECORDS_PER_WORKLOAD`. A workload with none returns an empty vector. An undecodable record is skipped with one `observation.row.skipped` warning (the asymmetry of ADR-0048: observation rows skip). It is also the read the deletion stage hydrates from.
- `async fn retire_workload_terminations(&self, workload_id: &WorkloadId) -> Result<(), ObservationStoreError>`. Deletes every record of the workload in one mutation. Idempotent: no record is `Ok(())`. Emits no subscription event.

`write_alloc_lifecycle` contract, extended (signature unchanged), in one atomic mutation with the row and its occurrence:

- Postcondition, newly-terminal write (`current.state.is_terminal()` and the superseded row is absent, non-terminal or unreadable, and the write dominates): exactly one record `TerminationRecord::from_ended_row(&current)` is present at key `(workload, ordinal)` afterward. If a record already exists at that key it is left unchanged. Then, if the workload holds more than `TERMINATION_RECORDS_PER_WORKLOAD` records, the lowest ordinals beyond the bound are deleted.
- A terminal-to-terminal write, a non-terminal write and a non-dominating write leave the record set unchanged.
- Precondition on the row: `ended_at.is_some()` iff `state.is_terminal()` for a write that appends a record; a non-terminal row never carries `ended_at`. A violation returns `ObservationStoreError::EndTimeMismatch { alloc_id }` and writes nothing. A terminal-to-terminal write forwards the stored row's `ended_at` and is not subject to the first clause.
- Invariant: no terminal row of an allocation exists in the store without its record in the same committed state, except after retirement of the workload's records (ADR-0431) or eviction beyond the bound (ADR-0430).

Writers: every terminal writer supplies `ended_at` from its injected clock: the shim arms from `tick.now_unix`, reclamation from its `clock`, `handle_exit_event` from the `clock` its caller already holds (the clock is threaded to it), `close_lost_launches` from `state.clock`. `build_alloc_status_row` takes `ended_at` as a required argument beside `started_at`; `FinalizeFailed` and every terminal-to-terminal writer forward the prior row's value. The exit observer, `close_lost_launches` and the launch-ending helpers write `ended_at` and nothing else new; no other field of any row changes.

### 3.2 `overdrive-core`: the count

`IncarnationTerminations` (pure, return-only; no store access):

- `terminations(first_ordinal: AllocationOrdinal, current: Option<&AllocStatusRow>) -> u32`: `0` for `None`; else `(current.ordinal - first_ordinal) + u32::from(current.state.is_terminal())`, saturating.
- `restarts(first_ordinal, current) -> u32`: `terminations` minus one when `current` is terminal, never below zero.

`first_ordinal` is `max(floor, 1)` for the head's `alloc_floor` (random-allocation-identity § 3.3); `current` is the in-scope row of the highest ordinal. Precondition (V-1): ordinals of the incarnation are dense from `first_ordinal` and every row below `current` is terminal. Behaviour when the precondition does not hold is not specified; it is what the model check and V-1 exclude.

### 3.3 Wire and CLI (`overdrive-control-plane/src/api.rs`, `overdrive-cli`)

`AllocStatusResponse` gains `terminations: TerminationHistoryBody` (serde default, always present):

- `count: u32` terminations of the current incarnation; `restarts: u32`.
- `retained: Vec<TerminationRecordBody>` oldest first, at most `TERMINATION_RECORDS_PER_WORKLOAD`, each: `alloc_id`, `state` (`AllocStateWire`), `reason`, `detail`, `terminal`, `stderr_tail`, `text_truncated`, `started_at`, `ended_at`. The ordinal is not on the wire (random-allocation-identity ruled it off).

`AllocStatusRowBody` drops `restart_count` and `last_terminated`; `LastTerminatedBody` is deleted; `api/openapi.yaml` is regenerated. The handler computes `terminations` from the head floor, the in-scope rows it already reads, and `workload_terminations`. A Job and a Service both carry it. `restart_budget` (the reconciler's attempt budget, a different quantity, ADR-0078 D3) is unchanged.

`overdrive workload describe`: a summary line states `Restarts` and `Terminations`; a block `Termination history` lists the retained entries newest first, each with end time, state, reason text, exit code or signal when the reason carries one, `detail` when present, and the `stderr_tail` lines, with a note `(showing K of N)` when `count` exceeds `retained.len()` and a marker on a truncated entry. The per-row `Restarts` column and the `last terminated:` block are removed. All entry text is rendered through ADR-0429's neutraliser (D7). Exact layout is the crafter's.

### 3.4 Deletion stage (`overdrive-core` `aggregate/lineage.rs`, `overdrive-reconcilers`)

`TeardownStage::RetiringTerminationHistory`, last in `DECIDED_STAGES`. `DeletionFacts` gains `terminations_held: bool`, observed from `workload_terminations` through the `ObservationStore` already in `HydrationContext`. `stage_satisfied` is `!terminations_held`. While it remains and every earlier stage is satisfied, `plan_teardown` emits `Action::RetireTerminationHistory { workload_id, correlation }`, paced like the other stage actions. The shim executor calls `retire_workload_terminations`; a store error returns `ShimError` and the paced retry re-emits. `Action::CompleteWorkloadDeletion` is emitted only when no stage remains. The stage is recomputed from observation each tick, never persisted.

### 3.5 Reuse analysis and contract shapes (§ effect isolation)

| Component | Existing alternative | Verdict | Contract shape, universe, assertion |
|---|---|---|---|
| termination record family | `alloc_lifecycle_occurrences` (alloc-keyed, 64, no wall time or stderr, retired with the alloc) | new family, no existing alternative: wrong key, bound and lifetime | bounded-change inside `write_alloc_lifecycle`: universe = {alloc row, its occurrence, the workload's record set}; store conformance asserts the record-set delta of each write is one of {none, add one, add one and evict oldest} |
| `write_alloc_lifecycle` | itself | extend | bounded-change, as above; adapter equivalence test drives both adapters through one sequence |
| `TerminationRecord::from_ended_row`, `IncarnationTerminations` | none | new | pure-function; proptest over rows and ordinals |
| `AllocStatusRow`, `build_alloc_status_row` | itself | extend: remove two fields, add `ended_at` | pure-function (builder); shim acceptance asserts every other field is as before |
| `workload_terminations` | `alloc_status_rows`, `alloc_lifecycle_occurrences` | new read accessor, read-only | pure read; no write method on the read path |
| `retire_workload_terminations`, teardown stage and action | `plan_teardown` stages, `CompleteWorkloadDeletion` | extend | bounded-change: the workload's record set only; idempotent |
| `describe` handler and renderer | `in_scope_alloc_rows`, `render_last_terminated_detail` | reuse the scope read; replace the renderer | pure-function (render) |
| neutraliser (ADR-0429) | none | new, CLI crate | pure-function |
| restart budget (`restart_counts`) | n/a | untouched | single restart authority stays in `WorkloadLifecycle` (ADR-0087) |

C4, component level of the changed subsystem:

```mermaid
C4Component
  title Termination history: writers, store and readers
  Container_Boundary(cp, "overdrive serve") {
    Component(writers, "Terminal writers", "shim arms, exit observer, reclamation, boot closer", "End allocations through the sole write route")
    Component(store, "ObservationStore", "write_alloc_lifecycle", "Writes row, occurrence and termination record in one mutation")
    Component(plan, "WorkloadLifecycle", "reconciler", "Issues ordinals; retires history at deletion")
    Component(api, "alloc status handler", "HTTP", "Counts from ordinals and reads retained records")
  }
  Container(cli, "overdrive CLI", "workload describe", "Renders history through the neutraliser")
  Rel(writers, store, "ends allocations through")
  Rel(plan, store, "retires termination history in")
  Rel(api, store, "reads records and rows from")
  Rel(cli, api, "requests allocation status from")
```

### 3.6 Pinned conformance projection

The model's variables project from: allocation rows from `alloc_status_rows()` (state class); retained records from `workload_terminations(workload)`; the floor from `read_head`'s `alloc_floor`; the derived count from the handler's pure `IncarnationTerminations` over those. The Quint driver drives the store through `write_alloc_lifecycle`, `retire_workload_terminations` and the teardown planner through their production entry points; no `Sim*` adapter feeds a projected variable.

## Wave: DESIGN / [REF] Observable behaviour (acceptance criteria)

- After a crash and the replacement reaching `Running`, `describe` shows `Restarts` one higher and a history entry for the crash with its reason, exit code or signal, end time and stderr tail where the driver gave one.
- Three crashes give `Restarts 3`, `Terminations 3` and three entries. After more than ten, `Terminations` is the exact count, ten entries show, and the note names the shortfall.
- A launch rejected by the driver, a provision failure, a fail-closed install and a launch abandoned at boot each add one entry and one termination; a failed first launch followed by a successful retry shows `Restarts 1` and the rejection in the history.
- Operator `workload restart`, a probe kill, platform reclamation and an operator stop each add one entry. A job that completes adds one.
- A terminal-to-terminal re-stamp adds no entry. Two terminal writers racing to end one allocation leave exactly one entry.
- The count and entries survive retirement of every old allocation row, a control-plane restart and a crash at any point of the restart path.
- After `workload delete` and redeploy, `Restarts` and `Terminations` are 0 and the history is empty; after deletion completes the workload holds no record.
- Text in an entry is capped and flagged; with D7, no control character other than tab reaches the terminal from entry text.
- A placement refused at admission adds no entry and does not change the count (D6, X3).

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| allocation terminal row | the ending writer through the store | the allocation has ended | the writer's own cause | none new |
| termination record | `write_alloc_lifecycle` | this allocation's first end is recorded | the row and its prior | allocation state, restart budget |
| workload deletion completion | `WorkloadLifecycle` teardown | the workload holds no state | the stage set | existing stage meanings |

### Gate G-1: `RetiringTerminationHistory`

- **Existing evidence:** ADR-0383 and ADR-0384 (deletion completes when no stage remains); `plan_teardown` and `stage_satisfied` (`overdrive-reconcilers/src/workload_lifecycle.rs`), `Action::CompleteWorkloadDeletion` to `complete_workload_deletion::dispatch` in the shim.
- **Owner:** the `WorkloadLifecycle` teardown planner.
- **Promise:** when `CompleteWorkloadDeletion` is emitted, the workload holds no termination record.
- **Affected state:** deletion completion only.
- **Failure projection:** a store error is a `ShimError` and a paced re-emission; a duplicate action is idempotent; a cancelled action is re-decided next tick; a disconnect leaves the stage remaining and it is re-decided from observation after restart. A record that a late terminal write adds is impossible: the stage runs only after `EndingAllocations` is satisfied and every later write of an ended allocation is terminal-to-terminal.
- **Explicitly unaffected:** allocation states, restart budget, `describe` of a live workload, address release, volume erase, service purge.
- **Ordering:** after every existing stage, before completion; consumes the existing teardown pacing schedule, no new deadline.
- **Counterexample:** retire before `EndingAllocations` is satisfied: a running allocation ends afterwards and its record outlives deletion, then appears in the redeclared workload's history.
- **Evidence lane:** Quint model and a seeded `overdrive-sim` invariant over the teardown trajectory; a store conformance test for idempotent retirement; no kernel behaviour is claimed.

Required boundary scenarios: gate available (stage satisfied, completion follows); store unavailable (typed error, paced retry, deletion does not complete); unrelated states (allocation states and budget unchanged); late terminal write (cannot add a record after retirement); control-plane restart mid-stage (re-decided); feature absent (no record family: the pre-feature path is unchanged only before D1 lands, the stage is the last to land).

## Wave: DESIGN / [REF] Formal protocol model

Required: this design adds a multi-writer, crash-sensitive write rule (many writers can end one allocation concurrently; a record must appear exactly once per ended allocation, atomically with its row) and a deletion stage, and its count relies on the mint and fence of another protocol. **Dispatch request for `quint-modeler`** (not modelled in this pass; checks unrun; decision ids D1 to D4):

- Directory `specs/quint/termination-history/`: specs, `checks.toml`, `hazard/`, `evidence/`, `README.md`. It imports the mint and fence rules of `specs/quint/random-allocation-identity/` or restates them at the same abstraction.
- Execution model (README assumption): one atomic step of the store is one `write_alloc_lifecycle` mutation (row, occurrence, record, eviction); one evaluation of `WorkloadLifecycle` mints at most one ordinal and issues one launch; a launch completes asynchronously into a Pending, Running, Failed or Terminated row; the environment may crash after the ordinal is issued and before the first row, after the first row, and between any two store mutations; boot ends Pending rows and reclaims non-terminal ones.
- Actions: `Evaluate`, `WriteFirstRow` (Pending or direct terminal), `Run`, `EndBy(source)` for source in {exit observer, stop, probe kill, reclaim, boot launch closer, driver rejection, fail-closed}, `Restamp` (terminal-to-terminal), `CrashAndBoot`, `DeleteBegin`, `RetireHistory`, `DeleteComplete`, `Redeclare`. Writers race: `EndBy` may be enabled for two sources on one allocation.
- Invariants: `ExactCount` (the derived count equals a ghost tally of ended allocations of the incarnation); `NoHiddenTermination` (every ended allocation is in the retained set or older than the retained window and counted); `WindowIsNewest` (retained records are the newest min(N, count)); `Bounded` (retained at most N); `OneRecordPerAllocation`; `RecordIffEnded` (a terminal row exists only with its record, outside retirement and eviction); `DenseOrdinals` and `LowerAllocationsEnded` (the preconditions of D2); `IncarnationScoped` (after `Deleted` no record exists and after `Redeclare` the count is 0). Liveness: a deletion eventually completes, given fair Overdrive actions only (ticks, retire, store); no fairness on guests or operators.
- Hazard variants, one per decision: D1 `bugRecordInSeparateStep` (crash between row and record breaks `RecordIffEnded`); D2 `bugCountFromRetained` and a mint that skips an ordinal (break `ExactCount`); D3 `bugNoEviction` (breaks `Bounded`); D4 `bugCompleteBeforeRetire` (breaks `IncarnationScoped`); D6 `bugRefusalWritesRow` expected to break the ADR-0338 invariant `I_CAPACITY_WAIT_NEVER_EXHAUSTS` only if the user rules X1.
- Named runs (each a `[[check]]`, `backend = "evaluator"`, `expect = "holds"`): `CrashLoopBeyondWindowKeepsCount`, `FailedLaunchThenRetryCounted`, `BootAbandonedLaunchRecorded`, `OperatorRestartRecorded`, `PlatformReclamationRecorded`, `RestampAddsNoRecord`, `RaceExitVsStopOneRecord`, `CrashBeforeFirstRowNoPhantom`, `DeleteRedeployResetsHistory`, `ProbeKillRecorded`; plus one exhaustive safety check on the main module.
- Assumptions to discharge: the store mutation is atomic (redb transaction, Tier-3 real-store test of a crash between statements is not needed: one transaction); sole write route (V-2, held); a terminal writer has a wall clock (V-3, held).
- Cost budget: one spec, ten evaluator runs, one exhaustive check, four to five hazards, all `ci = true`, expected under two minutes each.

## Wave: DESIGN / [REF] Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | The allocations of an incarnation are ordinals `first_ordinal` to current without gaps, and every one below the current has ended, on every production path (fresh placement after an operator stop, restart, platform reclamation, generation replacement, a `Suspended` or `Draining` row, a refused placement that issued an ordinal, a retry after a crash before the first row) | **contract-shaping (D2)**: falsified, D2 and ADR-0428 return to the user | **Open. The user runs this before approval**: read the mint and fence in `workload_lifecycle.rs` (`start_decision`, `current_alloc`, the candidate rules) against `AllocState::Suspended` and `Draining`, then the model check of § Formal protocol model with the `DenseOrdinals` and `LowerAllocationsEnded` invariants |
| V-2 | Every terminal row passes through `write_alloc_lifecycle` | contract-shaping (D1) | **Held**: type-level absence of an allocation write variant, `unreachable!` arms in both adapters, 12 non-test callers listed in § Premise |
| V-3 | Every terminal writer can obtain a wall-clock `UnixInstant` | contract-shaping (D1, the `ended_at` row field) | **Held**: shim `tick.now_unix`; reclamation `clock.unix_now()`; exit observer holds the injected clock in its retry wrapper; boot closer `state.clock`. Threading the clock into `handle_exit_event` and `close_lost_launches` is internal structure |
| V-4 | An allocation left `Running` by `Withdrawn` or `FailStopped` activation is ended later by a terminal write (stop, exit observer, boot reclamation) | not contract-shaping | **Held in part**: a stop or restart supersedes through `StopAllocation`; a VMM exit writes through the exit observer; at boot `ReclaimAllocation` ends a non-terminal row. Shutdown-left rows rely on boot reclamation; DELIVER re-traces |
| V-5 | Every producer of a `TransitionReason` string payload bounds it, or the record constructor does | not contract-shaping | **Open**: VM boot console and diagnostic text are bounded to five lines; `DriverInternalError.detail` and similar host text have no cap in tree. If any producer is unbounded, add the cap at the producer (a DELIVER finding, not a contract change) |
| V-6 | No consumer branches on `restart_count` or `last_terminated` | not contract-shaping | **Held** at HEAD (builder, handler, api, render, the sim invariant helper that renders them into trace text); DISTILL checks trace goldens |

## Wave: DESIGN / [REF] Interaction with terminal-alloc-retirement

Termination records are not allocation rows or occurrences and are not named by `retire_allocations`: they survive retirement of every allocation row (R3). If retirement lands, `TeardownStage::RetiringAllocations` and `RetiringTerminationHistory` are two adjacent stages; the later feature to land orders them. If the proposed removal of the floor lands, `first_ordinal` is 1 and § 3.2 changes by that one expression. Neither feature is amended by this one.

## Wave: DESIGN / [REF] Budgets

Hot path: none. A terminal write happens per termination (lifecycle path, bounded by the restart ceiling and operator actions). It adds, inside the transaction that already writes the row and occurrence, one record insert, one prefix scan of at most N+1 records and at most one delete; no extra fsync. `describe` adds one prefix scan of at most N records, a field read and a pure count.

Storage: at most 10 records per workload, each up to two 4 KiB texts plus the typed reason: about 85 KiB worst case, under 1 KiB typical. A crash loop does not grow it. The retained set is deleted at workload deletion. Terminal row: one `ended_at` added, two fields removed.

Validation budget: the single Quint spec of § Formal protocol model; one store conformance extension; one `overdrive-sim` teardown invariant; no new lane, tool or xtask command.

## Wave: DESIGN / [REF] Scope limitations and open items (surfaced, none filed)

1. **Bounds without a configuration surface:** 10 records and 4096 bytes per text (ADR-0430). A knob would be a separate decision. Proposed tracking issue on approval: lift the fixed bounds.
2. **Not subscribable and not gossiped:** the record family is accessor-only like the occurrence family; eviction and retirement are local deletions. Multi-node semantics belong to the planned gossip-delete mechanism that terminal-alloc-retirement already defers to a named issue; the number was not verified in this pass (no `gh`). It is the planned mechanism and this design points the same way.
3. **History ends with the incarnation:** deleting a workload discards its history (ADR-0431). This is the counter's definition, not a cap.
4. **VM crash rows carry no `stderr_tail`** because the VM exit watcher produces none; entries show whatever the row holds. The separate problem of which source is a VM's stderr is untouched.
5. **Placements refused at admission are not in the history** (D6, X3), pending the user's reading.
6. **The count depends on ordinals being dense and lower allocations ended** (V-1).
7. **Tests that encode the old rule** are deleted with the code: the same-key `advance` tests, the `restart_count == 0` and `last_terminated.is_none()` assertions in `action_shim/replacement_acceptance.rs`, and the render and wire acceptances of `last terminated:`.

## Wave: DESIGN / [REF] Handoff to DISTILL (after approval and V-1)

DISTILL authors: (1) a `serve` plus `deploy` case through production entry points that crashes a workload several times and checks `describe`; (2) store conformance for the extended `write_alloc_lifecycle` and the two new methods, one case per distinct writer path, adapter equivalence; (3) the `IncarnationTerminations` and `from_ended_row` proptests; (4) a teardown trajectory invariant in `overdrive-sim` for G-1; (5) the quint-connect drivers for `specs/quint/termination-history/`, each named run pinned by `#[quint_test]` plus `#[quint_run]`; (6) the ADR-0429 neutraliser proptest and render acceptance over the history, the Job failure summary and the Service deploy failure block; (7) fault cases: two writers racing one allocation, a crash before the first row, a crash after the first row, a re-stamp, retirement then late write. External integrations: none. Contract tests: none needed.
