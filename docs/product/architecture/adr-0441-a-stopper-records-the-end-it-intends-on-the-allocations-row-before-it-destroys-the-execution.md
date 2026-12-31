# ADR-0441: A stopper records the end it intends on the allocation's row before it destroys the execution

## Status

**Proposed** (decision D15 of `restart-history-across-replacement`, awaiting the user's ruling). The interface contract, gate and failure projection are in the feature delta (§ 3.4e, Gate G-6). It completes ADR-0439 (the stopper writes the end) and ADR-0440 (reclamation ends a row whose execution is gone) so that the recorded cause is the stopper's under every interleaving and after a process death.

## Context

A stopper of an active VM allocation (`StopAllocation` for every cause, the two fail-closed launch helpers) destroys the execution with `Driver::stop` and only then writes the allocation's end. The execution cannot be recovered, and the stopper's cause lives in process memory and in the reconciler's re-derivation from intent and rows. Two things can end the row after the stop: the stopper's retry, and `VmReclamation` once the supervision claim is absent (ADR-0440). The claim is process-local (`VmDriver.live`), so a process death clears it, and boot's reclamation drive runs before the reconcilers' first evaluation. With no durable record of the cause, whichever ender lands first decides it, and `VmReclamation`'s cause is `PlatformReclaimed`: a recorded wrong cause, which R1 forbids. A race resolved by "the first write wins" is a design that records the wrong cause on some interleavings.

Two further defects sit in the same window. The stop arm releases its supervision claim when its row read or write fails, which hands the allocation to reclamation while the stopper still owes the write. And a stop whose retry is no longer planned (intent changed after the stop landed on the VM) leaves a `Running` row with no execution that no reconciler re-emits.

## Decision

**Before a stopper destroys the execution of an active VM allocation it records the end it intends on the allocation's row, and every ender writes that recorded end.**

1. The record is the allocation's row in state `Draining`, carrying the end's reason, detail and terminal claim. It is written before `Driver::stop`. The first recorded end stands: a stopper that finds a `Draining` row keeps the recorded end and does not replace it. A natural exit that lands first is the allocation's first end and stands (ADR-0439).
2. A `Draining` row is an end in flight. Its end state is a function of the recorded reason (a stop reason ends `Terminated`, a failure reason ends `Failed`). Backend membership, which renders only `Running` rows, leaves at the record: `ServiceLifecycle` removes the allocation from the backend row and plans no stop over it. The held SVID stays until the terminal row, because the execution still runs during the stop and its handshakes read the held material. No planner starts or restarts over the row, and no stream announces a verdict for it: a `terminal` claim projects to a verdict only from a terminal row or event.
3. Every ender writes the recorded end: the stop arm completing a `Draining` row, and the `VmReclamation` executor for the host-surface reclamation of a `Draining` row (ADR-0440). Which of them lands first does not change the cause. Each write is stamped one above the row it read, so it is accepted only if no write landed since, and `Ok(None)` is never read as written; the stop arm writes the end only after `kill_scope` returned `Ok` for the allocation's scope (feature delta § 3.4e).
4. `WorkloadLifecycle` owns the owed completion of every `Draining` row: it emits `StopAllocation` in every intent and phase, paced by its `cleanup_emissions` retry memory (G-3), whatever the workload's intent has since become. The end is owed because the execution was destroyed, not because the stop is still wanted.
5. The stopper holds the allocation's supervision claim from `Driver::stop` until its own end write has landed or the row is found terminal; no row read or write error releases it. Reclamation therefore never preempts a stopper's cleanup in process, and the re-emission in item 4 guarantees the retry that the retained claim waits for.
6. A stop arm whose recording write fails does not call `Driver::stop`: nothing is destroyed, the row stays `Running` and the stop is re-emitted. A fail-closed helper stops regardless, because failing closed outranks the record. When its recording write failed it holds its intended end in the shim's intended-end index (ADR-0433), which the `VmReclamation` executor consumes.

## Alternatives considered

The requirement is that the recorded cause of an allocation's end is the true one (R1) whichever ender lands first, after a write failure and after a process death, with the stopper's cleanup never preempted and no end stranded.

- **The stopper keeps the claim until its terminal write lands, with no durable record.** Violates: R1 after a process death (the claim is process-local, boot's drive runs first, the cause is `PlatformReclaimed`); a retry no longer planned strands the retained claim and the row with no ender.
- **Reclamation yields to any stopper a reconciler would still owe.** Violates: single authority, because `VmReclamation` would read other reconcilers' decisions; and it does not reach the fail-closed helpers.
- **Write the terminal row before `Driver::stop`.** Violates: cleanup-first (ADR-0439): the row is terminal before the stopper's cleanup converged, so a successor can start while the execution and its network lease still exist.
- **Carry the cause in a new row field on `Running` rows.** Violates: none of R1, and changes the `AllocStatusRow` layout and its archive envelope for a fact that `Draining` already expresses; `Draining` has no writer today, so no existing row changes meaning.
- **Gate the fail-closed helpers' stop on the record.** Violates: fail-closed: an allocation whose interception failed would keep running while the store is down.
- **Accept the wrong cause as a bounded exposure.** Violates: R1.

The chosen option violates none except the one residual stated below. Build cost, stated and not weighed: one extra durable write per stop (one allocation-row write, once per allocation lifetime, on a lifecycle path), a `Draining` writer and its planner rules, one precedence rule in the reclamation executor, one classification of reasons to end states.

## Consequences

Positive: a stopped or failed-closed allocation's one end carries the stopper's cause under every interleaving of the stopper's retry and reclamation, after a store write failure and after a process death; the stopper's cleanup is never preempted in process; no end depends on a stop still being wanted; the restart budget charges a fail-closed `Failed` end as the helper intended, never as a platform reclaim.

Negative: **residual, stated.** A fail-closed helper whose recording write failed, whose end write also failed, and whose process then died before the store recovered ends under `PlatformReclaimed` with `detail` stating that no execution was found. No durable surface was writable when the cause existed, and the helper may not delay its stop on the store, so the cause survived only in process memory. It is bounded to one allocation per such coincidence. The extra write adds one store write to every stop. A `Draining` row now has a writer, so the code that reads `Draining` (the restartable-state predicate, the start rules, the CLI and API renderers) is re-traced.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4e, Gate G-6); ADR-0266, ADR-0427, ADR-0433, ADR-0439, ADR-0440; `.claude/rules/design.md`, `.claude/rules/reconcilers.md`.
