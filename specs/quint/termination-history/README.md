# termination-history

Quint model of the termination history of `docs/feature/restart-history-across-replacement/feature-delta.md` (section "Formal protocol model"), at the accepted design of 2026-12-30: ADR-0427 (D1, an immutable record appended by the same store mutation that writes the allocation's first terminal row), ADR-0428 (D2, the count derived from the allocation ordinals), ADR-0430 (D3, the newest N records kept), ADR-0431 (D4, the head transaction advances the incarnation identity, then the finished incarnation's history is reclaimed; the boot step reclaims what a crash left), ADR-0436 (D6, a refused placement is counted in a tally cell with its newest cause, uncharged), ADR-0433 (D8, an outstanding `Pending` launch is ended before a successor is minted; re-emission of `EndLaunch` and `StopAllocation` is paced), ADR-0435 (D10, what a reader sees is a function of the records it holds and the head's incarnation identity), ADR-0437 (D11, the incarnation identity: a head counter stamped on every row, record and tally cell). D5 and D7 have no protocol rule. **D9 (the write basis, ADR-0434) is not modelled here**: it moved to terminal-alloc-retirement (ruling 5), whose own model owns the retirement actions and the late-write hazard.

Spec: `termination_history.qnt` (module `th_conf` for the types and the step vocabulary, `termination_history` for the machine, mains `th_main`, `th_live`, `th_conf_main`). Hazards: `hazard/termination_history_hazards.qnt`. Checks: `checks.toml` (26: 1 exhaustive safety, 3 liveness, 9 hazards, 13 runs, all `ci = true`). D4 adds no teardown stage, so the workload-deletion spec (`specs/quint/workload-deletion/`) is unchanged by this feature.

## Abstraction

One workload. The allocation mint and the incarnation floor of `specs/quint/random-allocation-identity` are **restated** at its abstraction (that spec's module is a closed state machine, so it cannot be imported into a larger one): ordinal = `max(floor, 1 + highest held in-scope ordinal)`, issued only when no in-scope row exists or the current (highest) row is terminal; the head transaction raises the floor to 1 + the highest surviving in-scope ordinal (unchanged when none survives). Allocation ids and nonces are left out. Held rows are keyed by ordinal and carry `Pending | Running | Failed | Terminated`. **Identity (D11).** The head carries `inc`, a counter (initially 1) that the head transaction advances and nothing resets. Every row is stamped with the head's `inc` when its ordinal is issued (`seen`); a termination record is `{inc, ord}`; the refusal tally is one cell `{ver, count, lastSeq}` per `inc` of the writer's node, created at count 1, only incremented, never reset. `lastSeq` abstracts `last_refused_at` (a monotone refusal sequence); `ver` is the cell's version (equal to `lastSeq` on the single node, not projected). What a reader sees is selected by the head's `inc`, never by the floor or by an ordinal. `RET` is `TERMINATION_RECORDS_PER_WORKLOAD` (production 10; the logic does not depend on the value), `MAXORD` bounds the ordinals, `MAXC` the faults (control-plane crashes and cleanup-executor failures, one shared budget), `MAXREF` the refused placements and `MAXINC` the head's counter (`MAXINC - 1` deletions per run).

The mint modelled is the accepted, row-derived mint of random-allocation-identity (landed; feature-delta V-1 Held at origin/main 452f302d8).

**`recs` and `cells` are the physical sets of the single node's store.** What a reader sees is `visRecs(recs, inc, RET)` (the newest `RET` records whose `inc` is the head's) and the count of the cell keyed by the head's `inc` (`refCnt`, newest cause `lastRefShown`). A record or cell of a finished incarnation that is not yet reclaimed is on disk and invisible. `termCnt` is read from the newest visible record and `first = max(floor, 1)`.

State, by owner:

| Variable | Meaning | Kind |
|---|---|---|
| `phase`, `inc`, `floor`, `intent` | the workload head: `Declared | Deleting | Deleted`, the incarnation identity counter (D11), the incarnation floor, the head intent while Declared (`Run | Stopped | Withdrawn`; changes only while Declared, set by the operator's stop and withdraw, a redeclared workload starts with `Run`) | modelled |
| `rows` | held allocation rows by ordinal | modelled |
| `recs`, `cells`, `refSeq` | physical termination records `{inc, ord}`, physical tally cells by `inc`, the last refusal sequence id | modelled |
| `stuck`, `cleanReq` | D8 environment and executor: a `Pending` row whose dispatch returned `Err`; the cleanup actions (`EndLaunch`, `StopAllocation`) an evaluation emitted and the executor has not run | modelled |
| `held` | D8 pacing: the View's cleanup retry memory of the one allocation slot is held back (a cleanup was emitted, failed, and the allocation is still owed it). **Model-only**: the View is private to the reconciler and exposes no accessor | model-only |
| `down`, `crashes` | the process is down; fault budget used | environment |
| `ended`, `alloc`, `dupRec`, `seen`, `hiIssued`, `pend`, `booted`, `gh` | ghosts, never projected: the allocations of the incarnation that ended and were created, a second record for one allocation, the stamp of the row each ordinal held, the highest ordinal issued (`mintSkips` hazard), the D1 hazard's deferred record step, "the last action was `Boot`" (`StaleReclaimedAfterBoot`), and `gh` = the true refusal tally of the incarnation, its newest refusal sequence, and the first ordinal each cell was written under (read only by the `visibleByOrdinal` hazard) | ghost |

## Execution model (assumption; the owner's units of work)

- **One atomic step of the store is one `write_alloc_lifecycle` mutation**: the row, its occurrence, the termination record append and the eviction beyond `RET` are one action (D1, D3). Mutations that end an allocation: `Launch` (Failed: driver rejection, fail-closed; or `Terminated` when the launch is abandoned because the head is `Deleting`), `EndBy(ord, src)` for `src` in exit observer, stop (operator restart), probe kill, reclaim (`ReclaimAllocation`), `Boot` (`close_lost_launches`), an `Evaluate` whose first row is already terminal (`mode = direct`), `EndLaunch` and `StopRunning` (D8). A write onto an already-terminal row is terminal-to-terminal and appends nothing (`Restamp`, or the losing `EndBy` of a race).
- **One `Evaluate` of `WorkloadLifecycle`** mints at most one ordinal and issues one launch, or, over an allocation owed a cleanup, mints nothing and emits that cleanup action: `pending` (a stuck `Pending` current: `EndLaunch`, enabled in every phase but `Deleted` and every intent; V-7: a `Pending` seen at hydration is never a launch still in flight) or `stop` (a `Running` current owed a stop: head `Declared` with intent `Stopped` or `Withdrawn`, or `Deleting`: `StopAllocation`). One evaluation emits each owed action at most once. It mints only while the head is `Declared` with intent `Run`. Other modes: `none` (a `Pending` first row), `direct` (a terminal first row), `c2` (control-plane crash after the View write and before the first row). Other non-issuing evaluations are not modelled.
- **Pacing (D8, ruling 6, G-3).** The owed set is decided from rows alone (`owedRow`): a stuck `Pending` current owes `EndLaunch`; a `Running` current in a stopped, withdrawn or `Deleting` workload owes `StopAllocation`. `held` is true after an emitted cleanup failed and the allocation is still owed. `Evaluate` over an owed allocation emits only when `held` is false; a held-back evaluation emits and mints nothing (it is not a separate action: the evaluation is simply not enabled). The executor outcome of `EndLaunch(ord, ok)` and `StopRunning(ord, ok)` is nondeterministic: success ends the row with its record and drops the entry (`held` false); failure leaves the row, sets `held` while still owed, and consumes one unit of the fault budget `MAXC` (no new constant). `BackoffElapses` clears `held` (the deadline is an Overdrive timer; weakly fair; enabled whether or not the process is up, since it is wall time). A row ended by another writer, a crash that finds the allocation no longer owed, or an intent change that makes it not owed drops the entry (the next evaluation drops it before reading it; the model drops it at that event). A `Crash` loses the emitted-but-unrun cleanup actions and keeps the View entry written before their dispatch, so a still-owed allocation is `held` after the crash ("backoff continues across a control-plane restart"). The backoff's value (1, 2, 5, 10, 30, 60 s) is a schedule on `tick.now_unix`, outside the model; the model shows that holding back never strands the allocation (`L_PENDING_ENDED`, `L_DELETE_COMPLETES`) and never lets a successor be minted over it (`LowerAllocationsEnded`, `DenseOrdinals` hold while `held`). `CompleteWorkloadDeletion` is not paced.
- **The five write-failure sites of D8 are one abstract action, `DispatchReturnsErr`.** Each leaves a `Pending` row with the dispatch returned; the differing release sets of the sites are an executor property proved by the per-site executor tests (DISTILL item 0), not a protocol difference.
- **`Refuse` (D6) is one evaluation whose issued placement the guest-network pool refuses.** Same enabling as a mint; one mutation: write the writer's tally cell of the head's `inc` (count + 1, `lastSeq` = a fresh sequence id). It writes no row, termination record or ordinal and charges nothing. There is no refusal record family: only the newest cause is kept.
- **Deletion is the teardown pipeline plus a two-mutation completion (D4).** `DeleteBegin` (bounded by `MAXINC`), then (Overdrive's own, fair) ending every allocation, then completion, then `Redeclare`. Completion is **two actions on two stores**: `DeleteComplete` is the head transaction (enabled when every row is terminal, no precondition on the presence of records or cells; raises the floor, sets `inc' = inc + 1` and the head `Deleted`; touches no record or cell), and `ReclaimHistory` (`retire_workload_history`, enabled while the process is up and some record or cell has `inc` below the head's; deletes exactly those, nothing at or above the head's). A `Crash` may fall between them; `Boot` applies `ReclaimHistory` atomically before any other action (the boot step), then `close_lost_launches`. No action deletes while the head is `Deleting`, so `ExactCount` and `ExactRefusals` hold there. **The teardown ends `Running` rows through a paced `StopAllocation` and in-flight launches (a `Pending` row whose dispatch did not return an error) through the delete handler's lane supersession (`fTeardown`). It does not end a stuck `Pending`: `EndLaunch` is the only teardown or stop path for it, in every phase and intent.**
- Completes asynchronously afterwards: `Launch` (only a `Pending` row whose dispatch did not return an error), `EndLaunch`, `StopRunning`; the environment: `DispatchReturnsErr(ord)`, `SetIntent`, `Crash` (any point between two store mutations, budget `MAXC`), the executor failures above.
- **Boot** is the boot step (`ReclaimHistory`), then `close_lost_launches`: it ends `Pending` rows only. A non-terminal row of a vanished VM is ended by the reclamation drive through `ReclaimAllocation` (`EndBy(.., "reclaim")` at any time).
- **Retirement of allocation rows is not in this model** (moved to terminal-alloc-retirement, ruling 5, Y2). No action deletes an allocation row, so ordinals of a finished incarnation stay below the floor. The claim that history scoping is correct whether or not retirement removes the floor holds **by construction** (the identity is in every key and every read selects by it); it is covered by the visibility proptest and the key-encoder proptests (feature-delta § 3.1, DISTILL item 3) and is not model-checked here.
- **The replica model is not in this model** (deferred, ruling 3, Z2): see "Deferred to GH #337" below.

## Invariants and the decision each defends

`Safety` is the conjunction below, one exhaustive TLC check over `th_main` (`th-safety`). The derived count is `IncarnationTerminations::terminations` of the design (D2): `termCnt` is 0 when no record of the head's incarnation is visible, else `newest - first + 1`. `restartCnt = if no in-scope row then 0 else top - first`; it exists only while `Declared`.

| Invariant | Decision | Meaning |
|---|---|---|
| `ExactCount` | D2, D4 | while `Declared` and while `Deleting`, the derived count equals the ghost tally of ended allocations of the incarnation (no action deletes while `Deleting`, so a crash or a failing reclaim never makes it short) |
| `ExactRestarts` | D2 | `restarts` equals the number of ended allocations that a later allocation followed |
| `DenseOrdinals` | D2 (its precondition, V-1) | the allocations of the incarnation are exactly the ordinals `first..highest`, no gap |
| `LowerAllocationsEnded` | D2 (V-1), D8 | every allocation below the highest has ended; holds while `held` |
| `NoHiddenTermination` | D1 | every ended allocation has a record or is older than the retained window |
| `RecordIffEnded` | D1 | an in-scope terminal row has its record (or is beyond the window), and a record exists only for an ended allocation |
| `OneRecordPerAllocation` | D1 | no allocation yields a second record |
| `WindowIsNewest` | D3 | the retained records are the newest `min(RET, tally)` ended allocations |
| `Bounded` | D3 | at most `RET` records per incarnation (a finished incarnation's records may outlive it until reclaimed) |
| `IncarnationScoped` | D4, D10, D11 | every record and cell has `inc` at or below the head's and none above; a `Deleted` head holds no record or cell of its own identity; what a reader sees is the head's incarnation only |
| `StaleReclaimedAfterBoot` | D4 | immediately after `Boot` no record or cell is below the head's `inc` |
| `ExactRefusals` | D6, D11 | while `Declared` and `Deleting`, the refusal count (the cell keyed by the head's `inc`) equals the ghost tally of refused placements of the incarnation |
| `LastRefusalIsNewest` | D6 | the shown last cause (the cell's `lastSeq`) equals the newest refusal of the incarnation |
| `RefusalsOutsideTerminations` | D6 | a refusal creates no ended allocation, termination record or ordinal |
| `HeldOnlyWhileOwed` | D8 pacing | `held` implies a stuck `Pending` current or a `Running` current owed a stop exists |

Liveness (weak fairness only on Overdrive's own actions, never on guests, launches, operators, the head intent, executor failures or crashes):

| Property | Decision | Fairness | Meaning |
|---|---|---|---|
| `L_PENDING_ENDED` (`th-live-pending-ended`) | D8 | our tick over a stuck `Pending` (`Evaluate("pending")`), its executor's success, `BackoffElapses`, `Boot` | a stuck `Pending` current is eventually ended in every phase and intent, under a finite fault budget |
| `L_DELETE_COMPLETES` (`th-live-delete-completes`) | D4, D8 | the teardown of in-flight launches, our ticks (`pending`, `stop`) and executors' success, `BackoffElapses`, the head transaction, `Boot` | a `Deleting` workload eventually reaches `Deleted`, with a paced cleanup in play |
| `L_STALE_RECLAIMED` (`th-live-stale-reclaimed`) | D4 | `ReclaimHistory`, `Boot` only | stale history (below the head's identity) is eventually absent under a finite crash budget |

The fault, refusal and deletion budgets are finite (`MAXC`, `MAXREF`, `MAXINC`, environment assumptions: a persistent crash never boots, and a cleanup that fails forever is outside these properties; the pacing keeps retrying and never gives up, and the model shows it does not strand while failures are finite).

## Hazards (one per decision, `expect = "violation"`)

| Check | Decision | Rule weakened | Invariant that fails |
|---|---|---|---|
| `th-hazard-record-in-separate-step` | D1 | the record is a second store step after the terminal row; a crash loses it | `RecordIffEnded` |
| `th-hazard-mint-skips` | D2 | the mint draws ordinals from a counter of every ordinal issued, so an issue that yields no row leaves a gap | `DenseOrdinals` |
| `th-hazard-no-eviction` | D3 | the write does not evict beyond the bound | `Bounded` |
| `th-hazard-delete-before-transaction` | D4 | the previous order: the history is deleted while the head is `Deleting`, then the head transaction (`RetireFirst`); the deleting workload shows fewer terminations than it had (and no refusals) | `ExactCount` (and `ExactRefusals`) |
| `th-hazard-refusal-counted-as-termination` | D6 | a refusal appends a termination record and an ended allocation | `RefusalsOutsideTerminations` |
| `th-hazard-mint-over-pending` | D8 | the mint ignores a stuck `Pending` current and issues the next ordinal over it | `LowerAllocationsEnded` |
| `th-hazard-backoff-never-elapses` | D8 pacing | `BackoffElapses` removed: a cleanup that failed is never re-emitted; the stuck `Pending` is never ended | `L_PENDING_ENDED` |
| `th-hazard-visible-from-physical` | D10 | a reader decides visibility from the physical record set (no identity, no newest-`N` cut): between the head transaction and the reclaim the finished incarnation's records show | `IncarnationScoped` |
| `th-hazard-visible-by-ordinal` | D11 | a reader selects records by `ord >= first` and cells by their first ordinal instead of the head's `inc` (the previous rule): a refusal-only incarnation raises no floor, so its cell shows in the redeclared incarnation before the reclaim | `ExactRefusals` |

The two hazards that existed for the replica (D10, D11) are **re-expressed on the single node** through the cross-store crash gap: `DeleteComplete` and `Redeclare` before `ReclaimHistory` leave the finished incarnation's history physically present, and a reader that decides visibility from physical presence (D10) or from ordinal scope (D11) shows it. Both fail on the single-node main's invariants and need no replica. Retirement's late-write hazard (D9) and the previous D4 hazard (`completionLeavesHistory`) are gone with their decisions' revisions (D9 moved; D4's rule is now `th-hazard-delete-before-transaction`). `evidence/traces/th-hazard-visible-by-ordinal.txt` survives the re-record (it is now the single-node trace: a refusal, a deletion that raises no floor, `Redeclare` before the reclaim). `th-hazard-completion-leaves-history` and `th-hazard-late-write-creates` no longer exist, so their traces are not written.

## Critical scenario to named run (`backend = "evaluator"`, all on `th_conf_main`; the base driver pins these 13)

| Scenario | Run |
|---|---|
| a crash loop past the window keeps the newest records and the exact count | `CrashLoopBeyondWindowKeepsCount` |
| a launch rejected with no `Pending` row is one termination; the retry shows one restart | `FailedLaunchThenRetryCounted` |
| a `Pending` launch abandoned by a control-plane crash is closed at boot and recorded | `BootAbandonedLaunchRecorded` |
| operator restart (`StopAllocation`), platform reclamation and a probe kill are each one record | `NonExitSourcesRecorded` |
| a terminal-to-terminal re-stamp adds no record | `RestampAddsNoRecord` |
| two writers racing to end one allocation leave one record | `RaceExitVsStopOneRecord` |
| a crash before the first row leaves no row, record or count; the retry takes the same ordinal | `CrashBeforeFirstRowNoPhantom` |
| the head transaction advances the identity and touches no record (the count for the new identity is 0, the history still on disk); the reclaim deletes it; the redeclared workload starts at zero above the floor | `DeleteRedeployResetsHistory` |
| a crash falls between the head transaction and the reclaim: counts 0 on the redeclared incarnation, boot reclaims, no record or cell below the head's `inc` | `CrashBetweenCompletionTransactionAndReclaim` |
| a dispatch error leaves `Pending`; it is ended (Failed, recorded) before the successor is minted | `DispatchErrAfterPendingEndedBeforeSuccessor` |
| a stuck `Pending` is ended while the intent is Stopped and, in the same incarnation, while `Deleting`; the deletion then completes (transaction, then reclaim) | `StuckPendingEndedWhileStoppedAndDeleting` |
| a refused placement is counted in its cell with its newest cause, writes no row or ordinal, moves no termination or restart count; completion's transaction hides it and the reclaim deletes it | `RefusalRecordedNotCounted` |
| a persistent cleanup failure is paced: the cleanup of a stuck `Pending` fails twice with `BackoffElapses` between, then succeeds, and the successor exists only after the row ended; the same for a `Running` row owed a stop under a stop intent | `PersistentCleanupFailurePaced` |

The held-back evaluation of the pacing scenarios (nothing emitted, nothing minted while `held`) is the action not being enabled; the run asserts the effect (`cleanReq == Set()`, no successor row, `LowerAllocationsEnded`, `HeldOnlyWhileOwed`).

## Findings (the design as written before the 2026-12-30 rulings did not hold; answered by the accepted revision)

**F-1 (D10, D6, D4; was ADR-0435 clause 1 and 3, ADR-0436 clause 4): a replica showed a previous incarnation's refusals. Answered by D11 (ADR-0437).** Under a floor-scoped rule a re-delivered refusal record and tally cell of a deleted refusal-only incarnation were visible in the redeclared one. With the identity, visibility selects by the head's `inc`. On the single node the same failure is the crash gap: the hazard `th-hazard-visible-by-ordinal` reproduces it (a refusal, a deletion that raises no floor, `Redeclare` before the reclaim, the old cell visible), and `th-safety` shows the identity rule holds (`ExactRefusals`, `IncarnationScoped`).

**F-2 (D10, D4; was ADR-0435 clause 1): between the history stage and the floor raise a replica showed the retired records it held, and the stage could repeat under re-delivery. Answered by D4 as revised (ADR-0431).** There is no history stage and no deletion before the head transaction: the head transaction advances the identity first, so visibility switches at one mutation, and the reclaim is local storage reclamation that is never a correctness input. `th-safety` (`ExactCount`, `ExactRefusals` hold in every `Deleting` state), `th-live-stale-reclaimed` and `th-live-delete-completes` hold, and `th-hazard-delete-before-transaction` shows the previous order loses the count.

**F-3 (cross-feature, by construction, not model-checked): the argument of ADR-0435 rested on the incarnation floor, which terminal-alloc-retirement D11 proposes to remove.** With the identity, visibility, record keys and the tally depend on neither the floor nor ordinal monotonicity. This is covered by the visibility proptest and the key-encoder proptests, not by a model check here (the retirement part moved to terminal-alloc-retirement's own model, ruling 5).

**Modelling correction recorded (not a design finding).** The first full `th-safety` run after the pacing action was added reported `HeldOnlyWhileOwed` violated: `StopAllocation` emitted under a `Stopped` intent, the operator set the intent back to `Run`, then the in-flight executor failed and set `held` for an allocation no longer owed. The spec's failure outcome set `held` unconditionally; the design says the next evaluation drops the entry of an allocation no longer owed (feature-delta § 3.4a, "Reset"). The failure outcome now sets `held` only while the allocation is still owed. The earlier run in the same session had also reported 14 mismatches caused by a precedence error of the spec (`held' = held and ...` parsed as `(held' = held) and ...`, disabling `Boot`, `Crash`, `SetIntent` and `EndBy`); fixed by parenthesising.

## Deferred to GH #337 (replicated observation store)

The replica model and its checks are out of this feature (ruling 3, Z2). The tracked scope limitation (feature-delta § Scope limitations, item 2): **R4 holds on the single-node store only; a replicated observation store must not be enabled before GH #337 lands.** The checks that must be added and hold there (feature-delta § D10): a replica that holds any subset of the writer's records, cells and refusal state of any incarnation, delivered in any order and any number of times, with deletes delivered only if the store replicates them, computes the same visible set and counts as the writer once it holds what the writer holds (visible equals writer, count equals writer, never shows a reclaimed record, refusal count and newest cause converge), and never shows a record or cell of another incarnation, whether or not a row existed in its own; and completion's repeat or block under re-delivery (no history stage, so none). Boundedness there also depends on the replicated-deletion mechanism (#68 `CorrosionStore`, ADR-0007's `TombstoneSweeper`). Record authorship on a replicated store is GH #69. The removed replica actions (`GossipRec`, `GossipRecDel`, `GossipRef`, `GossipCell`), the `rp` variable, the `GOSSIP` constant and the replica invariants are in git history of this directory.

## Bounds

The invariants are checked exhaustively on small finite instances. `RET = 1` is the smallest window that two ended allocations exceed, `MAXORD = 3` gives a third ordinal after a redeploy (the floor), `MAXC = 1` one fault, `MAXREF = 2` two refusals, `MAXINC = 3` two deletions (so a record or cell of an incarnation two behind the head can sit on disk). The runs use `RET = 2`, `MAXORD = 5`, `MAXC = 4` (the pacing run fails a cleanup four times), `MAXREF = 2`, `MAXINC = 3`. Measured on the metal host (TLC, 4 workers, `--record --full`, run `1363737-1798649231.497`):

| Main (check) | `RET` | `MAXORD` | `MAXC` | `MAXREF` | `MAXINC` | Distinct states | Check time |
|---|---|---|---|---|---|---|---|
| `th_main` (`th-safety`) | 1 | 3 | 1 | 2 | 3 | 185,443 | 32.2 s |
| `th_live` (the three liveness checks) | 1 | 2 | 1 | 1 | 2 | 5,819 | 18.8 s, 18.2 s, 18.8 s |
| the nine hazards (each its own instance; counterexample found early) | 1 to 2 | 2 to 4 | 0 to 2 | 0 to 1 | 2 | 10 to 2,219 at stop | 25.2 s to 26.0 s |
| the 13 named runs (`quint test`) | 2 | 5 | 4 | 2 | 3 | n/a | 5.0 s to 6.3 s |

Against the approved ceiling (120 s per check, 1,000,000 distinct states per main, 12 minutes in series): the largest check is 32.2 s, the largest main 185,443 states, the series total 393.1 s (6.55 minutes: safety 32.2 s, liveness 55.7 s, hazards 229.6 s, runs 75.5 s). No check is near a breach; every check is `ci = true` and `timeout_secs = 120` where TLC runs it. The previous revision's numbers (`th_main` 98,064 states, `th_gossip` 331,167, `th_ret_main` 155,538, about 9.2 minutes) are not evidence of this design. `MAXINC` is a finite environment budget the model needs: the head's counter advances at every completion.

## Assumptions and the item that discharges each

| Assumption | Discharged by |
|---|---|
| The store mutation is atomic (row, occurrence, record, eviction, tally cell in one redb transaction) | feature-delta "Assumptions to discharge" (one transaction); DISTILL store conformance for the extended `write_alloc_lifecycle` and `record_placement_refusal` |
| Every terminal row passes through `write_alloc_lifecycle` | feature-delta V-2 (held) |
| A terminal writer has a wall clock (`ended_at`) | feature-delta V-3 (held) |
| The mint, the fence (a successor only after a terminal predecessor) and the floor are those of random-allocation-identity; per-target evaluations are serialised; dispatch and the first row happen inside the tick | `specs/quint/random-allocation-identity`; feature-delta V-1 (Held at origin/main 452f302d8); the model here re-checks the consequences D2 depends on |
| A terminal row never returns to non-terminal | random-allocation-identity (fresh ids) |
| Completion runs only after every allocation has ended, so no terminal write can add a record afterwards | `plan_teardown` stage order (ADR-0383/0384; `EndingAllocations` before `CompleteWorkloadDeletion`); `th-safety`; the workload-deletion spec (`I_COMPLETE_LAST`) |
| **The completion executor's two mutations are separate store mutations on two stores** (the head transaction on the intent store, the reclaim on the observation store), a `Crash` may fall between them, and `Boot` reclaims every record and cell below the head's identity before anything else runs | feature-delta § 3.4 executor tests of the completion order (a failing or conflicting transaction leaves the history complete and nothing reclaimed; a failing reclaim after the commit leaves the head `Deleted`, the history invisible and zero counts on redeclare; the boot step reclaims it); DISTILL boot-step acceptance; run `CrashBetweenCompletionTransactionAndReclaim`, `th-live-stale-reclaimed` |
| A `Pending` row seen at hydration is never a launch still in flight: the dispatch is awaited inside its evaluation and evaluations of one target are serialised | feature-delta V-7 (held; DELIVER re-traces every `?` after the `Pending` write and both dispatch callers) |
| Teardown ends `Running` rows and in-flight `Pending` launches, never a stuck `Pending`, which only `EndLaunch` ends, in every phase and intent; `Evaluate("pending")` is enabled in `Declared` (every intent) and `Deleting` | feature-delta § 3.4a; V-7; `th-live-pending-ended` |
| The head's intent changes only while `Declared` (operator stop and withdraw); a redeclared workload starts with intent `Run` | the stop, withdraw and create handlers (ADR-0382 guarded transitions); `workload-deletion` `I_NO_STRAY_STOP`; DISTILL production-path case |
| A refusal occurs only where a mint would be issued (head `Declared`, intent `Run`, no in-scope row or a terminal current) and consumes no ordinal | feature-delta D6 and Gate G-1; `RefusalsOutsideTerminations`; DISTILL production-path case |
| The five write-failure sites of D8 are one abstract event (the row stays `Pending`, the dispatch has returned) | feature-delta § 3.4a; the per-site executor tests (DISTILL item 0) |
| An emitted cleanup action's executor outcome is success (the row ends) or failure (the row is unchanged, the allocation is owed again); one evaluation emits each owed action at most once; the View entry is written before the dispatch, so a crash loses the action and keeps the entry | feature-delta § 3.4a (pacing, "Emission rule", "Reset"); Gate G-3; DISTILL G-3 cases (injected persistent failure with `SimClock`; backoff continues across a restart) |
| The pacing deadline is an Overdrive timer (`tick.now_unix` and `next_evaluation_at`); the only wait on it is fair. The backoff schedule's values are outside the model | feature-delta Gate G-3 ("Evaluation retention"); the pure `reconcile` pacing test with injected `tick.now_unix` |
| A fault budget of `MAXC`, a refusal budget of `MAXREF`, a deletion budget of `MAXINC - 1` per run | environment assumptions; a persistent crash never boots, so no property about completion applies; refusals are a lost-race path the occupancy check paces (V-9); the deletion budget only makes the state space finite |
| The head's `incarnation` persists for the life of the workload id and a redeclaration reads it, so the counter is never reset; no tally cell is reset (a cell exists per incarnation) | feature-delta V-8 (held, code reading); DELIVER re-traces the create handler's copy of the identity |
| Refusals are written inside the serialised dispatch of the arm that issued it, so a refusal cannot follow completion's head transaction | feature-delta Gate G-1 ("No late record"); `th-safety` (`IncarnationScoped`) |
| Single node: the production store has no gossip | ADR-0435 (`LocalObservationStore`); the replicated store is #68, #69; replica checks deferred to GH #337 |

## Conformance projection (the driver reads only these; feature-delta § 3.6)

| Model variable | Production owner accessor |
|---|---|
| `rows` (ordinal, state class) | `ObservationStore::alloc_status_rows()` filtered to the workload |
| `recs` | `ObservationStore::workload_terminations(&WorkloadId, incarnation)` with `incarnation` = the head's; each record's ordinal through `TerminationRecord::ordinal` |
| `refCnt` (and `lastRefShown`) | `AllocStatusResponse.placement_refusals.count` from the `alloc_status` handler; the store accessor `workload_placement_refusals` is read only to cross-check `last` |
| `phase`, `floor`, `inc` | `WorkloadHead.phase`, `WorkloadHead.alloc_floor` and `WorkloadHead.incarnation` through `handlers::read_head` |
| `termCnt` | `AllocStatusResponse.terminations.count` from the `alloc_status` handler |
| `restartCnt` | `AllocStatusResponse.terminations.restarts` from the `alloc_status` handler (`Some` only while `Declared`) |
| `stuck`, `cleanReq`, `intent`, `seen`, `held` | not projected (`held` is model-only: the View is private to the reconciler): the driver drives the dispatch error through the shim's error path, the intent through the stop and withdraw handlers, and reads the effect in `rows` and `recs` |

Model-only, not projected: `ended`, `alloc`, `dupRec`, `hiIssued`, `pend`, `crashes`, `down` (the crash is the driver's environment step), `booted`, `refSeq`, `gh`, `cells` (read through `refCnt` only), `conf_step`.

Driving ports (action to production owner): `Evaluate` through `run_convergence_tick`; `Launch`, `EndLaunch`, `StopRunning`, `DispatchReturnsErr`, `EndBy`, `Restamp`, `Boot`, `Refuse` through the shim arms, the exit observer, reclamation and `close_lost_launches` (each ends through `write_alloc_lifecycle`; a refusal through `record_placement_refusal`); the `ok = false` outcome of `EndLaunch` and `StopRunning` is fault injection at the `ObservationStore` and driver ports; `BackoffElapses` is the driver advancing the injected `SimClock` past the deadline and running the next tick through `run_convergence_tick`; `DeleteBegin`, `Redeclare`, `SetIntent` through the handlers and the teardown planner; `DeleteComplete` (the head transaction alone) through `Action::CompleteWorkloadDeletion` and its executor with the reclaim step failed or stubbed at the `ObservationStore` port by the driver's fault injection; `ReclaimHistory` through `retire_workload_history` (the executor and the boot step; `Boot` runs it).
