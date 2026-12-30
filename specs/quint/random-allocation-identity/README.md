# random-allocation-identity

Quint model of the allocation-identity protocol of `docs/feature/random-allocation-identity/feature-delta.md`
(sections 1-3, 7, 8, 10): ADR-0411 (D1, opaque never-reused id), ADR-0412 (D2, a per-evaluation nonce the id is minted
from), ADR-0413 (D3, the row ordinal and the current allocation), ADR-0414 (D4, the incarnation floor is an ordinal
floor). All four were approved on 2026-12-28; the spec states them as written.

Spec: `random_allocation_identity.qnt` (modules `random_allocation_identity`, `raid_main`, `raid_conf_main`).
Hazards: `hazard/random_allocation_identity_hazards.qnt`. Checks: `checks.toml`.

## Abstraction

One workload. Allocation ids and nonces are abstract model-only tokens `1..5` (`NP`); the mint is injective (id = its
nonce) and a token drawn leaves the pool. At most 4 allocations exist per run (`MAXORD`, ordinals 1..4); the ordinal is
`u32` in the design; a workload with no ordinal left to issue (floor or greatest ordinal at `u32::MAX`) has its
start withheld by the single start decision and issues nothing, while every other action of the evaluation (stop,
finalisation, deletion) still runs; `MAXORD` abstracts nothing about it, and `Evaluate` over a workload below `MAXORD` is
unaffected. Held rows are **keyed by ordinal** (unique across all held rows of a
workload) and carry a state `Pending | Running | Failed | Terminated` (`Failed`, `Terminated` are terminal). Rows are
never removed (no retirement in this feature). The workload head is `Declared | Deleting | Deleted` with an ordinal
floor. `viewCount` is the number of persisted `restart_counts` keys.

## Execution model (the owner's unit of work)

- One atomic step of the owner is **one `Evaluate` of the WorkloadLifecycle target**: the runtime draws a fresh nonce
  when it builds the `TickContext` (modelled as a `nondet` pool pick inside `Evaluate`; no action takes a nonce and the
  conformance driver never supplies one), hydrates the held in-scope rows (ordinal, state) and the incarnation floor,
  `reconcile` decides, the View is persisted (fsync) and **then** every action is dispatched. Dispatching
  `StartAllocation` / `RestartAllocation` creates a `Pending` first row stamped with the action's ordinal and id. The
  decision is: issue one successor iff the head is `Declared` and no in-scope row exists or the current (highest-ordinal)
  row is terminal; its ordinal is `max(floor, 1 + highest in-scope ordinal)`.
- **The target is held from admit to the completion of the evaluation, dispatch included.** The scheduler is the
  production entry: `admit` claims the target in `active_targets` (`convergence_scheduler.rs:210`), `drain_pending` skips
  any target in that blocked set (`overdrive-core/src/eval_broker.rs:144-147`), and `record_completion` releases it only
  after `run_convergence_tick` has returned, which is after the dispatch (`convergence_scheduler.rs:272`; V-5 Held). The
  convergence lane opens inside the tick before hydration and is closed by `LaneGuard` when the tick returns
  (`reconciler_runtime.rs:186-209,1598-1599`); `open_lane` replaces the table entry, so a second tick of the same target
  while a first is in flight would reopen the lane and strand the first dispatch's supersession signal. That interleaving
  is unreachable (the scheduler never admits it); the only callers of `run_convergence_tick` that could produce it are
  test fixtures, and the conformance driver must not.
- **The launch park is inside the issuing evaluation's dispatch** (feature-delta 3.7), so the issuing evaluation is still
  running, and its target held, for as long as its launch is parked. In the model that interval is exactly "a row is
  `Pending`" (`parked(rows)`): every `Pending` row is a parked launch of the one held evaluation (older rows are terminal
  because an issue needs a terminal current row), or, after the c3 crash, the remnant of a crashed one that `Boot` closes.
  Consequences encoded in the actions: **`Evaluate` is disabled while any row is `Pending`**; **`Launch(ord, ok)` is the
  completion of the held evaluation** (Pending to Running or Failed, or to `Terminated` whatever `ok` when the head is
  `Deleting`); a non-issuing `Evaluate` over a `Pending` row therefore never happens (it would be a second concurrent
  evaluation of a held target).
- **Environment and handler actions that may interleave with a held target** (each runs outside the scheduler):
  `DeleteBegin` (`handlers::delete_workload` commits the `Deleting` head and raises the open lane's supersession signal,
  `handlers.rs:1576-1578`, `reconciler_runtime.rs:627`; the parked dispatch, still in its lane, reads it when it resumes, so
  `Launch` under `Deleting` ends the `Pending` row `Terminated`, `LaunchSuperseded`; with no parked launch the signal has no
  lane to hit and the head change is read by the next evaluation); `Exit(ord)` (the exit observer writes a terminal row for a
  `Running` row; no `Running` row exists while a launch is parked); `Boot` (process crash: ends the held evaluation, the lane
  and its signal die with the process, `close_lost_launches` ends every `Pending` row `Terminated`,
  `LaunchLostWithControlPlane`); `Redeclare` (`submit_workload` on a `Deleted` head; unreachable while parked because
  `Deleted` needs every row terminal). `DeleteBegin` is enabled only on a `Declared` head, so it cannot occur twice; a
  second `delete_workload` over a `Deleting` or `Deleted` head changes nothing the model projects.
- The teardown evaluations and the non-issuing evaluations are atomic: they have no park, so no environment
  action lands inside them. The only yield inside a held evaluation is the launch park.
- **Deletion takes one evaluation per teardown stage, and each stage's effect is synchronous within its tick.** Under a
  `Deleting` head, `plan_teardown` (`workload_lifecycle.rs:2362-2422`) decides from the facts hydrated that tick. With
  every row terminal and the fixture's Service (one listener, frontend address `F` and a VIP acquired at submit,
  `handlers.rs:~585-600`), the sequence is:
  1. first `Evaluate` with every row terminal: the purge reads landed (nothing is programmed or backed; the purge emits no
     action, `workload_lifecycle.rs:2389-2392`), `F` is held, so the plan is `ReleaseServiceFrontend` only
     (`:2397-2403`); the VIP is held back while the frontend half stands (`:2404-2407`). The arm
     (`action_shim/mod.rs:3650-3661`) removes the listener facts and releases `F`, in memory, awaited in the tick.
  2. second `Evaluate`: the frontend half is gone, the allocator still holds the VIP: `ReleaseServiceVip`
     (`:2404-2411`); the arm (`action_shim/mod.rs:3644`, `release_service_vip::dispatch`) releases it awaited in the tick.
  3. third `Evaluate`: `remaining_stages` is empty (the VIP is gone, so the purge and address reads are exact,
     `workload_lifecycle.rs:685-691`, `:755`), so the plan is `CompleteWorkloadDeletion` (`:2371-2376`); the arm
     (`action_shim/mod.rs:3671`) runs `complete_workload_deletion::dispatch`, which in one `IntentStore::txn` moves the head
     to `Deleted` and raises the floor. The tick awaits it (`reconciler_runtime.rs:1745`).
  No stage completes asynchronously in the fixture: each effect is dispatched and awaited inside the `run_convergence_tick`
  that emitted it, and the next tick re-hydrates it. The model is one `stages` counter: `DeleteBegin` sets it to
  `TEARDOWN = 2`; an `Evaluate` under `Deleting` with every row terminal decrements it while it is above zero and completes
  (head `Deleted`, floor raised) when it is zero. An `Evaluate` under `Deleting` with a `Running` row ends every `Running`
  row in the same evaluation and decrements nothing: the allocation stage is remaining, so `plan_teardown` returns only
  `StopAllocation { terminal: Stopped { by: SystemGc } }` per `Running` row (`workload_lifecycle.rs:2389-2399`, routed from
  `reconcile_inner` `:1019-1023`), dispatched and awaited in the tick; the address reads stay unread while a row is live
  (`:686`), so no address stage can run on that tick. A `Pending` row means the target is held, so no `Evaluate` runs
  until `Launch` or `Boot` ends it.
  Pacing does not delay a stage in the fixture: the two release actions carry distinct correlation keys, each is first
  emitted at its stage, and the driver advances the clock past the backoff before every tick. The model abstracts the
  volume stage as absent (no `[vm.volume]`). A non-issuing `Evaluate` still needs a free pool token (the nondet draw is
  unconditional in the model); with `NP = 5` and at most 4 ordinals this bounds only reachability, not safety.
- Crash, as two variants of an `Evaluate` that issues, each ending the held evaluation: **c2** after the View write and
  before the first row (the View holds an entry for an id that never got a row; the target is released by the process
  dying, nothing is parked), **c3** at the launch park, after the first row (the `Pending` row exists). A crash before
  the View write changes no persisted state (the nonce is discarded) and is not modelled. After a crash only `Boot` is
  enabled.
- A non-issuing evaluation also draws a nonce in production; it is discarded, unobservable, and not modelled. The
  model's issue predicate is a **superset** of production's (feature-delta section 3.7, "Assumption: the model's issue
  predicate equals production's under the fixture's conditions"): the restart budget and backoff, an operator stop, a
  Job's natural exit and placement failure issue nothing in production where the model issues. The model checks
  identity and order per issue, not the budget.

## Evaluate audit: (phase x row state) to production path to spec branch

Fixture: Service, one listener, F and VIP, no volume, restart budget not exhausted, clock past backoff, `Exit` is a crash
exit, no operator stop, no generation bump, placement succeeds. `workload_lifecycle.rs` unless named. "current" is the
highest in-scope ordinal (`current_alloc`, `:1535`); in-scope rows are those at or above the head's floor
(`hydrate_workload_lifecycle_actual`).

| Phase | In-scope rows | Production path | Spec branch |
|---|---|---|---|
| Declared | none | `start_rules` `:1792-1836` -> `Launch::Fresh{None}` -> `fresh_outcome` `:1369`: StartAllocation, ordinal `issued_ordinal` `:1501` = max(floor, 1) | `act`, `wants` (cur < 0) |
| Declared | current Pending | held target: the issuing evaluation's dispatch is parked (`convergence_scheduler.rs` `active_targets`); no second evaluation | `not(parked(rows))` disables Evaluate |
| Declared | a Running row (current) | `start_rules` finds an active Running row (`:1810-1815`) -> `Withheld::Running`, `withheld_outcome` `:1148`: no action (replacement not pending: no generation bump) | not `act` (`wants` false), rows unchanged |
| Declared | current Failed / Terminated (not intentionally stopped; includes a `Boot`-closed abandoned launch) | `Launch::Restart` `:1835`; `restart_outcome` `:1300`: backoff elapsed (fixture), `issued_ordinal` = max(floor, 1 + greatest): RestartAllocation | `act`, `nxt = max(floor, top + 1)` |
| Declared | older rows terminal below a terminal current | same as the previous row: only the greatest ordinal decides (`current_alloc`) | `pickCurrent`, `wants` |
| Declared | Failed / Terminated current, restart budget spent | `Withheld::BudgetSpent` -> FinalizeFailed: no successor | not modelled: excluded by the fixture (README, assumptions); the model's issue predicate is a superset |
| Deleting | a Running row (any other rows terminal; no Pending, which would hold the target) | `reconcile_inner` `:1019-1023` (`desired.deletion` is Some) -> `plan_teardown` `:2374`: EndingAllocations remains (`stage_satisfied` `:2291`), emits `StopAllocation{Stopped{SystemGc}}` per Running row `:2389-2399`; dispatched and awaited in the tick | not `act`: `rows' = endRunning(rows)` (coarse class Ended), `stages` unchanged (`tearing` needs every row terminal) |
| Deleting | Pending row | held target (parked launch); `Launch` ends it Terminated by lane supersession, or `Boot` ends it | Evaluate disabled by `parked`; `Launch` under Deleting -> Terminated |
| Deleting | every row terminal, `stages > 0` | `plan_teardown`: purge landed, F held then VIP held: `ReleaseServiceFrontend` (`:2409-2414`) then `ReleaseServiceVip` (`:2417-2423`), each awaited in the tick | `tearing`, `stages' = stages - 1` |
| Deleting | every row terminal, `stages == 0` | `remaining_stages` empty: `CompleteWorkloadDeletion` (`:2383-2387`), `complete_workload_deletion::dispatch` moves the head to Deleted and raises the floor above every row (`action_shim/complete_workload_deletion.rs:76-84`) | `completes`: phase Deleted, floor = max(floor, top + 1) when a row is in scope |
| Deleted | none in scope (the floor was raised above every row) | the completion deletes the workload body (`complete_workload_deletion.rs:100`), so `desired.job` is None: the Absent branch `:1069-1110` stops in-scope Running rows, there are none: no action | not `act` (phase is not Declared), rows unchanged; `tearing` false |
| Declared (after `Redeclare`) | none in scope; held rows below the floor | head back to Declared, floor carried; `in_scope_alloc_rows` drops rows below the floor; `Launch::Fresh{None}` with `issued_ordinal` = max(floor, 1) | `Redeclare` keeps `floor`; `ins` filters; `nxt = max(floor, top + 1)` |
| any | the process is down | `Boot` precedes any evaluation; `close_lost_launches` ends every Pending row Terminated | `not(down)`; `Boot` |

Cases the spec does not distinguish (identical to the listed ones for what is projected): Deleting with a Draining row
and a Declared head with a Draining current are not reachable in the fixture (no driver drain).

## Invariants (named after the decision they defend)

`Safety` is the conjunction of the four below, checked exhaustively as one check (`raid-safety`).

| Invariant | Decision | Meaning |
|---|---|---|
| `UniqueIds` | D1 via D2 | no id is persisted by an issue twice across the run (ghost `issued`); a row exists only from an issue, so a repeated row id implies a repeated issue (model-only; the driver asserts id distinctness separately on observed values, delta 3.7) |
| `OrdinalsUniqueInIncarnation` | D3 | no first row is created at an ordinal a held row already has, so ordinals are unique across held rows and so within an incarnation (ghost `dupOrd`); the model's only collision detector for the ordinal-keyed `rows.put`, which would otherwise overwrite silently. It has no hazard of its own: `floorIgnoredByMint` is its witness (the redeclared mint at ordinal 1 collides with the held row at 1), and it also fires `MintAboveFloor`. Kept rather than removed because feature-delta sections 3.3 and 7 name it |
| `CurrentIsHighestOrdinal` | D3 | every evaluation selects as current the in-scope row with the highest ordinal (checked on every reachable state, so on the pre-state of every `Evaluate`) |
| `MintAboveFloor` | D4 | every issued ordinal is at or above the floor at issue (ghost `mintOk`) |

## Hazards (one per decision that has machinery to weaken, `expect = "violation"`)

D1 has no hazard of its own: its never-reused promise holds only through D2's draw.

| Check | Decision | Rule weakened | Invariant |
|---|---|---|---|
| `raid-hazard-nonce-reused-across-crash` (`bugNonceReusedAcrossCrash`) | D2 | the nonce survives a crash (c2 or c3): the re-issue mints the same id again | `UniqueIds` |
| `raid-hazard-current-by-id-order` (`bugCurrentByIdOrder`) | D3 | current picked by greatest id, not ordinal | `CurrentIsHighestOrdinal` |
| `raid-hazard-floor-ignored-by-mint` (`bugFloorIgnoredByMint`) | D4 | the mint ignores the floor: a redeclared id issues below it | `MintAboveFloor` |

## Critical scenario to named run (on `raid_conf_main`, `backend = "evaluator"`)

| Scenario | Run |
|---|---|
| initial placement, failure, restart twice; ordinals ascend and the current is the highest | `CrashLoopOrdinalsAscend` |
| c2: crash after the View write before the first row; re-issue with a fresh id and the same ordinal; exactly one live allocation | `CrashAfterViewWriteBeforeRowReissues` |
| c3: crash after the first row; that row is current, ends terminal at boot; the next issue continues above it | `CrashAfterFirstRowKeepsCurrent` |
| delete, redeclare; the first new ordinal is at or above the carried floor and the new row is in scope | `RedeclareContinuesAboveFloor` |

## Assumptions and the item that discharges each

| Assumption | Discharged by |
|---|---|
| Per-target evaluations are serialised: one `Evaluate` is atomic per target and only one nonce is live per target | feature-delta V-5 (**Held**: `convergence_scheduler.rs` `active_targets`, `eval_broker.rs:144-147`) |
| The View is persisted before any action is dispatched | `crates/overdrive-control-plane/src/reconciler_runtime.rs:1652-1667` (ADR-0035 step ordering 7 before 9); the `WriteThroughOrdering` DST invariant |
| Every first row is written by a creator that carries the action's ordinal, and every other writer supersedes a row | feature-delta V-3 (**Held**, every `build_alloc_status_row` call outside tests read) |
| A `Pending` row precedes the launch only when the spec carries a guest transport (the production composition: `StartAllocation` always sets `AllocationSpec.transport`); with no transport the first row is the arm's own Running or Failed row. The model's `Pending` first row is the production composition | feature-delta section 3.2; `record_pending_launch` (`action_shim/mod.rs:214`); DISTILL conformance driver composes the production shape |
| `close_lost_launches` ends every `Pending` row terminal at boot | `vm_reclamation_boot.rs:240` (feature-delta section 3.2); DISTILL conformance driver step `Boot` |
| The fixture's conditions make the model's issue predicate (a superset) equal production's before every issuing `Evaluate`: Service-kind workload, restart budget not exhausted, `SimClock` past the backoff, `Exit` injected as a crash exit, no operator stop, placement succeeds (feature-delta section 3.7). A row closed by `Boot` is an abandoned launch (`Terminated`, `LaunchLostWithControlPlane`): the reconciler treats it as never having run, so no backoff or budget applies and production issues the successor at once under the Service-kind, no-stop and placement conditions | the DISTILL conformance driver's precondition assertions on its fixture, checked before each `Evaluate` |
| An entropy draw never returns a token already drawn (128-bit collisions are unreachable) | ADR-0412 consequences; no spike |
| A launch parked when the head enters `Deleting` is abandoned before `Running`: `handlers::delete_workload` raises the lane's supersession signal, the driver reads it before creating anything (`vm_driver.rs:~1492`) and the arm ends the `Pending` row `Terminated` / `LaunchSuperseded` (`action_shim/mod.rs:~2437`); the model applies this to every `Launch` while `Deleting` | feature-delta section 3.7 ("A launch parked when the workload enters deletion is abandoned before Running"); the DISTILL conformance driver's `Launch` handler arms `SimDriver::park_next_start(true)` so the sim honours the signal |
| The delete stages end every row before the head completes, and no allocation is issued while the head is not `Declared` | ADR-0384/0385 (workload-deletion spec `specs/quint/workload-deletion`) |
| The fixture's teardown has exactly `TEARDOWN = 2` stages between all-rows-terminal and the completing evaluation: a Service with one listener holds `F` and a VIP from submit and from every `Redeclare` (a submit re-acquires both); `workload-lifecycle` is the only registered reconciler and the dataplane is a `SimDataplane`, so no backend row or programmed frontend exists and the purge reads landed at once; no volume; the two releases succeed on their first emission (no failed release, no paced retry) | the DISTILL conformance driver asserts the preconditions before the first `Evaluate` under `Deleting`: `F` and the VIP held, no `service_backends` row with backends, nothing programmed, no declared volume; the stage count itself is checked by the per-step `phase` comparison (a different count diverges there) |

## Conformance projection (the driver reads only these; feature-delta section 3.7)

| Model variable | Production owner accessor |
|---|---|
| `rows` (ordinal, state) | `ObservationStore::alloc_status_rows()` filtered to the workload: `AllocStatusRow.ordinal`, `.state` |
| `phase` | the workload head's `phase` (`Declared`, `Deleting`, `Deleted`) through `handlers::read_head` (`handlers.rs:742`, `HeadRead.head.phase`) |
| `floor` | the workload head's `alloc_floor` through the same `handlers::read_head`; read as its `Display` (base-10) |
| `viewCount` | the persisted View: `ViewStoreExt::bulk_load::<WorkloadLifecycleView>("workload-lifecycle")` on the `ViewStore` the runtime was built over, count of `restart_counts` keys, read after `persist_view` |
| the issued ordinal of an `Evaluate` | `ordinal` of the `Start`/`RestartAllocation` the dispatched actions carry, read through the rows once the dispatch has written them |

The `rows` comparison is on the coarse class `Pending` / `Running` / `Ended`; the spec's `Failed` / `Terminated` labels are mnemonics (production's split differs: delta section 3.7).

Model-only (not projected): the id and nonce tokens (`rowId`, `issued`), `pool`, `kept`, `down`, `dupIssue`,
`dupOrd`, `mintOk`, `stages`, `conf_step`. `UniqueIds` is a model invariant defended by the D2 hazard; the driver asserts
id distinctness separately on the observed `alloc_id`s. `conf_step` records the action taken on
`raid_conf_main` only and exposes no nonce.
