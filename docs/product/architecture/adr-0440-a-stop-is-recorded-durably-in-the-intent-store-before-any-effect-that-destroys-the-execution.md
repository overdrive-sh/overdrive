# ADR-0440: A stop is recorded durably in the intent store before any effect that destroys the execution

## Status

**Accepted 2026-12-31** (decision D14 of `restart-history-across-replacement`; the user's rulings R15 and R24 of 2026-12-31). The interface contract, key layout, ports, gate and failure projection are in the feature delta (§ 3.4d, Gate G-6). It carries the end a failing launch site intended (ADR-0433) as well as every destroyer's cause. How long the intent lives is ADR-0445; the commit state and the withdrawal of a probe kill are ADR-0446.

## Context

A stopper destroys an execution and the execution's exit carries no cause. Prior art holds the cause as desired state written before the kill and read by the agent that acts: Kubernetes records `deletionTimestamp` (and, in KEP-3329, the `DisruptionTarget` condition) before any kill; Nomad's server owns `DesiredStatus`; ECS holds `desiredStatus` and `stopCode`. No source records the intended end as an observed-state row written by the component that destroys the instance.

Overdrive has five destroyers: `WorkloadLifecycle` (operator stop, withdrawn, deletion, replacement), `ServiceLifecycle` (the two probe kills), `VmReclamation` (platform reclamation), `EndLaunch` (the cleanup stop of a returned launch) and the two fail-closed launch helpers (shim-internal, no reconciler plans them, failing closed outranks everything). The decider of a probe kill, a reclamation or a helper has no desired-side fact today; the operator causes have one (the stop sentinel, the deletion head, the generation). The cause lives only in process memory and in the reconciler's re-derivation. Every holder of the intent store today holds every write method.

## Decision

**Before any effect that destroys an allocation's execution, the destroyer records a stop intent for the allocation in the intent store. The first recorded intent stands; every destroying effect acts on the standing intent.**

1. The record is one key per allocation under the workload, holding the intended end: either a stop (`Stopped`, with its reason and terminal claim) or a failure (`Failed`, with its reason and detail), and the time it was recorded. The value is a versioned envelope (ADR-0048); the key is a non-lineage sibling of the workload, so deletion's completion removes any that remain with the workload. A fail-closed end's detail carries facts only: the failing stage and the typed error class, never guest- or workload-authored text or material that can embed a secret.
2. The record is one atomic insert-if-absent, preceded by a read so that a re-emission over a standing intent opens no write transaction. It returns the standing intent: the destroyer's own when it inserted, the earlier one when another decider recorded first. A second decider's cause is dropped; the first intent stands.
3. The destroyer is the executor of the action that carries the decision: the `StopAllocation` arm, the `ReclaimAllocation` executor, `EndLaunch` and the two helpers record as their first step. The reclamation executor records `PlatformReclaimed` only when it read the allocation's scope occupied (ADR-0442); over a scope with no live task it destroys no execution and records nothing.
4. Access to the intent is through one-operation ports over the same store: a read-only port, a record port, a commit port (ADR-0446), a clear port and a withdraw port (ADR-0446). Reconcilers hold the read port only; the observer and boot's closer hold read and clear; the destroyers hold read, record, commit and clear; the withdraw executor holds read and withdraw. No reconciler can write an intent.
5. A record that fails stops a reconciler-planned destroyer before it destroys anything: the row stays non-terminal and the planner re-emits on the pacing of ADR-0433 and ADR-0438. A fail-closed helper destroys anyway, because failing closed outranks the record; its end then carries the observed exit without a cause (ADR-0441).
6. A standing key that cannot be decoded refuses: the arm returns before it destroys, hydration refuses the target's evaluation (ADR-0048 § 3, ADR-0086), the observer records the exit with no intent alongside, and nothing replaces or deletes the value. Only storage corruption produces it.
7. A launch site whose end write failed records the end it intended as the allocation's stop intent, through the record port, before it returns its error (sites 2, 3 and 4 and the `Failed` write of site 5; ADR-0433). `EndLaunch` records at every site, over a `Pending` row: when no intent stands, the end it records is the end it will write, `Failed` / `LaunchDispositionLost`; when one stands, it acts on the standing intent. The row it writes carries that intent's end. Boot's `close_lost_launches` destroys nothing, so it records nothing; it reads the allocation's standing intent and writes that end when one stands, else `LaunchLostWithControlPlane`.
8. The controller that dies between the record and the kill leaves the intent standing; `WorkloadLifecycle` owes the destruction of every non-terminal allocation that has one (ADR-0443).

## Alternatives considered

The requirement is that the cause of an allocation's end is the true one (R1) under every interleaving of the stopper's retry and platform reclamation, after a write failure and after a process death, written where prior art writes it.

- **A separate `RecordStopIntent` action, with each reconciler planning the stop only after the intent is read back.** Violates uniformity: the fail-closed helpers, `EndLaunch` and `VmReclamation` do not plan through a reconciler or cannot wait for one, so a second recording path exists beside it; adds an evaluation of latency to every stop and a two-phase planner to three reconcilers.
- **A `Draining` observation row written by the stopper before the kill.** Violates the state layers (observed state asserts a future end), prior art (no source does it), and costs ten reader changes and three reconciler evaluations per stop; the row cannot be cleared once the execution is destroyed.
- **A reconciler's View entry.** Violates single authority: the exit observer and `VmReclamation` cannot read another reconciler's View.
- **Derive the cause from existing desired state only.** Violates R1 for probe kills, reclamation and the helpers, which have no desired-side fact.
- **One slot per workload.** Violates when replicas are implemented (GH #282): a new allocation's intent overwrites the intent of one still running.
- **A process-local index only (ADR-0433's shape).** Violates R1 after a process death: the intended cause is lost and the end becomes `LaunchLostWithControlPlane`; it also holds one fact in two places, with its own removal rules and a hand-off to row retirement.
- **The process-local index kept as a fallback beside the durable record.** Violates `.claude/rules/design.md` § "Design the correct mechanism": a fallback around a fact the design can observe.
- **The full store handle everywhere.** Violates the read-only reach of reconcilers and the observer: any holder could write or delete an intent.

The chosen option has exposures that every option has: a launch site whose observation write and intent write both fail ends `LaunchDispositionLost` (one allocation per coincidence of two store failures); a fail-closed helper whose record or commit fails destroys with no cause (failing closed outranks the record; one allocation per coincidence of an intent-store write failure with an install failure), and an undecodable standing key leaves one allocation undestroyable (storage corruption only). Whether a recorded intent can be withdrawn before the first destroying effect is ADR-0446. Build cost, stated and not weighed: one intent value type and key constructor in core, small ports, one record call in each destroyer and failing launch site, one read in the observer, `WorkloadLifecycle` and `ServiceLifecycle`, and one intent-store write per destroyed allocation.

## Consequences

Positive: the stopper's cause survives the stopper, a process death and a competing ender; backend membership leaves at the intent (Kubernetes `terminating`); the held SVID and the capacity reservation need no change, because the row stays `Running` until the exit is written; no observation row changes meaning; no reconciler holds a write port.

Negative: intent-store writes (each an fsync) precede every destroying effect (the record, and the commit of ADR-0446), so the stop starts later than at HEAD (a benchmark is requested, feature delta § Budgets); a recorder racing deletion's completion can leave one orphan key under a deleted workload, invisible and reclaimed by the next completion of the id.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4d, Gate G-6); ADR-0048, ADR-0086, ADR-0433, ADR-0439, ADR-0441, ADR-0443, ADR-0445, ADR-0446; `.claude/rules/design.md`, `.claude/rules/rust.md`.
