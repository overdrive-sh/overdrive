# terminal-alloc-retirement

Quint model of the retirement protocol of `docs/feature/terminal-alloc-retirement/feature-delta.md` (sections 2 to 4, 8, 9; GH #320).
All decisions D1 to D12 are ACCEPTED (2026-12-31). D10 is decided A: there is no scope guard, the guest-network lease is the only guard (the spec has none). Decisions modelled: D2 ADR-0417 (retention rule), D3 ADR-0416 (owner and holder
guard: the guest-network lease), D4 ADR-0415 (atomic `retire_allocations`, probe write follows the row), D5 ADR-0434 (`Supersede` over an absent row is a
no-op), D6 ADR-0418 (View prune to the hydrated set), D7 ADR-0419 (`RetiringAllocations`), D12 (option O3: SVID-issue failure conservation across retirement). D8 ADR-0420 (no incarnation floor) is modelled by `Redeclare` and the ordinal
derivation over held rows; it has no rule of its own the model can weaken, so it has no hazard (see "Hazards"). Not modelled: D1 (sequencing), D9 (wire ordinal).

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
retained rows). The occurrence rows ride with the alloc row (written and removed with it; V-3 serialises
every other writer with the retire); only the probe row has an independent writer in the model. The SVID-status row is modelled only by its
monotone failure count `fails(id)` (D12); it rides with the alloc row. A per-workload `tally` (one number: one workload, one node) holds the
sum of failure counts folded from retired allocations; the ghost `rec` counts every failure recorded in the incarnation.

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
- **D12 `SvidIssueFails(id)`** is an environment/CA-fault action, enabled for a Running row (SvidLifecycle issues only for Running rows)
  while `fails(id) < FMAX`. **Environment assumption: `FMAX = 1`**, a count bound of one failure per allocation, to keep the state space within
  the validation budget (sums over three ids reach 3). In production the failure is recorded inside the awaited dispatch of the workload
  target (V-3), so it needs no interleaving of its own; it is a separate action here only because it touches the SVID-status row alone and the
  CA fault is an environment fact. `RetireAllocations` inside `EvaluateWL` is ONE atomic store mutation: it removes the row families of every
  named allocation and adds each one's failure count to `tally` in the same step (a named id with no row folds nothing, so retiring twice
  cannot double-count; saturation is moot under the bound). `tally` is the visible total of the head's incarnation: the cell is keyed
  `(workload, incarnation, node)` and read by the head's incarnation, so the head transaction of `CompleteWorkloadDeletion` (which advances the
  incarnation) makes the visible total `0` in the same atomic step it writes `Deleted`; the model's single step is exactly that transaction, and there is
  no interim state to model. The finished incarnation's physical cell and its reclaim are not modelled (an invisible cell is no decision input). `Redeclare`
  starts at `tally = 0`, `rec = 0`. `SvidIssueFails` is in `tar_main`, `tar_live` (the liveness check affords it: 26.0 s) and the conformance main.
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
- **Retention guard is the lease only (A5).** The planner holds a terminal row back by retention (a) to (d) and by its guest-network
  lease; there is no scope guard. The model keeps `scope` and `ScopeRemoval` because vm-reclamation (environment) removes a scope
  and the lease is released only once its scope is absent: `RECL` requires `not(scope)`, and a scope is created only together with
  its lease (the issue in `EvaluateWL`). So a row whose scope stands is leased and is never retired. This coupling is the sole
  reason such a row is never retired; it is an environment assumption (A5 below), not a second guard. `bugRetireIgnoresHolder`
  makes the planner ignore the lease.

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
| `SvidIssueFails` | `run_convergence_tick("svid-lifecycle", <the workload's target>)` with the `Ca` driven port scripted to fail issuance; the failure is recorded by the production issue path, never written by the driver. Assumption: `SvidLifecycle` issues only for `Running` rows and a workload holds at most one, so the model's per-allocation choice is the one tick of the workload |
| `OperatorRestart`, `Delete`, `Redeclare` | the restart, delete and submit handlers, as in `docs/feature/random-allocation-identity/feature-delta.md` section 3.7 |

**Model-only actions (no pinned driving port, not in `tar_conf_main`):** `ObserverRead`, `ObserverWrite` (the exit observer's
`handle_exit_event` is private; its read and write are one unit of work of the owner and no driving port can split them) and
`CrashAfterPersist` (no persist-to-dispatch fault port exists). The two runs that need them, `LateObserverWriteDropped` and
`CrashAfterPersistOrphanKeyPruned`, are **model-only runs** on `tar_main`; the conformance driver does not pin them.

Projected state (accessors pinned in the feature-delta): `phase` = `handlers::read_head`; `rs` (class, ordinal) =
`alloc_status_rows()` filtered to the workload; `probe` = `list_probe_results_for_alloc`; `lease` = `GuestAttachmentView::observe`;
`scope` = `VmHostState::observe().scopes` (the existing method; `SimVmHostState` is the named arbiter of the fact, paired with
the Tier-3 `vm_host_state_equivalence` case that proves the real adapter reports the same scopes); `wl`, `sl` = `ViewStoreExt::bulk_load` of the
two Views; `fails` (held rows) = `ObservationStore::workload_svid_issue_status_row(&AllocationId)` (`issue_failures`, 0 when no row);
`tally` = `ObservationStore::retired_svid_issue_failures(&WorkloadId, IncarnationId) -> Result<u64, ObservationStoreError>` with the head's incarnation (sum of that incarnation's per-node cells, 0 when none). Retirement is observed through its postcondition on `alloc_status_rows()`; there is no "retire request" projection.
**Model-only (ghosts, not projected):** `retired` (terminal class frozen at retirement), `gh` (flags `regress bnd vwh dedup`),
`rec` (every SVID-issue failure recorded in the incarnation), `maxOrd`, `incStart`, `nextId`, `obs` (in-memory observer read), `down`, `conf_step`. The ghost "all rows ever issued" is `gcl(i)`
(held class, else the frozen class).

## Invariants (named after the decision they defend)

`Safety` is the conjunction of the ten below, checked exhaustively as one check (`tar-safety`).

| Invariant | Decision | Meaning |
|---|---|---|
| `LeaseSafety` | D3 | a lease never outlives its row (a scope never outlives its lease, A5, so a row whose scope stands is covered) |
| `DecisionPreserved` | D2 | while Declared, the start/restart decision over the held rows equals the one over the ghost set of all rows issued in the incarnation: issue-a-successor, next ordinal, and the production count basis (budget carrier) |
| `CurrentAlwaysHeld` | D2/D3 | while Declared, the greatest-ordinal row of the incarnation is never retired |
| `OrdinalNeverRegresses` | D8 (rests on D2, D7) | every first row of an incarnation has an ordinal above every earlier row of it, and a redeclared workload sees no row of an earlier incarnation |
| `NoResurrection` | D4, D5 | a retired allocation never has an alloc row or a probe row again |
| `ViewWithinHeld` | D6 | after an Evaluate completes, every per-allocation View key of that reconciler is a row hydrated by that Evaluate or the successor it issued (a retired row's key follows one Evaluate later, an orphan key is pruned) |
| `DedupHeldWhileHydrated` | D6 | `ServiceLifecycle` never drops the dedup marker of an allocation that is still hydrated and live, so no stop is re-emitted |
| `DeletedHoldsNoRows` | D7 (+ D12 tally clear) | a `Deleted` workload holds no alloc row, no probe row and a zero tally |
| `BoundedRows` | D2/D3 | after an Evaluate with no holder standing, the held rows are within the plan-time retained set |
| `SvidFailuresConserved` | D12 | while the head is not `Deleted`, the sum of the failure counts of held rows plus `tally` equals the ghost total recorded in the incarnation |

Liveness `rowsBoundedEventually` (D2/D3/D7): under `weakFair(EvaluateWL)` and `eventually(always(up))`, always eventually no
held terminal row is un-retained (not current, not the settled basis) and holds no lease; under `Deleting`, once no row
is non-terminal, always eventually every row without a lease is retired. A leased row is not a debt: its lease is released by the
reclaim inside a fair Evaluate once vm-reclamation (the environment) has removed the scope, and the row is named after it. Checked
on `tar_live`.

## Hazards (one per decision, `expect = "violation"`)

D8 has no hazard: it has no rule of its own to weaken (below). The `Deleted` tally-zero clause is part of `DeletedHoldsNoRows` and has no hazard of its own. No witnesses, no `*-alt-*` checks, no bounded copy of an exhaustive check.

| Check | Decision | Rule weakened | Invariant |
|---|---|---|---|
| `tar-hazard-late-probe-creates-row` (`bugLateProbeCreatesRow`) | D4 | a probe write for an absent alloc row creates a probe row | `NoResurrection` |
| `tar-hazard-supersede-creates-row` (`bugSupersedeCreatesRow`) | D5 | a `Supersede` write over an absent row creates the row | `NoResurrection` |
| `tar-hazard-retire-ignores-holder` (`bugRetireIgnoresHolder`) | D3 | the planner ignores the lease | `LeaseSafety` |
| `tar-hazard-retire-count-basis` (`bugRetireCountBasis`) | D2 | the settled count basis is not retained | `DecisionPreserved` |
| `tar-hazard-prune-hydrated-key` (`bugPruneHydratedKey`) | D6 | the `ServiceLifecycle` prune keeps only this tick's emissions, dropping the marker of a hydrated live allocation | `DedupHeldWhileHydrated` |
| `tar-hazard-complete-before-retire` (`bugCompleteBeforeRetire`) | D7 | no `RetiringAllocations` stage: `CompleteWorkloadDeletion` once no row is non-terminal | `DeletedHoldsNoRows` |
| `tar-hazard-retire-drops-failure-count` (`bugRetireDropsFailureCount`) | D12 | `RetireAllocations` removes the row without folding its failure count into the tally | `SvidFailuresConserved` |

**D8 has no hazard.** D8 removes the incarnation floor; ordinals derive from held rows only, so a redeclared id issues ordinal 1
because a deleted workload holds no rows. Each candidate weakening against `OrdinalNeverRegresses` belongs to another decision. (w1) the derivation ignores
the held rows of the current incarnation after a retirement: that is the retirement of the current row, D2's rule (`CurrentAlwaysHeld`),
not a rule of D8's. (w2) a redeclared workload sees the rows of the earlier incarnation: that is D7's rule (the `RetiringAllocations`
stage; `tar-hazard-complete-before-retire`), not D8's. No other rule of D8's exists in the spec: keeping a floor is equally correct, so removing it is a
simplification whose only safety dependencies are D2 and D7. `OrdinalNeverRegresses` stays in `Safety` and is exercised by
`RedeployStartsAtOrdinalOne`.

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
| D12 an allocation fails SVID issuance, is superseded, ends, its lease is reclaimed, a later Evaluate retires it: the tally reads 1 while held rows hold the rest; conserved across `Boot` | `RetireFoldsFailureCount` |

Scenarios 2, 6, 7, 8 of section 5 have no run: 2 (store error retries) and 7 (feature disabled: nothing named) are planner or store
behaviour with no protocol interleaving; 6 is a display; 8 (orphan with withdrawn intent) is a resync-driven Evaluate that the
`EvaluateWL` of `CrashLoopRetiresSuperseded` already covers (the resync pass is the model's scheduler).

## Assumptions and the item that discharges each

| Assumption | Discharged by |
|---|---|
| Evaluations of one target are serialised across reconcilers, held from admit through dispatch | V-1 (**Held**: `convergence_scheduler.rs`, `eval_broker.rs`) |
| A probe write can follow the terminal row, cancellation and retirement | V-2 (reachable by code, not observed in 54 stops, P-2, kernel 7.0.0-48); the model keeps the over-approximation |
| The exit observer can write over a terminal Service row | V-4 (reachable by code, not observed in 54 stops, P-2); `ObserverRead`/`ObserverWrite` (model-only) stay while D5 awaits the user's ruling (feature-delta section 2a) |
| Every writer of an allocation-keyed row other than the observer, the probe runner and vm-reclamation runs inside an awaited dispatch of the workload target (so the SVID-status and occurrence rows need no interleaving of their own; in particular `issue_failures` is recorded only there, so the retire's fold cannot interleave with a recording) | V-3 (**Held**) |
| D12 bound: at most `FMAX = 1` SVID-issue failure is recorded per allocation (an environment bound for the state space, not a production limit; the rule is count-independent) | the validation budget below; no production item |
| A lease is reclaimed once the row is terminal and its scope is absent (`teardown_guest_network` releases a lease only after the scope is observed absent); the reclaim runs under `Deleting` | V-8 (**Held**, P-1, native metal, kernel 7.0.0-48: scope removed by `vm-reclamation`, lease released by the reclaim retry, head stayed `Deleting`) |
| A5: on the production composition a cgroup scope exists only while its guest-network lease is held (the only scope creator is `VmDriver`; the lease is assigned before any VMM; the lease is released only once the scope is observed absent; boot reserves a lease for a busy scope). The model's `scope` bit is the cgroup scope only (run dirs and clones are discarded without a row, S-1); it never reaches "scope held, no lease". This is the sole reason a row whose scope stands is never retired | V-12 (verified at HEAD) |
| After a reclaim tick the target is re-evaluated at once; after an artifact-only release only the resync pass wakes it | feature-delta section 3.4 wakeup table. The model's only fairness is `weakFair(EvaluateWL)` (the resync pass), the weaker wake, so no action or property changes |
| Vm-reclamation discards run dirs and rootfs clones without a row | `plan_reclamation` (`vm_reclamation.rs:182-192`), `action_shim/reclamation.rs:426-444` |
| A launch parked when the head enters `Deleting` is abandoned before Running | `random-allocation-identity` assumption (`LaunchSuperseded`) |
| `close_lost_launches` ends every `Pending` row terminal at boot | `vm_reclamation_boot.rs`; feature-delta 3.2 of `random-allocation-identity` |
| Over-approximation: `ProbeTick` is enabled for any allocation that ever ran, also after a restart in which the in-flight tick died | safe (a superset of production's); the conformance driver's `ProbeTick` calls the runner's public record path |
| Over-approximation: `Boot` is enabled at any time (a clean restart), not only after a crash | safe (a superset) |

## Validation cost (budget line)

Recorded on the metal host (run `363257-1798759318.449`, kernel 7.0.0-48, 20 checks all matching `expect`):
`tar-safety` (exhaustive, ten invariants, `FMAX = 1`; `heap_mb = 4096`, `workers = 4`) 145.0 s, peak 2232 MiB (within its 900 s timeout, `ci = false`);
liveness on `tar_live` 26.0 s; seven hazards 17.7 to 19.2 s each; eleven named runs 3.9 to 4.4 s each; serial sum 343.9 s (5.7 minutes), wall clock 145.0 s.
The failure counts and the tally multiply the state space, which is why `tar-safety` declares its own heap and workers. The runner records times, not state counts; the time ceilings are the budget. Each `nondet` is scoped to its own disjunct of `step`: with the nondets outside the `any`, the
same model generated 40M successors and took 270 s.
