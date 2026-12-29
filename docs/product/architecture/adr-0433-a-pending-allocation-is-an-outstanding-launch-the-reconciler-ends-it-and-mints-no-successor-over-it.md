# ADR-0433: A `Pending` allocation is an outstanding launch: the reconciler ends it and mints no successor over it

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D8 of `restart-history-across-replacement`).

## Context

A launch writes a `Pending` row before its VMM exists (ADR-0353), and the dispatch that wrote it either ends the row (`Running`, `Failed`) or returns an error. The `StartAllocation` arm can return an error after the `Pending` write: the driver started, the `Running` write failed with an observation-store error, and the arm tore the VMM down and returned `Err` with the row still `Pending`. Other `?` returns after the `Pending` write leave the same state. Boot ends a `Pending` row left by a dead process (ADR-0355), so only a live process with a returned dispatch is unowned.

The planner answers a fresh placement for a `Pending` current (a `Pending` row is not a restart candidate) and the scheduler counts only `Running` rows as holding capacity, so a successor ordinal is minted over the `Pending` predecessor. That breaks the property the termination count (ADR-0428) and the one-live-allocation rule rest on, and the predecessor's end is never recorded until a boot.

The dispatch is awaited inside its evaluation and evaluations of one target are serialised, so an evaluation that reads a `Pending` current is never reading a launch in flight.

## Decision

**A `Pending` current allocation is a launch whose dispatch ended without a disposition. `WorkloadLifecycle` mints no successor over it and emits `EndLaunch` for it; the executor cleans up what the launch held and ends the row `Failed` with a typed reason.**

1. While the current allocation row is `Pending`, `reconcile` mints no ordinal and emits `Action::EndLaunch` naming the allocation, once per evaluation. It consults no View state.
2. The executor releases what the launch held (lease, network, driver supervision) before it writes, as the stop arm does, then writes the row `Failed` with `TransitionReason::LaunchDispositionLost` through the one write route. The row is a termination and its record is written in the same mutation (ADR-0427). It is `Failed`, so the restart budget charges it and a persistent failure ends in `BackoffExhausted`.
3. A write error leaves the row `Pending`; the next evaluation re-emits and still mints nothing. A row retired in the meantime makes the write a no-op (ADR-0434).
4. Boot's `close_lost_launches` is unchanged and owns a `Pending` row left by a dead process.

## Alternatives considered

- **The failed-Running-write arm ends the row itself and nothing else changes.** Violates: every termination recorded and `LowerAllocationsEnded`: the second write goes to the store that rejected the first, and if it fails too the row stays `Pending` and a successor is minted over it; the other `?` returns are not covered. Build cost: one write in one arm.
- **Withhold the successor over a `Pending` current and add nothing else.** Violates: every termination recorded and liveness: the row is ended only by the next boot, so the workload has no successor until then and the node has no operator to reboot it. Build cost: one withheld case.
- **Re-dispatch the outstanding launch under the same allocation id.** Violates: every termination recorded and a bounded retry: the launch is never ended, so no budget is charged and a persistent write failure repeats a VMM start and stop every evaluation. Build cost: one planner case.
- **Reuse `StopAllocation` to end it.** Violates: the recorded cause (the row would read as an operator-class stop, not a lost launch). Build cost: no new action.

## Consequences

Positive: the replacement fence is a rule of the planner and does not depend on when a `Pending` row is visible; one allocation per workload at a time holds without the dispatch being infallible; a lost launch is a recorded, charged termination.

Negative: a new action, a planner case, a shim arm and a reason variant; a `Pending` row waits one evaluation for its end, during which the workload has no successor. The decision rests on the dispatch being awaited inside its evaluation (feature delta V-7).

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4a, Gate G-2); ADR-0353, ADR-0355, ADR-0338, ADR-0427, ADR-0428, ADR-0434; `docs/feature/random-allocation-identity/feature-delta.md`.
