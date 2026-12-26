# Quint specification: terminal allocation retirement (GH #320)

Model of retiring the rows of terminal allocations, per decisions D6-D11 (ADR-0415 to ADR-0420, PROPOSED, not accepted). Contracts and the pinned projection: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3, 4, 7. Oracle for DISTILL `quint-connect` drivers (`.claude/rules/testing.md` section "Quint conformance"). This directory replaces the model of the previous design (retirement watermark, mint floor); neither exists any more.

Run: `cargo xtask metal run -- cargo xtask quint typecheck`, then `cargo xtask metal run -- cargo xtask quint check --subsystem specs/quint/terminal-alloc-retirement [--name <check>]`. Evidence is written only by `--record`.

## Execution model (the owner's units of work)

- One `Evaluate(target)` of `WorkloadLifecycle` (`EvalWL(issue, dispatch)`): hydrate the held in-scope rows (ordinal, terminal or not) and the leases; plan (the retire planner, or the teardown stage when the head is `Deleting`; the View prune to the hydrated set runs BEFORE the tick's issuance); persist the View; dispatch every action at once: `RetireAllocations` calls the store, the successor row is issued. `dispatch = false` is a control-plane crash between the View persist and the dispatch (assumption A4): the View is written, the actions are lost, the next Evaluate recomputes them. The issuance is folded into the Evaluate (the row appears in the same step): the real StartAllocation executes asynchronously, which the model does not need because a freshly issued row is the current allocation and never retirable.
- One `Evaluate` of `ServiceLifecycle` (`EvalSL(dispatch)`): hydrate the allocation listing (`Complete` or `Unread`); `reconcile` emits `FinalizeFailed` once per terminal allocation not in `terminal_announced` and prunes that set to the held set, only when the listing is `Complete`; `Unread` emits nothing and returns the View unchanged.
- The resync pass is a plain, dispatching `EvalWL(false, true)` for every managed target. It is the only action the model gives fairness (`weakFair`); the interest-router wake is latency and is not modelled.
- Environment, no fairness: allocation exit, lease acquire and release (`ReclaimAllocationNetwork`), a late probe write for a minted id, a planner/store disagreement (`UnsafeRetire`), the listing flip, withdraw, delete, redeclare, control-plane crash. A failed hydration is not an action: no tick runs.
- Window: `WIN` superseded rows beside the current one; production `TERMINAL_ALLOC_RETENTION = 5` (window 1 + 5 = 6). The model proves the window logic at `WIN = 2` (window 3) with 5 ids (`MAXI`); nothing in the logic depends on the constant. The ordinal of a held row is its rank by id among the held rows (production issues highest-held + 1 and never retires the highest while the workload is `Declared`, so ordinal order and mint order agree).

Store operations: `retire_allocations(ids)` is atomic (a named held row that is not terminal refuses the whole call and nothing changes; an absent id is skipped; it removes row, occurrences, probe rows). `write_probe_result` is update-only (a no-op when no allocation row is held).

## Modules

`terminal_alloc.qnt`: mains `terminal_retire_store` (store, planner, lease, probe, teardown families), `terminal_retire_views` (Service and Workload View families), both `WIN = 2`; conformance main `terminal_retire_conf` (every family, records `conf_step`, hosts the named runs). `hazard/terminal_alloc_hazards.qnt`: one module per decision.

## Decisions, invariants, hazards

| Decision | Invariants | Hazard (`expect = "violation"`) |
|---|---|---|
| D6 retire store operation, update-only probe write | `NoResurrection`, `RetireOnlyTerminal` | `bugLateProbeCreatesRow` (probe write is an upsert) |
| D7 `WorkloadLifecycle` retires terminal, lease-free rows | `LeaseSafety`, `CurrentAlwaysHeld` | `bugRetireIgnoresLease` |
| D8 window of the current row plus `WIN` | `Bounded`, liveness `rowsBoundedEventually` | `bugWindowTooLarge` (planner keeps one row more) |
| D9 View prune on the hydrated set, gated on a `Complete` listing | `NoReEmit`, `ViewWithinHeld` | `bugPruneUngated` |
| D10 teardown stage `RetiringAllocations` | `DeletedHoldsNoRows` | `bugCompleteBeforeRetire` |
| D11 floor removed | rests on D10's invariant and hazard | none |

`Safety` is the conjunction of the eight invariants; named runs assert it. `Bounded` is checked as a flag set by the planning step: after each plan no terminal, lease-free row beyond the window is left unnamed (the planner runs on the hydrated rows, so a successor issued in the same Evaluate is outside the bound). `CurrentAlwaysHeld` is stated for a `Declared` head: the teardown stage legitimately retires the current row of a `Deleting` workload. `rowsBoundedEventually`: under `weakFair` of the resync Evaluate only, infinitely often no eligible row sits beyond the window.

## Named runs (listed in `checks.toml`, evaluator backend on `terminal_retire_conf`)

| Critical scenario | Run |
|---|---|
| a crash loop past the window retires the oldest rows, View keys follow | `RetireOldestBeyondWindow` |
| a late probe write for a retired id is dropped, one for a held id accepted | `LateProbeWriteDropped` |
| a leased old row stays, a newer eligible row still retires, retire after release | `LeaseHolderStaysThenRetires` |
| plan lost to a crash is recomputed; crash between retire and prune re-emits nothing | `CrashBetweenRetireAndPrune` |
| an Unread listing prunes nothing and emits nothing | `UnreadListingPrunesNothing` |
| the store refuses a retire naming a live row and changes nothing | `StoreRefusesNonTerminal` |
| a withdrawn workload with rows beyond the window is retired by a resync Evaluate | `OrphanRetiredAtResync` |
| delete waits for earlier stages, retires every row, then completes | `DeleteRetiresBeforeDeleted` |
| after `Deleted` a redeclare starts with no old rows (ordinal 1) | `RedeclareStartsEmpty` |

## Pinned observable projection (model variable to production accessor)

| Model variable | Production accessor |
|---|---|
| held rows, states, ordinals (`st.row`) | `ObservationStore::alloc_status_rows()` filtered to the workload |
| probe rows (`st.probe`) | `ObservationStore::list_probe_results_for_alloc(&AllocationId)` |
| leases (`st.lease`) | `GuestAttachmentView::observe(&[AllocationId])` leases map |
| Service announced set (`sv.ann`) | `terminal_announced` of the `ServiceLifecycleView` returned by `reconcile` |
| listing (`sv.complete`) | `ServiceLifecycleState.listing` (`AllocationListing::{Complete, Unread}`) |
| WorkloadLifecycle View keys (`wl.keys`) | public `restart_counts` of the returned `WorkloadLifecycleView` |
| retire request (the `plan` of `EvalWL`) | the `Action::RetireAllocations` in the actions returned by `reconcile` |
| terminal emissions (`sv.emitted`, `gh.dup`) | the `FinalizeFailed` actions returned by `ServiceLifecycleReconciler::reconcile` |
| head phase (`wl.head`) | `WorkloadHeadV1.phase` through the existing head read |
| ever-minted count `st.nm`, `st.retired`, `wl.withdrawn`, `gh.*`, late-write source | model-only, not projected |

Driving ports: `reconcile` of both reconcilers, `action_shim::dispatch` for `RetireAllocations`, the store write paths and `retire_allocations`. No `Sim*` adapter feeds a projected variable.

## Assumptions

| Id | Assumption | Discharged by |
|---|---|---|
| A1 | a probe task can write after the terminal row (`probe_runner/mod.rs:748`) | feature-delta V-2 (held at HEAD); `LateProbeWriteDropped`; the LWW-harness update-only case; a seeded-sim scenario |
| A2 | a lease exists only while the allocation row is held (ADR-0134) | `GuestAttachmentView` contract; the model's `LeaseSafety` states it |
| A3 | a terminal row never returns to non-terminal (ids are fresh, sibling D1) | `random-allocation-identity` model and fence tests; `StoreRefusesNonTerminal` |
| A4 | the View is persisted before its actions dispatch (`reconciler_runtime.rs:1652-1667`) | `WriteThroughOrdering` DST invariant |
| A5 | `managed_targets` enumerates a workload holding rows unless its head is `Deleted` (`workload_lifecycle.rs:222-248`) | `OrphanRetiredAtResync`, `DeleteRetiresBeforeDeleted`; DISTILL seeded-sim orphan scenario; feature-delta V-5 (carried, not re-read at HEAD) |
| A6 | single node: gossip merge is not modelled | none, out of scope (S1, GH #337) |

Scope limits: `observed`, `liveness_last_acted_run` and `startup_last_acted_run` of `ServiceLifecycleView` prune under the same rule as the modelled `terminal_announced` and are not modelled separately; the occurrences and the `workload_svid_issue_status` row are removed with the allocation row and are not modelled separately; the lease reclaim is the abstract `Release` action.
