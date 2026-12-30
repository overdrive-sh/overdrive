# termination-history

Quint model of the termination history of `docs/feature/restart-history-across-replacement/feature-delta.md` (section "Formal protocol model"): ADR-0427 (D1, an immutable record appended by the same store mutation that writes the allocation's first terminal row), ADR-0428 (D2, the count derived from the allocation ordinals), ADR-0430 (D3, the newest N records kept), ADR-0431 (D4, the history retired by workload deletion), ADR-0436 (D6, a refused placement is recorded, uncharged, counted on its own line), ADR-0433 (D8, an outstanding `Pending` launch is ended before a successor is minted), ADR-0434 (D9, a terminal write over a retired row is a no-op), ADR-0435 (D10, what a reader sees is a function of the records it holds and the incarnation's first ordinal). D5 and D7 have no protocol rule. The design is PROPOSED; the spec states the decisions as written.

Spec: `termination_history.qnt` (modules `th_conf` for the types and the step vocabulary, `termination_history` for the machine, mains `th_main`, `th_gossip`, `th_ret_main`, `th_live`, `th_replica_refs`, `th_conf_main`, `th_ret_conf_main`). Hazards: `hazard/termination_history_hazards.qnt`. Checks: `checks.toml`. The workload-deletion spec (`specs/quint/workload-deletion/`) models the teardown stage of D4.

## Abstraction

One workload. The allocation mint and the incarnation floor of `specs/quint/random-allocation-identity` are **restated** at its abstraction (that spec's module is a closed state machine, so it cannot be imported into a larger one): ordinal = `max(floor, 1 + highest held in-scope ordinal)`, issued only when no in-scope row exists or the current (highest) row is terminal; `DeleteComplete` raises the floor to 1 + the highest surviving in-scope ordinal. Allocation ids and nonces are left out: their uniqueness is that spec's `UniqueIds`, and an allocation here is its ordinal. Held rows are keyed by ordinal and carry `Pending | Running | Failed | Terminated`. The termination record is a retained set of ordinals (key = workload, ordinal). `RET` is `TERMINATION_RECORDS_PER_WORKLOAD` and `RETREF` is `PLACEMENT_REFUSALS_PER_WORKLOAD` (production 10 each; the logic does not depend on the value), `MAXORD` bounds the ordinals, `MAXC` the crashes and `MAXREF` the refused placements.

The mint modelled is the accepted, row-derived mint and ordinal floor of random-allocation-identity, not HEAD's attempt-derived bridge mint, which does not meet V-1 (feature-delta V-1: C2, C3); this feature ships after that mint lands.

**`recs` is the physical record set of the writer's node.** On the single-node store `workload_terminations(&WorkloadId, first_ordinal)` is the visible set: `visOrds(recs, first, RET)`, the newest `RET` records with ordinal at or above `first = max(floor, 1)` (D10). The writer reads through the same function a replica does. `wvis` is that set; `termCnt` is read from its newest record.

State, by owner:

| Variable | Meaning | Kind |
|---|---|---|
| `phase`, `floor`, `intent` | the workload head: `Declared | Deleting | Deleted`, the incarnation floor, the head intent while Declared (`Run | Stopped | Withdrawn`; set by the operator's stop and withdraw, reset to `Run` by a redeploy) | modelled |
| `rows` | held allocation rows by ordinal | modelled |
| `recs` | retained termination records | modelled |
| `rf` | the refusal family: `refs` (records `{ord, seq}`: the ordinal the placement would have taken and its unique sequence id), `seq` (the next sequence id), `cell` (the writer node's tally cell `{ver, first, count}`) | modelled |
| `stuck`, `endReq` | D8 environment: a `Pending` row whose dispatch returned `Err`, and the `EndLaunch` an evaluation emitted over it | modelled |
| `down`, `crashes` | the process is down; crash budget | environment |
| `rp` | a peer's physical copy: `recs`, `refs`, `cell` (D10) | environment (the second replica) |
| `ended`, `alloc`, `dupRec`, `histGone`, `seen`, `hiIssued`, `pend`, `gh` | ghosts, never projected: the allocations of the incarnation that ended and were created, a second record for one allocation, the history was retired by this deletion, ordinals that ever held a row, the highest ordinal issued (`mintSkips` hazard), the D1 hazard's deferred record step, and `gh` = every termination record ever created, every refusal ever made and the true refusal tally of the incarnation | ghost |

## Execution model (assumption; the owner's units of work)

- **One atomic step of the store is one `write_alloc_lifecycle` mutation**: the row, its occurrence, the termination record append and the eviction beyond `RET` are one action (D1, D3). Mutations that end an allocation: `Launch` (Failed: driver rejection, fail-closed; or `Terminated` when the launch is abandoned because the head is `Deleting`), `EndBy(ord, src)` for `src` in exit observer, stop (`StopAllocation`, operator stop and restart), probe kill (through `StopAllocation`), reclaim (`ReclaimAllocation`), `Boot` (`close_lost_launches`), an `Evaluate` whose first row is already terminal (`mode = direct`: no `Pending` row), and `EndLaunch` (D8). A write onto an already-terminal row is terminal-to-terminal and appends nothing (`Restamp`, or the losing `EndBy` of a race).
- **One `Evaluate` of `WorkloadLifecycle`** mints at most one ordinal and issues one launch, or, over a stuck `Pending` current, mints nothing and emits `EndLaunch`: hydrate the held in-scope rows, the floor and the head intent, `reconcile`, persist the View, dispatch (first row written inside the tick, per random-allocation-identity). It mints only while the head is `Declared` with intent `Run`. Modes: `none` (a `Pending` first row), `direct` (a terminal first row), `c2` (control-plane crash after the View write and before the first row), `pending` (D8: the current is a `Pending` row whose dispatch returned an error; V-7: it is never a launch still in flight, so the evaluation mints nothing and emits `EndLaunch`; enabled in every phase but `Deleted` and every intent). Other non-issuing evaluations are not modelled.
- **`Refuse` (D6) is one evaluation whose issued placement the guest-network pool refuses.** Same enabling as a mint (head `Declared`, intent `Run`, no in-scope row or the current row terminal, the ordinal within `MAXORD`); one mutation: insert the refusal record `{ord = the ordinal it would have taken, seq = a fresh id}`, write the writer's tally cell (count + 1 when the cell carries the current `first`, else 1), reclaim refusal records beyond `RETREF` (the oldest by `seq`). It writes no row, termination record or ordinal (the next issue reuses the ordinal) and charges nothing.
- Completes asynchronously afterwards: `Launch` (only a `Pending` row whose dispatch did not return an error), `EndLaunch`, `EndBy`; the environment: `DispatchReturnsErr(ord)`, `SetIntent`, `LateSupersede(ord)` (D9: a writer that read ordinal `ord`'s terminal row writes after `Retire` removed it; under `Supersede` the write finds no row and writes nothing), `Crash` (any point between two store mutations, budget `MAXC`), `Boot`.
- **Boot** is `close_lost_launches`: it ends `Pending` rows only. A non-terminal row of a vanished VM is ended by the reclamation drive through `ReclaimAllocation` (`EndBy(.., "reclaim")` at any time).
- **Deletion** is the teardown pipeline: `DeleteBegin`, then (Overdrive's own, fair) ending every allocation, `RetireHistory` (only when every row is terminal; deletes every termination record, refusal record and the tally cell in one mutation), `DeleteComplete` (only when no record, refusal record or tally cell remains), then `Redeclare`. **The teardown ends `Running` rows and in-flight launches (a `Pending` row whose dispatch did not return an error: the delete handler's lane supersession). It does not end a stuck `Pending`: `EndLaunch` is the only teardown or stop path for it, in every phase and intent.** `fTeardown` is exactly that set.
- **Retirement of allocation rows (terminal-alloc-retirement)** is the second driver's set of actions, `Retire(ord)` and `LateSupersede(ord)`. Quint cannot express "a second stateful module imports the first and adds actions to its `step`": the imported `step` collides with the importing module's (QNT101), an import cannot be selective, and an aliased import renames every variable (`ret::b::x`), which the conformance projection cannot read. The split is therefore a pair of constants: `RETIRE` puts `Retire` and `LateSupersede` in the step relation. The base mains (`th_main`, `th_live`, `th_conf_main`) have `RETIRE = false`, so the base driver drives only the actions production can take at HEAD. `th_ret_main` (exhaustive `Safety`), `th_ret_conf_main` (the runs `CountSurvivesRowRetirementWhileDeleting`, `LateWriteAfterRetirementIsNoOp`) and the hazard `th_bugLateWriteCreates` have `RETIRE = true`.
- **The second replica (D10) is an environment of the visibility function, not a production action.** `GossipRec`, `GossipRecDel`, `GossipRef`, `GossipCell` deliver, in any order and any number of times, an insert, a delete, a refusal record and a tally cell (a last-write-wins merge by version) of the writer's families, including older copies of records the writer evicted or retired. No fairness on any of them. They are in the step relation only when `GOSSIP` is set (`th_gossip`, `th_replica_refs`, `th_bugVisibleFromPhysical`) and only `TRACK` maintains the ghost they read; `th_conf_main` has `TRACK` and not `GOSSIP`, so a conformance driver maps no gossip action, and the replica runs execute them directly. The replica reads the floor from the head (an intent-store read, consistent); deletes reach it only if the store replicates them, so any subset of the writer's history is a legal replica state.

## Invariants and the decision each defends

`Safety` is the conjunction below, one exhaustive TLC check over each main of a distinct configuration (`th-safety` the writer, `th-gossip-safety` the writer plus the replica, `th-ret-safety` the writer plus the retirement actions). The derived count is `IncarnationTerminations::terminations` of the design (D2): `termCnt` is 0 when no record is visible, else `newest - first + 1` over the visible records. `restartCnt = if no in-scope row then 0 else top - first` (the latest in-scope row's ordinal minus `first`; no record is read); it exists only while `Declared`.

| Invariant | Decision | Meaning |
|---|---|---|
| `ExactCount` | D2 | while `Declared`, and while `Deleting` until `RetireHistory`, the derived count equals the ghost tally of ended allocations of the incarnation (allocation rows may already be retired; the count does not read them) |
| `ExactRestarts` | D2 | `restarts` equals the number of ended allocations that a later allocation followed |
| `DenseOrdinals` | D2 (its precondition, V-1) | the allocations of the incarnation are exactly the ordinals `first..highest`, no gap |
| `LowerAllocationsEnded` | D2 (its precondition, V-1), D8 | every allocation below the highest has ended |
| `NoHiddenTermination` | D1 | every ended allocation has a record or is older than the retained window (the count covers it) |
| `RecordIffEnded` | D1 | an in-scope terminal row has its record (or is beyond the window), and a record exists only for an ended allocation |
| `OneRecordPerAllocation` | D1 | no allocation yields a second record |
| `WindowIsNewest` | D3 | the retained records are the newest `min(RET, tally)` ended allocations |
| `Bounded` | D3 | at most `RET` records are retained |
| `IncarnationScoped` | D4, D9 | a `Deleted` workload holds no record, refusal record or tally cell; a `Declared` one holds records only of its own incarnation; a late write over a retired row creates neither row nor record |
| `ExactRefusals` | D6 | while `Declared`, and while `Deleting` until `RetireHistory`, the refusal count (the tally cell of the current incarnation) equals the ghost tally of refused placements of the incarnation, beyond the retained window |
| `RefusalsOutsideTerminations` | D6 | a refusal creates no ended allocation, termination record or ordinal: `ended` is within `alloc`, `recs` within `ended`, ordinals dense |
| `RefusalsBounded` | D6 | at most `RETREF` refusal records are retained |
| `ReplicaVisibleEqualsWriter` | D10 | once the replica holds the writer's records, the visible set it computes (newest `RET` at or above `first`) equals the writer's |
| `ReplicaCountEqualsWriter` | D10 | and the terminations count it computes equals the writer's |
| `ReplicaNeverShowsReclaimed` | D10 | a record the writer reclaimed (evicted or retired) that the replica holds or is re-delivered is never visible |

The three replica invariants are conditioned on `repSettled`: the replica holds every record the writer holds, and the workload is not `Deleting` with its history stage already run (finding F-2). `ReplicaRefusalsConverge` states the same for the refusal family; it is not part of `Safety` (finding F-1).

Liveness `L_PENDING_ENDED` (D8): a stuck `Pending` current is eventually ended in every phase and every intent, with weak fairness only on our reconcile tick over it (`Evaluate("pending")`), the executor of the `EndLaunch` it emits, and `Boot`; the dispatch error, the intent and the crash get no fairness (finite crash budget). Liveness `L_DELETE_COMPLETES` (D4): with weak fairness only on Overdrive's own actions (the teardown ending of `Running` rows and in-flight launches, the tick and `EndLaunch` over a stuck `Pending`, `RetireHistory`, `DeleteComplete`, `Boot`), a `Deleting` workload eventually reaches `Deleted`. Guests, launches, operators, the head intent, gossip and crashes get no fairness; the crash and refusal budgets are finite (`MAXC`, `MAXREF`, environment assumptions: a persistently crashing control plane never boots and so completes nothing, which is outside this property).

`ExactCount` and `ExactRefusals` do not apply after `RetireHistory`: the history is discarded then and the counts are 0. Because the count reads the newest visible record and the floor, retirement of every allocation row while `Deleting` does not change it (run `CountSurvivesRowRetirementWhileDeleting`).

## Hazards (one per decision, `expect = "violation"`)

| Check | Decision | Rule weakened | Invariant that fails |
|---|---|---|---|
| `th-hazard-record-in-separate-step` | D1 | the record is a second store step after the terminal row; a crash loses it | `RecordIffEnded` |
| `th-hazard-mint-skips` | D2 | the mint draws ordinals from a counter of every ordinal issued, so an issue that yields no row leaves a gap | `DenseOrdinals` |
| `th-hazard-no-eviction` | D3 | the write does not evict beyond the bound | `Bounded` |
| `th-hazard-complete-before-retire` | D4 | `DeleteComplete` does not wait for the history to be retired | `IncarnationScoped` |
| `th-hazard-refusal-counted-as-termination` | D6 | a refusal appends a termination record and an ended allocation | `RefusalsOutsideTerminations` |
| `th-hazard-mint-over-pending` | D8 | the mint ignores a stuck `Pending` current and issues the next ordinal over it | `LowerAllocationsEnded` |
| `th-hazard-late-write-creates` | D9 | a terminal write over a retired row recreates the row and appends a record | `IncarnationScoped` |
| `th-hazard-visible-from-physical` | D10 | a replica reads its physical record set (no floor, no newest-`N` cut) | `ReplicaVisibleEqualsWriter` |

One further check is expected to be violated and is **not a hazard**: `th-replica-refusals` states `ReplicaRefusalsConverge` on the design's own rules and finds a counterexample (finding F-1).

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
| deletion retires the history; the redeclared workload starts at zero above the floor | `DeleteRedeployResetsHistory` |
| a dispatch error leaves `Pending`; it is ended (Failed, recorded) before the successor is minted | `DispatchErrAfterPendingEndedBeforeSuccessor` |
| a stuck `Pending` is ended while the intent is Stopped and, in a second incarnation, while `Deleting`; the deletion then completes | `StuckPendingEndedWhileStoppedAndDeleting` |
| a refused placement is recorded and counted on its own line, writes no row or ordinal, moves no termination or restart count; deletion retires it | `RefusalRecordedNotCounted` |
| an evicted record and a record of a deleted incarnation are re-delivered to a replica and are never visible (the Deleting window of F-2 is asserted too) | `RedeliveryAfterEvictionAndRedeployInvisible` |

On `th_ret_conf_main` (retirement's actions; the second driver pins these):

| Scenario | Run |
|---|---|
| the count survives retirement of every allocation row while `Deleting` | `CountSurvivesRowRetirementWhileDeleting` |
| a late terminal write over a retired row writes nothing | `LateWriteAfterRetirementIsNoOp` |

## Findings (the design as written does not hold, or is silent)

**F-1 (D10, D6, D4; ADR-0435 clause 1 and 3, ADR-0436 clause 4): a replica shows a previous incarnation's refusals.** `th-replica-refusals` (`ReplicaRefusalsConverge`, expected violated) finds the counterexample. A refusal consumes no ordinal, so the floor at deletion completion (one above the highest in-scope *row*) is not above the refusal's `ordinal` (the ordinal it would have taken): that record stays at or above the next incarnation's `first_ordinal`, so a copy re-delivered after the deletion is visible, and for an incarnation that never held a row (refusals only) the floor is not raised at all, so the tally cell's `first_ordinal` equals the next incarnation's and the replica adds the old count to the new one. ADR-0435's argument ("a record below `first_ordinal` belongs to an earlier incarnation by construction") holds for termination records (an allocation's ordinal is below the raised floor) and not for refusal records and the tally cell. On the single-node store the history stage deletes them, so nothing is visible; the exposure is the replicated store only. The architect has to pin a fix (for example the floor also covers the highest refusal ordinal, or the refusal record and cell carry an incarnation identity the head also carries); then the check flips to `holds` and `ReplicaRefusalsConverge` joins `Safety`.

**F-2 (D10, D4; ADR-0435 clause 1): between the history stage and the floor raise a replica shows the retired records it holds.** `RedeliveryAfterEvictionAndRedeployInvisible` asserts it. While the workload is `Deleting` after `RetireHistory` and before `DeleteComplete` raises the floor, a record of the incarnation being deleted is at or above `first_ordinal`, so a replica that holds it (it was not told of the delete, or an older copy was re-delivered) shows it, and after replicated deletes of the newer records an evicted older one can become the newest visible record. The window closes at `DeleteComplete`, which raises the floor. The three replica invariants exclude exactly this window. Also, `workload_history_held` on a node that receives a re-delivered record sees it held again, so `DeleteComplete` waits and `RetireHistory` repeats: the churn ADR-0435 does not claim to bound (R5); completion is not guaranteed while delivery continues.

**F-3 (cross-feature, not modelled): the argument of ADR-0435 rests on the incarnation floor, which terminal-alloc-retirement D11 proposes to remove.** With the floor removed `first_ordinal` is 1 for every incarnation, so no re-delivered record of an earlier incarnation is below it; the visibility rule would then show it. D10 and D11 cannot both land as written.

## Bounds

The invariants are checked exhaustively on small finite instances. `RET = 1` is the smallest window that two ended allocations exceed (`WindowIsNewest` with eviction), `MAXORD = 3` gives a third ordinal after a redeploy (the floor), `MAXC = 1` one crash, `MAXREF = 2` with `RETREF = 1` two refusals against a window of one. The runs use `RET = 2`, `MAXORD = 5`, `MAXC = 2`, `MAXREF = 2`. Distinct states and wall time on the metal host, per main (TLC, 4 workers):

| Main (check) | `RET` | `MAXORD` | `MAXC` | `MAXREF` | Distinct states | Check time |
|---|---|---|---|---|---|---|
| `th_main` (`th-safety`) | 1 | 3 | 1 | 2 | 94,302 | 30.8 s |
| `th_gossip` (`th-gossip-safety`, adds the replica) | 1 | 3 | 0 | 0 | 20,511 | 27.4 s |
| `th_ret_main` (`th-ret-safety`, adds `Retire`, `LateSupersede`) | 1 | 3 | 1 | 1 | 135,207 | 33.1 s |
| `th_live` (both liveness checks) | 1 | 2 | 1 | 1 | not recorded | 24.8 s, 24.3 s |
| `th_replica_refs` (`th-replica-refusals`, violation) | 1 | 2 | 0 | 1 | not recorded | 22.5 s |

Two larger bounds were measured once for this revision and are not kept as checks (a bounded copy beside the exhaustive check of the same invariant adds validation cost and no coverage): `RET = 2`, `MAXORD = 4`, `MAXC = 1`, `MAXREF = 2` has 599,904 distinct states (71.6 s); the previous bound `RET = 2`, `MAXORD = 6`, `MAXC = 2`, `MAXREF = 2` has 35,587,110 distinct states and `Safety` holds there too (59 min 38 s of TLC; the pre-change spec, without intent, refusals and the replica, took 694.7 s at that bound). The `th_gossip` and `th_replica_refs` mains carry the replica's state (`rp`, `gh`), which is why they are separate mains with no crash and, for the first, no refusals: with the replica in `th_main` the state space did not finish in 3000 s.

## Assumptions and the item that discharges each

| Assumption | Discharged by |
|---|---|
| The store mutation is atomic (row, occurrence, record, eviction, refusal record and cell in one redb transaction) | feature-delta "Assumptions to discharge" (one transaction, no Tier-3 crash test needed); DISTILL store conformance for the extended `write_alloc_lifecycle` and `record_placement_refusal` |
| Every terminal row passes through `write_alloc_lifecycle` | feature-delta V-2 (held) |
| A terminal writer has a wall clock (`ended_at`) | feature-delta V-3 (held) |
| The mint, the fence (a successor only after a terminal predecessor) and the floor are those of random-allocation-identity; per-target evaluations are serialised; dispatch and the first row happen inside the tick | `specs/quint/random-allocation-identity` (its V-5 and V-3); the model here re-checks the consequences D2 depends on |
| A terminal row never returns to non-terminal | random-allocation-identity (fresh ids); terminal-alloc-retirement A3 |
| The current (highest in-scope) row is never retired while the workload is `Declared` | terminal-alloc-retirement D7/D8 (`CurrentAlwaysHeld`) |
| The teardown stage runs only after every allocation has ended, so no terminal write can add a record afterwards | `plan_teardown` stage order (ADR-0383/0384, ADR-0431); `th-safety`, `th-hazard-complete-before-retire`; the workload-deletion spec (`I_COMPLETE_LAST`) |
| Boot (`close_lost_launches`) ends `Pending` rows only; the reclamation drive ends unsupervised non-terminal VM rows through `ReclaimAllocation` | random-allocation-identity `Boot`; feature-delta V-4 (held in part, DELIVER re-traces) |
| A `Pending` row seen at hydration is never a launch still in flight: the dispatch is awaited inside its evaluation and evaluations of one target are serialised | feature-delta V-7 (held; DELIVER re-traces every `?` after the `Pending` write) |
| A refusal is written inside the serialised dispatch of the arm that issued it, so it cannot follow `RetireHistory` | feature-delta Gate G-1 ("No late record"); `th-safety` (`IncarnationScoped`) |
| A crash budget of `MAXC`, a refusal budget of `MAXREF` per run | environment assumptions; a persistent crash never boots, so no property about completion applies; refusals are a lost-race path the occupancy check paces |
| The replica reads the head's floor consistently (an intent-store read); records and cells are delivered in any order, any number of times, and a delete is delivered only if the store replicates deletes | ADR-0435; an adapter-equivalence and union-order proptest of the visibility function (feature-delta DISTILL item 3) |
| A tally cell is written only by its own node and merged last-write-wins by version | ADR-0436 clause 3; the visibility proptest |
| Single node: the production store has no gossip | ADR-0435 (`LocalObservationStore`); the replicated store is #68, #69 |

## Conformance projection (the driver reads only these; feature-delta 3.6)

| Model variable | Production owner accessor |
|---|---|
| `rows` (ordinal, state class) | `ObservationStore::alloc_status_rows()` filtered to the workload |
| `recs` | `ObservationStore::workload_terminations(&WorkloadId, from)` with `from` = ordinal 1; each record's ordinal through `TerminationRecord::ordinal` (not `alloc_id`) |
| `rf.refs`, `refCnt` | `ObservationStore::workload_placement_refusals(&WorkloadId, first_ordinal)`: `retained` and `count` |
| `phase`, `floor` | `WorkloadHead.phase` and `WorkloadHead.alloc_floor` through `handlers::read_head` |
| `termCnt` | the pure `IncarnationTerminations::terminations` over `first_ordinal` and the newest returned record's ordinal |
| `restartCnt` | the pure `IncarnationTerminations::restarts` over `first_ordinal` and the highest in-scope row ordinal (while `Declared`) |
| `histHeld` | `ObservationStore::workload_history_held` |
| `stuck`, `endReq`, `intent`, `seen` | not projected: the driver drives the dispatch error through the shim's error path, the intent through the stop and withdraw handlers, and reads the effect in `rows` and `recs` |

Model-only, not projected: `ended`, `alloc`, `dupRec`, `histGone`, `hiIssued`, `pend`, `crashes`, `down` (the crash is the driver's environment step), `rp`, `gh` (the replica and its ghosts; no conformance main steps them), `conf_step`.
Driving ports: `Evaluate` through `run_convergence_tick`; `Launch`, `EndLaunch`, `DispatchReturnsErr`, `EndBy`, `Restamp`, `Boot`, `Refuse` through the shim arms, the exit observer, reclamation and `close_lost_launches` (each ends through `write_alloc_lifecycle`, a refusal through `record_placement_refusal`); `RetireHistory` through `Action::RetireWorkloadHistory` and `retire_workload_history`; `DeleteBegin`, `DeleteComplete`, `Redeclare`, `SetIntent` through the handlers and the teardown planner; `Retire` and `LateSupersede` (a `RETIRE` main only) through retirement's `retire_allocations`.
