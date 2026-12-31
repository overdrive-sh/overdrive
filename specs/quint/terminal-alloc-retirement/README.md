# terminal-alloc-retirement

Quint model of the retirement protocol of `docs/feature/terminal-alloc-retirement/feature-delta.md` (sections 2 to 4, 8, 9; GH #320).
All decisions are PROPOSED, none accepted. Decisions modelled: D2 ADR-0417 (retention rule), D3 ADR-0416 (owner and holder
guards: lease and cgroup scope), D4 ADR-0415 (atomic `retire_allocations`, probe write follows the row), D5 ADR-0434 (`Supersede` over an absent row is a
no-op), D6 ADR-0418 (View prune to the hydrated set), D7 ADR-0419 (`RetiringAllocations`). D8 ADR-0420 (floor removed) has one hazard
check on D7's main, with its own invariant `OrdinalNeverRegresses`. Not modelled: D1 (sequencing), D9 (wire ordinal).

Spec: `terminal_alloc.qnt` (modules `tar_conf`, `terminal_alloc`, `tar_main`, `tar_live`, `tar_conf_main`). The conformance main
`tar_conf_main` (`REC = true`) contains only actions with a pinned driving port; `ObserverRead`, `ObserverWrite` and
`CrashAfterPersist` are **model-only actions**, guarded by `not(REC)`, present in `tar_main`, `tar_live` and the hazard mains.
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
- **Separate actions (environment or asynchronous, not inside an Evaluate):** `CrashAfterPersist` (model-only: an Evaluate that persisted its
  View and dispatched nothing, then a control-plane crash; only `Boot` is enabled afterwards), `Boot` (restart: `Pending` rows end
  `Abandoned`, the in-memory observer read is dropped; rows and Views persist), `LaunchOutcome` (Pending to Running or Failed,
  Abandoned under `Deleting`: the launch park is the issuing evaluation's dispatch, but a `Pending` row does not block another
  Evaluate), `WorkloadExit` (Running to Exited), `ObserverRead(id)` then `ObserverWrite` (the exit observer's late write over a
  terminal Service row: the read and the write are two actions, so an Evaluate that retires can fall between them; model-only), `ProbeTick(id)`
  (a probe tick in flight writes its probe row after the terminal row and after retirement), `ScopeRemoval(id)`
  (vm-reclamation, a separate reconciler, removes the cgroup scope of a terminal row), `OperatorRestart`
  (generation replacement ends a Running current; the next Evaluate issues the successor), `Delete`, `Redeclare`.
  **There is no `LeaseRelease` action:** the lease is reclaimed by an action inside `EvaluateWL` (`append_reclaim_actions`).
- **Fairness (liveness only), on Overdrive's own action only:** `weakFair(EvaluateWL)`, the resync pass, which carries the lease
  reclaim. None on the guest or workload (`LaunchOutcome`, `WorkloadExit`), the probe runner, the observer, vm-reclamation's
  `ScopeRemoval` (modelled as the environment: the property does not depend on it), `Boot`, `Delete`, `Redeclare`, the
  operator. The fault budget is not a counter: crashes are bounded by the id supply (each `CrashAfterPersist` that matters consumes
  an id) and the liveness antecedent is `eventually(always(up))`: no control-plane crash stands forever.
- **Observer window.** The exit observer's real window at HEAD is one attempt's read-to-write interval. An operator stop emits no
  `ExitEvent` at HEAD (`vm_driver.rs:2725` `try_begin_ending` fails after `stop` moves the entry to `EndingInFlight`; the only send
  is `:2750`, after `cleanup_driver_artifacts`), so the model's `ObserverRead`/`ObserverWrite` over-approximate a natural exit
  racing a delete. Under restart-history D13/R27 (the observer retains the exit and retries until durable) the window is the
  store-failure duration. The model keeps the over-approximation.
- **Retention guard is the cgroup scope only.** Run dirs and rootfs clones are discarded by vm-reclamation without a row
  (`plan_reclamation`, `vm_reclamation.rs:182-192`), so only a scope needs its row. In the model, and on the production path, a scope
  is present only while its lease is held (the lease is released only once the scope is absent), so "scope held, no lease" is
  unreachable and the scope guard in the plan is defence in depth outside the model's reach. `bugRetireIgnoresHolder` ignores
  lease and scope together. `HostArtifactHolderStaysThenRetires` was deleted: its trace equals `LeaseHolderStaysThenRetires`.

## Conformance: actions, driving ports and projection

Conformance-mapped actions (in `tar_conf_main`) and the driving port each reaches:

| Action | Driving port |
|---|---|
| `EvaluateWL`, `EvaluateSL` | `run_convergence_tick(reconciler, target)` of the reconciler runtime |
| `Boot` | rebuild of the runtime over the same stores plus the boot reclamation pass (as `quint_restart_generation.rs`) |
| `LaunchOutcome` | scripted start outcome of `SimDriver` at the `Driver` driven port |
| `WorkloadExit` | a `SimDriver` exit event delivered through `take_exit_receiver` to the production exit observer |
| `ProbeTick` | `ObservationStore::write_probe_result` |
| `ScopeRemoval` | environment script of `SimVmHostState` (named arbiter, paired with Tier-3 `vm_host_state_equivalence`) |
| `OperatorRestart`, `Delete`, `Redeclare` | the restart, delete and submit handlers, as in `docs/feature/random-allocation-identity/feature-delta.md` section 3.7 |

**Model-only actions (no pinned driving port, not in `tar_conf_main`):** `ObserverRead`, `ObserverWrite` (the exit observer's
`handle_exit_event` is private; its read and write are one unit of work of the owner and no driving port can split them) and
`CrashAfterPersist` (no persist-to-dispatch fault port exists). The two runs that need them, `LateObserverWriteDropped` and
`CrashAfterPersistOrphanKeyPruned`, are **model-only runs** on `tar_main`; the conformance driver does not pin them.

Projected state (accessors pinned in the feature-delta): `phase` = `handlers::read_head`; `rs` (class, ordinal) =
`alloc_status_rows()` filtered to the workload; `probe` = `list_probe_results_for_alloc`; `lease` = `GuestAttachmentView::observe`;
`scope` = `VmHostState::scopes_present(&BTreeSet<AllocationId>)` (new method proposed in the design; `SimVmHostState` is the
arbiter; fallback `VmHostState::observe()` if the design keeps the existing method); `wl`, `sl` = `ViewStoreExt::bulk_load` of the
two Views. Retirement is observed through its postcondition on `alloc_status_rows()`; there is no "retire request" projection.
**Model-only (ghosts, not projected):** `retired` (terminal class frozen at retirement), `gh` (flags `regress bnd vwh dedup`),
`maxOrd`, `incStart`, `nextId`, `obs` (in-memory observer read), `down`, `conf_step`. The ghost "all rows ever issued" is `gcl(i)`
(held class, else the frozen class).

## Invariants (named after the decision they defend)

`Safety` is the conjunction of the nine below, checked exhaustively as one check (`tar-safety`).

| Invariant | Decision | Meaning |
|---|---|---|
| `LeaseSafety` | D3 | a lease never outlives its row (a scope never outlives its lease in the model, so a scope-only row is covered) |
| `DecisionPreserved` | D2 | while Declared, the start/restart decision over the held rows equals the one over the ghost set of all rows issued in the incarnation: issue-a-successor, next ordinal, and the production count basis (budget carrier) |
| `CurrentAlwaysHeld` | D2/D3 | while Declared, the greatest-ordinal row of the incarnation is never retired |
| `OrdinalNeverRegresses` | D8 | every first row of an incarnation has an ordinal above every earlier row of it, and a redeclared workload sees no row of an earlier incarnation |
| `NoResurrection` | D4, D5 | a retired allocation never has an alloc row or a probe row again |
| `ViewWithinHeld` | D6 | after an Evaluate completes, every per-allocation View key of that reconciler is a row hydrated by that Evaluate or the successor it issued (a retired row's key follows one Evaluate later, an orphan key is pruned) |
| `DedupHeldWhileHydrated` | D6 | `ServiceLifecycle` never drops the dedup marker of an allocation that is still hydrated and live, so no stop is re-emitted |
| `DeletedHoldsNoRows` | D7 | a `Deleted` workload holds no alloc row and no probe row |
| `BoundedRows` | D2/D3 | after an Evaluate with no holder standing, the held rows are within the plan-time retained set |

Liveness `rowsBoundedEventually` (D2/D3/D7): under `weakFair(EvaluateWL)` and `eventually(always(up))`, always eventually no
held terminal row is un-retained (not current, not the settled basis) with its scope gone; under `Deleting`, once no row
is non-terminal, always eventually every row without a scope is retired. A row whose scope stands is not a debt: only
vm-reclamation (the environment here) releases it. Checked on `tar_live`.

## Hazards (one per decision, `expect = "violation"`)

D8 has one check, on D7's hazard main (below). No witnesses, no `*-alt-*` checks, no bounded copy of an exhaustive check.

| Check | Decision | Rule weakened | Invariant |
|---|---|---|---|
| `tar-hazard-late-probe-creates-row` (`bugLateProbeCreatesRow`) | D4 | a probe write for an absent alloc row creates a probe row | `NoResurrection` |
| `tar-hazard-supersede-creates-row` (`bugSupersedeCreatesRow`) | D5 | a `Supersede` write over an absent row creates the row | `NoResurrection` |
| `tar-hazard-retire-ignores-holder` (`bugRetireIgnoresHolder`) | D3 | the planner ignores lease and scope | `LeaseSafety` |
| `tar-hazard-retire-count-basis` (`bugRetireCountBasis`) | D2 | the settled count basis is not retained | `DecisionPreserved` |
| `tar-hazard-prune-hydrated-key` (`bugPruneHydratedKey`) | D6 | the `ServiceLifecycle` prune keeps only this tick's emissions, dropping the marker of a hydrated live allocation | `DedupHeldWhileHydrated` |
| `tar-hazard-complete-before-retire` (`bugCompleteBeforeRetire`) | D7 | no `RetiringAllocations` stage: `CompleteWorkloadDeletion` once no row is non-terminal | `DeletedHoldsNoRows` |
| `tar-hazard-incarnation-floor-removed` (`bugCompleteBeforeRetire`) | D8 | no completion stage, so rows of the deleted incarnation survive and a redeployed workload sees them | `OrdinalNeverRegresses` |

## Critical scenario to named run (`backend = "evaluator"`; on `tar_conf_main` except the two model-only runs on `tar_main`)

| Scenario (feature-delta section 5) | Run |
|---|---|
| 1 crash loop, restarts: superseded rows retire, current and count basis stay, View keys follow | `CrashLoopRetiresSuperseded` |
| 4 late probe tick after the terminal row and after retirement | `LateProbeWriteDropped` |
| 4 observer write over a retired Service row (model-only run, `tar_main`) | `LateObserverWriteDropped` |
| 3 a leased old row (scope gone) stays, retires after the lease releases (also covers the scope-held case) | `LeaseHolderStaysThenRetires` |
| 5 crash after the View persist, before the first row: orphan key pruned (model-only run, `tar_main`) | `CrashAfterPersistOrphanKeyPruned` |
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
| The exit observer can write over a terminal Service row | V-4 (reachable by code, not observed in 54 stops, P-2); `ObserverRead`/`ObserverWrite` (model-only) stay while D5 awaits the user's ruling (feature-delta section 2a) |
| Every writer of an allocation-keyed row other than the observer, the probe runner and vm-reclamation runs inside an awaited dispatch of the workload target (so the SVID-status and occurrence rows need no interleaving of their own) | V-3 (**Held**) |
| A lease is reclaimed once the row is terminal and its scope is absent (`teardown_guest_network` releases a lease only after the scope is observed absent); the reclaim runs under `Deleting` | V-8 (**Held**, P-1, native metal, kernel 7.0.0-48: scope removed by `vm-reclamation`, lease released by the reclaim retry, head stayed `Deleting`). The model's `scope` bit is the cgroup scope only (run dirs and clones are discarded without a row, S-1); the model therefore never reaches "scope held, lease released" |
| After a reclaim tick the target is re-evaluated at once; after an artifact-only release only the resync pass wakes it | feature-delta section 3.4 wakeup table. The model's only fairness is `weakFair(EvaluateWL)` (the resync pass), the weaker wake, so no action or property changes |
| `VmHostState::scopes_present` reports whether a scope stands for each queried id (arbiter `SimVmHostState`) | Tier-3 `vm_host_state_equivalence` (A5), extended to the new method |
| Vm-reclamation discards run dirs and rootfs clones without a row | `plan_reclamation` (`vm_reclamation.rs:182-192`), `action_shim/reclamation.rs:426-444` |
| A launch parked when the head enters `Deleting` is abandoned before Running | `random-allocation-identity` assumption (`LaunchSuperseded`) |
| `close_lost_launches` ends every `Pending` row terminal at boot | `vm_reclamation_boot.rs`; feature-delta 3.2 of `random-allocation-identity` |
| Over-approximation: `ProbeTick` is enabled for any allocation that ever ran, also after a restart in which the in-flight tick died | safe (a superset of production's); the conformance driver's `ProbeTick` calls the runner's public record path |
| Over-approximation: `Boot` is enabled at any time (a clean restart), not only after a crash | safe (a superset) |

## Validation cost (budget line)

Recorded on the metal host (4 TLC workers, 2 GiB heap, run `327183-1798734810.315`): `tar-safety` 584,456 distinct states, 40.5 s;
liveness on `tar_live` 14,964 distinct states, 16.6 s; seven hazards 113 to 12,916 distinct states (`tar-hazard-incarnation-floor-removed`
296), 15.6 to 16.9 s each; ten named runs 3.4 to 4.2 s each; serial sum about 210 s (3.5 minutes). Each `nondet` is scoped to its own
disjunct of `step`: with the nondets outside the `any`, the same model generated 40M successors and took 270 s.
