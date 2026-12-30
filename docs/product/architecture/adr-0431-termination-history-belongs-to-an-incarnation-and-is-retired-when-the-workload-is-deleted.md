# ADR-0431: Termination history belongs to an incarnation and is retired when the workload is deleted

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D4 of `restart-history-across-replacement`). It adds no teardown stage and changes the meaning of no existing deletion stage.

## Context

An incarnation is the interval between a workload's declaration and its deletion; the head's incarnation identity names it (ADR-0437). Termination records and placement-refusal records (ADR-0436) carry the identity of the incarnation that wrote them, so a record left behind by a deleted incarnation is invisible to a redeclared one (ADR-0435) but would occupy storage forever. At HEAD no observation row is ever deleted; terminal-alloc-retirement (proposed) states that at `Deleted` the workload holds no allocation row, occurrence or probe row.

`CompleteWorkloadDeletion` is the action that ends a deletion: one intent transaction, led by a requirement that the head is unchanged since it was read, moves the head to `Deleted` and removes the workload's intent. It runs only when no teardown stage remains, that is, after every allocation has ended.

## Decision

**The history of a workload is the history of its current incarnation. It resets when the workload is deleted and redeclared. Deletion's completion deletes every history record of the workload, then advances the head's incarnation identity in the transaction that completes the deletion.**

1. The completion executor, on a head that is `Deleting` (any other phase is a repeated or stale action and answers `Ok`), first deletes every termination record, placement-refusal record and tally cell of the workload at every incarnation, in one idempotent mutation that emits no event; a store error returns the typed error, leaves the head untouched, and the paced re-emission retries. Then it runs the existing completion transaction, which now also sets the head's incarnation to the next identity. There is no history stage: nothing observes the physical presence of records, so a record a peer re-delivers cannot delay, repeat or block completion.
2. The order is fixed. A crash after the delete and before the transaction leaves a `Deleting` head and an empty local history, and the next evaluation re-emits completion. The reverse order would leave a `Deleted` head, for which completion is a no-op, and records that nothing would ever reclaim.
3. Visibility switches at the transaction, not at the delete: records of the finished incarnation carry an earlier identity from that instant, on every node, so a record re-delivered afterwards is invisible. Between the delete and the transaction, one executor run, the local history of a `Deleting` workload is empty; no record of another incarnation is ever visible, and the history being discarded is the history of the incarnation being deleted.
4. Allocations have ended before completion runs, a launch's `Create` write finishes inside its serialised evaluation before the teardown evaluation is admitted, and a `Supersede` write over a retired row writes nothing (ADR-0434), so no write adds a record afterwards. A late write that did would carry the finished identity and be invisible; the next completion of the workload would reclaim it.
5. After redeclare the incarnation starts with no visible records and a count of zero. Deleting a workload discards its history; the history is not kept for audit beyond deletion.
6. Nothing is persisted for this decision beyond the head's identity: a control-plane restart mid-deletion re-emits completion from the head's phase.

## Alternatives considered

- **A teardown stage `RetiringHistory` satisfied by the physical absence of records.** Violates: completion has no guarantee while a peer re-delivers records (the stage is satisfied, a re-delivered record unsatisfies it, retirement repeats), and between retirement and completion a replica that holds a retired record shows it. Build cost: a stage, a deletion-hydration probe per `Deleting` evaluation, a wire literal and its consumers.
- **A stage satisfied by a head fact set before the records are deleted.** Violates: bounded storage on the single-node store when the control plane crashes between the fact and the delete (completion proceeds, the records are never reclaimed). Build cost: a phase payload and a stage.
- **A stage satisfied by a head fact set after the records are deleted.** Violates: nothing completion-ward; it carries the same one-run window as the chosen option plus a phase payload, a stage on the wire and the CLI, and a second head write. Build cost: higher than the chosen option for no property it lacks.
- **Keep records across redeploy (history scoped to the workload id).** Violates: an exact count for the incarnation and the explicit incarnation boundary.
- **Leave the records at deletion and hide them by identity.** Violates: bounded storage (every deleted workload leaves records forever) and the rule that a deleted workload holds no state. (The identity does hide them on read, ADR-0435; the delete reclaims the storage.)
- **Retire a record together with its allocation row.** Violates: survival of retirement, the reason the family exists.
- **Delete by eviction when the next incarnation's records arrive.** Violates: bounded storage for workloads never redeclared.

## Consequences

Positive: deletion leaves no history on the single-node store; redeploy starts clean; no new stage, wire literal, `DeletionFacts` field or deletion-hydration probe; completion's guarantee does not depend on delivery.

Negative: the completion executor gains an observation-store delete and a typed error path; the completion transaction gains the identity advance; the history of a deleted workload is not recoverable; on a replicated store a peer's old copy can re-deliver a record after completion, which is invisible (ADR-0435) and whose reclamation depends on the replicated-deletion mechanism that does not exist; a re-delivered record is reclaimed by the next completion of the same workload id.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0427, ADR-0428, ADR-0434, ADR-0435, ADR-0436, ADR-0437, ADR-0384, ADR-0383; `docs/feature/terminal-alloc-retirement/feature-delta.md`.
