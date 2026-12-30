# ADR-0439: A stop's terminal row is written by the stopper, and the exit observer writes nothing for an intentional stop

## Status

**Accepted (2026-12-30)** (decision D13 of `restart-history-across-replacement`, user ruling option (a)). The interface contract, failure projection and dependents are in the feature delta (§ 3.4c). It refines the first-terminal-write rule of ADR-0427 for allocations that a stopper ends.

## Context

ADR-0427 records an allocation's termination from its first terminal write, immutably. A stopper (`StopAllocation` for an operator stop, a liveness or startup probe kill, a replacement or a system stop; platform reclamation; the fail-closed launch helpers; `EndLaunch`'s cleanup) calls `Driver::stop` and then writes its own terminal row carrying its own cause. The driver port requires `Driver::stop` to set the allocation's `intentional_stop` flag before it signals, and the driver's exit event then carries `intentional_stop: true`. The exit observer classifies that event `Terminated` / `Stopped { by: Operator }` with no terminal claim, whoever stopped, and writes it over the prior row. That write can precede the stopper's cleanup and row write, so it is the first terminal write: the record captures `Operator` for a probe kill or a replacement, the stopper's later write is terminal-to-terminal and leaves the record unchanged, and a rejected re-stamp leaves the `Operator` row standing. It also writes a terminal row before the stopper's cleanup has converged, which the stop arm's cleanup-first protocol forbids.

At HEAD the production `VmDriver` emits no exit event for a stop and sets `intentional_stop` false in its only event; `SimDriver` and any driver that honours the port contract emit the event. The seeded simulation therefore records a different first cause than production, and a driver honouring the contract would reproduce the defect in production.

## Decision

**The stopper writes the end of the allocation it stops, and the exit observer writes no row for an exit event that carries `intentional_stop`.**

1. For an event with `intentional_stop: true` the observer returns without a row, an occurrence or a lifecycle event, as it does for an absent or finished prior.
2. A natural exit (`intentional_stop: false`) is unchanged. A natural exit that lands before the stopper's write is the allocation's first end and its one record.
3. `ExitEvent.intentional_stop` keeps its name, type and ordering rule; no public API is added. The documented meaning becomes "this exit is the end of a stop the stopper owns".
4. If the process dies between `Driver::stop` and the stopper's write, the row stays `Running` with no VMM and the next boot's reclamation drive ends it with the platform-reclamation cause: one record with a cause that is true for what the new process observed. The exposure is one stop's duration and one termination's cause per process death in that window.

## Alternatives considered

Each lists the requirements it violates; the requirement is that the record and the row carry the true stop cause whichever of the stopper and the exit event arrives first, with the terminal row written only after cleanup converged.

- **The stop arm records its intended terminal in a shim-local index before `Driver::stop`, and the exit observer's intentional-stop write reads it.** Violates: cleanup-first (the observer still writes a terminal row before cleanup converged), and one writer per end (two writers still race, with a cross-task index to keep consistent). The same process-death exposure as the chosen option. Build cost: an index, a handle shared between the shim and the observer, tests for both orders.
- **Carry the cause through the driver port (`Driver::stop` takes the cause, the exit event returns it).** Violates: cleanup-first, as above. Build cost: a signature change on a core port and every driver.
- **The observer defers to the stop arm only for `StopAllocation`.** Violates: every other stopper (`reclaim_guest_network`, the fail-closed helpers, the restart cleanup, `EndLaunch`) keeps the defect.
- **Write the record from the stop arm only.** Violates: ADR-0427's rule that every terminal write passes through the one route and no writer ends an allocation without recording it.
- **Remove `intentional_stop` from the event and have the driver emit nothing for a stop (what `VmDriver` does).** Violates: a future driver whose watcher cannot be silenced would write `Failed` over the stopper's cause. Build cost: removing a public field of a core port struct.

The chosen option violates none. Build cost, stated and not weighed: deleting one classification arm and its tests, and rewriting the contract text.

## Consequences

Positive: the cause of a stop is the stopper's own on every path; the terminal row follows converged cleanup; production, the seeded simulation and the port contract agree; the observer has one fewer write path.

Negative: a process death after `Driver::stop` and before the stopper's write records the platform-reclamation cause for that termination (bounded as above). The observer's intentional-stop tests are rewritten.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4c); ADR-0427, ADR-0433, ADR-0438; `.claude/rules/design.md`.
