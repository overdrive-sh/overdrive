# Feature delta: restart history across replacement

Wave: DESIGN, propose mode. Status: **PROPOSED, nothing accepted.** Decisions D1 to D9 await user approval (`.claude/rules/design.md`). V-1 is Held-conditional (below). The spec at `specs/quint/termination-history/` models D1 to D4 as they stood before D8, D9 and the record-derived count of D2; the spec changes listed in § Formal protocol model must be applied and the checks re-run before independent review. Code anchors are read at HEAD `05e34e006`; names are the stable anchor. Builds on `docs/feature/random-allocation-identity/feature-delta.md` (ACCEPTED, mid-DELIVER; none of its decisions is changed) and interacts with `docs/feature/terminal-alloc-retirement/feature-delta.md` (PROPOSED; § Interaction).

**Ordering dependency.** This feature ships after random-allocation-identity's row-derived mint and ordinal floor have landed. HEAD's bridge mint is attempt-derived and does not meet V-1 (§ Validation items).

ADRs (one decision each): ADR-0427 (D1), ADR-0428 (D2), ADR-0430 (D3), ADR-0431 (D4), ADR-0432 (D5), ADR-0429 (D7, independent), ADR-0433 (D8), ADR-0434 (D9). D6 is a requirement reading with no ADR unless the user rules otherwise. On approval ADR-0078 receives a dated supersession note for the parts ADR-0432 supersedes.

## Wave: DESIGN / [REF] Requirements

R1 every termination of an allocation of an incarnation is observable (crash, probe kill, operator restart, platform reclamation, rejected or failed launch, launch abandoned by a control-plane crash), none hidden, filtered or uncounted. R2 `describe` shows the current incarnation's restart count and termination history (cause, exit code or signal, timestamps, stderr tail where the driver gives one) to an approved bound, the count exact beyond it. R3 the history survives terminal-alloc-retirement, control-plane restart and a crash at any point of the restart path, with no loss, duplicate or double count. R4 correct under whole-row last-write-wins and under gossip: no shape a concurrent merge can silently discard. R5 fixed per-incarnation storage; crash-loop growth bounded without losing the count or the how-often signal. R6 explicit incarnation semantics (reset at delete-and-redeploy; fate at deletion). R7 guest-controlled text bounded and rendered safely. R8 production-drivable through `overdrive serve` and `overdrive deploy`.

No requirement is contradictory. R1's wording "rejected launches" has one reading that needs a user ruling (D6).

## Wave: DESIGN / [REF] Premise (ground it)

Production path: `overdrive serve`, `overdrive deploy <SPEC>`, the allocation reaches `Running`, it ends (crash through the exit observer, probe kill and operator stop through `StopAllocation`, platform reclamation through `ReclaimAllocation`, driver rejection and fail-closed paths in the `StartAllocation` and `RestartAllocation` arms, boot `close_lost_launches` for a `Pending` row, and a launch whose dispatch returned an error after its `Pending` row, ended by `EndLaunch` (D8)), `WorkloadLifecycle` emits `RestartAllocation` or `StartAllocation` with the next ordinal, and the shim writes the successor's rows.

Read at HEAD:

- Every terminal row reaches the store through `ObservationStore::write_alloc_lifecycle`, the documented sole authoring route (`ObservationWrite` has no allocation variant; both adapters `unreachable!` on the generic path). Non-test callers: `record_pending_launch`, `end_launch`, the three `fail_closed_*` helpers, the `FinalizeFailed`, `StartAllocation`, `RestartAllocation` and `StopAllocation` arms (`action_shim/mod.rs`), `action_shim/reclamation.rs`, `vm_reclamation_boot.rs` `close_lost_launches`, and `worker/exit_observer.rs` `handle_exit_event`.
- `write_alloc_lifecycle` already installs the last-write-wins row and appends an immutable occurrence in one atomic mutation, evicting beyond 64 per allocation. The occurrence is keyed by allocation, has a `LogicalTimestamp` and no `stderr_tail`, and is deleted with the allocation by retirement.
- `AllocStatusRow.last_terminated` and `restart_count` derive only from the superseded row at the same key (`CrashFacts::advance`). Allocation ids are never reused (ADR-0411), so a restart writes a new key with no prior row and the fields are never populated: `describe` shows `Restarts 0` and no `last terminated:` after a crash. No reconciler reads either field.
- A launch refused by the guest-network pool writes no row and charges nothing (ADR-0338, accepted): the refusal returns from `provision_and_inject_netns` before `record_pending_launch` runs.
- **A dispatch can return an error after its `Pending` row and leave that row `Pending`.** On `StartAllocation`, `record_pending_launch` writes `Pending`, `driver.start` succeeds, and `write_alloc_lifecycle(Running)` fails with an observation-store error: the arm stops the VM, retires the lease, tears the network down and returns `Err`, and the row stays `Pending` (`action_shim/mod.rs`, the `Err(write_err)` arm of the Running write). Other `?` returns after the `Pending` write leave the same state. On the next tick `start_rules` answers `Launch::Fresh` for a `Pending` current (`is_restart_candidate` is false for `Pending`), `free_capacity` counts only `Running` rows as holding capacity (`scheduler.rs`), so a successor ordinal is minted while the predecessor is still `Pending`, until boot's `close_lost_launches` ends it. That violates `LowerAllocationsEnded` and leaves an allocation whose end is never recorded until a boot. The dispatch is awaited inside its evaluation (`reconciler_runtime.rs`, `dispatch_with_workflow_intent(...).await`) and evaluations of one target are serialised (random-allocation-identity V-5), so a `Pending` current row read at hydration is never a launch still in flight: it is a launch whose dispatch has returned, or whose process died (boot closes that one). D8 owns it.
- **Not every first row is `Pending`.** `record_pending_launch` writes nothing when the launch holds no guest lease (`address` is `None`), so a launch with no lease has no `Pending` row: its first row is `Running` or `Failed`. A first terminal row with no superseded row is therefore a real write, not an anomaly (D9).
- Wall clock: the shim has `tick.now_unix`; reclamation has an injected `clock`; the exit observer holds an injected `clock` only in its retry wrapper and passes none to `handle_exit_event`; `close_lost_launches` reads none (`state.clock` exists unused). VM crash rows carry `stderr_tail: None` (the VM exit watcher sets it so); that is a separate open problem and this design shows whatever the row holds.

The state is reachable in a real deploy (crash a deployed workload, then `describe`); no `Sim*`-only state is involved. Prior art: ADR-0078's research (bounded record plus scalar; Nomad's ring is per node and non-gossiped; a last-N blob in a merged row is disqualified; a bounded append-only table with eviction by the row's own writer is approved).

### Inherited deferral re-tested

ADR-0078 Alt-C rejected an append-only crash table "on cost and sequencing, not correctness", because "two additive fields close the gap with zero new primitives", and D7 item 1 set a revisit trigger. The premise is broken by ADR-0105 and ADR-0411 (the fields have no producer). The trigger is met by R2. The table is therefore taken, in the bounded form the research approved, as ADR-0427.

## Wave: DESIGN / [REF] Decisions (proposed)

The recommended option of every decision below has no requirement violation; the alternatives' violations are in each ADR. Build cost is stated there and decided nothing. D2's recommendation is conditional on V-1, which holds under the accepted random-allocation-identity contract (§ Validation items).

| Id | Decision | ADR |
|---|---|---|
| D1 | One immutable termination record per ended allocation, keyed (workload, ordinal), appended by the same store mutation that writes the allocation's first terminal row; the row gains `ended_at` | 0427 |
| D2 | Terminations of the incarnation are counted on read from the incarnation's first ordinal and the ordinal of the newest retained record; nothing stored | 0428 |
| D3 | Keep the newest N records (proposed 10) and cap each record's `detail` and `stderr_tail` (proposed 4096 bytes each) | 0430 |
| D4 | History is per incarnation; a new teardown stage retires the records at workload deletion | 0431 |
| D5 | `AllocStatusRow` drops `last_terminated` and `restart_count`; one envelope version bump | 0432 |
| D6 | Reading of R1: the history covers every ended allocation; a placement refused at guest-network admission creates no allocation and is not in it (ADR-0338 stands) | none |
| D7 | The CLI neutralises control characters in workload- and driver-authored text where it renders it | 0429 |
| D8 | A `Pending` current allocation is a launch whose dispatch ended without a disposition: no successor is minted over it and the reconciler ends it through a new `EndLaunch` action | 0433 |
| D9 | `write_alloc_lifecycle` takes a write basis, `Create` or `Supersede`; a `Supersede` write over an absent row is a no-op, so a late write cannot recreate a retired row or its record | 0434 |

### D1 to D5 in one view

Option set for where the history lives and how it is written, each against R1 to R8 (full text in ADR-0427): inherit two row fields at the first row of the replacement violates R1, R2, R4; derive at read from rows and occurrences violates R3 and exact count; one mutable per-workload row with counter and last N violates R4 and R3; records written by a separate call after the row violates R1 and R3; re-key the occurrence table violates R2, R3. Only immutable per-termination records appended in the row's own mutation have none. Count (ADR-0428): counter row violates R3, R4; stored sequence number violates R4; count of retained records violates R2 or R5; EventSeries run rows violate R4; deriving from the current allocation row violates R2 while the workload is `Deleting` (retirement removes the row); deriving from the ordinal of the newest retained record has none given V-1. Retention (ADR-0430): EventSeries collapse violates R4; unbounded violates R5; last-1 violates R2; last-N immutable has none. Incarnation (ADR-0431): keep across redeploy violates R2 exactness and R6; leave at deletion violates R5 and R6; retire at deletion has none. Row fields (ADR-0432): keep both violates R2 (two sources, one a literal zero); remove has none.

### D6: a request for a ruling, not a recommendation to exclude

R1 says every termination of an allocation. ADR-0338 (accepted) decides that a placement the guest-network pool refuses writes no allocation row and charges no restart attempt, because it is a capacity race and no allocation exists. Options for the user:

| Option | What it does | Requirement violations | Build cost |
|---|---|---|---|
| X1 | Write a charged `Failed` row for a refusal, so it is a termination | Reverses ADR-0338: a persistently full node exhausts the budget and finalises `BackoffExhausted` for a sound spec (a reachable failure); the count's denseness is unaffected | reverse an accepted ADR, new reason use, flip acceptances |
| X2 | Record each refusal as its own non-allocation record beside the history, uncounted by ordinals | None against R1 read widely; adds a second record family, its bound and its retirement | a second family, a second bound, ADR-0338 amended in its consequences |
| X3 | An allocation that never existed has no termination; the refusal stays a log event | None under the reading "every allocation that existed"; violates R1 under the reading "every refused or ended launch" | none |

The design assumes X3, because R1's subject is "an allocation" and ADR-0338 records that nothing depends on a refusal's occurrence. This is the user's reading to confirm: if R1 includes refused placements, X2 is the option without violations and D6 becomes a decision with an ADR. Not filed, not deferred: it is scope the user rules on.

### The inclusion rule (pinned; D6 confirms its edge)

**An allocation counts as a termination exactly when it produced an allocation row and that row ended.** Every ending counts: a start rejected by the driver, a provision failure, a fail-closed install, a launch superseded by a stop or restart, a launch lost with the control plane and closed at boot, a launch ended by `EndLaunch`, an operator stop, a crash, a probe kill, platform reclamation, a natural exit. A refusal at guest-network admission produces no row and does not count (D6, X3).

It differs from the reconciler's restart budget (`restart_counts`, `basis_attempts`, `is_launch_abandoned`, ADR-0078 D3), which is a different quantity with a different job. The budget counts the attempts the planner charges against `restart_policy` and gates the next restart: it excludes rows ended `Terminated` with `LaunchSuperseded` or `LaunchLostWithControlPlane` (a launch that never ran is not a failure to charge), is read from the View and from the count-basis row, and resets with a generation advance. The termination count counts every ended allocation of the incarnation and gates nothing. A launch superseded before it ran is a termination and is not charged; a launch ended by `EndLaunch` is both (it is `Failed`, so the budget charges it and the history shows it). `restart_budget` on the wire is unchanged.

### D7

Unchanged in decision from the earlier proposal; its sink list now names the termination-history renderer in place of the `last terminated:` block (ADR-0429). Violations of not doing it: R7. Cost: one function and one render acceptance.

### D8: a launch whose dispatch ended with its `Pending` row still `Pending` (ADR-0433)

Premise: § Premise, the dispatch-error bullet. The defect is a class (every `?` return after the `Pending` write), of which the failed Running write is one instance.

| Option | What it does | Requirement violations | Build cost |
|---|---|---|---|
| P1 | The failed-Running-write arm also ends the `Pending` row `Failed` in a second store write | R1, R3, `LowerAllocationsEnded`: the store that rejected the first write is the one asked for the second; if that fails too the row stays `Pending` and a successor is minted over it; other `?` returns are not covered | one write in one arm |
| P2 | `start_rules` mints no successor over a `Pending` current, and nothing else | R1, R3 (liveness): the row is ended only by the next boot, so the workload stays without a successor and its end is unrecorded until then, and the node has no operator to reboot it | one withheld case |
| P3 | A `Pending` current is a launch whose dispatch has returned: no successor is minted, and `WorkloadLifecycle` emits `EndLaunch { alloc_id }`; the executor cleans up what the launch held, then ends the row `Failed` with a new typed reason, which records the termination in the same store write | None | one `Action` variant, one planner case, one shim arm, one `TransitionReason` variant, tests |
| P4 | The reconciler re-dispatches the outstanding launch under the same id | R1, R3: the launch is never ended or recorded, so no budget is charged and a persistent write failure repeats a VM start and stop every tick without bound | one planner case |

Recommendation: P3. It fixes the class, keeps `LowerAllocationsEnded` a rule of the planner instead of an accident of when `Pending` is visible, charges the restart budget (the row is `Failed`) so a persistent failure ends in `BackoffExhausted`, and gives the row an owner while the process lives. Its premise is that a `Pending` current at hydration is never a live launch (V-7, held).

### D9: a late write over a retired row (ADR-0434)

Premise: terminal-alloc-retirement (proposed) deletes terminal allocation rows, at deletion all of them; every writer that supersedes a row reads the prior first and writes later. A write that lands after the retirement finds no superseded row, which the first-terminal-write rule of D1 reads as a first write: it recreates the row and appends a record. At HEAD no row is deleted, so the state is reachable only once retirement lands, but D1's rule must not depend on that feature's timing.

Traces at HEAD (the contract below is what changes when retirement lands):

- Exit observer, `handle_exit_event`: reads the prior; an absent prior returns `Ok(None)` and writes nothing. The write that follows the read is the window.
- `StopAllocation`: the first read of an absent prior returns `Ok(())` with nothing written. The re-read inside the two-proposal loop answers `Ok(None) => unreachable!` on the stated premise that the store has no row delete; that premise is false once retirement lands, so the arm must treat an absent prior as "retired, nothing to write".
- The `FinalizeFailed`, reclamation and boot-closer writers read a prior and write over it; `record_pending_launch` and the first-row writes of the start arms are the only writers that legitimately write with no superseded row.

| Option | What it does | Requirement violations | Build cost |
|---|---|---|---|
| W1 | Nothing: a terminal write over an absent row appends a record when none exists | R3, R6: a late write recreates a retired row and, after the history is retired, appends a record to a deleted workload that shows in the redeclared one | none |
| W2 | Append only when the row's ordinal exceeds every retained record's ordinal | R3 only after the history is retired: with no record retained, a straggler appends; the row is still recreated | one comparison |
| W3 | `write_alloc_lifecycle` takes a basis, `Create` or `Supersede`; `Supersede` over an absent row writes nothing and returns `Ok(None)` (the shape of a last-write-wins loser) | None | one required parameter on the one write route, every call site names its basis, both adapters |
| W4 | A second write method for supersession | None | a second route to the store, V-2's "sole route" becomes two |

Recommendation: W3. It also supplies the no-recreation property terminal-alloc-retirement states and does not state how it achieves for allocation rows.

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

`pub enum AllocWriteBasis { Create, Supersede }` (`overdrive-core`, observation module). `Create`: the writer holds no prior row for this allocation (the first row of an allocation, whether `Pending`, `Running` or terminal). `Supersede`: the writer read a prior row and writes over it.

`write_alloc_lifecycle(row, source, basis: AllocWriteBasis)` is the one write route; the new parameter is required, with no default, and every caller names its basis: `record_pending_launch` and the first-row writes of the start arms pass `Create` when `find_prior_alloc_row` returned `None` and `Supersede` otherwise; the exit observer, the `StopAllocation` and `FinalizeFailed` arms, `EndLaunch`, reclamation and `close_lost_launches` pass `Supersede`. Contract, in one atomic mutation with the row and its occurrence:

- **`Supersede` over an absent row writes nothing and returns `Ok(None)`**: no row, no occurrence, no record, no event (the shape of a last-write-wins loser). The decision is made in the same mutation as the write. A retired allocation is not recreated by a late write.
- Postcondition, newly-terminal write (`current.state.is_terminal()`, and the superseded row is absent under `Create` or non-terminal or unreadable, and the write dominates): exactly one record `TerminationRecord::from_ended_row(&current)` is present at key `(workload, ordinal)` afterward. If a record already exists at that key it is left unchanged. Then, if the workload holds more than `TERMINATION_RECORDS_PER_WORKLOAD` records, the lowest ordinals beyond the bound are deleted. The appended record is never the one evicted: by `LowerAllocationsEnded` an allocation ends for the first time while it is the highest allocation of the incarnation, so its ordinal exceeds every retained ordinal and is among the newest `N`.
- A terminal-to-terminal write, a non-terminal write and a non-dominating write leave the record set unchanged.
- Precondition on the row: `ended_at.is_some()` iff `state.is_terminal()` for a write that appends a record; a non-terminal row never carries `ended_at`. A violation returns `ObservationStoreError::EndTimeMismatch { alloc_id }` and writes nothing. A terminal-to-terminal write forwards the stored row's `ended_at` and is not subject to the first clause.
- Invariant: no terminal row of an allocation exists in the store without its record in the same committed state, except after retirement of the workload's records (ADR-0431) or eviction beyond the bound (ADR-0430).

Writers: every terminal writer supplies `ended_at` from its injected clock: the shim arms from `tick.now_unix`, reclamation from its `clock`, `handle_exit_event` from the `clock` its caller already holds (the clock is threaded to it), `close_lost_launches` from `state.clock`. `build_alloc_status_row` takes `ended_at` as a required argument beside `started_at`; `FinalizeFailed` and every terminal-to-terminal writer forward the prior row's value. The exit observer, `close_lost_launches` and the launch-ending helpers write `ended_at` and nothing else new; no other field of any row changes.

Writers over an absent row: the exit observer and `StopAllocation` write nothing when the prior they read is absent. The `StopAllocation` re-read inside its two-proposal loop treats an absent prior as "retired, nothing to write" and ends the arm after its cleanup; it does not assert unreachability. A write whose prior vanishes between the read and the write is a `Supersede` over an absent row and is a no-op (above).

### 3.2 `overdrive-core`: the count

`IncarnationTerminations` (pure, return-only; no store access):

- `terminations(first_ordinal: AllocationOrdinal, newest_record: Option<AllocationOrdinal>) -> u32`: `0` for `None` or when `newest_record < first_ordinal`; else `(newest_record - first_ordinal) + 1`.
- `restarts(first_ordinal, newest_record, latest_allocation: Option<AllocationOrdinal>) -> u32`: `terminations` minus one when no allocation followed the newest ended one (`latest_allocation` is `None` or not above `newest_record`), never below zero.

`first_ordinal` is `max(floor, 1)` for the head's `alloc_floor` (random-allocation-identity § 3.3); `newest_record` is the highest ordinal among the workload's retained records; `latest_allocation` is the highest in-scope held row ordinal. Precondition (V-1): the allocations of the incarnation are exactly the ordinals `first_ordinal` to the latest, without gaps, and every one below the latest has ended; with the atomic record write (D1) and the newest-kept retention (D3), the ended allocations are then exactly `first_ordinal` to `newest_record`. Behaviour when the precondition does not hold is not specified; it is what the model check and V-1 exclude.

The count reads the records and the floor, not the current allocation row, so it is the same before and after allocation rows are retired and while the workload is `Deleting`. It is `0` once deletion has retired the history (D4), the same moment the history is discarded. `restarts` needs the latest allocation row, which retirement removes at deletion: the handler returns it only while the workload is `Declared`.

### 3.3 Wire and CLI (`overdrive-control-plane/src/api.rs`, `overdrive-cli`)

`AllocStatusResponse` gains `terminations: TerminationHistoryBody` (serde default, always present):

- `count: u32` terminations of the current incarnation; `restarts: Option<u32>`, `None` while the head is `Deleting`.
- `retained: Vec<TerminationRecordBody>` oldest first, at most `TERMINATION_RECORDS_PER_WORKLOAD`, each: `alloc_id`, `state` (`AllocStateWire`), `reason`, `detail`, `terminal`, `stderr_tail`, `text_truncated`, `started_at`, `ended_at`. The ordinal is not on the wire (random-allocation-identity ruled it off).

`AllocStatusRowBody` drops `restart_count` and `last_terminated`; `LastTerminatedBody` is deleted; `api/openapi.yaml` is regenerated. The handler computes `count` from the head floor and `workload_terminations`, and `restarts` additionally from the in-scope rows it already reads. A Job and a Service both carry it.

**What `describe` shows for a `Deleting` workload.** The `Terminations` line and the history, exact, from the records the deletion has not yet retired; no `Restarts` line (`restarts` is `None`), because the latest allocation row that decides it is being retired. After the history stage has run, `count` is `0` and the history is empty, which is what the workload then holds. The count and the history come from one source and cannot disagree at any point of deletion. `restart_budget` (the reconciler's attempt budget, a different quantity, ADR-0078 D3) is unchanged.

`overdrive workload describe`: a summary line states `Restarts` (omitted when `restarts` is `None`) and `Terminations`; a block `Termination history` lists the retained entries newest first, each with end time, state, reason text, exit code or signal when the reason carries one, `detail` when present, and the `stderr_tail` lines, with a note `(showing K of N)` when `count` exceeds `retained.len()` and a marker on a truncated entry. The per-row `Restarts` column and the `last terminated:` block are removed. All entry text is rendered through ADR-0429's neutraliser (D7). Exact layout is the crafter's.

### 3.4 Deletion stage (`overdrive-core` `aggregate/lineage.rs`, `overdrive-reconcilers`)

`TeardownStage::RetiringTerminationHistory`, last in `DECIDED_STAGES`. `DeletionFacts` gains `terminations_held: bool`, observed from `workload_terminations` through the `ObservationStore` already in `HydrationContext`. `stage_satisfied` is `!terminations_held`. While it remains and every earlier stage is satisfied, `plan_teardown` emits `Action::RetireTerminationHistory { workload_id, correlation }`, paced like the other stage actions. The shim executor calls `retire_workload_terminations`; a store error returns `ShimError` and the paced retry re-emits. `Action::CompleteWorkloadDeletion` is emitted only when no stage remains. The stage is recomputed from observation each tick, never persisted.

### 3.4a Outstanding launch (`overdrive-core`, `overdrive-reconcilers`, shim)

- `Action::EndLaunch { alloc_id: AllocationId, correlation: CorrelationKey }`: the correlation is `(target, spec_hash, "end-launch")` per the convention of the other lifecycle actions.
- `TransitionReason::LaunchDispositionLost`: unit variant, appended after the existing variants (the row envelope bump of ADR-0432 absorbs it). Meaning: the launch's dispatch returned without writing the launch's disposition. Class: failure; the row it ends is `Failed`, so the restart budget charges it. Its operator text and wire mapping follow the existing reason pattern; no payload.
- **Planner rule.** While the current allocation (the in-scope row of the highest ordinal) is `Pending`, `WorkloadLifecycle::reconcile` mints no ordinal and emits no start or restart for the workload, and emits `Action::EndLaunch { alloc_id: <that row's id> }` once per evaluation. It consults no View field and writes none: the decision is read from the row.
- **Executor (shim).** Cleanup first, row last, as the `StopAllocation` arm does: retire the guest-network lease and tear the network down for the allocation, ask the owning driver to stop it (a `NotFound` is not an error), release its supervision, then write the row `Failed` with `TransitionReason::LaunchDispositionLost`, `terminal: None`, `started_at: None`, the `Pending` row's address, kind and ordinal carried, `ended_at` from `tick.now_unix`, `Supersede` basis. A store error returns `ShimError` and the next evaluation re-emits. A `Supersede` over an absent row (the row was retired) is `Ok(None)` and ends the arm. Idempotent.
- **After the row is ended** the current allocation is `Failed` and the existing restart path (budget, backoff) issues the next ordinal.
- Boot is unchanged: `close_lost_launches` still ends `Pending` rows left by a process that died, with `LaunchLostWithControlPlane`, before the first evaluation.

### 3.5 Reuse analysis and contract shapes (§ effect isolation)

| Component | Existing alternative | Verdict | Contract shape, universe, assertion |
|---|---|---|---|
| termination record family | `alloc_lifecycle_occurrences` (alloc-keyed, 64, no wall time or stderr, retired with the alloc) | new family, no existing alternative: wrong key, bound and lifetime | bounded-change inside `write_alloc_lifecycle`: universe = {alloc row, its occurrence, the workload's record set}; store conformance asserts the record-set delta of each write is one of {none, add one, add one and evict oldest} |
| `write_alloc_lifecycle` | itself | extend: the record append (D1) and the write basis (D9) | bounded-change, as above; a `Supersede` over an absent row is a no-op: universe = {} ; adapter equivalence test drives both adapters through one sequence including a retired-row case |
| `EndLaunch` action, planner case, shim arm | `StopAllocation` arm (cleanup protocol), `end_launch`, `close_lost_launches` | extend: the shim arm reuses the stop arm's cleanup and the `end_launch` row builder; no existing action ends a `Pending` row with an honest cause | planner case pure-function (reads rows, returns an action); executor bounded-change: universe = {the one allocation's row, occurrence and record, its lease and network}; unit test over the planner, shim acceptance over an injected Running-write failure |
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

The model's variables project from: allocation rows from `alloc_status_rows()` (state class); retained records from `workload_terminations(workload)`; the floor from `read_head`'s `alloc_floor`; the derived count from the handler's pure `IncarnationTerminations` over the floor, the newest retained record's ordinal and the latest in-scope row's ordinal. The Quint driver drives the store through `write_alloc_lifecycle` (with each caller's own basis), `retire_workload_terminations`, `EndLaunch` and the teardown planner through their production entry points; no `Sim*` adapter feeds a projected variable.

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
- A launch whose Running write failed and whose dispatch returned an error is ended by the next evaluation with one entry (reason `LaunchDispositionLost`) and one termination, and no successor allocation exists before that entry does.
- While a workload is `Deleting`, `Terminations` and the history are exact until the history stage runs, and no `Restarts` line shows.
- A write that lands after its allocation row was retired creates no row and no entry.

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| allocation terminal row | the ending writer through the store | the allocation has ended | the writer's own cause | none new |
| termination record | `write_alloc_lifecycle` | this allocation's first end is recorded | the row and its prior | allocation state, restart budget |
| workload deletion completion | `WorkloadLifecycle` teardown | the workload holds no state | the stage set | existing stage meanings |
| allocation `Pending` row | the shim's launch dispatch while it runs; `WorkloadLifecycle` (through `EndLaunch`) once it has returned; boot for a dead process | a launch is outstanding and has no disposition yet | the dispatch's own writes | successor minting, the restart budget |

### Gate G-2: `LaunchOutstanding` (D8)

- **Existing evidence:** ADR-0353 and ADR-0355 (`Pending` is the launch record; boot ends a `Pending` row of a dead process); `reconciler_runtime.rs` awaits the dispatch inside the evaluation; random-allocation-identity V-5 (one evaluation per target at a time); production path `run_convergence_tick` to `start_rules` to `fresh_outcome` to `StartAllocation`, and the shim `StartAllocation` arm to `write_alloc_lifecycle`.
- **Owner:** `WorkloadLifecycle` for the decision; the shim for the effect.
- **Promise:** no successor ordinal is minted while the current allocation has not ended.
- **Affected state:** successor minting only (and the one `Pending` row's end).
- **Failure projection:** the end write fails: `ShimError`, the row stays `Pending`, the next evaluation re-emits and still mints nothing; duplicate: idempotent; cancelled: re-decided from the row; the row was retired: `Ok(None)`, nothing written; process death: boot's `close_lost_launches`.
- **Explicitly unaffected:** a `Running` or terminal current allocation; the capacity wait (ADR-0338: a placement the pool refuses writes no row, so there is no `Pending` to gate); the restart budget (it charges the `Failed` row exactly like any failed launch); allocation states other than the one `Pending` row.
- **Ordering:** after the dispatch returned (the evaluation that sees `Pending` is a later one), before any successor ordinal; consumes the existing evaluation pacing, no new deadline.
- **Counterexample:** a `Pending` row read while its launch is still in flight would make `EndLaunch` kill a live launch; the dispatch is awaited inside the evaluation and evaluations of a target are serialised, so a later evaluation never meets a live launch (V-7).
- **Evidence lane:** Quint model; a seeded `overdrive-sim` invariant over an injected Running-write failure; a store-failure acceptance through `StartAllocation`.

### Gate G-1: `RetiringTerminationHistory`

- **Existing evidence:** ADR-0383 and ADR-0384 (deletion completes when no stage remains); `plan_teardown` and `stage_satisfied` (`overdrive-reconcilers/src/workload_lifecycle.rs`), `Action::CompleteWorkloadDeletion` to `complete_workload_deletion::dispatch` in the shim.
- **Owner:** the `WorkloadLifecycle` teardown planner.
- **Promise:** when `CompleteWorkloadDeletion` is emitted, the workload holds no termination record.
- **Affected state:** deletion completion only.
- **Failure projection:** a store error is a `ShimError` and a paced re-emission; a duplicate action is idempotent; a cancelled action is re-decided next tick; a disconnect leaves the stage remaining and it is re-decided from observation after restart. A record that a late terminal write adds is impossible: the stage runs only after `EndingAllocations` is satisfied, and a later write of an ended allocation is either terminal-to-terminal (the row still exists) or a `Supersede` over a retired row, which writes nothing (D9).
- **Explicitly unaffected:** allocation states, restart budget, `describe` of a live workload, address release, volume erase, service purge.
- **Ordering:** after every existing stage, before completion; consumes the existing teardown pacing schedule, no new deadline.
- **Counterexample:** retire before `EndingAllocations` is satisfied: a running allocation ends afterwards and its record outlives deletion, then appears in the redeclared workload's history.
- **Evidence lane:** Quint model and a seeded `overdrive-sim` invariant over the teardown trajectory; a store conformance test for idempotent retirement; no kernel behaviour is claimed.

Required boundary scenarios: gate available (stage satisfied, completion follows); store unavailable (typed error, paced retry, deletion does not complete); unrelated states (allocation states and budget unchanged); late terminal write (cannot add a record after retirement); control-plane restart mid-stage (re-decided); feature absent (no record family: the pre-feature path is unchanged only before D1 lands, the stage is the last to land).

Required boundary scenarios for G-2: end write available (the `Pending` row ends `Failed`, the successor follows); end write unavailable (typed error, row stays `Pending`, no successor, re-emitted); a `Running` current (no `EndLaunch`, the pre-feature path); a launch refused at admission (no row, no `EndLaunch`, the capacity wait is unchanged); a late success (a `Supersede` write over the ended row is terminal-to-terminal and adds no record); control-plane restart with a `Pending` row (boot closes it as before); feature absent (a `Pending` current mints a successor, the pre-feature behaviour this decision removes).

## Wave: DESIGN / [REF] Formal protocol model

Required: this design adds a multi-writer, crash-sensitive write rule (many writers can end one allocation concurrently; a record must appear exactly once per ended allocation, atomically with its row), a late-write rule, an outstanding-launch rule and a deletion stage, and its count relies on the mint and fence of another protocol. The spec is `specs/quint/termination-history/` (specs, `checks.toml`, `hazard/`, `evidence/`, `README.md`; the modeler owns them). It restates the mint, fence and floor of `specs/quint/random-allocation-identity/` at its abstraction. The mint modelled is that accepted contract's row-derived mint and ordinal floor; HEAD's attempt-derived bridge mint is not modelled.

Execution model (README assumption): one atomic step of the store is one `write_alloc_lifecycle` mutation (row, occurrence, record, eviction); one evaluation of `WorkloadLifecycle` mints at most one ordinal and issues one launch, or, over a `Pending` current, mints nothing and emits `EndLaunch`; a launch completes asynchronously into a `Pending`, `Running`, `Failed` or `Terminated` row, or its dispatch returns an error with the `Pending` row standing; the environment may crash after the ordinal is issued and before the first row, after the first row, and between any two store mutations; boot ends `Pending` rows (`close_lost_launches`, the first step of `vm_reclamation_boot::converge`), and the reclamation drive that follows in the same `converge` ends unsupervised non-terminal VM rows with `ReclaimAllocation`, the same writer the steady-state `VmReclamation` tick uses. Boot ends nothing else: a `Running` row whose VMM is gone is ended by the exit observer or by reclamation, never by `close_lost_launches`.

**Spec changes this revision requires** (the modeler applies them; decision ids D1 to D4, D8, D9):

1. **D2, count source (F-1).** The derived count is `0` when no record is retained or `newest_record < first_ordinal`, else `newest_record - first_ordinal + 1`, where `newest_record` is the highest ordinal in `recs`. `restartCnt` is `termCnt` minus one when no allocation follows the newest ended one, and is defined only while `Declared`. `ExactCount` holds while `Declared`, and while `Deleting` until `RetireHistory`; after `RetireHistory` the count is `0` and `ExactCount` does not apply (the history is discarded). Add a named run `CountSurvivesRowRetirementWhileDeleting`: crash loop, `DeleteBegin`, allocation rows retired, the count read before `RetireHistory` equals the tally.
2. **D2 hazard.** Remove `th-hazard-count-from-retained` (a rejected alternative: ADR-0428 records it): its `checks.toml` entry, hazard module, evidence trace files and README row. `th-hazard-mint-skips` stays as D2's one hazard.
3. **D9, late write (F-3).** Add an action `LateSupersede(ord)`: a writer that read ordinal `ord`'s terminal row writes after `Retire` removed that row. Under `Supersede` it is a no-op (no row, no record). Add a hazard `bugLateWriteCreates` (the write recreates the row and appends a record when none is retained) breaking `IncarnationScoped` (a record in a `Deleted` workload) and a named run `LateWriteAfterRetirementIsNoOp`. A writer with no prior (`Create`) is the first-row actions, unchanged.
4. **D8, outstanding launch (C1).** Add an environment action `DispatchReturnsErr`: after `WriteFirstRow(Pending)` the dispatch returns an error and the `Pending` row stands (no crash). Add `Evaluate` over a `Pending` current: no mint, `EndLaunch` enabled; add `EndLaunch(ord)`: writes `Failed` with a record (Overdrive's own, weakly fair). `LowerAllocationsEnded` and `DenseOrdinals` must hold on every path through it. Add a hazard `bugMintOverPending` (the mint ignores a non-terminal `Pending` current) breaking `LowerAllocationsEnded`, and a named run `DispatchErrAfterPendingEndedBeforeSuccessor`. Liveness: a `Pending` current is eventually ended, with fairness on `EndLaunch` and `Boot` only.
5. **F-2.** No new invariant: `WindowIsNewest` and `LowerAllocationsEnded` already require that the ended allocation is the highest ended ordinal. README states that an ending allocation is within the newest `N` because of `LowerAllocationsEnded`, and that eviction never removes the record being appended.
6. **F-5.** README execution model and its Boot assumption row take the text above (boot ends `Pending` rows; `ReclaimAllocation` is a separate writer, `EndBy(.., "reclaim")`). README drops the "not modelled: late terminal write" row (it is now D9's `LateSupersede`) and states that the modelled mint is the accepted row-derived mint.
7. **Projection table.** `termCnt` from the floor and the newest retained record's ordinal; `restartCnt` additionally from the latest in-scope row; the driver passes each writer's own basis.

Invariants (unchanged unless stated above): `ExactCount`; `NoHiddenTermination`; `WindowIsNewest`; `Bounded`; `OneRecordPerAllocation`; `RecordIffEnded`; `DenseOrdinals` and `LowerAllocationsEnded` (the preconditions of D2, and what G-2 enforces); `IncarnationScoped`. Liveness: a deletion eventually completes and an outstanding `Pending` current is eventually ended, given fair Overdrive actions only (ticks, `EndLaunch`, retire, store, boot); no fairness on guests, workloads or operators.

Hazard variants, one per decision: D1 `bugRecordInSeparateStep`; D2 a mint that skips an ordinal; D3 `bugNoEviction`; D4 `bugCompleteBeforeRetire`; D8 `bugMintOverPending`; D9 `bugLateWriteCreates`. D6 `bugRefusalWritesRow` only if the user rules X1.

Named runs (each a `[[check]]`, `backend = "evaluator"`, `expect = "holds"`): `CrashLoopBeyondWindowKeepsCount`, `FailedLaunchThenRetryCounted`, `BootAbandonedLaunchRecorded`, `OperatorRestartRecorded`, `PlatformReclamationRecorded`, `RestampAddsNoRecord`, `RaceExitVsStopOneRecord`, `CrashBeforeFirstRowNoPhantom`, `DeleteRedeployResetsHistory`, `ProbeKillRecorded`, and the three added above (`CountSurvivesRowRetirementWhileDeleting`, `LateWriteAfterRetirementIsNoOp`, `DispatchErrAfterPendingEndedBeforeSuccessor`); plus one exhaustive safety check on the main module.

Assumptions to discharge: the store mutation is atomic (redb transaction; one transaction, no Tier-3 crash test needed); sole write route (V-2, held, the route now takes a basis); a terminal writer has a wall clock (V-3, held); a `Pending` current at hydration is never a live launch (V-7, held).

Cost budget: one spec, thirteen evaluator runs, one exhaustive check, six hazards (one per decision D1 to D4, D8, D9), all `ci = true`, expected under two minutes each.

## Wave: DESIGN / [REF] Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | The allocations of an incarnation are ordinals `first_ordinal` to the latest without gaps, and every one below the latest has ended, on every production path (fresh placement after an operator stop, restart, platform reclamation, generation replacement, a `Suspended` or `Draining` row, a refused placement that issued an ordinal, a retry after a crash before the first row) | **contract-shaping (D2)** | **Held-conditional** (code reading at HEAD `05e34e006`). Holds under the accepted random-allocation-identity contract: one allocation slot per workload with no replica placement, no successor while one is `Running`, `Draining` and `Suspended` never written, the mint reads held rows so an issue that wrote no row reuses its ordinal, the first ordinal is 1 at a fresh deploy and the floor after a redeploy. **Falsified against HEAD's bridge mint**: (C2) `next_allocation_attempt` reads the View's `restart_counts` keys, so an ADR-0338 capacity refusal (the shim returns `Err` with no row) or a crash between the View write-through and the first row skips an ordinal and an attempt-derived count over-counts; (C3) the floor is in attempt units, so `first_ordinal` is off by one after a redeploy. Both disappear when random-allocation-identity's row-derived mint and ordinal floor land. A third path (C1, a `Pending` current minted over) is closed by D8. **This feature ships after random-allocation-identity's mint and ordinal floor** |
| V-2 | Every terminal row passes through `write_alloc_lifecycle` | contract-shaping (D1) | **Held**: type-level absence of an allocation write variant, `unreachable!` arms in both adapters, 12 non-test callers listed in § Premise |
| V-3 | Every terminal writer can obtain a wall-clock `UnixInstant` | contract-shaping (D1, the `ended_at` row field) | **Held**: shim `tick.now_unix`; reclamation `clock.unix_now()`; exit observer holds the injected clock in its retry wrapper; boot closer `state.clock`. Threading the clock into `handle_exit_event` and `close_lost_launches` is internal structure |
| V-4 | An allocation left `Running` by `Withdrawn` or `FailStopped` activation is ended later by a terminal write (stop, exit observer, boot reclamation) | not contract-shaping | **Held in part**: a stop or restart supersedes through `StopAllocation`; a VMM exit writes through the exit observer; at boot `close_lost_launches` ends `Pending` rows only, and the reclamation drive that follows in `vm_reclamation_boot::converge` ends unsupervised non-terminal VM rows through `ReclaimAllocation`. Shutdown-left rows rely on that boot drive; DELIVER re-traces |
| V-5 | Every producer of a `TransitionReason` string payload bounds it, or the record constructor does | not contract-shaping | **Open**: VM boot console and diagnostic text are bounded to five lines; `DriverInternalError.detail` and similar host text have no cap in tree. If any producer is unbounded, add the cap at the producer (a DELIVER finding, not a contract change) |
| V-6 | No consumer branches on `restart_count` or `last_terminated` | not contract-shaping | **Held** at HEAD (builder, handler, api, render, the sim invariant helper that renders them into trace text); DISTILL checks trace goldens |
| V-7 | A `Pending` current allocation seen at hydration is never a launch still in flight | contract-shaping (D8) | **Held**: the dispatch is awaited inside its evaluation (`reconciler_runtime.rs`) and evaluations of one target are serialised (random-allocation-identity V-5), so a later evaluation meets a `Pending` row only after its dispatch returned or its process died. DELIVER re-traces every `?` return after the `Pending` write |

## Wave: DESIGN / [REF] Interaction with terminal-alloc-retirement

Termination records are not allocation rows or occurrences and are not named by `retire_allocations`: they survive retirement of every allocation row (R3). If retirement lands, `TeardownStage::RetiringAllocations` and `RetiringTerminationHistory` are two adjacent stages; the later feature to land orders them. If the proposed removal of the floor lands, `first_ordinal` is 1 and § 3.2 changes by that one expression. Neither feature is amended by this one. Two contracts meet there. (1) Retirement's statement that "a retired id has no row and no later write recreates one" is realised for allocation rows by D9's `Supersede` basis; retirement's own text leaves `write_alloc_lifecycle` unchanged and relies on in-flight updaters targeting only the newest allocations, which does not hold while a workload is `Deleting` (every terminal row is retired). Whichever lands second adapts its text. (2) The `unreachable!` in the `StopAllocation` re-read ("the store exposes no allocation-current delete operation") is false once retirement lands; the arm's contract is "an absent prior is retired, write nothing" (§ 3.1).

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
6. **The count depends on ordinals being dense and lower allocations ended** (V-1), and on the newest ended allocation's record being retained (D1 atomic write, D3 newest-kept).
7. **Tests that encode the old rule** are deleted with the code: the same-key `advance` tests, the `restart_count == 0` and `last_terminated.is_none()` assertions in `action_shim/replacement_acceptance.rs`, and the render and wire acceptances of `last terminated:`.

## Wave: DESIGN / [REF] Handoff to DISTILL (after approval; random-allocation-identity's mint and floor landed)

DISTILL authors: (0) the D8 and D9 cases: an injected Running-write failure through `StartAllocation` ends the `Pending` row `Failed` on the next evaluation before any successor; a `Supersede` write after retirement writes nothing on both adapters; (1) a `serve` plus `deploy` case through production entry points that crashes a workload several times and checks `describe`; (2) store conformance for the extended `write_alloc_lifecycle` and the two new methods, one case per distinct writer path, adapter equivalence; (3) the `IncarnationTerminations` and `from_ended_row` proptests; (4) a teardown trajectory invariant in `overdrive-sim` for G-1; (5) the quint-connect drivers for `specs/quint/termination-history/`, each named run pinned by `#[quint_test]` plus `#[quint_run]`; (6) the ADR-0429 neutraliser proptest and render acceptance over the history, the Job failure summary and the Service deploy failure block; (7) fault cases: two writers racing one allocation, a crash before the first row, a crash after the first row, a re-stamp, retirement then late write. External integrations: none. Contract tests: none needed.
