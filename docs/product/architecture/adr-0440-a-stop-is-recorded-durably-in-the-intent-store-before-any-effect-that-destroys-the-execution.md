# ADR-0440: A stop is recorded durably in the intent store before any effect that destroys the execution

## Status

**Proposed** (decision D14 of `restart-history-across-replacement`, awaiting the user's ruling). The interface contract, key layout, gate and failure projection are in the feature delta (§ 3.4d, Gate G-6). It extends ADR-0433's intended-end index to every destroyer.

## Context

A stopper destroys an execution and the execution's exit carries no cause. Prior art holds the cause as desired state written before the kill and read by the agent that acts: Kubernetes records `deletionTimestamp` (and, in KEP-3329, the `DisruptionTarget` condition) before any kill; Nomad's server owns `DesiredStatus`; ECS holds `desiredStatus` and `stopCode`. No source records the intended end as an observed-state row written by the component that destroys the instance. A source that writes a cause and then fails to act (KEP-3329) clears it after a timeout, because a pod without `deletionTimestamp` is still a running pod.

Overdrive has five destroyers: `WorkloadLifecycle` (operator stop, withdrawn, deletion, replacement), `ServiceLifecycle` (the two probe kills), `VmReclamation` (platform reclamation), `EndLaunch` (the cleanup stop of a returned launch) and the two fail-closed launch helpers (shim-internal, no reconciler plans them, failing closed outranks everything). The decider of a probe kill, a reclamation or a helper has no desired-side fact today; the operator causes have one (the stop sentinel, the deletion head, the generation). The cause lives only in process memory and in the reconciler's re-derivation.

## Decision

**Before any effect that destroys an allocation's execution, the destroyer records a stop intent for the allocation in the intent store. The first recorded intent stands; it is never superseded or cleared; every destroying effect acts on the standing intent.**

1. The record is one key per allocation under the workload (`workloads/<workload>/stopping/<allocation>`), holding the intended end: either a stop (`Stopped`, with its reason and terminal claim) or a failure (`Failed`, with its reason and detail), and the time it was recorded. The value is a versioned envelope (ADR-0048); the key is a non-lineage sibling of the workload, so deletion's completion removes it with the workload.
2. The record is one atomic insert-if-absent. It returns the standing intent: the destroyer's own when it inserted, the earlier one when another decider recorded first. A second decider's cause is dropped; the first intent stands.
3. The destroyer is the executor of the action that carries the decision: the `StopAllocation` arm, the `ReclaimAllocation` executor, `EndLaunch` and the two helpers record as their first step. The destroying code takes the standing intent as an argument, obtainable only from the record or read functions, so a destroying effect without a standing intent does not compile. The one exception is the leftover cleanup of an execution that is already gone: the `ReclaimAllocation` executor records `PlatformReclaimed` only when it read the allocation's scope occupied (ADR-0442); over a scope with no live task it destroys no execution and records nothing, and its cleanup takes the witness that read returns instead of an intent.
4. A record that fails stops a reconciler-planned destroyer before it destroys anything: the row stays non-terminal and the planner re-emits on the pacing of ADR-0433 and ADR-0438. A fail-closed helper destroys anyway, because failing closed outranks the record; its end then carries the observed exit without a cause (ADR-0441).
5. Lifetime. The intent is a commitment to destroy that one execution (allocation ids are never reused), so it is not cleared. It is read until the allocation's termination record is written, removed with the workload at deletion's completion, and removed by terminal-alloc-retirement with the allocation row it names. Between them it is storage in the class of the allocation rows themselves.
   `EndLaunch` records at every site, over a `Pending` row: the end it records is the end it writes (the intended-end index's cause, else `Failed` / `LaunchDispositionLost`), and the row it writes carries that intent. Boot's `close_lost_launches` destroys nothing, so it records nothing; it reads the allocation's standing intent and carries it on the `LaunchLostWithControlPlane` row it writes.
6. The controller that dies between the record and the kill leaves the intent standing; `WorkloadLifecycle` owes the destruction of every non-terminal allocation that has one (ADR-0443). Nothing clears an intent, so nothing needs a reaper.

## Alternatives considered

The requirement is that the cause of an allocation's end is the true one (R1) under every interleaving of the stopper's retry and platform reclamation, after a write failure and after a process death, written where prior art writes it.

- **A separate `RecordStopIntent` action, with each reconciler planning the stop only after the intent is read back.** Violates uniformity: the fail-closed helpers, `EndLaunch` and `VmReclamation` do not plan through a reconciler or cannot wait for one, so a second recording path exists beside it; adds an evaluation of latency to every stop and a two-phase planner to three reconcilers. Build cost, stated and not weighed.
- **A `Draining` observation row written by the stopper before the kill (the earlier D15).** Violates the state layers (observed state asserts a future end), prior art (no source does it), and costs ten reader changes and three reconciler evaluations per stop; the row cannot be cleared once the execution is destroyed.
- **A reconciler's View entry.** Violates single authority: the exit observer and `VmReclamation` cannot read another reconciler's View.
- **Derive the cause from existing desired state only.** Violates R1 for probe kills, reclamation and the helpers, which have no desired-side fact.
- **One slot per workload.** Violates when replicas are implemented (GH #282): a new allocation's intent overwrites the intent of one still running.
- **A process-local index only (ADR-0433's shape).** Violates R1 after a process death.

The chosen option violates none on the single-node store. Build cost, stated and not weighed: one intent value type and key constructor in core, one record function used by five executors, one read in the observer, `WorkloadLifecycle` and `ServiceLifecycle`, and one intent-store write per destroyed allocation.

## Consequences

Positive: the stopper's cause survives the stopper, a process death and a competing ender; backend membership leaves at the intent (Kubernetes `terminating`); the held SVID and the capacity reservation need no change, because the row stays `Running` until the exit is written; no observation row changes meaning.

Negative: a recorded stop is irreversible, so a probe that recovers between the record and the kill still loses its execution (the successor is minted as for any kill); one intent-store write (one fsync) precedes every destroying effect; stop intents accumulate per stopped allocation until the workload is deleted or terminal-alloc-retirement removes the row (its hand-off, § Interaction of the feature delta); a recorder racing deletion's completion can leave one orphan key under a deleted workload, invisible and reclaimed by the next completion of the id.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4d, Gate G-6); ADR-0048, ADR-0433, ADR-0439, ADR-0441, ADR-0443; `.claude/rules/design.md`, `.claude/rules/rust.md`.
