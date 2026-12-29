# ADR-0431: Termination history belongs to an incarnation and is retired when the workload is deleted

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D4 of `restart-history-across-replacement`). It adds one teardown stage; it does not change the meaning of any existing deletion stage.

## Context

An incarnation is the interval between a workload's declaration and its deletion; the head's allocation floor identifies it (ADR-0384; no incarnation id exists). The count is derived relative to the incarnation's first ordinal (ADR-0428). Termination records and placement-refusal records (ADR-0436) are keyed by workload and ordinal, so a record left behind by a deleted incarnation is invisible to a redeclared one (ADR-0435) but would occupy storage forever. At HEAD no observation row is ever deleted; terminal-alloc-retirement (proposed) states that at `Deleted` the workload holds no allocation row, occurrence or probe row.

## Decision

**The history of a workload is the history of its current incarnation. It resets when the workload is deleted and redeclared, and its records are retired by workload deletion before it completes.**

1. A new teardown stage `RetiringHistory` (wire literal `retiring_history`) follows the existing stages in declaration order. It is satisfied when `EndingAllocations` is satisfied and the workload holds no termination record, placement-refusal record or tally cell at any ordinal. Until then `plan_teardown` emits one retire action naming the workload as soon as `EndingAllocations` is satisfied; the store deletes every record of both families and every tally cell of the workload in one mutation; the action is idempotent.
2. `CompleteWorkloadDeletion` is emitted only when no stage remains, including this one. Allocations have ended before the stage runs, a launch's `Create` write finishes inside its serialised evaluation before the teardown evaluation is admitted, and a `Supersede` write over a retired row writes nothing (ADR-0434), so no write can add a record afterwards.
3. After redeclare the incarnation starts with no visible records and a count of zero. Deleting a workload discards its history; the history is not kept for audit beyond deletion.
4. Stage state is not persisted: it is re-decided from observation each tick, so a control-plane restart mid-deletion resumes correctly. The deletion hydration reads the held fact only for a `Deleting` head.

## Alternatives considered

- **Keep records across redeploy (history scoped to the workload id).** Violates: an exact count for the incarnation and the explicit incarnation boundary the platform already defines.
- **Leave the records at deletion and hide them on read by the floor.** Violates: bounded storage (every deleted workload leaves records forever) and the rule that a deleted workload holds no state. Build cost: none. (The floor does hide them on read, ADR-0435; the stage reclaims the storage.)
- **Retire a record together with its allocation row.** Violates: survival of retirement, the reason the family exists.
- **Delete by eviction when the next incarnation's records arrive.** Violates: bounded storage for workloads never redeclared.
- **One stage per family.** Violates nothing, but adds an observable stage on the wire and in the CLI for no distinct ordering; both families share one prerequisite and one retirement mutation.

## Consequences

Positive: deletion leaves no history; redeploy starts clean; one idempotent action and one stage.

Negative: the wire enum `TeardownStage` gains a fifth literal (OpenAPI regeneration, pinned tests, `workload-deletion` Quint spec and driver); deletion hydration gains a store probe; if terminal-alloc-retirement lands first, its retiring stage and this one are two adjacent stages and the later feature adapts the order; the history of a deleted workload is not recoverable; on a replicated store a peer's old copy can re-deliver a record after retirement, which is invisible (ADR-0435) and whose reclamation depends on the replicated-deletion mechanism that does not exist.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0427, ADR-0428, ADR-0434, ADR-0435, ADR-0436, ADR-0384, ADR-0383; `docs/feature/terminal-alloc-retirement/feature-delta.md`.
