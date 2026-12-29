# termination-history

Quint model of the termination history of `docs/feature/restart-history-across-replacement/feature-delta.md` (section "Formal protocol model"): ADR-0427 (D1, an immutable record appended by the same store mutation that writes the allocation's first terminal row), ADR-0428 (D2, the count derived from the allocation ordinals), ADR-0430 (D3, the newest N records kept), ADR-0431 (D4, the history retired by workload deletion), ADR-0433 (D8, an outstanding `Pending` launch is ended before a successor is minted), ADR-0434 (D9, a terminal write over a retired row is a no-op). The design is PROPOSED; the spec states the decisions as written.

Spec: `termination_history.qnt` (modules `th_conf`, `termination_history`, mains `th_main`, `th_live`, `th_conf_main`). Hazards: `hazard/termination_history_hazards.qnt`. Checks: `checks.toml`.

## Abstraction

One workload. The allocation mint and the incarnation floor of `specs/quint/random-allocation-identity` are **restated** at its abstraction (that spec's module is a closed state machine, so it cannot be imported into a larger one): ordinal = `max(floor, 1 + highest held in-scope ordinal)`, issued only when no in-scope row exists or the current (highest) row is terminal; `DeleteComplete` raises the floor to 1 + the highest surviving in-scope ordinal. Allocation ids and nonces are left out: their uniqueness is that spec's `UniqueIds`, and an allocation here is its ordinal. Held rows are keyed by ordinal and carry `Pending | Running | Failed | Terminated`. The termination record is a retained set of ordinals (key = workload, ordinal). `RET` is `TERMINATION_RECORDS_PER_WORKLOAD` (production 10; the logic does not depend on the value, the model uses 2 so a window is exceeded in a handful of steps), `MAXORD` bounds the ordinals, `MAXC` is the crash budget.

The mint modelled is the accepted, row-derived mint and ordinal floor of random-allocation-identity (ordinal = `max(floor, 1 + highest held in-scope ordinal)`), not HEAD's attempt-derived bridge mint, which does not meet V-1 (feature-delta V-1: C2, C3); this feature ships after that mint lands.

Environment variables of D8/D9: `stuck` (Pending rows whose dispatch returned an error and whose row stands; no launch follows), `endReq` (`EndLaunch` actions emitted by an evaluation over a stuck `Pending` current, not yet executed), `seen` (ghost: ordinals that ever held a row; a late writer read one of them).

Ghosts (model-only, never projected): `seen`, `ended` (allocations of the incarnation that have ended: the tally the count must equal), `alloc` (allocations created in the incarnation), `dupRec`, `histGone`, `hiIssued` (used by the `mintSkips` hazard only), `pend` (the D1 hazard's deferred record step).

## Execution model (assumption; the owner's units of work)

- **One atomic step of the store is one `write_alloc_lifecycle` mutation**: the row, its occurrence, the termination record append and the eviction beyond `RET` are one action (D1, D3). Mutations that end an allocation: `Launch` (Failed: driver rejection, fail-closed; or `Terminated` when the launch is abandoned because the head is `Deleting`), `EndBy(ord, src)` for `src` in exit observer, stop (`StopAllocation`, operator stop and restart), probe kill (through `StopAllocation`), reclaim (`ReclaimAllocation`), `Boot` (`close_lost_launches`), and an `Evaluate` whose first row is already terminal (`mode = direct`: no `Pending` row), and `EndLaunch` (D8: the executor of the `EndLaunch` an evaluation emitted over a stuck `Pending` current; `Failed` with its record in one mutation). A write onto an already-terminal row is terminal-to-terminal and appends nothing (`Restamp`, or the losing `EndBy` of a race). Retirement (`Retire`) deletes a terminal row.
- **One `Evaluate` of `WorkloadLifecycle`** mints at most one ordinal and issues one launch: hydrate the held in-scope rows and the floor, `reconcile`, persist the View, dispatch (first row written inside the tick, per random-allocation-identity). Modes: `none` (a `Pending` first row), `direct` (a terminal first row), `refuse` (the dispatch yields no row and nothing crashes, e.g. a refused placement), `c2` (control-plane crash after the View write and before the first row), `pending` (D8: the current is a `Pending` row whose dispatch returned an error; V-7: it is never a launch still in flight, so the evaluation mints nothing and emits `EndLaunch`, which enables the weakly fair `EndLaunch(ord)`). Other non-issuing evaluations are not modelled.
- Completes asynchronously afterwards: `Launch` (only a `Pending` row whose dispatch did not return an error), `EndLaunch`, `EndBy`; the environment: `DispatchReturnsErr(ord)` (after `WriteFirstRow(Pending)` the dispatch returns an error, the `Pending` row stands, nothing crashes), `LateSupersede(ord)` (D9: a writer that read ordinal `ord`'s terminal row writes after `Retire` removed it; under `Supersede` the write finds no row and writes nothing), `Crash` (any point between two store mutations, budget `MAXC`), `Boot`.
- **Boot** is `close_lost_launches`, the first step of `vm_reclamation_boot::converge`: it ends `Pending` rows only. The reclamation drive that follows in the same `converge` ends unsupervised non-terminal VM rows through `ReclaimAllocation`, the writer the steady-state `VmReclamation` tick uses; the model has it as `EndBy(.., "reclaim")` at any time. Boot ends nothing else: a `Running` row whose VMM is gone is ended by the exit observer or by reclamation.
- **Deletion** is the teardown pipeline: `DeleteBegin`, then (Overdrive's own, fair) ending every allocation, `RetireHistory` (only when every row is terminal), `DeleteComplete` (only when no record remains), then `Redeclare`.
- Retirement of allocation rows (terminal-alloc-retirement) is an environment action: any terminal row except the current (highest in-scope) one while `Declared`; any terminal row while `Deleting`.

## Invariants and the decision each defends

`Safety` is the conjunction below, one exhaustive TLC check (`th-safety`). The derived count is `IncarnationTerminations::terminations` of the design (D2): `termCnt` is 0 when no record is retained or the newest retained record is below `first_ordinal = max(floor, 1)`, else `newest - first + 1`, where `newest` is the highest ordinal in `recs`. `restartCnt` is `termCnt - 1` when no allocation follows the newest ended one (the latest in-scope row is that one), else `termCnt`; it exists only while `Declared`.

| Invariant | Decision | Meaning |
|---|---|---|
| `ExactCount` | D2 | while `Declared`, and while `Deleting` until `RetireHistory`, the derived count equals the ghost tally of ended allocations of the incarnation (allocation rows may already be retired; the count does not read them) |
| `ExactRestarts` | D2 | `restarts` equals the number of ended allocations that a later allocation followed |
| `DenseOrdinals` | D2 (its precondition, V-1) | the allocations of the incarnation are exactly the ordinals `first..highest`, no gap |
| `LowerAllocationsEnded` | D2 (its precondition, V-1), D8 | every allocation below the highest has ended; the ending allocation is therefore always the highest ended ordinal, within the newest `N` (F-2), and eviction never removes the record being appended |
| `NoHiddenTermination` | D1 | every ended allocation has a record or is older than the retained window (the count covers it) |
| `RecordIffEnded` | D1 | an in-scope terminal row has its record (or is beyond the window), and a record exists only for an ended allocation |
| `OneRecordPerAllocation` | D1 | no allocation yields a second record (writers racing, re-stamps) |
| `WindowIsNewest` | D3 | the retained records are the newest `min(RET, tally)` ended allocations |
| `Bounded` | D3 | at most `RET` records are retained |
| `IncarnationScoped` | D4, D9 | a `Deleted` workload holds no record; a `Declared` one holds records only of its own incarnation (after `Redeclare` the count is 0 and no record exists); a late write over a retired row creates neither row nor record |

`DenseOrdinals` and `LowerAllocationsEnded` are checked against the faithful mint (above) and are stated over the ghosts `alloc` and `ended`, not over held rows, so retirement cannot mask a gap. Liveness `L_PENDING_ENDED` (D8): a stuck `Pending` current is eventually ended, with weak fairness on our reconcile tick over it (`Evaluate("pending")`), `EndLaunch`, `Boot` and the teardown ending only; the dispatch error and the crash get no fairness (finite crash budget). Liveness `L_DELETE_COMPLETES`: with weak fairness only on Overdrive's own actions (teardown ending of allocations, `RetireHistory`, `DeleteComplete`, `Boot`), a `Deleting` workload eventually reaches `Deleted`. Guests, launches, operators and crashes get no fairness; the crash budget is finite (`MAXC`, an environment assumption: a persistently crashing control plane never boots and so completes nothing, which is outside this property).

`ExactCount` does not apply after `RetireHistory`: the history is discarded then and the count is 0. Because the count reads the newest retained record and the floor, retirement of every allocation row while `Deleting` does not change it (run `CountSurvivesRowRetirementWhileDeleting`).

## Hazards (one per decision, `expect = "violation"`)

| Check | Decision | Rule weakened | Invariant that fails |
|---|---|---|---|
| `th-hazard-record-in-separate-step` | D1 | the record is a second store step after the terminal row; a crash loses it | `RecordIffEnded` |
| `th-hazard-mint-skips` | D2 | the mint draws ordinals from a counter of every ordinal issued, so an issue that yields no row leaves a gap | `DenseOrdinals` |
| `th-hazard-no-eviction` | D3 | the write does not evict beyond the bound | `Bounded` |
| `th-hazard-complete-before-retire` | D4 | `DeleteComplete` does not wait for the history to be retired | `IncarnationScoped` |
| `th-hazard-mint-over-pending` | D8 | the mint ignores a stuck `Pending` current and issues the next ordinal over it | `LowerAllocationsEnded` |
| `th-hazard-late-write-creates` | D9 | a terminal write over a retired row recreates the row and appends a record | `IncarnationScoped` |

## Critical scenario to named run (on `th_conf_main`, `backend = "evaluator"`)

| Scenario | Run |
|---|---|
| a crash loop past the window keeps the newest records and the exact count | `CrashLoopBeyondWindowKeepsCount` |
| a launch rejected with no `Pending` row is one termination; the retry shows one restart | `FailedLaunchThenRetryCounted` |
| a `Pending` launch abandoned by a control-plane crash is closed at boot and recorded | `BootAbandonedLaunchRecorded` |
| operator restart (`StopAllocation`) is recorded | `OperatorRestartRecorded` |
| platform reclamation is recorded | `PlatformReclamationRecorded` |
| a probe kill is recorded | `ProbeKillRecorded` |
| a terminal-to-terminal re-stamp adds no record | `RestampAddsNoRecord` |
| two writers racing to end one allocation leave one record | `RaceExitVsStopOneRecord` |
| a crash before the first row leaves no row, record or count; the retry takes the same ordinal | `CrashBeforeFirstRowNoPhantom` |
| deletion retires the history; the redeclared workload starts at zero above the floor | `DeleteRedeployResetsHistory` |
| the count survives retirement of every allocation row while `Deleting` | `CountSurvivesRowRetirementWhileDeleting` |
| a late terminal write over a retired row writes nothing | `LateWriteAfterRetirementIsNoOp` |
| a dispatch error leaves `Pending`; it is ended (Failed, recorded) before the successor is minted | `DispatchErrAfterPendingEndedBeforeSuccessor` |

## Assumptions and the item that discharges each

| Assumption | Discharged by |
|---|---|
| The store mutation is atomic (row, occurrence, record, eviction in one redb transaction) | feature-delta "Assumptions to discharge" (one transaction, no Tier-3 crash test needed); DISTILL store conformance for the extended `write_alloc_lifecycle` |
| Every terminal row passes through `write_alloc_lifecycle` | feature-delta V-2 (held) |
| A terminal writer has a wall clock (`ended_at`) | feature-delta V-3 (held) |
| The mint, the fence (a successor only after a terminal predecessor) and the floor are those of random-allocation-identity; per-target evaluations are serialised; dispatch and the first row happen inside the tick | `specs/quint/random-allocation-identity` (its V-5 and V-3); the model here re-checks the consequences D2 depends on |
| A terminal row never returns to non-terminal | random-allocation-identity (fresh ids); terminal-alloc-retirement A3 |
| The current (highest in-scope) row is never retired while the workload is `Declared` | terminal-alloc-retirement D7/D8 (`CurrentAlwaysHeld`) |
| The teardown stage runs only after every allocation has ended, so no terminal write can add a record afterwards | `plan_teardown` stage order (ADR-0383/0384); `th-safety`, `th-hazard-complete-before-retire` |
| Boot (`close_lost_launches`) ends `Pending` rows only; the reclamation drive that follows in `vm_reclamation_boot::converge` ends unsupervised non-terminal VM rows through `ReclaimAllocation` (modelled as `EndBy(.., "reclaim")` at any time) | random-allocation-identity `Boot`; feature-delta V-4 (held in part, DELIVER re-traces) |
| A `Pending` row seen at hydration is never a launch still in flight: the dispatch is awaited inside its evaluation and evaluations of one target are serialised (`Launch` is not enabled on a stuck row; `Evaluate("pending")` needs a stuck current) | feature-delta V-7 (held; DELIVER re-traces every `?` after the `Pending` write) |
| A crash budget of `MAXC` per run | environment assumption; a persistent crash never boots, so no property about completion applies |
| Single node: gossip merge is not modelled | out of scope per ADR-0427 (accessor-only family, local deletions) |

## Conformance projection (the driver reads only these; feature-delta 3.6)

| Model variable | Production owner accessor |
|---|---|
| `rows` (ordinal, state class) | `ObservationStore::alloc_status_rows()` filtered to the workload |
| `stuck`, `endReq` | not projected: the driver drives the dispatch error through the shim's error path and reads the effect in `rows` and `recs` |
| `recs` | `ObservationStore::workload_terminations(&WorkloadId)` (ordinals via the records' `alloc_id`, ordered) |
| `phase`, `floor` | the workload head's `phase` and `alloc_floor` through `handlers::read_head` |
| `termCnt` | the pure `IncarnationTerminations::terminations` over the head floor and the newest retained record's ordinal (`workload_terminations`); each writer passes its own basis |
| `restartCnt` | the pure `IncarnationTerminations::restarts`, additionally from the latest in-scope row (while `Declared`); each writer passes its own basis |

Model-only, not projected: `ended`, `alloc`, `seen`, `dupRec`, `histGone`, `hiIssued`, `pend`, `crashes`, `down` (the crash is the driver's environment step), `conf_step`.
Driving ports: `Evaluate` through `run_convergence_tick`; `Launch`, `EndLaunch`, `DispatchReturnsErr`, `LateSupersede`, `EndBy`, `Restamp`, `Boot` through the shim arms, the exit observer, reclamation and `close_lost_launches` (each ends through `write_alloc_lifecycle`); `Retire` through `retire_allocations`; `RetireHistory` through `Action::RetireTerminationHistory` and `retire_workload_terminations`; `DeleteBegin`, `DeleteComplete`, `Redeclare` through the delete handler and the teardown planner.
