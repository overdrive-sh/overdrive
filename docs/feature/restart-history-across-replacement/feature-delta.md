# Feature delta: restart history across replacement

Wave: DESIGN, propose mode. Status: **PROPOSED, nothing accepted.** Decisions D1 to D10 await user approval (`.claude/rules/design.md`). V-1 is Held-conditional and is a hard DELIVER precondition (§ Validation items). The spec at `specs/quint/termination-history/` models D1 to D4, D8 and D9 and does not yet model D6 (refusal records), the intent dimension of D8, or the record-derived restarts of D2; the modeler changes listed in § Formal protocol model must be applied and the checks re-run before independent review. Code anchors are read at HEAD; names are the stable anchor. Builds on `docs/feature/random-allocation-identity/feature-delta.md` (ACCEPTED, mid-DELIVER; none of its decisions is changed) and interacts with `docs/feature/terminal-alloc-retirement/feature-delta.md` (PROPOSED; § Interaction).

**Ordering dependency.** This feature ships after random-allocation-identity's row-derived mint and ordinal floor have landed. HEAD's bridge mint is attempt-derived and does not meet V-1.

ADRs (one decision each): ADR-0427 (D1), ADR-0428 (D2), ADR-0430 (D3), ADR-0431 (D4), ADR-0432 (D5), ADR-0436 (D6), ADR-0429 (D7, independent), ADR-0433 (D8), ADR-0434 (D9), ADR-0435 (D10). On approval ADR-0078 receives a dated supersession note for the parts ADR-0432 supersedes, and ADR-0338's consequences paragraph is rewritten in place (ADR-0338 is not implemented) for D6.

## Wave: DESIGN / [REF] Requirements

R1 every termination of an allocation of an incarnation is observable (crash, probe kill, operator restart, platform reclamation, rejected or failed launch, launch abandoned by a control-plane crash), none hidden, filtered or uncounted; a placement refused at guest-network admission is read as inside R1 (D6). R2 `describe` shows the current incarnation's restart count and termination history (cause, exit code or signal, timestamps, stderr tail where the driver gives one) to an approved bound, the count exact beyond it. R3 the history survives terminal-alloc-retirement, control-plane restart and a crash at any point of the restart path, with no loss, duplicate or double count. R4 correct under whole-row last-write-wins and under gossip: no shape a concurrent merge can silently discard. R5 fixed per-incarnation storage; crash-loop growth bounded without losing the count or the how-often signal. R6 explicit incarnation semantics (reset at delete-and-redeploy; fate at deletion). R7 guest-controlled text bounded and rendered safely. R8 production-drivable through `overdrive serve` and `overdrive deploy`.

## Wave: DESIGN / [REF] Premise (ground it)

Production path: `overdrive serve`, `overdrive deploy <SPEC>`, the allocation reaches `Running`, it ends (crash through the exit observer, probe kill and operator stop through `StopAllocation`, platform reclamation through `ReclaimAllocation`, driver rejection and fail-closed paths in the `StartAllocation` and `RestartAllocation` arms, boot `close_lost_launches` for a `Pending` row, and a launch whose dispatch returned an error after its `Pending` row, ended by `EndLaunch` (D8)), `WorkloadLifecycle` emits `RestartAllocation` or `StartAllocation` with the next ordinal, and the shim writes the successor's rows.

Read at HEAD:

- Every terminal row reaches the store through `ObservationStore::write_alloc_lifecycle`, the documented sole authoring route. Non-test callers: `record_pending_launch`, `end_launch`, the `fail_closed_*` helpers, the `FinalizeFailed`, `StartAllocation`, `RestartAllocation` and `StopAllocation` arms (`action_shim/mod.rs`), `action_shim/reclamation.rs`, `vm_reclamation_boot.rs` `close_lost_launches`, and `worker/exit_observer.rs` `handle_exit_event`.
- `write_alloc_lifecycle` installs the last-write-wins row and appends an immutable occurrence in one atomic mutation, evicting beyond 64 per allocation (`overdrive-store-local/src/observation_backend.rs:555-559`; sim `overdrive-sim/src/adapters/observation_store.rs:363-367`). The occurrence is keyed by allocation, has a `LogicalTimestamp` and no `stderr_tail`. At HEAD no observation row is deleted except by that eviction.
- `AllocStatusRow.last_terminated` and `restart_count` derive only from the superseded row at the same key (`CrashFacts::advance`). Allocation ids are never reused (ADR-0411), so a restart writes a new key with no prior row and the fields are never populated: `describe` shows `Restarts 0` and no `last terminated:` after a crash.
- A launch refused by the guest-network pool writes no row and charges nothing (ADR-0338, accepted, not implemented in its consequences): `GuestAddressPool::assign` returns `AdmissionCapReached | LeaseRetiring | PoolExhausted` (`guest_network.rs`), `is_guest_network_admission_refusal` (`action_shim/mod.rs:745`) matches them, the Start arm returns the error before any row (`:2263-2268`), the Restart arm returns it through `finish_restart` (`:2838-2850`); only the log event `guest_network.admission_refused` (`guest_network.rs:628`) records it. The reconciler's occupancy check paces the wait, so a refusal is a lost race, not a per-tick event. Each placement carries a freshly minted `AllocationId` (`AllocationId::mint(nonce)`, nonce drawn per evaluation, random-allocation-identity D2), so a refused placement's id is unique and never held by a row.
- **A dispatch can return an error after its `Pending` row and leave that row `Pending`.** In the `StartAllocation` arm the paths after `record_pending_launch` that return with the row still `Pending` (`action_shim/mod.rs`): the identity-failure path whose `end_launch_identity_failed` write fails (`:2364-2408`); a `StartSuperseded` whose `end_launch` write fails (`:2458-2486`); a start error whose `Failed` write fails (`:2487-2493`, `:2635-2690`); and the `Err(write_err)` arm of the Running write (`:2637-2690`), where the arm retires the lease, ignores the result of `driver.stop` (`let _`), releases supervision, then returns early on `mtls_lifecycle.stop_alloc(...)?` and `teardown_for_dispatch(...)?`. The Restart arm has the analogous returns (`:3228-3287`, `:3322-3341`). On the next tick `start_rules` answers `Launch::Fresh` for a `Pending` current (`is_restart_candidate` is false), `free_capacity` counts only `Running` rows, so a successor ordinal is minted over the `Pending` predecessor until boot's `close_lost_launches` ends it. D8 owns it.
- The dispatch is awaited inside its evaluation (`reconciler_runtime.rs:1745` `dispatch_with_workflow_intent(...).await`; `dispatch_with_guest_network` awaits each action in turn, `action_shim/mod.rs:1184-1207`; no non-test `tokio::spawn` in the shim). Evaluations are polled in place from `in_flight` (`convergence_scheduler.rs`), and the broker admits at most one evaluation per target, excluding active targets (`eval_broker.rs:144`, `record_completion` removes the claim). A stop, restart or delete raises the target's lane signal (`supersede_workload_lane`, `handlers.rs:118`, `:1577`, `:1699`, `:1801`), which an in-flight launch observes and ends itself `Terminated` with `LaunchSuperseded` inside its evaluation. So a `Pending` current row read at hydration is never a launch in flight (V-7).
- **Not every first row is `Pending`.** `record_pending_launch` writes nothing when the launch holds no guest lease (`action_shim/mod.rs:227-229`); its first row is the final `Running`/`Failed` write with no `Pending` predecessor. Production provisioning always sets a lease address (`provision_and_inject_netns`, `:1468`); the case is reachable where the transport is absent. A first terminal row with no superseded row is a real write (D9).
- Wall clock: the shim has `tick.now_unix`; reclamation has an injected `clock`; the exit observer holds an injected `clock` only in its retry wrapper; `close_lost_launches` reads none (`state.clock` exists, `AppState.clock`). VM crash rows carry `stderr_tail: None`; that is a separate open problem and this design shows whatever the row holds.

The state is reachable in a real deploy (crash a deployed workload, then `describe`); no `Sim*`-only state is involved. Prior art: ADR-0078's research (bounded record plus scalar; Nomad's ring is per node and non-gossiped; a last-N blob in a merged row is disqualified; a bounded append-only table with eviction by the row's own writer is approved).

### Inherited deferral re-tested

ADR-0078 Alt-C rejected an append-only crash table "on cost and sequencing, not correctness", because "two additive fields close the gap with zero new primitives", and set a revisit trigger. The premise is broken by ADR-0105 and ADR-0411 (the fields have no producer). The trigger is met by R2. The table is taken in the bounded form the research approved (ADR-0427).

ADR-0338's consequence "nothing depends on a refusal's occurrence" is re-tested by D6: R1 makes the occurrence operator-observable, so the premise is overturned for observability. Its decision (no row, no charge, the occupancy check paces the wait) is kept unchanged.

## Wave: DESIGN / [REF] Decisions (proposed)

The recommended option of every decision below has no requirement violation on the store this platform runs today (single-node `LocalObservationStore`); the alternatives' violations are in each ADR. D10 states exactly what it does not claim for a replicated store. Build cost is stated in the ADRs and decided nothing. D2's recommendation is conditional on V-1.

| Id | Decision | ADR |
|---|---|---|
| D1 | One immutable termination record per ended allocation, keyed (workload, ordinal), appended by the same store mutation that writes the allocation's first terminal row; the row gains `ended_at` | 0427 |
| D2 | Terminations are counted on read from the incarnation's first ordinal and the ordinal of the newest record; restarts are the latest allocation's ordinal minus the first; nothing stored | 0428 |
| D3 | The visible history is the newest N records (proposed 10); every text a record carries (`detail`, `stderr_tail`, the typed reason's strings) is capped (proposed 4096 bytes each) | 0430 |
| D4 | History is per incarnation; a new teardown stage `RetiringHistory` retires the records at workload deletion | 0431 |
| D5 | `AllocStatusRow` drops `last_terminated` and `restart_count`; the layout and `TransitionReason` change in place (greenfield ruling 2026-12-28) | 0432 |
| D6 | A placement refused at guest-network admission is recorded as its own uncharged placement-refusal record with an exact per-incarnation count, shown on its own line, outside the termination count | 0436 |
| D7 | The CLI neutralises control characters in workload- and driver-authored text where it renders it | 0429 |
| D8 | A `Pending` allocation whose dispatch has returned is an outstanding launch: no successor is minted over it and the reconciler ends it through a new `EndLaunch` action in every branch | 0433 |
| D9 | `write_alloc_lifecycle` takes a write basis, `Create` or `Supersede`, from the row the writer holds; a `Supersede` over an absent row is a no-op | 0434 |
| D10 | The visible history is a function of the record set and the incarnation floor; physical deletion (eviction, retirement) is local reclamation, never a correctness input | 0435 |

### D1 to D5 in one view

Option set for where the history lives and how it is written, each against R1 to R8 (full text in ADR-0427): inherit two row fields at the first row of the replacement violates R1, R2, R4; derive at read from rows and occurrences violates R3 and exact count; one mutable per-workload row with counter and last N violates R4 and R3; records written by a separate call after the row violates R1 and R3; re-key the occurrence table violates R2, R3. Only immutable per-termination records appended in the row's own mutation have none. Count (ADR-0428): counter row violates R3, R4; stored sequence number violates R4; count of retained records violates R2 or R5; EventSeries run rows violate R4; deriving from the current allocation row violates R2 while the workload is `Deleting`; deriving from the newest record's ordinal has none given V-1. Retention (ADR-0430): EventSeries collapse violates R4; unbounded violates R5; last-1 violates R2; last-N immutable has none. Incarnation (ADR-0431): keep across redeploy violates R2 exactness and R6; leave at deletion violates R5 and R6; retire at deletion has none. Row fields (ADR-0432): keep both violates R2; remove has none.

### D6: placement refusals are recorded (ADR-0436)

Context: a guest-network admission refusal creates no allocation. R1 lists "rejected or failed launch"; the user reading is that a refused placement is inside R1. Problem: today it is a log line only, so an operator cannot see from `describe` that a workload lost placement races.

| Option | What it does | Requirement violations | Build cost |
|---|---|---|---|
| X1 | Write a charged `Failed` row for a refusal | R6-adjacent harm: a persistently full node exhausts the restart budget and finalises `BackoffExhausted` for a sound spec (reverses ADR-0338); consumes an ordinal, so V-1 and D2 change | reverse an accepted ADR, new reason use |
| X2 | Record each refusal as its own non-allocation record plus a per-node exact tally, uncharged, outside the termination count | None | a second record family, a tally cell, one write method, one read accessor, one render block, one retirement clause |
| X3 | Leave the refusal a log event | R1 (the occurrence is hidden from `describe`) | none |

Recommendation: X2 (ADR-0436). Design in full:

- **Record** `PlacementRefusalRecordV1` (`workload_id`, `alloc_id` the refused placement's id, `ordinal` the ordinal the placement would have taken, `node_id` the node whose pool refused, `cause: PlacementRefusalCause` = `AdmissionCapReached { held, retiring, cap } | LeaseRetiring | PoolExhausted`, `refused_at: UnixInstant`). It is not an allocation: no row, no occurrence, no ordinal consumed (an issue that wrote no row reuses its ordinal), no restart-budget charge, no change to `terminations`, `restarts` or `restart_budget`.
- **Keying.** `(workload, alloc_id)`. The id is freshly minted per placement and never reused, so keys are unique, and a re-dispatch of the very same action finds its record present and changes nothing.
- **Exact count without a stored global counter.** One tally cell per `(workload, node)`, `{ first_ordinal, count }`, written only by its own node in the same mutation that inserts the record, incremented only when the insert was new. A cell is single-writer and monotone, so a whole-row last-write-wins merge cannot lose an increment (the node's later write has the larger count). The count shown is the sum of the cells whose `first_ordinal` equals the current incarnation's `first_ordinal`; a cell of an earlier incarnation is ignored on read (D10).
- **Bound and retention.** The newest `PLACEMENT_REFUSALS_PER_WORKLOAD` records (proposed 10) by `(refused_at, alloc_id)` are visible; the writer's mutation reclaims older ones locally (D10). No free text: every field is fixed-size, so no text cap applies.
- **Retirement.** The same stage that retires terminations retires the refusal records and tally cells (D4).
- **Rendering.** A separate line `Refused placements N` and, only when N > 0, a block `Placement refusals (showing K of N)` newest first, each entry: time, node, cause. Not added to `Terminations`, `Restarts` or `restart_budget`; a refusal is not a termination because no allocation existed. An entry carries no allocation id on the wire.
- **Write failure exposure (stated, not hidden).** If the refusal arm's own store write fails, the arm returns the store error and the log event stands; the refusal is not replayed (the occupancy check then waits). The exposure is exactly an observation-store write failing at that instant, in which state every other write of the node also fails; its bound is one record per such failure.
- **ADR-0338 re-test.** Its decision stands unchanged. Its sentence "nothing depends on its occurrence" is replaced on approval: the occurrence is an operator-observable fact (R1) recorded durably, still uncharged.

### The inclusion rule (pinned)

**An allocation counts as a termination exactly when it produced an allocation row and that row ended.** Every ending counts: a start rejected by the driver, a provision failure, a fail-closed install, a launch superseded by a stop or restart, a launch lost with the control plane and closed at boot, a launch ended by `EndLaunch`, an operator stop, a crash, a probe kill, platform reclamation, a natural exit. A refusal at guest-network admission produces no row; it is a placement refusal (D6), counted on its own line.

It differs from the reconciler's restart budget (`restart_counts`, `basis_attempts`, `is_launch_abandoned`, ADR-0078 D3): the budget counts the attempts the planner charges against `restart_policy`, excludes rows ended `Terminated` with `LaunchSuperseded` or `LaunchLostWithControlPlane`, and gates the next restart. The termination count counts every ended allocation and gates nothing. A launch ended by `EndLaunch` is `Failed`, so the budget charges it and the history shows it. `restart_budget` on the wire is unchanged.

### D7

Decision unchanged; its sink list names the termination-history renderer and the multi-line classification of `format_service_failed_block` is corrected (ADR-0429). Violations of not doing it: R7. Cost: one function and one render acceptance.

### D8: an outstanding launch is ended in every branch (ADR-0433)

Premise: § Premise, the dispatch-error bullet. The defect is a class (every return after the `Pending` write that leaves the row `Pending`).

| Option | What it does | Requirement violations | Build cost |
|---|---|---|---|
| P1 | The failed-Running-write arm also ends the `Pending` row `Failed` in a second write | R1, R3, `LowerAllocationsEnded`: the store that rejected the first write is asked again; other returns are not covered | one write in one arm |
| P2 | `start_rules` mints no successor over a `Pending` current, nothing else | R1, R3 (liveness): the row is ended only by the next boot | one withheld case |
| P3 | A `Pending` row is an outstanding launch; every branch of `WorkloadLifecycle` (run, stopped, withdrawn, `Deleting`) emits `EndLaunch` for it and mints nothing; the executor cleans up, then ends the row `Failed` with a typed reason | None | one `Action` variant, planner emission in four places, one shim arm, one reason variant |
| P4 | The reconciler re-dispatches the outstanding launch under the same id | R1, R3: never ended, no charge, a persistent failure repeats a VM start and stop without bound | one planner case |

Recommendation: P3. A Pending row in a workload that is stopped, withdrawn or `Deleting` has no other owner: `plan_teardown` and the stop and GC branches stop only `Running` rows, and `stage_satisfied(EndingAllocations)` requires no `Pending` row (`allocation_is_live`, `workload_lifecycle.rs:2273-2283`), so without `EndLaunch` in those branches a stuck `Pending` blocks deletion until a reboot. Premise: V-7 (held).

### D9: a late write over a retired row (ADR-0434)

Premise: terminal-alloc-retirement (proposed) deletes terminal allocation rows. A writer whose read precedes the retirement and whose write follows it finds no row, which D1's rule would read as a first write: it recreates the row and appends a record to a deleted workload. At HEAD no row is deleted; the state is reachable only once retirement lands. **Placement (ruled on correctness only).** Both placements are equally correct once both features landed. D9 stays here because the property it protects, "a deleted workload holds no termination record", is this feature's invariant (`IncarnationScoped`), and D1's rule must be correct whichever feature lands first. **Ordering dependency.** The `Supersede` arm is production-reachable only after retirement lands; before that it is covered by store conformance on both adapters and no production claim is made. If retirement lands first, it carries the basis parameter as specified in ADR-0434 and this feature adds D1 over it. **Conformance driver if retirement has not landed.** The actions `Retire` and `LateSupersede` drive retirement's `retire_allocations`, which does not exist; the modeler splits them out of the base machine (§ Formal protocol model), so the base driver drives only actions production can take at HEAD, and the retirement-dependent driver (runs `CountSurvivesRowRetirementWhileDeleting`, `LateWriteAfterRetirementIsNoOp`) is authored when retirement's port exists and until then is gated `#![cfg(any())]` with the `pending-owner-api` marker naming `retire_allocations` (`.claude/rules/testing.md`).

| Option | What it does | Requirement violations | Build cost |
|---|---|---|---|
| W1 | Nothing | R3, R6: a late write recreates a retired row and appends a record to a deleted workload | none |
| W2 | Append only when the ordinal exceeds every retained ordinal | R3 after the history is retired (none retained, so a straggler appends); the row is still recreated | one comparison |
| W3 | A required basis `Create` or `Supersede`; `Supersede` over an absent row writes nothing | None | one required parameter on the one route, every call site names it, both adapters |
| W4 | A second write method for supersession | None | V-2's sole route becomes two |

Recommendation: W3.

### D10: the replicated shape (ADR-0435)

Context: the observation store is single-node at HEAD (`LocalObservationStore`, redb); `CorrosionStore` is open work (#68, #69). The platform's deletion discipline for a replicated store is ADR-0007 (a delete is a tombstone swept by age, default 72 h; `alloc_status` is `SweepPolicy::Never` and physical removal of terminated-allocation rows is expressly out of scope there). #337 (open, no comments) is the spike on watermark-based pruning of never-reused-id rows under gossip; it is unresolved. Problem: eviction beyond N and retirement at deletion are deletes; under gossip a plain delete is re-delivered by any peer holding an older copy.

| Option | What it does | Requirement violations | Build cost |
|---|---|---|---|
| G1 | Eviction and retirement are per-record tombstones swept by age (ADR-0007) | R5 once a node is partitioned longer than the sweep window (a swept tombstone no longer suppresses the old copy; ADR-0007's own limit); depends on the unbuilt `TombstoneSweeper` and a new sweep class (#68, #69) | a tombstone column, sweep policy, read filter |
| G2 | A replicated per-workload max-register watermark prunes rows at merge (the #337 shape) | unproven: #337 is open and asks whether it is possible under CR-SQLite; ADR-0415 rejected the watermark for allocation rows | depends on the spike |
| G3 | The visible history is computed at read from the record set and the incarnation floor: the newest N records with ordinal at or above `first_ordinal`; deletion is local reclamation, a storage optimisation whose resurrection changes nothing visible | R4, R6, R3: none. R5 on a replicated store: resurrection churn between local reclamation and anti-entropy is bounded only by the store's replicated-deletion mechanism (#68, ADR-0007, #337), which is unbuilt; **not claimed** | read accessors take `first_ordinal`; the retire stage reads a physical "held" fact |

Recommendation: G3. Correctness (R1 to R4, R6 to R8) holds on any store and does not depend on an unbuilt mechanism, because ordinals are monotone across incarnations of one workload id (the floor is `1 + the highest in-scope ordinal` at completion), so a record below `first_ordinal` belongs to an earlier incarnation by construction, and an evicted old record that returns is older than the newest N and is invisible. Counts are eventually exact: a node that has not yet merged the newest record under-counts until it does, as it shows the row itself late. R5 holds exactly on today's single-node store; it is not claimed on a replicated one. **This goes to the user as a sequencing decision** (§ User decisions).

## Wave: DESIGN / [REF] Interface contracts

### 3.1 `overdrive-core`: records, row, store

Constants: `TERMINATION_RECORDS_PER_WORKLOAD: usize = 10`; `TERMINATION_TEXT_MAX_BYTES: usize = 4096`; `PLACEMENT_REFUSALS_PER_WORKLOAD: usize = 10`. All proposed values for the user's approval.

`TerminationRecordV1` (`pub type TerminationRecord = TerminationRecordV1`; envelope `TerminationRecordEnvelope::V1` per ADR-0048, born at V1, not re-exported from the crate root; archive and decode through `archive_for_store` and `from_store_bytes`):

| Field | Type | Meaning and reader |
|---|---|---|
| `workload_id` | `WorkloadId` | owner; part of the key |
| `ordinal` | `AllocationOrdinal` | the ended allocation's ordinal; part of the key; read by the count and the visibility rule; not on the wire |
| `alloc_id` | `AllocationId` | the ended allocation; wire |
| `state` | `AllocState` | `Failed` or `Terminated` only; wire |
| `reason` | `Option<TransitionReason>` | the row's typed cause with every string payload capped (below); wire |
| `detail` | `Option<String>` | the row's `detail`, end-kept, at most `TERMINATION_TEXT_MAX_BYTES`; wire |
| `terminal` | `Option<TerminalCondition>` | the row's terminal claim at the first terminal write; its reader is the wire `exit_code`, which at HEAD derives from the row's `terminal` (`handlers.rs:171-177`, `Completed`/`Failed`), and the operator-stop versus system-stop cause |
| `stderr_tail` | `Option<String>` | the row's `stderr_tail`, end-kept, at most `TERMINATION_TEXT_MAX_BYTES`; wire |
| `text_truncated` | `bool` | true iff `detail`, `stderr_tail` or any reason string was shortened; wire |
| `started_at` | `Option<UnixInstant>` | the row's `started_at`; `None` when the allocation never ran; wire |
| `ended_at` | `UnixInstant` | the row's `ended_at` (owned by ADR-0427); wire |

`node_id` is not carried: no reader exists in the count, the wire, the render or the visibility rule, and the writer's node is single per ordinal by construction. A requirement that needs it adds it with its reader.

`TerminationRecord::from_ended_row(row: &AllocStatusRow) -> Result<TerminationRecord, TerminationRecordError>`: pure, return-only. Precondition: `row.state.is_terminal()` and `row.ended_at.is_some()`. Error variants: `NotTerminal`, `MissingEndTime`. The store surfaces them as a pass-through `#[from]` variant of `ObservationStoreError` (no separate `EndTimeMismatch` variant; a non-terminal row's `ended_at` has no reader and is not checked).

**Text bounding (one choke point).** `from_ended_row` bounds every guest- or host-authored string it copies: `detail`, `stderr_tail`, and every `String` payload of `reason` through the pure `TransitionReason::capped(&self, max_bytes) -> (TransitionReason, bool)`, an exhaustive `match` in `overdrive-core` so a new variant fails to compile until it declares its strings. A `Vec<String>` payload (`VmHypervisorAbsent.searched`) keeps whole leading elements up to `max_bytes` in total. The cut is `trunc_end(text, max) -> (String, bool)`, pure and total: keeps the end; the cut point moves forward to the next `char` boundary; never panics for any input including `max = 0`; the flag is computed after the boundary adjustment and is true iff the output is shorter than the input; an input at or under `max` is returned unchanged and unflagged; a lossy-decoded U+FFFD straddling the cut is an ordinary multibyte character handled by the same rule. Obligations (proptest, DISTILL): output is valid UTF-8, at most `max` bytes, a suffix of the input, flagged iff shorter, idempotent, on multibyte inputs, on inputs ending in U+FFFD runs, and for `max` smaller than one character. Worst case per record is 2 capped texts plus at most 3 capped strings of a reason variant (`VmKernelFormatUnsupported` at HEAD): 5 × 4096 B plus fixed fields ≈ 21 KiB. V-5 closes with this cap.

`PlacementRefusalRecordV1`, `PlacementRefusalCause` and `PlacementRefusalTally` are as in D6; `PlacementRefusalRecordEnvelope::V1` and `PlacementRefusalTallyEnvelope::V1`, born at V1.

`AllocStatusRow` (ADR-0432): removes `last_terminated` and `restart_count`; adds `ended_at: Option<UnixInstant>`. `AllocStatusRowV1` changes in place (greenfield ruling 2026-12-28, random-allocation-identity § 3.1): no `AllocStatusRowV2`, no `From<V1>`; `FIXTURE_V1` is regenerated and the envelope's `discriminant_offset_from_end` is re-pinned in the same commit; the supported upgrade is discarding the observation redb file. `LastTerminated`, `CrashFacts` and the snapshot constructor are deleted. `TransitionReason` gains `LaunchDispositionLost` appended after the existing variants; it is embedded in `AllocStatusRowV1.reason` and in `AllocLifecycleOccurrenceRowV1.reason`, both of whose envelopes have one variant, so both change in place: the occurrence row's layout is unchanged by an appended unit variant, so its fixture is unchanged and re-verified; the status row's fixture is regenerated for the layout above.

`ObservationStore` gains five methods (required, no default; every implementer is touched: the two adapters and about a dozen forwarding or test stores, `GatedObs` among them):

- `async fn workload_terminations(&self, workload_id: &WorkloadId, from: AllocationOrdinal) -> Result<Vec<TerminationRecord>, ObservationStoreError>`: read-only; the newest at most `TERMINATION_RECORDS_PER_WORKLOAD` records with `ordinal >= from`, ordered by ordinal ascending. An undecodable record is skipped with one `observation.row.skipped` warning.
- `async fn workload_placement_refusals(&self, workload_id: &WorkloadId, from: AllocationOrdinal) -> Result<PlacementRefusalHistory, ObservationStoreError>`: read-only; `PlacementRefusalHistory { count: u64, retained: Vec<PlacementRefusalRecord> }`; `count` is the sum of the workload's tally cells whose `first_ordinal == from`; `retained` the newest at most `PLACEMENT_REFUSALS_PER_WORKLOAD` records with `ordinal >= from`, ordered by `(refused_at, alloc_id)` ascending.
- `async fn record_placement_refusal(&self, record: PlacementRefusalRecord, first_ordinal: AllocationOrdinal) -> Result<(), ObservationStoreError>`: one atomic mutation: insert the record if the key is absent; only when it was absent, bump the writer node's tally cell (reset it to 1 when the cell's `first_ordinal` is older than `first_ordinal`); reclaim older records beyond the bound. Idempotent per key. Emits no subscription event.
- `async fn workload_history_held(&self, workload_id: &WorkloadId) -> Result<bool, ObservationStoreError>`: read-only; true iff any termination record, placement-refusal record or tally cell of the workload exists at any ordinal (the physical fact the deletion stage observes).
- `async fn retire_workload_history(&self, workload_id: &WorkloadId) -> Result<(), ObservationStoreError>`: deletes every termination record, placement-refusal record and tally cell of the workload in one mutation. Idempotent. Emits no subscription event.

`pub enum AllocWriteBasis { Create, Supersede }`. `write_alloc_lifecycle(row, source, basis: AllocWriteBasis)` is the one write route; the parameter is required. **The basis comes from the row the writer holds for this allocation**: `Supersede` when the writer read a row (`prior_row`) or wrote one (`pending_row` from `record_pending_launch`), `Create` only when it holds none. So the start arms' final `Running`/`Failed` write passes `Supersede` whenever `record_pending_launch` wrote a `Pending` row, although `prior_row` is `None` (`action_shim/mod.rs:2231` read once; the final write at `:2575-2635`; Restart arm `:3221-3222` passes `prior = None`); it passes `Create` only for a launch with no lease (no `Pending` row) and no prior. `record_pending_launch` passes `Create` (or `Supersede` over a prior). The exit observer, `StopAllocation`, `FinalizeFailed`, `EndLaunch`, reclamation and `close_lost_launches` pass `Supersede`. Contract, in one atomic mutation with the row and its occurrence:

- **`Supersede` over an absent row writes nothing and returns `Ok(None)`**: no row, no occurrence, no record, no event. The decision is in the same mutation as the write.
- Postcondition, newly-terminal write (`current.state.is_terminal()`, the superseded row absent under `Create` or non-terminal or unreadable, and the write dominates): exactly one record `from_ended_row(&current)` is present at `(workload, ordinal)` afterward; an existing record at that key is left unchanged; records beyond `TERMINATION_RECORDS_PER_WORKLOAD` (lowest ordinals) are reclaimed in the same mutation. The appended record is never the one reclaimed: by `LowerAllocationsEnded` an allocation ends for the first time while it is the highest allocation of the incarnation.
- A terminal-to-terminal write, a non-terminal write and a non-dominating write leave the record set unchanged.
- A write that would append a record from a terminal row with `ended_at == None` returns the `from_ended_row` error and writes nothing. A terminal-to-terminal write forwards the stored `ended_at`.
- Invariant (single-node store): no terminal row of an allocation exists in the store without its record in the same committed state, except after retirement (ADR-0431) or reclamation beyond the bound (ADR-0430). On a replicated store the row and its record are two replicated facts and agree once merged (ADR-0435).

Writers: every terminal writer supplies `ended_at` from its injected clock: the shim arms from `tick.now_unix`, reclamation from its `clock`, `handle_exit_event` from the clock its caller already holds, `close_lost_launches` from `state.clock`. `build_alloc_status_row` takes `ended_at` as a required argument beside `started_at`; `FinalizeFailed` and every terminal-to-terminal writer forward the prior row's value.

Writers over an absent row: the exit observer and `StopAllocation` write nothing when the prior they read is absent. The `StopAllocation` re-read inside its two-proposal loop (`action_shim/mod.rs:3510-3513`, `Ok(None) => unreachable!`) treats an absent prior as "retired, nothing to write" and ends the arm after its cleanup.

### 3.2 `overdrive-core`: the count

`IncarnationTerminations` (pure, return-only; no store access):

- `terminations(first_ordinal: AllocationOrdinal, newest_record: Option<AllocationOrdinal>) -> u32`: `0` for `None` or when `newest_record < first_ordinal`; else `(newest_record - first_ordinal) + 1`.
- `restarts(first_ordinal: AllocationOrdinal, latest_allocation: Option<AllocationOrdinal>) -> u32`: `0` for `None`; else `latest_allocation - first_ordinal`, never below zero. Under V-1 the incarnation's allocations are `first_ordinal..=latest` and every allocation after the first is a restart, so the earlier formula's two branches both equal this; it reads no record.

`first_ordinal` is `max(floor, 1)` of the head's `alloc_floor`; `newest_record` is the highest ordinal among the records `workload_terminations(workload, first_ordinal)` returns; `latest_allocation` is the highest in-scope held row ordinal. Precondition (V-1): the allocations of the incarnation are exactly the ordinals `first_ordinal` to the latest, without gaps, and every one below the latest has ended; with the atomic record write (D1) and newest-kept visibility (D3), the ended allocations are then exactly `first_ordinal` to `newest_record`. Behaviour when the precondition does not hold is not specified; V-1 and the model exclude it.

The count reads the records and the floor, not the current allocation row, so it is the same before and after allocation rows are retired and while the workload is `Deleting`. It is `0` once deletion has retired the history. `restarts` needs the latest allocation row, which retirement removes at deletion: the handler returns it only while the workload is `Declared`.

### 3.3 Wire and CLI (`overdrive-control-plane/src/api.rs`, `overdrive-cli`)

`AllocStatusResponse` gains `terminations: TerminationHistoryBody` and `placement_refusals: PlacementRefusalBody` (serde default, always present):

- `terminations.count: u32`; `terminations.restarts: Option<u32>`, `None` while the head is `Deleting`; `terminations.retained: Vec<TerminationRecordBody>` oldest first, at most `TERMINATION_RECORDS_PER_WORKLOAD`, each `alloc_id`, `state` (`AllocStateWire`), `reason`, `detail`, `exit_code` (projected from `terminal` as at `handlers.rs:171-177`), `terminal`, `stderr_tail`, `text_truncated`, `started_at`, `ended_at`. No ordinal.
- `placement_refusals.count: u64`; `placement_refusals.retained` oldest first, at most `PLACEMENT_REFUSALS_PER_WORKLOAD`, each `node_id`, `cause`, `refused_at`.

`AllocStatusRowBody` drops `restart_count` and `last_terminated`; `LastTerminatedBody` is deleted; `api/openapi.yaml` is regenerated (`cargo run -p overdrive-control-plane --bin openapi -- generate`, gated by `... -- check` and `tests/integration/openapi_gate.rs`). The handler (`alloc_status`, `handlers.rs:1880-2190`, which decodes the head itself and does not use `read_head`) computes `count` from the head floor and `workload_terminations`, and `restarts` from the in-scope rows it already reads.

**Response size.** Typical under 10 KiB. Worst case from retained records: 10 records × about 21 KiB raw ≈ 205 KiB, up to about 1.2 MiB when every byte is a control character JSON-escaped to six bytes; refusals add under 2 KiB. The handler's existing per-row list is unbounded and is unchanged. `describe` is an operator request, not a hot path; no measurement is requested.

**`Deleting`.** `Terminations` and the history are exact from the records the deletion has not yet retired; no `Restarts` line. After the history stage has run, `count` is `0`, the history empty, and `Refused placements` is `0`.

`overdrive workload describe`: summary lines `Restarts` (omitted when `None`), `Terminations`, `Refused placements`; a block `Termination history` newest first (end time, state, reason text, exit code or signal when present, `detail`, `stderr_tail` lines, `(showing K of N)` when `count` exceeds the retained, a marker on a truncated entry); a block `Placement refusals (showing K of N)` only when N > 0. The per-row `Restarts` column and the `last terminated:` block (`render_last_terminated_detail`, `render.rs:566-609`) are removed. All entry text passes through ADR-0429's neutraliser. Exact layout is the crafter's.

### 3.4 Deletion stage

`TeardownStage::RetiringHistory` (`overdrive-core/src/aggregate/lineage.rs`; `#[serde(rename_all = "snake_case")]`, so the wire literal is **`retiring_history`**; `as_str` gains the arm; declared last in the enum and in `DECIDED_STAGES`, which becomes five). `DeletionFacts` gains `history_held: bool`, observed from `workload_history_held` through the `ObservationStore` in `HydrationContext`, read in `read_deletion_with_volume` after `read_deletion_of` returns a deletion, so only a `Deleting` head pays one prefix probe per evaluation and per `remaining_stages_of` call (`handlers.rs:833-862`, whose callers are `deleting_refusal`, `teardown_remaining` at `:1605` and `alloc_status` at `:1972`). Hydration reads the observation store through `ctx.observation_store`, the core port trait that `SimObservationStore` implements: the seven narrow read-ports exist for sources that are not core traits, so no eighth port is declared; this is the existing exception every observation read in hydration uses (`alloc_status_rows` in `hydrate_workload_lifecycle_actual`).

`stage_satisfied(RetiringHistory)` is `EndingAllocations` satisfied and `!history_held`, so the remaining list never gains a stage as allocations end. `plan_teardown` emits `Action::RetireWorkloadHistory { workload_id, correlation }` once `EndingAllocations` is satisfied and `history_held`, beside the other stage actions (no other stage is its prerequisite), paced like them (`paced_correlation` gains the arm). The shim executor calls `retire_workload_history`; a store error returns `ShimError` and the paced retry re-emits. `Action::CompleteWorkloadDeletion` is emitted only when no stage remains. Not persisted: recomputed from observation each tick.

Consumers of the new literal: `api.rs:189`, `:460`; `error.rs:433` and the 409 text (`error.rs:964-975`, joins `as_str`); `streaming.rs:403` (emits `Progress` on any change); `api/openapi.yaml:3076-3085` (enum list and description); `render.rs:199` `remaining_stages` (joins `as_str`; the CLI prints `Remaining  ..., retiring_history` and keeps no label table, so no CLI label change); tests that pin four stages (`tests/integration/workload_deletion/support.rs:213-250` `STAGES_IN_ORDER`, `workload_delete_render.rs:67-71`, `workload_describe_lifecycle.rs:79-87`, `workload_delete_stream_end.rs:32,72`, `workload_lifecycle.rs` unit tests of `DECIDED_STAGES`).

### 3.4a Outstanding launch

- `Action::EndLaunch { alloc_id: AllocationId, correlation: CorrelationKey }`; correlation `(target, spec_hash or deletion revision, "end-launch")` per the other lifecycle actions; at most one outstanding launch exists per workload (V-1), so no allocation id is needed in the purpose. New arms: `dispatch_single` (`action_shim/mod.rs:1908`, no wildcard) and the test-side exhaustive `action_terminal` (`overdrive-core/tests/acceptance/workload_lifecycle_terminal_decision.rs:655`). `EndLaunch` names an allocation and mutates its row, so it is added to the reclaim conflict rule: `ReclaimConflictAction::EndLaunch`, `reclaim_owner` (`action_shim/validate.rs:71`), `reclaim_action_owners` (`workload_lifecycle.rs:384`) and `is_alloc_mutating_action` (`:989`); their `_` wildcards would otherwise let a `ReclaimAllocationNetwork` and an `EndLaunch` name one allocation unchecked (R11).
- `TransitionReason::LaunchDispositionLost`: unit variant, appended; failure class; the row it ends is `Failed`, so the restart budget charges it (it is not `Terminated` with `LaunchSuperseded` or `LaunchLostWithControlPlane`, `is_launch_abandoned`).
- **Planner rule (position pinned).** An outstanding launch is an in-scope row in state `Pending`. `WorkloadLifecycle::reconcile_inner` emits `Action::EndLaunch` for each outstanding launch (in allocation-id order) in every branch and mints no ordinal, consulting no View field:
  1. **`Deleting`** (`plan_teardown`): while `EndingAllocations` remains, `StopAllocation` for each `Running` row and `EndLaunch` for each `Pending` row.
  2. **Stop intent** (`desired_to_stop && job.is_some()`, `:1042-1065`): `StopAllocation` for `Running`, `EndLaunch` for `Pending`; `stop_actions.is_empty()` counts both.
  3. **Withdrawn** (GC branch, `job` absent, `:1066-1109`): the same.
  4. **Run**: before `start_decision` and therefore before every `start_rules` gate (`job_attempt_fenced`, the operator-stop veto, `Draining`, natural exit) and before the capacity branch: any outstanding launch emits `EndLaunch`, returns the actions with the View unchanged, and reaches no gate. A fenced Job or a vetoed workload with a stuck `Pending` therefore still ends it.
  The doc comment of `plan_teardown` ("`Pending` rows end through lane supersession or boot reclamation") is corrected: lane supersession ends a launch in flight; `EndLaunch` ends one whose dispatch returned.
- **Executor (shim), contract.** Read the allocation's row. Absent: `Ok(())`, nothing written. Not `Pending`: `Ok(())`, nothing changed (the action names a launch that has since ended). `Pending`: attempt every cleanup step, report the first error, and write the row only when every step succeeded. The cleanup set is exactly what a dispatch that returned after its `Pending` row can leave held (Q1 of the trace): retire the guest-network lease, tear the network down, ask the owning driver to stop the allocation (`NotFound` is not an error; the Running-write-failure path ignored this result), release its supervision, and `mtls_lifecycle.stop_alloc` (the early `?` returns of the Running-write-failure path skip network teardown when it fails). It does **not** release the SVID (`SvidLifecycle`'s `¬running ∧ held → DropSvid`, `svid_lifecycle.rs:545-551`, drops it for a non-running allocation), the `alloc_drivers` index entry (inserted only after the Running write, `:2706`) or probe supervision (`on_alloc_running` runs only after it, `:2784`), because a `Pending` row never reached them; DELIVER re-traces each (V-7). Then write the row `Failed`, `reason: LaunchDispositionLost`, `terminal: None`, `started_at: None`, the `Pending` row's address, kind and ordinal carried, `ended_at` from `tick.now_unix`, `Supersede`. A store or cleanup error returns `ShimError` and the next evaluation re-emits. A `Supersede` over an absent row is `Ok(None)` and ends the arm. Idempotent. The executor has no `node_id` filter, as the `StopAllocation` arm has none: single-node action routing is the platform's Phase 1 shape (V-7); `close_lost_launches`, a boot-wide scan, filters on `row.node_id == state.node_id` (`vm_reclamation_boot.rs:243`).
- After the row is ended the current allocation is `Failed` and the existing restart path (budget, backoff) issues the next ordinal. Boot is unchanged: `close_lost_launches` ends `Pending` rows of a dead process.

### 3.5 Reuse analysis and contract shapes

| Component | Existing alternative | Verdict | Contract shape, universe, assertion |
|---|---|---|---|
| termination record family | `alloc_lifecycle_occurrences` (alloc-keyed, 64, no wall time or stderr, retired with the alloc) | new family: wrong key, bound and lifetime | bounded-change inside `write_alloc_lifecycle`: universe = {alloc row, its occurrence, the workload's record set}; store conformance asserts each write's record-set delta is one of {none, add one, add one and reclaim oldest} |
| placement-refusal family | none | new: a non-allocation fact | bounded-change inside `record_placement_refusal`: universe = {the record, the writer node's tally cell}; delta is one of {none, add one and bump, add one, reset and reclaim} |
| `write_alloc_lifecycle` | itself | extend: record append (D1), basis (D9) | bounded-change; `Supersede` over an absent row: universe = {}; adapter equivalence drives both adapters through one sequence including a retired-row case |
| `EndLaunch` action, planner cases, shim arm | `StopAllocation` arm (cleanup), `end_launch`, `close_lost_launches` | extend: reuses the stop arm's cleanup steps and the `end_launch` row builder; no action ends a `Pending` row with an honest cause | planner cases pure-function (rows in, actions out); executor bounded-change: universe = {the one allocation's row, occurrence, record, lease, network, driver process, supervision, intercept} |
| `TerminationRecord::from_ended_row`, `trunc_end`, `TransitionReason::capped`, `IncarnationTerminations` | none | new | pure-function; proptests |
| `AllocStatusRow`, `build_alloc_status_row` | itself | extend in place | pure-function (builder) |
| read accessors (`workload_terminations`, `workload_placement_refusals`, `workload_history_held`) | `alloc_status_rows` | new read-only accessors | pure read; no write method on the read path |
| `retire_workload_history`, teardown stage and action | `plan_teardown` stages | extend | bounded-change: the workload's history families only; idempotent |
| `describe` handler and renderer | `in_scope_alloc_rows`, `render_last_terminated_detail` | reuse the scope read; replace the renderer | pure-function (render) |
| neutraliser (ADR-0429) | none | new, CLI crate | pure-function |
| restart budget (`restart_counts`) | n/a | untouched | single restart authority stays in `WorkloadLifecycle` (ADR-0087) |

C4, component level of the changed subsystem:

```mermaid
C4Component
  title Termination history: writers, store and readers
  Container_Boundary(cp, "overdrive serve") {
    Component(writers, "Terminal writers", "shim arms, exit observer, reclamation, boot closer", "End allocations through the sole write route")
    Component(refuse, "Placement refusal writer", "shim Start and Restart arms", "Records a refused placement beside the history")
    Component(store, "ObservationStore", "write_alloc_lifecycle, record_placement_refusal", "Writes row, occurrence and termination record in one mutation; records refusals")
    Component(plan, "WorkloadLifecycle", "reconciler", "Issues ordinals; ends outstanding launches; retires history at deletion")
    Component(api, "alloc status handler", "HTTP", "Counts from ordinals and reads the visible history")
  }
  Container(cli, "overdrive CLI", "workload describe", "Renders history through the neutraliser")
  Rel(writers, store, "ends allocations through")
  Rel(refuse, store, "records refusals in")
  Rel(plan, store, "retires history in")
  Rel(api, store, "reads records and rows from")
  Rel(cli, api, "requests allocation status from")
```

### 3.6 Pinned conformance projection

| Model variable | Production owner accessor |
|---|---|
| `rows` (ordinal, state class) | `ObservationStore::alloc_status_rows()` filtered to the workload |
| `recs` | `ObservationStore::workload_terminations(&WorkloadId, from)` with `from` = ordinal 1; each record's `TerminationRecord::ordinal` |
| `refs`, `refCnt` | `ObservationStore::workload_placement_refusals(&WorkloadId, first_ordinal)`: `retained` and `count` |
| `phase`, `floor` | `WorkloadHead.phase` and `WorkloadHead.alloc_floor` through `handlers::read_head` (`handlers.rs:742`) |
| `termCnt` | `IncarnationTerminations::terminations` over `first_ordinal` and the newest returned record's ordinal |
| `restartCnt` | `IncarnationTerminations::restarts` over `first_ordinal` and the highest in-scope row ordinal (while `Declared`) |
| `histHeld` | `ObservationStore::workload_history_held` |
| `stuck`, `endReq`, `intent`, `seen` | not projected: the driver drives the dispatch error through the shim's error path, the intent through the stop and withdraw handlers, and reads the effect in `rows` and `recs` |

Driving ports: `Evaluate` through `run_convergence_tick`; `Launch`, `EndLaunch`, `DispatchReturnsErr`, `EndBy`, `Restamp`, `Boot`, `Refuse` through the shim arms, the exit observer, reclamation and `close_lost_launches`; `RetireHistory` through `Action::RetireWorkloadHistory`; `DeleteBegin`, `DeleteComplete`, `Redeclare`, stop and withdraw through the handlers and the teardown planner; `Retire` and `LateSupersede` through retirement's `retire_allocations` (D9). No `Sim*` adapter feeds a projected variable.

## Wave: DESIGN / [REF] Observable behaviour (acceptance criteria)

- After a crash and the replacement reaching `Running`, `describe` shows `Restarts` one higher and a history entry with its reason, exit code or signal, end time and stderr tail where the driver gave one.
- Three crashes give `Restarts 3`, `Terminations 3` and three entries. After more than ten, `Terminations` is the exact count, ten entries show, and the note names the shortfall.
- A launch rejected by the driver, a provision failure, a fail-closed install and a launch abandoned at boot each add one entry and one termination; a failed first launch followed by a successful retry shows `Restarts 1` and the rejection in the history.
- Operator `workload restart`, a probe kill, platform reclamation and an operator stop each add one entry. A job that completes adds one.
- A terminal-to-terminal re-stamp adds no entry. Two terminal writers racing to end one allocation leave exactly one entry.
- The count and entries survive retirement of every old allocation row, a control-plane restart and a crash at any point of the restart path.
- After `workload delete` and redeploy, `Restarts`, `Terminations` and `Refused placements` are 0 and the history is empty; after deletion completes the workload holds no record.
- Text in an entry is capped and flagged, including the typed reason's strings; with D7, no control character other than tab reaches the terminal from entry text.
- A placement refused at admission adds one placement-refusal entry and one to `Refused placements`, and does not change `Terminations`, `Restarts` or `restart_budget` (D6).
- A launch whose Running write failed and whose dispatch returned an error is ended by the next evaluation with one entry (reason `LaunchDispositionLost`) and one termination, and no successor allocation exists before that entry does; the same holds when the workload is stopped, withdrawn or `Deleting` (the stuck `Pending` ends and deletion completes).
- While a workload is `Deleting`, `Terminations` and the history are exact until the history stage runs, and no `Restarts` line shows.
- A write that lands after its allocation row was retired creates no row and no entry.

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| allocation terminal row | the ending writer through the store | the allocation has ended | the writer's own cause | none new |
| termination record | `write_alloc_lifecycle` | this allocation's first end is recorded | the row and the writer's held row | allocation state, restart budget |
| placement-refusal record | the refusing shim arm through `record_placement_refusal` | this refusal happened | the pool's refusal | allocation states, restart budget, ordinals, capacity wait |
| workload deletion completion | `WorkloadLifecycle` teardown | the workload holds no state | the stage set | existing stage meanings |
| allocation `Pending` row | the shim's launch dispatch while it runs; `WorkloadLifecycle` (through `EndLaunch`) once it has returned; boot for a dead process | a launch is outstanding and has no disposition yet | the dispatch's own writes | successor minting, the restart budget |

### Changed Assumptions

- `start_decision` (`workload_lifecycle.rs:1852-1863`): "a fresh placement over a live row that is not an intentional stop (any non-stopped row) is not restarted, so it is no wait" treats a `Pending` current as a launch in flight at the attachment cap (`launch_in_flight`, answer `NothingOwed`). D8 changes the meaning: a `Pending` current is a launch whose dispatch has returned; `EndLaunch` is emitted before `start_decision`, so a `Pending` current never reaches this branch, and at the cap the launch's lease is released by `EndLaunch`, which frees the slot. DELIVER removes `Pending` from `launch_in_flight`.
- `plan_teardown` doc (`:2357-2361`): "`Pending` rows end through lane supersession or boot reclamation, so are not stopped here" becomes: lane supersession ends a launch in flight; `EndLaunch` ends a returned one.
- ADR-0338 consequence "nothing depends on its occurrence": replaced by D6; its decision is unchanged.

### Gate G-2: `LaunchOutstanding` (D8)

- **Existing evidence:** ADR-0353 and ADR-0355 (`Pending` is the launch record; boot ends a `Pending` row of a dead process); `reconciler_runtime.rs:1745` awaits the dispatch inside the evaluation; one evaluation per target (`eval_broker.rs:144`); production path `run_convergence_tick` to the four planner branches to `EndLaunch`, and the shim `StartAllocation` arm to `write_alloc_lifecycle`.
- **Owner:** `WorkloadLifecycle` for the decision; the shim for the effect.
- **Promise:** no successor ordinal is minted while an allocation has not ended, and an outstanding launch is ended whatever the workload's intent or phase.
- **Affected state:** successor minting, deletion's `EndingAllocations`, and the one `Pending` row's end.
- **Failure projection:** the end write or a cleanup step fails: `ShimError`, the row stays `Pending`, the next evaluation re-emits and still mints nothing; duplicate: idempotent; the row advanced or was retired: `Ok(())`; process death: boot's `close_lost_launches`.
- **Explicitly unaffected:** a `Running` or terminal current allocation; the capacity wait when no `Pending` row exists (ADR-0338: a refusal writes no row); the restart budget (it charges the `Failed` row like any failed launch); allocation states other than a `Pending` row.
- **Ordering:** after the dispatch returned (a later evaluation), before any successor ordinal and before every `start_rules` gate; consumes the existing evaluation pacing.
- **Counterexample:** a `Pending` row read while its launch is in flight would make `EndLaunch` kill a live launch; the dispatch is awaited inside its evaluation and one evaluation per target runs at a time (V-7). A second counterexample for the branch placement: emitting only in the run branch leaves a stuck `Pending` in a `Deleting` workload with no owner, and deletion never passes `EndingAllocations`.
- **Evidence lane:** Quint model (all intents and phases); a seeded `overdrive-sim` invariant over an injected Running-write failure in each branch; store-failure acceptance through `StartAllocation` and `RestartAllocation`.

### Gate G-1: `RetiringHistory`

- **Existing evidence:** ADR-0383 and ADR-0384; `plan_teardown` and `stage_satisfied` (`workload_lifecycle.rs`), `Action::CompleteWorkloadDeletion` to `complete_workload_deletion::dispatch`.
- **Owner:** the `WorkloadLifecycle` teardown planner.
- **Promise:** when `CompleteWorkloadDeletion` is emitted, the workload holds no termination record, placement-refusal record or tally cell.
- **Affected state:** deletion completion only.
- **Failure projection:** a store error is a `ShimError` and a paced re-emission; duplicate: idempotent; cancelled: re-decided next tick; restart: the stage remains and is re-decided from observation.
- **Explicitly unaffected:** allocation states, restart budget, `describe` of a live workload, address release, volume erase, service purge.
- **Ordering:** after `EndingAllocations`, before completion; consumes the existing teardown pacing.
- **No late record.** After `EndingAllocations` no terminal write adds a record: a `Create` writer (the lease-less launch's first row) runs inside a dispatch, and the delete handler's lane signal ends an in-flight launch inside its evaluation, so the teardown evaluation, which the broker admits only after that evaluation completed (`eval_broker.rs:144`, `record_completion`), meets a finished launch; later writers are `Supersede` (D9), which over a retired row write nothing. Refusal records are written inside the same serialised dispatch.
- **Counterexample:** retire before `EndingAllocations` is satisfied: a running allocation ends afterwards and its record outlives deletion, then appears in the redeclared workload's history.
- **Evidence lane:** Quint model and a seeded `overdrive-sim` invariant over the teardown trajectory; store conformance for idempotent retirement.

Required boundary scenarios G-1: gate available; store unavailable (typed error, paced retry, deletion does not complete); unrelated states unchanged; late terminal write cannot add a record after retirement; control-plane restart mid-stage re-decided; feature absent (no family: the stage is the last to land).

Required boundary scenarios G-2: end succeeds (the `Pending` row ends `Failed`, the successor follows) in each of the four branches; end write or cleanup unavailable (typed error, row stays `Pending`, no successor, re-emitted); a `Running` current (no `EndLaunch`); a launch refused at admission (no row, no `EndLaunch`, the capacity wait unchanged, one refusal record); late success (a `Supersede` over the ended row is terminal-to-terminal and adds no record); control-plane restart with a `Pending` row (boot closes it); feature absent (a `Pending` current mints a successor, the behaviour this decision removes).

## Wave: DESIGN / [REF] Formal protocol model

Required: this design adds a multi-writer, crash-sensitive write rule, a late-write rule, an outstanding-launch rule across four branches, a refusal record and a deletion stage, and its count relies on the mint and fence of another protocol. The spec is `specs/quint/termination-history/` (specs, `checks.toml`, `hazard/`, `evidence/`, `README.md`; the modeler owns them). It restates the mint, fence and floor of `specs/quint/random-allocation-identity/` at its abstraction.

**The spec as it is.** One workload; ordinals, floor, held rows (`Pending | Running | Failed | Terminated`), the retained record set, environment variables `stuck`, `endReq`, `seen`, ghosts `ended`, `alloc`, `dupRec`, `histGone`, `hiIssued`, `pend`. Actions: `Evaluate(mode)` with modes `none`, `direct`, `refuse`, `c2`, `pending`; `Launch`, `DispatchReturnsErr`, `EndLaunch`, `EndBy(ord, src)` for `exit`, `stop`, `probe`, `reclaim`, `LateSupersede`, `Restamp`, `Retire`, `AppendRec` (hazard only), `Crash`, `Boot`, `DeleteBegin`, `RetireHistory`, `DeleteComplete`, `Redeclare`, `Idle`. The count is derived from the floor and the highest retained ordinal; `restartCnt` is `termCnt` minus one when no allocation follows the newest ended one. Invariants (one exhaustive check, `Safety`): `ExactCount`, `ExactRestarts`, `NoHiddenTermination`, `WindowIsNewest`, `Bounded`, `OneRecordPerAllocation`, `RecordIffEnded`, `DenseOrdinals`, `LowerAllocationsEnded`, `IncarnationScoped`. Liveness: `L_DELETE_COMPLETES` and `L_PENDING_ENDED`, with fairness on Overdrive's own actions. Six hazards (D1 `bugRecordInSeparateStep`, D2 `bugMintSkips`, D3 `bugNoEviction`, D4 `bugCompleteBeforeRetire`, D8 `bugMintOverPending`, D9 `bugLateWriteCreates`). Thirteen named runs on `th_conf_main`. Today `fTeardown` ends every non-terminal row including a stuck `Pending` with weak fairness, and the model has no stop-intent or withdraw case.

Execution model (README assumption): one atomic step of the store is one `write_alloc_lifecycle` mutation (row, occurrence, record, reclamation); one evaluation of `WorkloadLifecycle` mints at most one ordinal and issues one launch, or, over a `Pending` current, mints nothing and emits `EndLaunch`; a launch completes asynchronously; the environment may crash after the ordinal is issued and before the first row, after the first row, and between any two store mutations; boot ends `Pending` rows, and the reclamation drive that follows ends unsupervised non-terminal VM rows with `ReclaimAllocation`.

**Cost budget (22 checks today).** One exhaustive safety check (`th-safety`, TLC, `ci = false`, `timeout_secs = 1800`, **694.7 s** in `evidence/summary.md`); two liveness checks (`th-live-delete-completes` 15.6 s, `th-live-pending-ended` 14.8 s, `ci = true`, `timeout_secs = 900`); six hazards (`ci = true`, `timeout_secs = 900`); thirteen evaluator runs (`ci = true`). The prior text "all `ci = true`, under two minutes each" is false for `th-safety`. After the changes below the machine gains an intent variable, a refusal set and a tally, which enlarge `th-safety`; the modeler must report the new time. **Budget line, user decision (§ User decisions).**

### Changes for the modeler (this revision; remove from this delta once applied)

termination-history (decision ids in brackets):

1. [D8, H1] Add `intent: str` in `{"Run","Stopped","Withdrawn"}` with environment actions `SetIntent`. `Evaluate("pending")` is enabled in every `phase` (`Declared` with any intent, and `Deleting`) when the current is a stuck `Pending`; `Evaluate("none"|"direct"|"c2")` mint only when `phase == "Declared"` and `intent == "Run"`. `EndLaunch` is the only teardown or stop path for a stuck `Pending`: remove stuck `Pending` rows from `fTeardown`'s fair set (it ends only `Running` rows, as `plan_teardown`, the stop branch and the GC branch do); `Boot` stays. `L_PENDING_ENDED` must hold in every phase and intent, with fairness on `Evaluate("pending")`, `EndLaunch`, `Boot` only. `L_DELETE_COMPLETES` then requires `EndLaunch` for a stuck `Pending` in a `Deleting` workload. Add named run `StuckPendingEndedWhileStoppedAndDeleting` (stuck `Pending`, `SetIntent("Stopped")`, `Evaluate("pending")`, `EndLaunch`; then a second incarnation: stuck `Pending`, `DeleteBegin`, `EndLaunch`, `RetireHistory`, `DeleteComplete`). No new hazard (D8 keeps `bugMintOverPending`).
2. [D2, S-2] `restartCnt = if ins.size() == 0 then 0 else top - first` (read from the latest in-scope row, defined while `Declared`); no `newest` term. `ExactRestarts` unchanged.
3. [S-6] Replace runs `OperatorRestartRecorded`, `PlatformReclamationRecorded`, `ProbeKillRecorded` and their three `checks.toml` entries by one run `NonExitSourcesRecorded`: one trajectory with `EndBy(.., "stop")`, `"reclaim"`, `"probe"` for three successive allocations, asserting one record each and the exact count. Store conformance keeps one case per writer path in DISTILL.
4. [D6] Add `refs: Set[(int, int)]` (refused attempt, sequence id), `refCnt` derived from per-incarnation tally ghost `refTally`, action `Refuse` replacing the `refuse` evaluate mode's silence: records a refusal without touching `rows`, `alloc`, `ended`, `recs`, `hiIssued`, `crashes`. Invariants `ExactRefusals` (the derived count equals the ghost tally while `Declared` and while `Deleting` until `RetireHistory`), `RefusalsOutsideTerminations` (`recs`, `alloc`, `ended` and `DenseOrdinals` unaffected), `RefusalsBounded` (at most `RETREF` visible). `RetireHistory` clears `refs` and the tally; the model has an incarnation floor so a refusal of an earlier incarnation is invisible. One hazard `bugRefusalCountedAsTermination` (a refusal appends to `recs` and `ended`), breaking `ExactCount` or `DenseOrdinals`; one named run `RefusalRecordedNotCounted`. Note: `RETREF` small as `RET`.
5. [D10] No gossip action is added (single-node model; ADR-0435 is a pure read function covered by proptests). The README states that `recs` is the physical set on a single node and that `workload_terminations(.., first_ordinal)` is the visible set.
6. [D9, M2] Split the retirement-dependent actions: a second stateful module `th_retirement` imports `termination_history` and adds `Retire` and `LateSupersede` to its `step`; the base machine `termination_history` drops them. Move runs `CountSurvivesRowRetirementWhileDeleting` and `LateWriteAfterRetirementIsNoOp` and hazard `bugLateWriteCreates` to `th_retirement` mains; the base `Safety` is checked over the base machine and the retirement `Safety` over `th_retirement`. The base driver then drives only HEAD-reachable actions.
7. [D4] Rename `RetireHistory` effects to clear the refusal family as well; `DeleteComplete` requires no record, refusal or tally.
8. [M9] README: map `recs` ordinals through `TerminationRecord::ordinal`, not `alloc_id`; map `phase`, `floor` to `WorkloadHead.phase` and `.alloc_floor` through `handlers::read_head`; add the rows of § 3.6; correct the budget line and fairness text.

workload-deletion (`specs/quint/workload-deletion/workload_deletion.qnt`, driver `crates/overdrive-control-plane/src/quint_workload_deletion.rs`): add a state variable `hist: bool` to `type S` (`:129`) set by any action that writes a terminal allocation row and cleared by a new `EvaluateWorkload` step after `endSat`; add `histSat`, `relHistEmit`, and extend `completeEmit` (`:377`), `canComplete` (`:931`) and `hasWork` (`:379`) with it; extend `I_COMPLETE_LAST` and `Safety` (`:613-648`) with "a `Deleted` head holds no history"; no new hazard (the existing `completeEarly` hazard covers completion with a stage remaining); regenerate `evidence/` and the README stage list. Driver: `WdState` gains `hist` and `from_value` reads it; `from_driver` (`:2727`) projects it through `workload_history_held`; `check_parked_create` baseline gains it; `GatedObs` (`:854`) forwards the five new methods; the `switch!` needs no arm unless a new action is added.

## Wave: DESIGN / [REF] Validation items

| Id | Claim | Class | Status |
|---|---|---|---|
| V-1 | The allocations of an incarnation are ordinals `first_ordinal` to the latest without gaps, and every one below the latest has ended, on every production path (fresh placement after an operator stop, restart, platform reclamation, generation replacement, a refused placement that issued an ordinal, a retry after a crash before the first row, a `Pending` current) | **contract-shaping (D2)** | **Held-conditional** (code reading). Holds under the accepted random-allocation-identity contract: one allocation slot per workload, no successor while one is `Running`, `Draining` and `Suspended` never written, the mint reads held rows so an issue that wrote no row reuses its ordinal, the first ordinal is 1 at a fresh deploy and the floor after a redeploy; a `Pending` current is closed by D8. **Falsified against HEAD's bridge mint**: (C2) `next_allocation_attempt` reads the View's `restart_counts` keys, so a capacity refusal or a crash between the View write-through and the first row skips an ordinal; (C3) the floor is in attempt units, so `first_ordinal` is off by one after a redeploy. **Hard DELIVER precondition**: no DELIVER step of D2 starts until the crafter has re-traced V-1 against the then-HEAD mint and recorded the trace in this table with the commit; a falsified re-trace returns the design to DESIGN |
| V-2 | Every terminal row passes through `write_alloc_lifecycle` | contract-shaping (D1) | **Held**: type-level absence of an allocation write variant, `unreachable!` arms in both adapters, 12 non-test callers |
| V-3 | Every terminal writer can obtain a wall-clock `UnixInstant` | contract-shaping (D1) | **Held**: shim `tick.now_unix`; reclamation `clock.unix_now()`; exit observer's injected clock; boot closer `state.clock` |
| V-4 | An allocation left `Running` by `Withdrawn` or `FailStopped` activation is ended later by a terminal write | not contract-shaping | **Held in part**: a stop or restart supersedes through `StopAllocation`; a VMM exit writes through the exit observer; at boot the reclamation drive ends unsupervised non-terminal VM rows through `ReclaimAllocation`. Shutdown-left rows rely on that boot drive; DELIVER re-traces |
| V-5 | Every string a record carries is bounded | not contract-shaping | **Closed by D3**: the record constructor caps `detail`, `stderr_tail` and every reason string (§ 3.1); producers are not trusted. At HEAD `DriverInternalError.detail`, `MtlsInterceptInstallFailed`, `WorkloadNetnsProvisionFailed` and the `Vm*` path and detail strings have no cap; only `WorkloadCrashedImmediately.stderr_tail` (`keep_last_n_lines`) and `VmBootDeadlineExceeded.console_tail` (8 KiB) do |
| V-6 | No consumer branches on `restart_count` or `last_terminated` | not contract-shaping | **Held** at HEAD (builder, handler, api, render, the sim invariant helper that renders them into trace text); DISTILL checks trace goldens |
| V-7 | A `Pending` current allocation seen at hydration is never a launch still in flight, on a single node | contract-shaping (D8) | **Held**: the dispatch is awaited inside its evaluation, evaluations of one target are serialised, and a stop, restart or delete ends an in-flight launch through its lane signal inside that evaluation (§ Premise). **Single-node premise**: `EndLaunch` has no `node_id` filter, as `StopAllocation` has none; the platform's Phase 1 is single-node. DELIVER re-traces every return after the `Pending` write in both arms and the cleanup set of § 3.4a |

## Wave: DESIGN / [REF] Interaction with terminal-alloc-retirement

Termination and refusal records are not allocation rows or occurrences and are not named by `retire_allocations`: they survive retirement of every allocation row (R3). If retirement lands, `TeardownStage::RetiringAllocations` and `RetiringHistory` are two adjacent stages; the later feature to land orders them. If the proposed removal of the floor lands, `first_ordinal` is 1 and § 3.2 changes by that one expression. Two contracts meet there: (1) retirement's "a retired id has no row and no later write recreates one" is realised for allocation rows by D9's `Supersede` basis; whichever lands second adapts its text. (2) The `unreachable!` in the `StopAllocation` re-read is false once retirement lands; the arm's contract is "an absent prior is retired, write nothing" (§ 3.1). The gossip case of retirement is #337's; D10 does not depend on it for correctness.

## Wave: DESIGN / [REF] Budgets

Hot path: none. A terminal write adds, inside the transaction that already writes the row and occurrence, one record insert, one prefix scan of at most N+1 records and at most one delete; no extra fsync. A refusal adds one insert, one tally cell write and one scan of at most M+1 records inside one transaction on a lost-race path. `describe` adds two prefix scans of at most N and M records and a pure count. A `Deleting` evaluation adds one `workload_history_held` probe (three prefix probes).

Storage: at most 10 termination records per workload, each up to five capped texts (about 21 KiB worst case, under 1 KiB typical), so about 205 KiB worst case (the earlier 85 KiB figure omitted the typed reason's strings); at most 10 refusal records (fixed-size, under 200 B) and one tally cell per node. A crash loop does not grow it. All are deleted at workload deletion.

Validation budget: see § Formal protocol model (22 checks today, `th-safety` 694.7 s off CI); one store conformance extension (five methods, the basis, the refusal write); one `overdrive-sim` teardown invariant; proptests for `trunc_end`, `TransitionReason::capped`, `IncarnationTerminations`, the visibility function of ADR-0435; no new lane, tool or xtask command.

## Wave: DESIGN / [REF] Scope limitations and open items

1. **Bounds without a configuration surface:** 10 termination records, 10 refusal records and 4096 bytes per text (ADR-0430, ADR-0436). Proposed tracking issue on approval: lift the fixed bounds. No issue created.
2. **Replicated store:** records are accessor-only and not subscribable. Correctness on a replicated store is by D10; boundedness there depends on the replicated-deletion mechanism that does not exist (#68 `CorrosionStore`, ADR-0007's `TombstoneSweeper`, #337 open with no comments). Proposed (user decides): a comment on #337 widening its scope to the two record families and the tally cell, naming this design as a consumer. Not created.
3. **History ends with the incarnation:** deleting a workload discards its history (ADR-0431); the counter's definition, not a cap.
4. **VM crash rows carry no `stderr_tail`** because the VM exit watcher produces none; entries show whatever the row holds.
5. **The count depends on ordinals being dense and lower allocations ended** (V-1), and on the newest ended allocation's record being visible (D1, D3).
6. **A refusal whose own record write fails is not replayed** (D6 exposure), bounded as stated there.
7. **Tests that encode the old rule** are deleted with the code: the same-key `advance` tests, the `restart_count == 0` and `last_terminated.is_none()` assertions in `action_shim/replacement_acceptance.rs`, and the render and wire acceptances of `last terminated:`.

## Wave: DESIGN / [REF] User decisions requested

1. **D6 (ADR-0436):** approve X2, the refusal record family with a tally, shown on its own line. Alternatives X1 (violates ADR-0338's budget protection), X3 (violates R1).
2. **D10 (ADR-0435), sequencing:** approve G3 and rule on boundedness of the history on a replicated store: (a) ship now on the single-node store with the exposure stated; a replicated store must supply replicated deletion for the two families before it is enabled, tracked by widening #337 (proposal above); or (b) hold the history's retirement and eviction semantics until #68 and #337 resolve. Recommendation: (a); correctness does not depend on the mechanism.
3. **Validation budget:** `th-safety` takes 694.7 s off CI today (timeout 1800); the changes above enlarge its state space and add 2 to 3 checks (25 total). Accept the growth, or have the modeler minimise bounds first (`MAXORD`, `MAXC`, `RET`) and report the time before the review round. Recommendation: modeler minimises, then you accept the reported number.
4. **Bounds:** 10 / 10 / 4096.
5. **Sequencing with terminal-alloc-retirement (D9):** the retirement-dependent runs and driver wait for retirement's port; this feature's base driver does not.

## Wave: DESIGN / [REF] Handoff to DISTILL (after approval; random-allocation-identity's mint and floor landed, V-1 re-traced)

DISTILL authors: (0) the D8 and D9 cases: an injected Running-write failure through `StartAllocation` and `RestartAllocation` ends the `Pending` row `Failed` on the next evaluation before any successor, in the run, stopped, withdrawn and `Deleting` branches; a `Supersede` write after retirement writes nothing on both adapters; (1) a `serve` plus `deploy` case through production entry points that crashes a workload several times and checks `describe`; (2) store conformance for the extended `write_alloc_lifecycle`, the five new methods, one case per distinct writer path, adapter equivalence; (3) proptests for `IncarnationTerminations`, `from_ended_row`, `trunc_end` and `TransitionReason::capped` (obligations in § 3.1), and the ADR-0435 visibility function (union order independence, a returned old record is invisible); (4) a teardown trajectory invariant in `overdrive-sim` for G-1 and a stuck-`Pending` deletion invariant for G-2; (5) quint-connect drivers for `specs/quint/termination-history/`, each named run pinned by `#[quint_test]` plus `#[quint_run]`, and the workload-deletion driver changes; (6) the ADR-0429 neutraliser proptest and render acceptance over the history, the Job failure summary and the Service deploy failure block; (7) fault cases: two writers racing one allocation, a crash before the first row, a crash after the first row, a re-stamp, a refusal; (8) wire and openapi regeneration, the five-stage lists in the pinned tests. External integrations: none. Contract tests: none needed.
