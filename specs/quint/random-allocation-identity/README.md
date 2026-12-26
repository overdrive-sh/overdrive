# random-allocation-identity

Quint model of the allocation-identity protocol of `docs/feature/random-allocation-identity/feature-delta.md`
(sections 1-3, 7): ADR-0411 (D1, opaque never-reused id), ADR-0412 (D2, a per-evaluation nonce the id is minted
from), ADR-0413 (D3, the row ordinal and the current allocation), ADR-0414 (D4, the incarnation floor is an ordinal
floor). All four are PROPOSED; the spec states them as written. D5 (boot probe) has no protocol rule.

Spec: `random_allocation_identity.qnt` (modules `random_allocation_identity`, `raid_main`, `raid_conf_main`).
Hazards: `hazard/random_allocation_identity_hazards.qnt`. Checks: `checks.toml`.

## Abstraction

One workload. Allocation ids and nonces are abstract tokens `1..5` (`NP`); the mint is injective (id = its nonce), a
token drawn leaves the pool, and at most 4 allocations exist per run (`MAXORD`, ordinals 1..4). Rows are never removed
(no retirement in this feature). A row has an ordinal and a state `Pending | Running | Failed | Terminated`
(`Failed`, `Terminated` are terminal). The workload head is `Declared | Deleting | Deleted` with an ordinal floor.

## Execution model (the owner's unit of work)

- One atomic step of the owner is **one `Evaluate` of the WorkloadLifecycle target**: the runtime draws a fresh
  `TickNonce`, hydrates the held in-scope rows (ordinal, state) and the incarnation floor, `reconcile` decides, the View
  is persisted (fsync) and **then** every action is dispatched. Dispatching `StartAllocation` / `RestartAllocation`
  creates a `Pending` first row stamped with the action's ordinal and id before any launch effect. The decision is:
  issue one successor iff the head is `Declared` and no in-scope row exists or the current (highest-ordinal) row is
  terminal; its ordinal is `max(floor, 1 + highest in-scope ordinal)`.
- Completes asynchronously afterwards (environment actions, one each): `Launch(id, ok)` (Pending to Running or
  Failed), `Exit(id)` (Running to Terminated), `DeleteBegin` (head Deleting), `DeleteComplete` (head Deleted once every
  row is terminal; the floor is raised to 1 + the highest in-scope ordinal), `Redeclare` (Deleted to Declared, floor
  carried), `Boot` (process restart; `close_lost_launches` ends every `Pending` row `Failed`).
- Crash, as three variants of an `Evaluate` that issues: **c1** before the View write (nothing persisted or dispatched,
  the nonce is lost), **c2** after the View write and before the first row (the View holds an entry for an id that never
  got a row), **c3** after the first row (the `Pending` row exists). After a crash only `Boot` is enabled.
- A non-issuing evaluation also draws a nonce in production; it is discarded, unobservable, and not modelled (it would
  only exhaust the finite pool). The restart-budget decision (whether a terminal current triggers a restart) is
  abstracted to "always restart": the model checks identity and order, not the budget.

## Invariants (named after the decision they defend)

| Invariant | Decision | Meaning |
|---|---|---|
| `UniqueIds` | D1, D2 | no id is persisted by an issue twice across the run (ghost `issued`) and no first row is created for an id that already has a row |
| `OrdinalsUniqueInIncarnation` | D3 | no two in-scope rows (`ordinal >= floor`) share an ordinal |
| `CurrentIsHighestOrdinal` | D3 | every evaluation selects as current the in-scope row with the highest ordinal (ghost `selOk`), and so does the state-level selection |
| `MintAboveFloor` | D4 | every issued ordinal is at or above the floor at issue (ghost `mintOk`) |
| `NoSecondLiveSuccessor` | D2 | at most one non-terminal row exists at any time: a crash never yields two live allocations from one issue |

## Hazards (one per decision, `expect = "violation"`)

| Check | Decision | Rule weakened | Invariant |
|---|---|---|---|
| `raid-hazard-id-from-ordinal` (`bugIdFromOrdinal`) | D1 | id derived from the ordinal: a c2 gap re-offers the id | `UniqueIds` |
| `raid-hazard-nonce-reused-across-crash` (`bugNonceReusedAcrossCrash`) | D2 | the nonce survives a crash: the re-issue mints the same id again | `UniqueIds` |
| `raid-hazard-current-by-id-order` (`bugCurrentByIdOrder`) | D3 | current picked by greatest id, not ordinal | `CurrentIsHighestOrdinal` |
| `raid-hazard-floor-ignored-by-mint` (`bugFloorIgnoredByMint`) | D4 | the mint ignores the floor: a redeclared id issues below it | `MintAboveFloor` |

## Critical scenario to named run (on `raid_conf_main`, `backend = "evaluator"`)

| Scenario | Run |
|---|---|
| initial placement, failure, restart twice; current is the highest ordinal though ids are out of order | `CrashLoopOrdinalsAscend` |
| c2: crash after the View write before the first row; re-issue with a fresh id and the same ordinal; exactly one live allocation | `CrashAfterViewWriteBeforeRowReissues` |
| c3: crash after the first row; that row is current, ends terminal at boot; the next issue continues above it | `CrashAfterFirstRowKeepsCurrent` |
| delete, redeclare; the first new ordinal is at or above the carried floor and the new row is in scope | `RedeclareContinuesAboveFloor` |

The c1 crash (nothing persisted) is covered by the exhaustive checks, not a named run: it leaves every observable
variable unchanged.

## Assumptions and the item that discharges each

| Assumption | Discharged by |
|---|---|
| Per-target evaluations are serialised: one `Evaluate` is atomic per target and only one nonce is live per target | feature-delta V-5 (the runtime's single-evaluation-per-target admission; DELIVER names its path). Falsification would permit two successors from two live nonces. |
| The View is persisted before any action is dispatched | `crates/overdrive-control-plane/src/reconciler_runtime.rs:1652-1667` (ADR-0035 step ordering 7 before 9); the `WriteThroughOrdering` DST invariant |
| The shim writes the first (`Pending`) row before any launch effect, stamped with the action's ordinal and id | `action_shim/mod.rs:214-257`; feature-delta V-3 (creators traced; `:930`, `:1001` untraced) |
| `close_lost_launches` ends every `Pending` row terminal at boot | `vm_reclamation_boot.rs:251` (feature-delta section 3.2); DISTILL conformance driver step `Boot` |
| An entropy draw never returns a token already drawn (128-bit collisions are unreachable) | ADR-0412 consequences; optional D5 boot probe (the user's to add); no spike |
| The delete stages end every row before the head completes, and no allocation is issued while the head is not `Declared` | ADR-0384/0385 (workload-deletion spec `specs/quint/workload-deletion`) |

## Conformance projection (the driver reads only these)

| Model variable | Production owner accessor |
|---|---|
| `rows` (id, ordinal, state) | `ObservationStore::alloc_status_rows()` filtered to the workload (`AllocStatusRow.alloc_id`, `ordinal`, `state`) |
| the issued id and ordinal of an `Evaluate` | `alloc_id` and `ordinal` of the `Action::StartAllocation` / `Action::RestartAllocation` returned by `WorkloadLifecycle::reconcile` |
| `floor` | `WorkloadLifecycleState.ordinal_floor` |
| `view` | the public `restart_counts` keys of the returned `WorkloadLifecycleView` |
| the nonce | supplied by the driver in `TickContext.nonce` (the action parameter `tok`) |
| `phase` | the workload head (`Declared`, `Deleting`, `Deleted`) as the deletion owner exposes it |

Model-only (not projected): `issued`, `dupIssue`, `dupRow`, `mintOk`, `selOk`, `pool`, `kept`, `down`.
`conf_step` records the action taken (D-UP-1) on `raid_conf_main` only.
