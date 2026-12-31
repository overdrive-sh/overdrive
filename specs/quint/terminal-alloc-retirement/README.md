# terminal-alloc-retirement

Quint model of the retirement protocol of `docs/feature/terminal-alloc-retirement/feature-delta.md` (sections 2 to 4, 8, 9; GH #320).
All decisions are PROPOSED, none accepted. Decisions modelled: D2 ADR-0417 (retention rule), D3 ADR-0416 (owner and holder
guards), D4 ADR-0415 (atomic `retire_allocations`, probe write follows the row), D5 ADR-0434 (`Supersede` over an absent row is a
no-op), D6 ADR-0418 (View prune to the hydrated set), D7 ADR-0419 (`RetiringAllocations`). D8 ADR-0420 (floor removed) rests on
D7's hazard. Not modelled: D1 (sequencing), D9 (wire ordinal).

Spec: `terminal_alloc.qnt` (modules `tar_conf`, `terminal_alloc`, `tar_main`, `tar_live`, `tar_conf_main`).
Hazards: `hazard/terminal_alloc_hazards.qnt`. Checks: `checks.toml`.

## ADR-0417 rule (c) is the settled basis (found by the model; it is the design)

The first form of rule (c) retained "the count basis (`last_ran_alloc`)". Production `last_ran_alloc` excludes only abandoned launches
(`is_launch_abandoned`), so a `Pending` successor IS the count basis the moment it is issued. First-pass counterexample (the
check `tar-safety` on the rule as written, violating `DecisionPreserved`, 7 states): issue ordinal 1; its launch fails
(`Failed`); its scope is removed and its lease reclaimed; the next Evaluate issues ordinal 2 (`Pending`, now the count basis)
and the next Evaluate retires ordinal 1 (terminal, not current, not the count basis since ordinal 2 is, no holder); the
control plane restarts, `close_lost_launches` ends the `Pending` row as an abandoned launch, and the count basis falls back to
ordinal 1, which is gone. The decision over the held rows ("no row ran, start fresh") differs from the one over all rows
("ordinal 1 ran, charge its budget"): a crash loop that restarts the control plane between issue and launch outcome resets the
restart budget. The spec therefore retains the **settled basis**: the greatest-ordinal row that is neither an abandoned launch
nor `Pending` (`SETTLED`). While a `Pending` successor exists the predecessor stays; it is named one Evaluate after the successor
leaves `Pending`. `SETTLED` subsumes "the greatest non-abandoned row" for retention (that row is either non-terminal, hence
retained by (a), or terminal and equal to `SETTLED`). `DecisionPreserved` still compares the production basis (`BASIS`, which
counts a `Pending` row) held against ghost. Revert the spec to `BASIS` in `NAMED`, `retainedPlan` and `noDebt` to reproduce the
counterexample.

## Abstraction

One workload, a Service (the Job natural-exit retention (d) is not modelled), kind-independent holders. Allocation ids are tokens
`1..NI` issued in increasing order (the production id is opaque and random; "current" is always chosen by **ordinal**, never by
token). `NI = 3`, `MAXORD = 3` for the safety main, hazards and conformance main; `tar_live` uses `NI = 2`, `MAXORD = 2` (the
fairness graph of the 3-id instance took 455 s, over the validation ceiling). A held row has a class `Pending | Running | Exited |
Failed | Abandoned` (`Exited`, `Failed`, `Abandoned` are terminal; `Failed` = launch failed; `Abandoned` = a launch closed at boot
or by deletion, never ran). An id's ordinal is fixed when its row is first written; an issue whose dispatch was lost leaves a View
key and no row (ordinal not consumed). The head phase is `Declared | Deleting | Deleted`; `Redeclare` starts a new incarnation
(`incStart`), ordinals restart at 1 (no floor). The address and volume teardown stages are omitted (they do not interact with the
retained rows). The occurrence rows and the SVID-status row ride with the alloc row (written and removed with it; V-3 serialises
every other writer with the retire); only the probe row has an independent writer in the model.

## Execution model (assumption, obeyed by the actions)

- **One atomic step of the owner is one `Evaluate(reconciler, target)`**: hydrate, `reconcile`, persist the View (fsync), dispatch
  every action, awaited. The scheduler admits at most one evaluation per target string across reconcilers and holds the target from
  admit through dispatch completion (V-1, Held), so `workload-lifecycle` (`EvaluateWL`) and `service-lifecycle` (`EvaluateSL`) on
  one workload never overlap; they are two actions over the same rows with separate Views (`wl`, `sl`). One `EvaluateWL` applies
  the whole planner output of its tick at once: the successor issue (a Pending row, lease and artifact created by the launch
  dispatch, View key persisted before it), the lease reclaim, the `RetireAllocations`, and, under `Deleting`, the stop of Running
  rows and the completion. The prune of `wl` precedes the tick's own issuance insert; the `sl` prune is the last step of its tick.
  The plan is computed from the rows hydrated at the start of the tick (so a row whose lease the same tick reclaims is named one
  Evaluate later).
- **Separate actions (environment or asynchronous, not inside an Evaluate):** `CrashAfterPersist` (an Evaluate that persisted its
  View and dispatched nothing, then a control-plane crash; only `Boot` is enabled afterwards), `Boot` (restart: `Pending` rows end
  `Abandoned`, the in-memory observer read is dropped; rows and Views persist), `LaunchOutcome` (Pending to Running or Failed,
  Abandoned under `Deleting`: the launch park is the issuing evaluation's dispatch, but a `Pending` row does not block another
  Evaluate), `WorkloadExit` (Running to Exited), `ObserverRead(id)` then `ObserverWrite` (the exit observer's late write over a
  terminal Service row: the read and the write are two actions, so an Evaluate that retires can fall between them), `ProbeTick(id)`
  (a probe tick in flight writes its probe row after the terminal row and after retirement), `HostArtifactRemoval(id)`
  (vm-reclamation, a separate reconciler, removes the scope / run dir / clone of a terminal row), `OperatorRestart`
  (generation replacement ends a Running current; the next Evaluate issues the successor), `Delete`, `Redeclare`.
  **There is no `LeaseRelease` action:** the lease is reclaimed by an action inside `EvaluateWL` (`append_reclaim_actions`).
- **Fairness (liveness only), on Overdrive's own action only:** `weakFair(EvaluateWL)`, the resync pass, which carries the lease
  reclaim. None on the guest or workload (`LaunchOutcome`, `WorkloadExit`), the probe runner, the observer, vm-reclamation's
  `HostArtifactRemoval` (modelled as the environment: the property does not depend on it), `Boot`, `Delete`, `Redeclare`, the
  operator. The fault budget is not a counter: crashes are bounded by the id supply (each `CrashAfterPersist` that matters consumes
  an id) and the liveness antecedent is `eventually(always(up))`: no control-plane crash stands forever.
- **Projection.** Pinned accessors (feature-delta section 8): `phase` = `handlers::read_head`; `rs` (class, ordinal) =
  `alloc_status_rows()` filtered to the workload; `probe` = `list_probe_results_for_alloc`; `lease` = `GuestAttachmentView::observe`;
  `art` = `VmHostState::observe` (arbiter, Tier-3 `vm_host_state_equivalence`); `wl`, `sl` = `ViewStoreExt::bulk_load` of the two
  Views; the retire request = the `Action::RetireAllocations` the shim dispatch records. **Model-only (ghosts, not projected):**
  `retired` (terminal class frozen at retirement), `gh` (flags `regress retNT bnd vwh dedup`), `maxOrd`, `incStart`, `nextId`, `obs`
  (in-memory observer read), `down`, `conf_step`. The ghost "all rows ever issued" is `gcl(i)` (held class, else the frozen class).

## Invariants (named after the decision they defend)

`Safety` is the conjunction of the eleven below, checked exhaustively as one check (`tar-safety`).

| Invariant | Decision | Meaning |
|---|---|---|
| `RetireOnlyTerminal` | D4 | no retire removed a non-terminal row (flag `retNT`; the store refuses it and the planner never names one) |
| `LeaseSafety` | D3 | a lease never outlives its row |
| `ArtifactSafety` | D3 | a host artifact never outlives its row. In this model a lease outlives its artifact only by the reclaim rule (see Assumptions), so `ArtifactSafety` is implied by `LeaseSafety`; it is kept because the design names the two guards separately |
| `DecisionPreserved` | D2 | while Declared, the start/restart decision over the held rows equals the one over the ghost set of all rows issued in the incarnation: issue-a-successor, next ordinal, and the production count basis (budget carrier) |
| `CurrentAlwaysHeld` | D2/D3 | while Declared, the greatest-ordinal row of the incarnation is never retired |
| `OrdinalNeverRegresses` | D8 | every first row of an incarnation has an ordinal above every earlier row of it, and a redeclared workload sees no row of an earlier incarnation |
| `NoResurrection` | D4, D5 | a retired allocation never has an alloc row or a probe row again |
| `ViewWithinHeld` | D6 | after an Evaluate completes, every per-allocation View key of that reconciler is a row hydrated by that Evaluate or the successor it issued (a retired row's key follows one Evaluate later, an orphan key is pruned) |
| `DedupHeldWhileHydrated` | D6 | `ServiceLifecycle` never drops the dedup marker of an allocation that is still hydrated and live, so no stop is re-emitted |
| `DeletedHoldsNoRows` | D7 | a `Deleted` workload holds no alloc row and no probe row |
| `BoundedRows` | D2/D3 | after an Evaluate with no holder standing, the held rows are within the plan-time retained set |

Liveness `rowsBoundedEventually` (D2/D3/D7): under `weakFair(EvaluateWL)` and `eventually(always(up))`, always eventually no
held terminal row is un-retained (not current, not the settled basis) with its host artifact gone; under `Deleting`, once no row
is non-terminal, always eventually every row without a host artifact is retired. A row whose artifact stands is not a debt: only
vm-reclamation (the environment here) releases it. Checked on `tar_live`.

## Hazards (one per decision, `expect = "violation"`)

D8 has no hazard of its own (it rests on D7's). No witnesses, no `*-alt-*` checks, no bounded copy of an exhaustive check.

| Check | Decision | Rule weakened | Invariant |
|---|---|---|---|
| `tar-hazard-late-probe-creates-row` (`bugLateProbeCreatesRow`) | D4 | a probe write for an absent alloc row creates a probe row | `NoResurrection` |
| `tar-hazard-supersede-creates-row` (`bugSupersedeCreatesRow`) | D5 | a `Supersede` write over an absent row creates the row | `NoResurrection` |
| `tar-hazard-retire-ignores-holder` (`bugRetireIgnoresHolder`) | D3 | the planner ignores lease and host artifact | `LeaseSafety` |
| `tar-hazard-retire-count-basis` (`bugRetireCountBasis`) | D2 | the settled count basis is not retained | `DecisionPreserved` |
| `tar-hazard-prune-hydrated-key` (`bugPruneHydratedKey`) | D6 | the `ServiceLifecycle` prune keeps only this tick's emissions, dropping the marker of a hydrated live allocation | `DedupHeldWhileHydrated` |
| `tar-hazard-complete-before-retire` (`bugCompleteBeforeRetire`) | D7 | no `RetiringAllocations` stage: `CompleteWorkloadDeletion` once no row is non-terminal | `DeletedHoldsNoRows` |

## Critical scenario to named run (on `tar_conf_main`, `backend = "evaluator"`)

| Scenario (feature-delta section 5) | Run |
|---|---|
| 1 crash loop, restarts: superseded rows retire, current and count basis stay, View keys follow | `CrashLoopRetiresSuperseded` |
| 4 late probe tick after the terminal row and after retirement | `LateProbeWriteDropped` |
| 4 observer write over a retired Service row | `LateObserverWriteDropped` |
| 3 a leased old row stays, retires after the lease releases | `LeaseHolderStaysThenRetires` |
| 3 a host-artifact-held row stays across Evaluates, retires after cleanup and reclaim | `HostArtifactHolderStaysThenRetires` |
| 5 crash after the View persist, before the first row: orphan key pruned | `CrashAfterPersistOrphanKeyPruned` |
| 5 crash between retire and prune: no stop re-emitted for a live allocation; the retired key is pruned | `ServiceViewPrunedAfterRetire` |
| 9 delete retires every row before `Deleted` | `DeleteRetiresBeforeDeleted` |
| 9 a leased terminal row delays completion until the lease is reclaimed | `DeleteWaitsForLease` |
| 9, 10 redeploy starts at ordinal 1 with no rows | `RedeployStartsAtOrdinalOne` |
| 2 the count basis stays while an abandoned launch is current | `CountBasisRetained` |

Scenarios 2, 6, 7, 8 of section 5 have no run: 2 (store error retries) and 7 (feature disabled: nothing named) are planner or store
behaviour with no protocol interleaving; 6 is a display; 8 (orphan with withdrawn intent) is a resync-driven Evaluate that the
`EvaluateWL` of `CrashLoopRetiresSuperseded` already covers (the resync pass is the model's scheduler).

## Assumptions and the item that discharges each

| Assumption | Discharged by |
|---|---|
| Evaluations of one target are serialised across reconcilers, held from admit through dispatch | V-1 (**Held**: `convergence_scheduler.rs`, `eval_broker.rs`) |
| A probe write can follow the terminal row, cancellation and retirement | V-2 (reachable by code, not observed in 54 stops, P-2, kernel 7.0.0-48); the model keeps the over-approximation |
| The exit observer can write over a terminal Service row | V-4 (reachable by code, not observed in 54 stops, P-2); `ObserverRead`/`ObserverWrite` stay while D5 awaits the user's ruling (feature-delta section 2a) |
| Every writer of an allocation-keyed row other than the observer, the probe runner and vm-reclamation runs inside an awaited dispatch of the workload target (so the SVID-status and occurrence rows need no interleaving of their own) | V-3 (**Held**) |
| A lease is reclaimed once the row is terminal and its scope is absent (`teardown_guest_network` releases a lease only after the scope is observed absent); the reclaim runs under `Deleting` | V-8 (**Held**, P-1, native metal, kernel 7.0.0-48: scope removed by `vm-reclamation`, lease released by the reclaim retry, head stayed `Deleting`). The model's `art` bit also covers run dirs and clones, which hold no lease in production; the model therefore never reaches "artifact held, lease released" (feature-delta section 8) |
| After a reclaim tick the target is re-evaluated at once; after an artifact-only release only the resync pass wakes it | feature-delta section 3.4 wakeup table. The model's only fairness is `weakFair(EvaluateWL)` (the resync pass), the weaker wake, so no action or property changes |
| `VmHostState::observe` reports every scope, run dir and clone | existing `vm_host_state_equivalence` (A5) |
| A launch parked when the head enters `Deleting` is abandoned before Running | `random-allocation-identity` assumption (`LaunchSuperseded`) |
| `close_lost_launches` ends every `Pending` row terminal at boot | `vm_reclamation_boot.rs`; feature-delta 3.2 of `random-allocation-identity` |
| Over-approximation: `ProbeTick` is enabled for any allocation that ever ran, also after a restart in which the in-flight tick died | safe (a superset of production's); the conformance driver's `ProbeTick` calls the runner's public record path |
| Over-approximation: `Boot` is enabled at any time (a clean restart), not only after a crash | safe (a superset) |

## Validation cost (budget line)

Recorded on the metal host (4 TLC workers, 2 GiB heap, run `227366-1798728665.262`): `tar-safety` 584,456 distinct states, 40.0 s;
liveness on `tar_live` 14,964 distinct states, 16.6 s; hazards 126 to 11,835 distinct states, 16 s each; named runs 4 s each;
in series about 2.5 minutes. Each `nondet` is scoped to its own disjunct of `step`: with the nondets outside the
`any`, the same model generated 40M successors and took 270 s.
