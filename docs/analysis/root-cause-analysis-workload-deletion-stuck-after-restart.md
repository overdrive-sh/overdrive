# RCA: a delete stays Deleting after a racing restart (`quint_wd_randomized`, seed 1, step 285)

Feature `workload-deletion`. Commit under analysis `37d519481`. Reproduced on metal with `QUINT_SEED=1` (native substrate, 4 runs, identical failure each time). Diagnostics were temporary and are reverted; logs are in `.context/workload-deletion/rca-stuck-{1..5}.log`.

## Conclusion

**Classification: driver defect, with a spec/driver abstraction mismatch. Not a production defect.**

Production never emits `CompleteWorkloadDeletion` for this workload because the convergence loop never evaluates `workload/wd-w` again: one `workload-lifecycle` evaluation, admitted before the delete committed, is still in flight, parked inside the driver's own observation-store gate (`GatedObs::write_alloc_lifecycle` awaiting `gates.place`). The loop does not admit a second evaluation for a target that has one in flight, so neither the 30 s resync pass nor any wake can reach the Deleting head. The restart's `/generation` write, the completion transaction's `Require(head)`, and sibling handling are not involved (the completion transaction never runs).

## Problem and scope

Trace: Create, Stop, CpCrash, Boot, DeleteRead, RestartRead, RestartCommit, DeleteCommit (handler return held), TickComplete. Model: head Deleted. Production after 600 injected ticks: head Deleting, no allocation or address, body/`/generation`/`/kind`/revision keys remain, no `/stop`.

## Five whys

1. **Why is the head still Deleting?** `CompleteWorkloadDeletion` was never dispatched. Evidence: no `complete txn` line (a diagnostic after `store.txn` in `complete_workload_deletion::dispatch` printed only for other traces) and no reconcile with `del=true` in the failing trace; the last reconcile of `wd-w` was `del=false stop=false gen=1 allocs=0 actions=1` (a `StartAllocation alloc-wd-w-1`).
2. **Why was no teardown reconcile run?** `workload-lifecycle` on `workload/wd-w` was admitted once (`admit ... at 1700000000s`, reconcile gen=1, `StartAllocation`) and never logged `complete`. During TickComplete the loop admitted only `vm-reclamation node/local` (at +30 s and +60 s, the resync pass). `drain_pending(capacity, &active_targets, ...)` (`overdrive-control-plane/src/lib.rs`, `spawn_convergence_loop`) skips targets in `active_targets`, which is cleared only when the evaluation future completes. No hydrate error was logged (diagnostic on both hydrate calls silent). So the wake and the resync were both submitted-but-blocked, not lost.
3. **Why does the evaluation not complete?** Its action dispatch awaits the `Pending` row write, which the driver parks: `GatedObs::write_alloc_lifecycle` calls `self.gates.place.pass().await` for a `Pending` row. Evidence: `place gate wait alloc=alloc-wd-w-1` printed, `place gate passed` never printed for this trace's final placement. The `place` gate opens only inside the `WlPlace` step (`Gates::owned_by`, `tick()`); TickComplete opens only `complete`.
4. **Why was a placement evaluation admitted outside a `WlPlace` step?** The restart committed (`RestartCommit`), which raises the spec generation and wakes the loop; the loop runs in real time (`submitted()` wake), not only on injected ticks, so the placement began before DeleteCommit and parked at the gate. The model has no state "placement dispatched, row not yet written": `WlPlace` is one atomic action (`row := R_PEND, lp := LP_LANE`). The driver splits it in two (evaluation begins at any step; row lands only at `WlPlace`), and a parked half holds the target's lane.
5. **Why does it not clear?** Production's answer to a delete racing a dispatch is the handler's lane supersession immediately after its commit; the driver also holds that (`DeleteCommit` parks the committed transaction's return until `DeleteSupersede`, and the trace never takes `DeleteSupersede`). The model allows `TickComplete` with `supDue` still true because it has no in-flight dispatch to wait for. Neither gate exists in production.

Root cause: the driver parks a started evaluation at a gate whose owner step is not taken, and the spec lets TickComplete follow without that step; the parked evaluation then blocks its own target. Contributing: the handler return parked by `DeleteCommit` removes the only production mechanism (supersession) that would end or abandon the dispatch.

## Falsified candidates

- Restart's `/generation` interfering with completion: falsified. `reconcile` is never called with a deletion; the completion executor is never reached. (The planner and executor treat `/generation` as a non-lineage sibling and delete it in the same transaction; that path completes in the 3 other traces, `complete txn outcome=Committed`.)
- "Plan never emits completion with a restart pending": falsified for the same reason; `desired.deletion` projects only the head phase, and `restart_pending` is on the non-deleting branch.
- "Reconciler not woken": partly right, wrong cause. The wake and resync fire; they are blocked by the in-flight evaluation, not undelivered.

## Ground the premise: is it production-reachable?

The interleaving (restart commits just before a delete) is reachable. The stall is not. In production the placement's row write has no gate, the evaluation finishes, the delete handler raises supersession right after its commit, any launch not past ensure abandons, and the next evaluation sees Deleting; teardown then waits on Pending/Draining rows and completes (`plan_teardown`). A production stall would need an unbounded await inside the dispatch (ensure or `Vmm::create` with no deadline), which is a separate question: ADR-0334 lets those run to their end and this trace does not exercise it.

## Fix and owner

Owner: acceptance designer (driver), with a note to the quint-modeler.

- Driver (minimal): never let a placement evaluation begin outside `WlPlace`. Hold the evaluation before it takes the target (before hydrate/dispatch), not at the row write; or make `RestartCommit`'s settle drain the loop to quiescence while the `place` gate is open and emit the placement as the model's `WlPlace`. Releasing `place` at TickComplete is wrong: it lands a `Pending` row the model does not have.
- Spec (modeler, only if the driver cannot hold the start cleanly): model the placement as two actions (dispatch begun, row written) with TickComplete disabled while a dispatch is in flight and not superseded. This matches production and removes the abstraction gap; it costs a state variable, so it is a proposal for the user.
- Production: no change.

Detection: the failure was found by the driver's own settle bound. A cheap guard is a driver assertion that no evaluation of the step's target is parked when a step is entered.
