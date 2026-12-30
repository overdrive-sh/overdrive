# termination-history

Quint model of the termination history of `docs/feature/restart-history-across-replacement/feature-delta.md` (section "Formal protocol model"): ADR-0427 (D1, an immutable record appended by the same store mutation that writes the allocation's first terminal row), ADR-0428 (D2, the count derived from the allocation ordinals), ADR-0430 (D3, the newest N records kept), ADR-0431 (D4, workload deletion's completion deletes the history), ADR-0436 (D6, a refused placement is recorded, uncharged, counted on its own line), ADR-0433 (D8, an outstanding `Pending` launch is ended before a successor is minted), ADR-0434 (D9, a terminal write over a retired row is a no-op), ADR-0435 (D10, what a reader sees is a function of the records it holds and the head's incarnation identity), ADR-0437 (D11, the incarnation identity: a head counter stamped on every row, record and tally cell). D5 and D7 have no protocol rule. The design is PROPOSED; the spec states the decisions as written.

Spec: `termination_history.qnt` (modules `th_conf` for the types and the step vocabulary, `termination_history` for the machine, mains `th_main`, `th_gossip`, `th_ret_main`, `th_live`, `th_conf_main`, `th_ret_conf_main`). Hazards: `hazard/termination_history_hazards.qnt`. Checks: `checks.toml`. D4 adds no teardown stage, so the workload-deletion spec (`specs/quint/workload-deletion/`) is unchanged by this feature.

## Abstraction

One workload. The allocation mint and the incarnation floor of `specs/quint/random-allocation-identity` are **restated** at its abstraction (that spec's module is a closed state machine, so it cannot be imported into a larger one): ordinal = `max(floor, 1 + highest held in-scope ordinal)`, issued only when no in-scope row exists or the current (highest) row is terminal; `DeleteComplete` raises the floor to 1 + the highest surviving in-scope ordinal (the floor is unchanged when no in-scope row survives). Allocation ids and nonces are left out: their uniqueness is that spec's `UniqueIds`, and an allocation here is its ordinal. Held rows are keyed by ordinal and carry `Pending | Running | Failed | Terminated`. **Identity (D11).** The head carries `inc`, a counter (initially 1) that `DeleteComplete` advances and nothing resets. Every held row is stamped with the head's `inc` when its ordinal is issued (`seen`, ordinal to stamp); a termination record is `{inc, ord}` with `inc` copied from its row; a refusal record is `{inc, seq}`; the tally is one cell `{ver, count}` per `inc` of the writer's node, created at 1, only incremented, never reset. What a reader sees is selected by the head's `inc`, never by the floor or by an ordinal. `RET` is `TERMINATION_RECORDS_PER_WORKLOAD` and `RETREF` is `PLACEMENT_REFUSALS_PER_WORKLOAD` (production 10 each; the logic does not depend on the value), `MAXORD` bounds the ordinals, `MAXC` the crashes, `MAXREF` the refused placements and `MAXINC` the head's counter (`MAXINC - 1` deletions per run).

The mint modelled is the accepted, row-derived mint and ordinal floor of random-allocation-identity, not HEAD's attempt-derived bridge mint, which does not meet V-1 (feature-delta V-1: C2, C3); this feature ships after that mint lands.

**`recs` is the physical record set of the writer's node.** On the single-node store `workload_terminations(&WorkloadId, incarnation)` is the visible set: `visRecs(recs, inc, RET)`, the newest `RET` records whose `inc` is the head's (D10, D11); `visRefs` the same for refusal records (`RETREF`), and `refCnt` the count of the cell keyed by the head's `inc`. The writer reads through the same function a replica does. `wvisR` is the visible set (`wvis` its ordinals); `termCnt` is read from its newest record and `first = max(floor, 1)`.

State, by owner:

| Variable | Meaning | Kind |
|---|---|---|
| `phase`, `inc`, `floor`, `intent` | the workload head: `Declared | Deleting | Deleted`, the incarnation identity counter (D11), the incarnation floor, the head intent while Declared (`Run | Stopped | Withdrawn`; changes only while Declared, set by the operator's stop and withdraw, a redeclared workload starts with `Run`) | modelled |
| `rows` | held allocation rows by ordinal | modelled |
| `recs` | retained termination records `{inc, ord}` | modelled |
| `rf` | the refusal family: `refs` (records `{inc, seq}`: the incarnation and the refused placement's unique sequence id), `seq` (the last sequence id; never reset), `cells` (the writer node's tally cell `{ver, count}` of each incarnation) | modelled |
| `stuck`, `endReq` | D8 environment: a `Pending` row whose dispatch returned `Err`, and the `EndLaunch` an evaluation emitted over it | modelled |
| `down`, `crashes` | the process is down; crash budget | environment |
| `rp` | a peer's physical copy: `recs`, `refs`, `cells` (D10); holds records, refusal records and cells of any incarnation | environment (the second replica) |
| `ended`, `alloc`, `dupRec`, `seen`, `hiIssued`, `pend`, `gh` | ghosts, never projected: the allocations of the incarnation that ended and were created, a second record for one allocation, the incarnation stamp of the row each ordinal held (a late writer reads one of them; the row stamp is also readable on the observation row), the highest ordinal issued (`mintSkips` hazard), the D1 hazard's deferred record step, and `gh` = every termination record ever created, every refusal ever made (with the cell count it wrote) and the true refusal tally of the incarnation | ghost |

## Execution model (assumption; the owner's units of work)

- **One atomic step of the store is one `write_alloc_lifecycle` mutation**: the row, its occurrence, the termination record append and the eviction beyond `RET` are one action (D1, D3). Mutations that end an allocation: `Launch` (Failed: driver rejection, fail-closed; or `Terminated` when the launch is abandoned because the head is `Deleting`), `EndBy(ord, src)` for `src` in exit observer, stop (`StopAllocation`, operator stop and restart), probe kill (through `StopAllocation`), reclaim (`ReclaimAllocation`), `Boot` (`close_lost_launches`), an `Evaluate` whose first row is already terminal (`mode = direct`: no `Pending` row), and `EndLaunch` (D8). A write onto an already-terminal row is terminal-to-terminal and appends nothing (`Restamp`, or the losing `EndBy` of a race).
- **One `Evaluate` of `WorkloadLifecycle`** mints at most one ordinal and issues one launch, or, over a stuck `Pending` current, mints nothing and emits `EndLaunch`: hydrate the held in-scope rows, the floor and the head intent, `reconcile`, persist the View, dispatch (first row written inside the tick, per random-allocation-identity). It mints only while the head is `Declared` with intent `Run`, stamping the row with the head's `inc`. Modes: `none` (a `Pending` first row), `direct` (a terminal first row), `c2` (control-plane crash after the View write and before the first row), `pending` (D8: the current is a `Pending` row whose dispatch returned an error; V-7: it is never a launch still in flight, so the evaluation mints nothing and emits `EndLaunch`; enabled in every phase but `Deleted` and every intent). Other non-issuing evaluations are not modelled.
- **`Refuse` (D6) is one evaluation whose issued placement the guest-network pool refuses.** Same enabling as a mint (head `Declared`, intent `Run`, no in-scope row or the current row terminal, the ordinal within `MAXORD`); one mutation: insert the refusal record `{inc = the head's, seq = a fresh id}`, write the writer's tally cell of that `inc` (created at 1, else count + 1; never reset), reclaim that incarnation's refusal records beyond `RETREF` (the oldest by `seq`, which abstracts `(refused_at, alloc_id)`). It writes no row, termination record or ordinal (the next issue reuses the ordinal) and charges nothing.
- Completes asynchronously afterwards: `Launch` (only a `Pending` row whose dispatch did not return an error), `EndLaunch`, `EndBy`; the environment: `DispatchReturnsErr(ord)`, `SetIntent`, `LateSupersede(ord)` (D9: a writer that read ordinal `ord`'s terminal row writes after `Retire` removed it; under `Supersede` the write finds no row and writes nothing), `Crash` (any point between two store mutations, budget `MAXC`), `Boot`.
- **Boot** is `close_lost_launches`: it ends `Pending` rows only. A non-terminal row of a vanished VM is ended by the reclamation drive through `ReclaimAllocation` (`EndBy(.., "reclaim")` at any time).
- **Deletion** is the teardown pipeline: `DeleteBegin` (bounded by `MAXINC`, an operator budget), then (Overdrive's own, fair) ending every allocation, then `DeleteComplete`, then `Redeclare`. `DeleteComplete` is one action (D4, D11): enabled when every row is terminal, with no precondition on the physical presence of records or cells; it deletes every termination record, refusal record and tally cell of the writer, raises the floor as before, sets `inc' = inc + 1` and the head `Deleted`. There is no history stage (the earlier `RetireHistory` is removed). The executor runs the history delete before the head transaction; a crash between the two leaves a `Deleting` head with an empty history that the next evaluation completes, so no intermediate state is observable by a reader and the case is an executor-test obligation, not a model action. **The teardown ends `Running` rows and in-flight launches (a `Pending` row whose dispatch did not return an error: the delete handler's lane supersession). It does not end a stuck `Pending`: `EndLaunch` is the only teardown or stop path for it, in every phase and intent.** `fTeardown` is exactly that set.
- **Retirement of allocation rows (terminal-alloc-retirement)** is the second driver's set of actions, `Retire(ord)` and `LateSupersede(ord)`. Quint cannot express "a second stateful module imports the first and adds actions to its `step`": the imported `step` collides with the importing module's (QNT101), an import cannot be selective, and an aliased import renames every variable (`ret::b::x`), which the conformance projection cannot read. The split is therefore a pair of constants: `RETIRE` puts `Retire` and `LateSupersede` in the step relation. The base mains (`th_main`, `th_live`, `th_conf_main`) have `RETIRE = false`, so the base driver drives only the actions production can take at HEAD. `th_ret_main` (exhaustive `Safety`), `th_ret_conf_main` (the runs `CountSurvivesRowRetirementWhileDeleting`, `LateWriteAfterRetirementIsNoOp`) and the hazard `th_bugLateWriteCreates` have `RETIRE = true`.
- **The second replica (D10) is an environment of the visibility function, not a production action.** `GossipRec`, `GossipRecDel`, `GossipRef`, `GossipCell` deliver, in any order and any number of times, an insert, a delete, a refusal record and a tally cell (a last-write-wins merge by version) of the writer's families, including older copies of records the writer evicted or retired. No fairness on any of them. They are in the step relation only when `GOSSIP` is set (`th_gossip`, `th_bugVisibleFromPhysical`, `th_bugVisibleByOrdinal`) and only `TRACK` maintains the ghost they read; `th_conf_main` has `TRACK` and not `GOSSIP`, so a conformance driver maps no gossip action, and the replica runs execute them directly. The replica reads the head's `inc` and floor from the head (an intent-store read, consistent), never from its own records; deletes reach it only if the store replicates them, so any subset of the writer's history, of any incarnation, is a legal replica state. A cell merge is last-write-wins by `ver` per `inc`.

## Invariants and the decision each defends

`Safety` is the conjunction below, one exhaustive TLC check over each main of a distinct configuration (`th-safety` the writer, `th-gossip-safety` the writer plus the replica and its refusals, `th-ret-safety` the writer plus the retirement actions). The derived count is `IncarnationTerminations::terminations` of the design (D2): `termCnt` is 0 when no record of the head's incarnation is visible, else `newest - first + 1` over the visible records. `restartCnt = if no in-scope row then 0 else top - first` (the latest in-scope row's ordinal minus `first`; no record is read); it exists only while `Declared`.

| Invariant | Decision | Meaning |
|---|---|---|
| `ExactCount` | D2 | while `Declared` and while `Deleting`, the derived count equals the ghost tally of ended allocations of the incarnation (allocation rows may already be retired; the count does not read them) |
| `ExactRestarts` | D2 | `restarts` equals the number of ended allocations that a later allocation followed |
| `DenseOrdinals` | D2 (its precondition, V-1) | the allocations of the incarnation are exactly the ordinals `first..highest`, no gap |
| `LowerAllocationsEnded` | D2 (its precondition, V-1), D8 | every allocation below the highest has ended |
| `NoHiddenTermination` | D1 | every ended allocation has a record or is older than the retained window (the count covers it) |
| `RecordIffEnded` | D1 | an in-scope terminal row has its record (or is beyond the window), and a record exists only for an ended allocation |
| `OneRecordPerAllocation` | D1 | no allocation yields a second record |
| `WindowIsNewest` | D3 | the retained records are the newest `min(RET, tally)` ended allocations |
| `Bounded` | D3 | at most `RET` records are retained |
| `IncarnationScoped` | D4, D9 | a `Deleted` workload holds no record, refusal record or tally cell (the physical part: completion deleted them on the single-node store); a `Declared` one holds records only of its own incarnation; a late write over a retired row creates neither row nor record |
| `ExactRefusals` | D6 | while `Declared` and while `Deleting`, the refusal count (the tally cell keyed by the head's `inc`) equals the ghost tally of refused placements of the incarnation, beyond the retained window |
| `RefusalsOutsideTerminations` | D6 | a refusal creates no ended allocation, termination record or ordinal: `ended` is within `alloc`, `recs` within `ended`, ordinals dense |
| `RefusalsBounded` | D6 | at most `RETREF` refusal records are retained |
| `ReplicaVisibleEqualsWriter` | D10 | once the replica holds the writer's records, the visible set it computes (newest `RET` of the head's `inc`) equals the writer's |
| `ReplicaCountEqualsWriter` | D10 | and the terminations count it computes equals the writer's |
| `ReplicaNeverShowsReclaimed` | D10 | a record the writer reclaimed (evicted or deleted) that the replica holds or is re-delivered is never visible |
| `ReplicaRefusalsConverge` | D10, D6, D11 | once the replica holds every refusal record and cell the writer holds, the visible refusal records and the count it computes equal the writer's (finding F-1 closed) |
| `ReplicaNeverShowsOtherIncarnation` | D11 | no termination record, refusal record or tally cell with an `inc` other than the head's is visible, whether or not any row existed in its incarnation |

The replica invariants are conditioned on `repSettled` (the replica holds every record the writer holds) and `refSettled` (every refusal record and cell): no phase is excluded, because completion deletes the writer's history and advances the identity in one step, so there is no window in which a copy of a deleted record is visible (findings F-1, F-2). `ReplicaNeverShowsOtherIncarnation` has no settledness condition.

Liveness `L_PENDING_ENDED` (D8): a stuck `Pending` current is eventually ended in every phase and every intent, with weak fairness only on our reconcile tick over it (`Evaluate("pending")`), the executor of the `EndLaunch` it emits, and `Boot`; the dispatch error, the intent and the crash get no fairness (finite crash budget). Liveness `L_DELETE_COMPLETES` (D4): with weak fairness only on Overdrive's own actions (the teardown ending of `Running` rows and in-flight launches, the tick and `EndLaunch` over a stuck `Pending`, `DeleteComplete`, `Boot`), a `Deleting` workload eventually reaches `Deleted`. Guests, launches, operators, the head intent, gossip and crashes get no fairness: a re-delivery to the replica cannot stop completion (no writer-side re-delivery is modelled and none is needed, nothing the writer does observes the physical presence of a record). The crash, refusal and deletion budgets are finite (`MAXC`, `MAXREF`, `MAXINC`, environment assumptions: a persistently crashing control plane never boots and so completes nothing, which is outside this property).

`ExactCount` and `ExactRefusals` hold while `Declared` and while `Deleting`; after `DeleteComplete` the history is gone and the identity has advanced, so both counts are 0. Because the count reads the newest visible record and the floor, retirement of every allocation row while `Deleting` does not change it (run `CountSurvivesRowRetirementWhileDeleting`).

## Hazards (one per decision, `expect = "violation"`)

| Check | Decision | Rule weakened | Invariant that fails |
|---|---|---|---|
| `th-hazard-record-in-separate-step` | D1 | the record is a second store step after the terminal row; a crash loses it | `RecordIffEnded` |
| `th-hazard-mint-skips` | D2 | the mint draws ordinals from a counter of every ordinal issued, so an issue that yields no row leaves a gap | `DenseOrdinals` |
| `th-hazard-no-eviction` | D3 | the write does not evict beyond the bound | `Bounded` |
| `th-hazard-completion-leaves-history` | D4 | `DeleteComplete` leaves the records, refusal records and tally cells in place | `IncarnationScoped` (a `Deleted` workload holds none on the single-node store) |
| `th-hazard-refusal-counted-as-termination` | D6 | a refusal appends a termination record and an ended allocation | `RefusalsOutsideTerminations` |
| `th-hazard-mint-over-pending` | D8 | the mint ignores a stuck `Pending` current and issues the next ordinal over it | `LowerAllocationsEnded` |
| `th-hazard-late-write-creates` | D9 | a terminal write over a retired row recreates the row and appends a record | `IncarnationScoped` |
| `th-hazard-visible-from-physical` | D10 | a replica reads its physical record set (no identity, no newest-`N` cut) | `ReplicaVisibleEqualsWriter` |
| `th-hazard-visible-by-ordinal` | D11 | a replica selects records and refusal records by `ord >= first` and cells by their first ordinal instead of the head's `inc` (the previous rule); the F-1 trace | `ReplicaNeverShowsOtherIncarnation` (and `ReplicaRefusalsConverge`) |

## Critical scenario to named run (`backend = "evaluator"`)

On `th_conf_main` (the writer's own actions; the base driver pins these):

| Scenario | Run |
|---|---|
| a crash loop past the window keeps the newest records and the exact count | `CrashLoopBeyondWindowKeepsCount` |
| a launch rejected with no `Pending` row is one termination; the retry shows one restart | `FailedLaunchThenRetryCounted` |
| a `Pending` launch abandoned by a control-plane crash is closed at boot and recorded | `BootAbandonedLaunchRecorded` |
| operator restart (`StopAllocation`), platform reclamation and a probe kill are each one record | `NonExitSourcesRecorded` |
| a terminal-to-terminal re-stamp adds no record | `RestampAddsNoRecord` |
| two writers racing to end one allocation leave one record | `RaceExitVsStopOneRecord` |
| a crash before the first row leaves no row, record or count; the retry takes the same ordinal | `CrashBeforeFirstRowNoPhantom` |
| completion deletes the history and advances the identity; the redeclared workload starts at zero above the floor | `DeleteRedeployResetsHistory` |
| a dispatch error leaves `Pending`; it is ended (Failed, recorded) before the successor is minted | `DispatchErrAfterPendingEndedBeforeSuccessor` |
| a stuck `Pending` is ended while the intent is Stopped and, in the same incarnation, while `Deleting`; the deletion then completes and deletes the history | `StuckPendingEndedWhileStoppedAndDeleting` |
| a refused placement is recorded and counted on its own line, writes no row or ordinal, moves no termination or restart count; completion deletes it | `RefusalRecordedNotCounted` |
| an evicted record, a record of a deleted incarnation and the tally cell of a deleted incarnation are re-delivered to a replica and are never visible, in the `Deleting` window or after `DeleteComplete` | `RedeliveryAfterEvictionAndRedeployInvisible` |
| an incarnation with refusals and no row is deleted and the workload redeclared; the old refusal record and cell re-delivered to a replica show "Refused placements" 0, and a new refusal is the only one counted (the F-1 trace) | `RefusalOnlyIncarnationRedeliveredInvisible` |

On `th_ret_conf_main` (retirement's actions; the second driver pins these):

| Scenario | Run |
|---|---|
| the count survives retirement of every allocation row while `Deleting` | `CountSurvivesRowRetirementWhileDeleting` |
| a late terminal write over a retired row writes nothing | `LateWriteAfterRetirementIsNoOp` |

## Findings (the design as written earlier did not hold; answered by the revision)

The first model of this feature (floor-scoped visibility, a history stage before completion) produced three findings. The design now in this spec answers them; the checks below prove it and the hazards show the old rule fails.

**F-1 (D10, D6, D4; was ADR-0435 clause 1 and 3, ADR-0436 clause 4): a replica showed a previous incarnation's refusals. Answered by D11 (ADR-0437).** A refusal consumes no ordinal, so the floor at completion is not above it, and for an incarnation that never held a row the floor is not raised at all; under the floor-scoped rule a re-delivered refusal record and tally cell of the deleted incarnation were visible and added to the new incarnation's count. With the identity, visibility selects by the head's `inc`: `th-gossip-safety` (`Safety`, which now holds `ReplicaRefusalsConverge` and `ReplicaNeverShowsOtherIncarnation`) holds, run `RefusalOnlyIncarnationRedeliveredInvisible` encodes the trace (`Refuse`, `DeleteBegin`, `DeleteComplete`, `Redeclare`, `GossipRef`, `GossipCell`; the replica shows 0), and the hazard `th-hazard-visible-by-ordinal` reproduces it under the previous rule: `evidence/traces/th-hazard-visible-by-ordinal.txt` is the counterexample (a refusal, a deletion that raises no floor, and the old refusal record visible to the replica of the new incarnation).

**F-2 (D10, D4; was ADR-0435 clause 1): between the history stage and the floor raise a replica showed the retired records it held, and the stage could repeat without end under re-delivery. Answered by D4 as revised (ADR-0431).** There is no history stage: `DeleteComplete` deletes the history, raises the floor and advances `inc` in one action, with no precondition on the physical presence of records or cells. `ReplicaVisibleEqualsWriter`, `ReplicaCountEqualsWriter` and `ReplicaNeverShowsReclaimed` hold with no phase excluded, and `L_DELETE_COMPLETES` holds with no fairness on gossip (`th-live-delete-completes`). The hazard `th-hazard-completion-leaves-history` shows the deletion is load-bearing for the single-node store.

**F-3 (cross-feature, not modelled): the argument of ADR-0435 rested on the incarnation floor, which terminal-alloc-retirement D11 proposes to remove.** With the identity, visibility, record keys and the tally no longer depend on the floor or on ordinal monotonicity, so the model is correct with the floor present or removed: the `RETIRE` mains (`th_ret_main`, `th_ret_conf_main`) let `Retire` empty `rows` before `DeleteComplete`, so the floor is not raised and the next incarnation reuses ordinal 1 (`CountSurvivesRowRetirementWhileDeleting` ends there with `floor == 0`, `inc == 2`), and `th-ret-safety` holds. The choice between X1, X2 and X3 is the user's (feature-delta § Interaction).

## Bounds

The invariants are checked exhaustively on small finite instances. `RET = 1` is the smallest window that two ended allocations exceed (`WindowIsNewest` with eviction), `MAXORD = 3` gives a third ordinal after a redeploy (the floor), `MAXC = 1` one crash, `MAXREF = 2` with `RETREF = 1` two refusals against a window of one, `MAXINC = 3` two deletions (so a record or cell of an incarnation two behind the head can be re-delivered). The runs use `RET = 2`, `MAXORD = 5`, `MAXC = 2`, `MAXREF = 2`, `MAXINC = 3`. Distinct states and wall time on the metal host, per main (TLC, 4 workers, one `--record` run):

| Main (check) | `RET` | `MAXORD` | `MAXC` | `MAXREF` | `MAXINC` | Distinct states | Check time |
|---|---|---|---|---|---|---|---|
| `th_main` (`th-safety`) | 1 | 3 | 1 | 2 | 3 | 98,064 | 30.8 s |
| `th_gossip` (`th-gossip-safety`, adds the replica and its refusals) | 1 | 3 | 0 | 1 | 3 | 331,167 | 57.5 s |
| `th_ret_main` (`th-ret-safety`, adds `Retire`, `LateSupersede`) | 1 | 3 | 1 | 1 | 3 | 155,538 | 33.1 s |
| `th_live` (both liveness checks) | 1 | 2 | 1 | 1 | 2 | 4,203 | 23.0 s, 23.0 s |
| the nine hazards (each its own instance) | 1 to 2 | 2 to 4 | 0 to 2 | 0 to 1 | 2 | not recorded | 31.3 s to 33.1 s |
| the 15 named runs (`quint test`) | 2 | 5 | 2 | 2 | 3 | n/a | 5.2 s to 7.1 s |

The previous revision's table, for comparison: `th_main` 94,302 states (30.8 s), `th_gossip` 20,511 (27.4 s, no refusals), `th_ret_main` 135,207 (33.1 s), `th_live` 24.8 s, `th_replica_refs` 22.5 s. This revision adds one head variable (`inc`) and one field on each record, removes the `th_replica_refs` main and its check (the refusals are folded into `th_gossip`, whose state space grows by the refusal family and the second deletion, from 20,511 to 331,167 states, and stays under one minute), and adds one hazard and one run. 29 checks: 5 exhaustive holds, 9 hazards, 15 runs. Every check is under two minutes and `ci = true`. `MAXINC` is a finite environment budget the model needs: the head's counter advances at every completion, so without a bound the state space is infinite (the previous model's floor advanced only with rows).

Two larger bounds were measured once for the previous revision and are not kept as checks (a bounded copy beside the exhaustive check of the same invariant adds validation cost and no coverage): `RET = 2`, `MAXORD = 4`, `MAXC = 1`, `MAXREF = 2` had 599,904 distinct states (71.6 s); `RET = 2`, `MAXORD = 6`, `MAXC = 2`, `MAXREF = 2` had 35,587,110 (59 min 38 s). Neither was re-measured here. The `th_gossip` main carries the replica's state (`rp`, `gh`), which is why it is a separate main with no crash: with the replica in `th_main` the state space did not finish in 3000 s at the previous revision.

## Assumptions and the item that discharges each

| Assumption | Discharged by |
|---|---|
| The store mutation is atomic (row, occurrence, record, eviction, refusal record and cell in one redb transaction) | feature-delta "Assumptions to discharge" (one transaction, no Tier-3 crash test needed); DISTILL store conformance for the extended `write_alloc_lifecycle` and `record_placement_refusal` |
| Every terminal row passes through `write_alloc_lifecycle` | feature-delta V-2 (held) |
| A terminal writer has a wall clock (`ended_at`) | feature-delta V-3 (held) |
| The mint, the fence (a successor only after a terminal predecessor) and the floor are those of random-allocation-identity; per-target evaluations are serialised; dispatch and the first row happen inside the tick | `specs/quint/random-allocation-identity` (its V-5 and V-3); the model here re-checks the consequences D2 depends on |
| A terminal row never returns to non-terminal | random-allocation-identity (fresh ids); terminal-alloc-retirement A3 |
| The current (highest in-scope) row is never retired while the workload is `Declared` | terminal-alloc-retirement D7/D8 (`CurrentAlwaysHeld`) |
| Completion runs only after every allocation has ended, so no terminal write can add a record afterwards | `plan_teardown` stage order (ADR-0383/0384; `EndingAllocations` before `CompleteWorkloadDeletion`); `th-safety`, `th-hazard-completion-leaves-history`; the workload-deletion spec (`I_COMPLETE_LAST`) |
| The completion executor deletes the history before the head transaction; a crash between the two leaves a `Deleting` head with an empty history, which the next evaluation completes (not a model action) | feature-delta executor tests of the completion order (delete fails; transaction fails after the delete) |
| Boot (`close_lost_launches`) ends `Pending` rows only; the reclamation drive ends unsupervised non-terminal VM rows through `ReclaimAllocation` | random-allocation-identity `Boot`; feature-delta V-4 (held in part, DELIVER re-traces) |
| A `Pending` row seen at hydration is never a launch still in flight: the dispatch is awaited inside its evaluation and evaluations of one target are serialised | feature-delta V-7 (held; DELIVER re-traces every `?` after the `Pending` write) |
| A refusal is written inside the serialised dispatch of the arm that issued it, so it cannot follow completion's delete | feature-delta Gate G-1 ("No late record"); `th-safety` (`IncarnationScoped`) |
| A crash budget of `MAXC`, a refusal budget of `MAXREF`, a deletion budget of `MAXINC - 1` per run | environment assumptions; a persistent crash never boots, so no property about completion applies; refusals are a lost-race path the occupancy check paces; the deletion budget only makes the state space finite (no rule depends on its value) |
| The replica reads the head's `inc` and floor from the head (a consistent intent-store read), never from its own records; records, refusal records and cells of any incarnation are delivered in any order, any number of times, and a delete is delivered only if the store replicates deletes | ADR-0435, ADR-0437; an adapter-equivalence and union-order proptest of the visibility function (feature-delta DISTILL item 3) |
| Teardown ends `Running` rows and in-flight `Pending` launches (a dispatch that has not returned), never a stuck `Pending`, which only `EndLaunch` ends, in every phase and intent; `Evaluate("pending")` is enabled in `Declared` (every intent) and `Deleting` | feature-delta § 3.4a; V-7 (held); `th-live-pending-ended` |
| The head's intent changes only while `Declared` (operator stop and withdraw); a redeclared workload starts with intent `Run` | the stop, withdraw and create handlers (ADR-0382 guarded transitions); `workload-deletion` `I_NO_STRAY_STOP` |
| A refusal occurs only where a mint would be issued (head `Declared`, intent `Run`, no in-scope row or a terminal current) and consumes no ordinal | feature-delta D6 and Gate G-1; `RefusalsOutsideTerminations` |
| Refusal records are reclaimed oldest first by `(refused_at, alloc_id)`, abstracted as the unique, monotone sequence id `seq` | ADR-0436; the visibility proptest (ordering key) |
| The head's `incarnation` persists for the life of the workload id and a redeclaration reads it, so the counter is never reset; no tally cell is reset (a cell exists per incarnation) | feature-delta V-8 (held, code reading); DELIVER re-traces the create handler's copy of the identity |
| A tally cell is written only by its own node and merged last-write-wins by version | ADR-0436 clause 3; the visibility proptest |
| Single node: the production store has no gossip | ADR-0435 (`LocalObservationStore`); the replicated store is #68, #69 |

## Conformance projection (the driver reads only these; feature-delta 3.6)

| Model variable | Production owner accessor |
|---|---|
| `rows` (ordinal, state class) | `ObservationStore::alloc_status_rows()` filtered to the workload |
| `recs` | `ObservationStore::workload_terminations(&WorkloadId, incarnation)` with `incarnation` = the head's (so only the head's incarnation is visible to the driver); each record's ordinal through `TerminationRecord::ordinal` (not `alloc_id`) |
| `rf.refs`, `refCnt` | `ObservationStore::workload_placement_refusals(&WorkloadId, incarnation)` with `incarnation` = the head's: `retained` and `count` |
| `phase`, `floor`, `inc` | `WorkloadHead.phase`, `WorkloadHead.alloc_floor` and `WorkloadHead.incarnation` (`IncarnationId`) through `handlers::read_head` |
| `termCnt` | the pure `IncarnationTerminations::terminations` over `first_ordinal` and the newest returned record's ordinal |
| `restartCnt` | the pure `IncarnationTerminations::restarts` over `first_ordinal` and the highest in-scope row ordinal (while `Declared`) |
| `stuck`, `endReq`, `intent`, `seen` | not projected (`seen`'s stamp is also the held `AllocStatusRow.incarnation`, but the model keeps it for ordinals whose row was retired): the driver drives the dispatch error through the shim's error path, the intent through the stop and withdraw handlers, and reads the effect in `rows` and `recs` |

Model-only, not projected: `ended`, `alloc`, `dupRec`, `hiIssued`, `pend`, `crashes`, `down` (the crash is the driver's environment step), `rp`, `gh` (the replica and its ghosts; no conformance main steps them), `conf_step`.
Driving ports: `Evaluate` through `run_convergence_tick`; `Launch`, `EndLaunch`, `DispatchReturnsErr`, `EndBy`, `Restamp`, `Boot`, `Refuse` through the shim arms, the exit observer, reclamation and `close_lost_launches` (each ends through `write_alloc_lifecycle`, a refusal through `record_placement_refusal`); `DeleteBegin`, `Redeclare`, `SetIntent` through the handlers and the teardown planner, and `DeleteComplete` through `CompleteWorkloadDeletion` (the history delete, the floor raise and the identity advance, one action; the model's `histHeld` is a spec-internal predicate over the physical state, not projected, because no history stage or `workload_history_held` exists); `Retire` and `LateSupersede` (a `RETIRE` main only) through retirement's `retire_allocations`.
