# ADR-0439: An exit is recorded faithfully by one writer, and no exit is suppressed because a stop was requested

## Status

**Proposed** (decision D13 of `restart-history-across-replacement`, awaiting the user's ruling). The interface contract, gate and failure projection are in the feature delta (§ 3.4c, Gate G-5). It refines the first-terminal-write rule of ADR-0427 for allocations that a stopper ends, and supersedes the clause of ADR-0103 under which the VM exit watcher emits no `ExitEvent` for a stop.

## Context

An execution's exit is an observed fact. The cause of a stop is a different fact, held by the controller that decided the stop. Every orchestrator reviewed records the first as it happened and keeps the second beside it: containerd's exit handler records every `TaskExit` and keeps the first, with no stop-versus-natural distinction; the kubelet's relist emits one `ContainerDied` for both; systemd records the exit's code and status, keeps the first failure, and uses a pending stop only to cancel the restart (`docs/research/orchestration/termination-attribution-and-stop-ownership-comprehensive-research.md`, Q1, Q8). No runtime event reviewed carries an intent flag.

At HEAD the driver port requires `Driver::stop` to set `intentional_stop` before it signals, and the exit observer classifies an event that carries it `Terminated` / `Stopped { by: Operator }` regardless of who stopped. The production `VmDriver` does not emit the event for a stop at all (the watcher returns when `stop` has claimed the entry), and `SimDriver` does. The seeded simulation and production therefore record different first causes, and a crash that lands during a stop is classified as the stop or never observed.

## Decision

**Every exit of a supervised execution is reported as exactly one `ExitEvent` and recorded by the exit observer, first exit wins, with the observed facts. No exit is suppressed, delayed or reclassified because a stop was requested.**

1. `ExitEvent.intentional_stop` is deleted. The `Driver` port requires one event per supervised execution exit, including an exit that a `Driver::stop` causes, carrying the exit code or signal, the stderr tail where the driver has one, and the OOM facts where it has them. The VM driver emits the event for a stop when the exit is observed (the VMM is reaped); a late reap after a stop that could not reap in its bound emits it then.
2. The observer writes the terminal row of an exit over any prior row that is not terminal, stamped exactly one above the row it read. A write that does not land (`Ok(None)`) is re-read: a terminal row stands (the first exit won), a non-terminal row is retried within the observer's bounded retry. The observer holds no branch that skips an event. For every event, a stop's included, it runs one order: `Driver::on_alloc_terminal` first (the event is the observation that the execution has ended, and the hook is row-independent and idempotent, ADR-0255), then the row write, then `release_supervision`, whatever the write's outcome. The write's bound is four attempts on store errors (50, 100, 200 ms back-off) and three lost races; when it is exhausted the observer writes no row, broadcasts the degraded event and releases the claim, and the row, `Running` with no host surface and a free claim, is ended `Failed` / `ExecutionLost` by ADR-0442. The exit's own facts are not recorded for that allocation (stated exposure: one allocation per write that fails past the bound; its termination is recorded and counted with the cause unknown).
3. What the row carries for an exit that a recorded stop intent may explain is decided by one pure function over the observed exit and the standing stop intent (ADR-0441). The observer reads the intent through the intent store.
4. Nothing else writes a terminal row for an execution that a watcher supervises. The stop arm writes no row (ADR-0443).

## Alternatives considered

The requirement is that every termination of an allocation is observable and none is hidden or reclassified (R1), with one writer per end and the row and record naming the same end.

- **The observer has no effect for an exit that carries `intentional_stop`; the stopper writes the end (the earlier D13, ADR-0439 as proposed before this decision).** Violates R1: a crash that lands during a stop, or a guest that exits nonzero on the stop's own signal, is recorded as the stop and the crash is invisible; the flag is a driver-set claim, not an observed fact, and no source reviewed has one. Violates one writer per end (the stop arm and the observer both write). Needs a compliance test for every driver and a supervision-claim rule to stop the observer's release from preempting the stopper.
- **Keep the flag and have the observer write both the stop and the crash.** Violates: a mis-set flag hides a crash; the flag remains the only discriminator and nothing observed backs it.
- **Fire the hook after the row write (ADR-0266's order for the stop arm).** Violates R1 on an exhausted write: the supervisor stays registered over a reaped execution, its probe rows fail, and a probe kill planned over it records a stop intent for an execution that already ended. ADR-0266's reason (probe rows as the stop's retry trigger) no longer holds: a stop's completion is level-driven from the row and the intent (ADR-0443).
- **Retain the event after an exhausted write and retry until the row is durable, holding the claim.** Keeps the exit's facts through a store outage that outlives the bound; violates the bound every piece of in-flight work carries (`.claude/rules/reconcilers.md`, superseded in-flight work) and makes ADR-0442's rule wait on a store that is failing for every writer. Neither option keeps the facts across a process death. Awaiting the user's ruling (feature delta, Q4); this ADR states the bounded option.
- **Record two facts per allocation (an exit record and a stop record).** Violates D1 (one immutable record per ended allocation) and doubles the history readers.

The chosen option violates none on the single-node store. Build cost, stated and not weighed: delete one field, one classification arm and its tests; the VM driver emits the stop's event; the observer gains an intent-store handle (about eight construction sites); `SimDriver` emits and scripts the stop's exit facts.

## Consequences

Positive: a stop and a natural exit are recorded by the same code path; a crash during a stop is a recorded crash; production, the seeded simulation and the port contract agree; the observer's hook, row and release order is one order for every exit.

Negative: ADR-0103's clause that the watcher emits no event for a stop is superseded (dated note on ADR-0103); every driver double is touched; the exit observer reads the intent store.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4c, Gate G-5); ADR-0103, ADR-0427, ADR-0440, ADR-0441, ADR-0443; `docs/research/orchestration/termination-attribution-and-stop-ownership-comprehensive-research.md`.
