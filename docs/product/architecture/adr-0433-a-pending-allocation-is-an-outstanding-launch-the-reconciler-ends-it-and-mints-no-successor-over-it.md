# ADR-0433: A `Pending` allocation is an outstanding launch: the reconciler ends it and mints no successor over it

## Status

**Accepted 2026-12-30** (decision D8 of `restart-history-across-replacement`; user rulings 4 and 6 of 2026-12-30: `EndLaunch` covers the five write-failure sites that leave a `Pending` row, and its re-emission, with `StopAllocation`'s, is paced by View retry memory).

## Context

A launch writes a `Pending` row before its VMM exists (ADR-0353), and the dispatch that wrote it either ends the row (`Running`, `Failed`, `Terminated`) or returns with the row still `Pending`: the `StartAllocation` and `RestartAllocation` arms have five in-process write-failure sites after `record_pending_launch` that tear down (some fully, some not) and return without ending the row: (1) the `Running` write fails after `driver.start` succeeded; (2) the `Failed` write fails after a `StartRejected` or driver error; (3) the `end_launch_identity_failed` write fails; (4) the `end_launch(.., LaunchSuperseded, ..)` write fails; (5) the restart-arm equivalents of (1) and (2). Boot ends a `Pending` row left by a dead process (ADR-0355), so only a live process with a returned dispatch is unowned.

Today the planner answers a fresh placement for a `Pending` current (a `Pending` row is not a restart candidate) and the scheduler counts only `Running` rows as holding capacity, so a successor ordinal is minted over the `Pending` predecessor, which breaks the property the termination count (ADR-0428) rests on. And no branch ends it: `plan_teardown`, the stop-intent branch and the withdrawn (GC) branch stop only `Running` rows, and the `EndingAllocations` stage requires no `Pending` row, so a stuck `Pending` in a stopped, withdrawn or `Deleting` workload has no owner until the next boot and deletion cannot pass `EndingAllocations`.

The dispatch is awaited inside its evaluation and one evaluation per target runs at a time; a stop, restart or delete ends a launch in flight through its lane signal inside that evaluation. So an evaluation that reads a `Pending` current is never reading a launch in flight (single-node premise, V-7).

## Decision

**A `Pending` allocation row is an outstanding launch whose dispatch ended without a disposition. In every branch, `WorkloadLifecycle` emits `EndLaunch` for it and mints no successor over it; the executor cleans up what the launch held and ends the row `Failed` with a typed reason.**

1. In each of the four branches (`Deleting`, stop intent, withdrawn, run), every in-scope `Pending` row yields one `Action::EndLaunch` naming the allocation per evaluation. In the run branch the check precedes `start_decision`, so it precedes every start gate and the capacity branch; no ordinal is minted. In the three stopping branches it accompanies the `StopAllocation` for `Running` rows. What is owed is decided from the observed rows alone; the View is read and written only by the emission pacing of item 3.
2. The executor attempts every cleanup step that a returned dispatch can leave held (guest-network lease, network, the owning driver's process, its supervision, the mTLS intercept) and reports the first error; only when every step succeeded does it write the row, re-reading the row immediately before the write (a terminal row written meanwhile by another writer stands: nothing is written and exactly one record exists). It writes the end the failed site intended when one was recorded (a superseded launch ends `Terminated` with `LaunchSuperseded`, uncharged; a rejected start or identity failure ends `Failed` with its own cause), else `Failed` with `TransitionReason::LaunchDispositionLost`, through the one write route. Every cleanup step is idempotent, so the executor's cleanup set is correct for each of the five sites above whatever the site already tore down (a step whose resource is already gone is not an error). The row is a termination and its record is written in the same mutation (ADR-0427). A `Failed` end is charged by the restart budget and a persistent failure ends in `BackoffExhausted`; a superseded end is not. It does not release the SVID (`SvidLifecycle` drops it for a non-running allocation), the driver index entry or probe supervision (neither exists before the `Running` write).
3. An error leaves the row `Pending`; the next evaluation re-emits and still mints nothing. A row that is absent or no longer `Pending` makes the action a no-op. Re-emission of `EndLaunch`, and of `StopAllocation`, is paced by View retry memory (user ruling 6, 2026-12-30): the first emission is immediate, a re-emission of the same action (same allocation, same cause) that the planner plans again waits the backoff recomputed from the persisted attempts and last emission time, and the entry is dropped when the action is no longer planned. Every `StopAllocation` and `EndLaunch` the reconciler plans is paced, whichever branch plans it. The planner decides what is owed; the View decides only when to emit again (`.claude/rules/reconcilers.md`). The pinned contract is the feature delta § 3.4a "Cleanup re-emission pacing". Pacing never lets a successor be minted: a held-back `EndLaunch` still mints nothing.
4. `EndLaunch` carries the allocation id only (`StopAllocation` carries no correlation either), and it is an allocation-naming action in the reclaim conflict rule. Boot's `close_lost_launches` is unchanged.

This changes an assumption of `start_decision`: its `launch_in_flight` reading of a `Pending` current at the attachment cap (NothingOwed) no longer applies; the launch's lease is released by `EndLaunch` and frees the slot.

## Alternatives considered

- **The failed-Running-write arm ends the row itself and nothing else changes.** Violates: every termination recorded and `LowerAllocationsEnded`: the second write goes to the store that rejected the first, and other returns are not covered. Build cost: one write in one arm.
- **Withhold the successor over a `Pending` current and add nothing else.** Violates: every termination recorded and liveness: the row is ended only by the next boot, and the node has no operator to reboot it. Build cost: one withheld case.
- **Emit `EndLaunch` in the run branch only.** Violates: liveness and deletion: a stuck `Pending` in a stopped, withdrawn or `Deleting` workload is never ended and `EndingAllocations` is never satisfied. Build cost: lower.
- **Re-dispatch the outstanding launch under the same allocation id.** Violates: every termination recorded and a bounded retry: the launch is never ended, no budget is charged, and a persistent write failure repeats a VMM start and stop every evaluation. Build cost: one planner case.
- **Reuse `StopAllocation` to end it.** Violates: the recorded cause (the row would read as an operator-class stop, not a lost launch).
- **No pacing: re-emit `EndLaunch` (and `StopAllocation`) every evaluation under the runtime's `Immediate` requeue.** Violates: nothing in R1 to R8, but a persistent driver or store failure repeats a full cleanup attempt each evaluation without bound. Not chosen (user ruling 6, 2026-12-30). Pacing only `EndLaunch` and leaving `StopAllocation` as it is would leave the same exposure on the closest peer, so both are paced.

## Consequences

Positive: the replacement fence is a rule of the planner in every branch and does not depend on when a `Pending` row is visible; a lost launch is a recorded, charged termination; deletion passes `EndingAllocations`.

Negative: a new action, four planner emission points, a shim arm, a reason variant and one persisted View field for the pacing (which also paces the existing `StopAllocation`); a `Pending` row waits one evaluation for its end, during which the workload has no successor. The decision rests on the dispatch being awaited inside its evaluation (feature delta V-7, with its single-node premise and a DELIVER re-trace of every return after the `Pending` write).

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4a, Gates G-2); ADR-0353, ADR-0355, ADR-0338, ADR-0427, ADR-0428; `docs/feature/random-allocation-identity/feature-delta.md`.
