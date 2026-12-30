# ADR-0439: A stop's terminal row is written by the stopper, and the exit observer has no effect for an intentional stop

## Status

**Accepted (2026-12-30)** (decision D13 of `restart-history-across-replacement`, user ruling option (a)), with the corrections of the revision under review (the observer's full effect set, the stop arm's rule over a terminal row, the process-death projection) **Proposed** until the user rules on them. The interface contract, failure projection and dependents are in the feature delta (§ 3.4c). It refines the first-terminal-write rule of ADR-0427 for allocations that a stopper ends.

## Context

ADR-0427 records an allocation's termination from its first terminal write, immutably. A stopper (`StopAllocation` for an operator stop, a liveness or startup probe kill, a replacement or a system stop; the fail-closed launch helpers; `EndLaunch`'s cleanup) calls `Driver::stop` and then writes its own terminal row carrying its own cause. The driver port requires `Driver::stop` to set the allocation's `intentional_stop` flag before it signals, and the driver's exit event then carries `intentional_stop: true`. The exit observer classifies that event `Terminated` / `Stopped { by: Operator }` with no terminal claim, whoever stopped, and writes it over the prior row. That write can precede the stopper's cleanup and row write, so it is the first terminal write: the record captures `Operator` for a probe kill or a replacement and the stopper's own cause is lost. The observer also runs, for every consumed event, `Driver::on_alloc_terminal` before its row write and `release_supervision` after it. For a stop those two effects run before the stopper's cleanup and row write: the first ends probe supervision ahead of ADR-0266's order (effects, row write, hook), and the second releases the VM supervision claim that keeps `VmReclamation` from authorising a reclaim of an allocation whose stopper is still working.

At HEAD the production `VmDriver` emits no exit event for a stop and sets `intentional_stop` false in its only event; `SimDriver` and any driver that honours the port contract emit the event. The seeded simulation therefore differs from production, and a driver honouring the contract would reproduce the defect in production.

A second defect sits in the stop arm: when a natural exit lands first (row `Failed`, record `Failed`), the arm overwrites the row with `Terminated` / `Stopped { by: stopper }`, so the row and the record disagree and the crash disappears from the row.

## Decision

**The stopper writes the end of the allocation it stops. The exit observer has no effect for an exit event that carries `intentional_stop`.**

1. For an event with `intentional_stop: true` the observer consumes it and does nothing else: no `on_alloc_terminal`, no row, no occurrence, no lifecycle event, no `release_supervision`. Each of those effects belongs to the stopper, which performs them after its own row write.
2. A natural exit (`intentional_stop: false`) is unchanged. A natural exit that lands before the stopper's write is the allocation's first end and its one record.
3. The stop arm leaves a terminal row it finds standing: it runs its cleanup and its hook and release calls, and writes no row over a terminal prior. The row and the record then name the same end.
4. `ExitEvent.intentional_stop` keeps its name, type and ordering rule; no public API is added. The documented meaning becomes "this exit is the end of a stop the stopper owns".
5. An allocation whose stopper stopped it and did not write its end carries the end the stopper recorded on the row before it stopped (ADR-0441). The stopper's re-emission and `VmReclamation` (ADR-0440) both write that recorded end, so the cause is the stopper's whichever of them lands first, after a row write failure and after a process death. The stopper holds the allocation's supervision claim from `Driver::stop` until its own end write has landed or the row is found terminal, so the stopper's cleanup is never preempted in process.
6. Exposure, stated: a real crash whose event the driver reads after `Driver::stop` set the flag is classified as the stop. The operating system cannot tell a crash from the signal it just received, so the allocation's one end carries the stopper's cause. It is bounded by one stop's duration per stopped allocation and is the behaviour of HEAD.

## Alternatives considered

Each lists the requirements it violates; the requirement is that the record and the row carry the true stop cause whichever of the stopper and the exit event arrives first, with the terminal row written only after cleanup converged and the hook after the row.

- **The stop arm records its intended terminal in a shim-local index before `Driver::stop`, and the exit observer's intentional-stop write reads it.** Violates: cleanup-first (the observer still writes a terminal row before cleanup converged), and one writer per end (two writers still race, with a cross-task index to keep consistent). Build cost: an index, a handle shared between the shim and the observer, tests for both orders.
- **Carry the cause through the driver port (`Driver::stop` takes the cause, the exit event returns it).** Violates: cleanup-first, as above. Build cost: a signature change on a core port and every driver.
- **The observer defers to the stop arm only for `StopAllocation`.** Violates: every other stopper keeps the defect.
- **The observer writes no row for an intentional stop but still fires the hook and the release.** Violates: the hook order of ADR-0266 and the supervision claim that gates reclamation, both before the stopper's cleanup has converged.
- **Write the record from the stop arm only.** Violates: ADR-0427's rule that every terminal write passes through the one route.
- **Remove `intentional_stop` from the event and have the driver emit nothing for a stop.** Evaluated in the feature delta as a separate decision request (the field's single reader, the one producer that emits it).
- **The stop arm writes its claim over a standing natural-exit row.** Violates: the row and the record agree on the allocation's end, and the crash stays visible on the row.

The chosen option violates none. Build cost, stated and not weighed: deleting one classification arm and its tests, moving two calls under a guard, narrowing one write condition, rewriting the contract text.

## Consequences

Positive: the cause of a stop is the stopper's own on every path; the terminal row follows converged cleanup; the hook follows the row; the claim a stopper holds is released by the stopper; production, the seeded simulation and the port contract agree; the observer has one fewer write path; the row and the record never disagree about a standing end.

Negative: a crash coinciding with a stop is recorded as the stop (item 6). A natural exit that beat an operator stop leaves the `Failed` row standing, so the operator-stop veto (an operator-stopped row blocks a re-submit's fresh start) does not apply to that allocation: the veto reads who ended the allocation, and the crash ended it. The observer's intentional-stop tests are rewritten.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4c, § 3.4d); ADR-0427, ADR-0433, ADR-0438, ADR-0440, ADR-0441; `.claude/rules/design.md`.
