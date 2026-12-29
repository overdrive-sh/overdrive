# ADR-0431: Termination history belongs to an incarnation and is retired when the workload is deleted

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D4 of `restart-history-across-replacement`). It adds one teardown stage; it does not change the meaning of any existing deletion stage.

## Context

An incarnation is the interval between a workload's declaration and its deletion; the head's allocation floor identifies it (ADR-0384; no incarnation id exists). The count is derived relative to the incarnation's first ordinal (ADR-0428). Termination records are keyed by workload and ordinal (ADR-0427), so a record left behind by a deleted incarnation would appear in the history of a redeclared one and would never be deleted. At HEAD no observation row is ever deleted; terminal-alloc-retirement (proposed) adds retirement of allocation rows at deletion and states that at `Deleted` the workload holds no allocation row, occurrence or probe row.

## Decision

**The history of a workload is the history of its current incarnation. It resets when the workload is deleted and redeclared, and the records are retired by workload deletion before it completes.**

1. A new teardown stage `RetiringTerminationHistory` follows the existing stages. It is remaining while any termination record of the workload exists. While it remains, `plan_teardown` emits one retire action naming the workload; the store deletes every record of the workload in one mutation; the action is idempotent.
2. `CompleteWorkloadDeletion` is emitted only when no stage remains, including this one. Allocations have ended before the stage runs (`EndingAllocations` precedes it), and a write that supersedes a row retired in the meantime writes nothing (ADR-0434), so no terminal write can add a record afterwards.
3. After redeclare the incarnation starts with no records and a count of zero. Deleting a workload discards its history; the history is not kept for audit beyond deletion.
4. Stage state is not persisted: it is re-decided from observation each tick, as every other stage is, so a control-plane restart mid-deletion resumes correctly.

## Alternatives considered

- **Keep records across redeploy (history scoped to the workload id).** Violates: an exact count for the incarnation (the derived count starts at the new floor, so the history and the count would disagree) and the explicit incarnation boundary the platform already defines.
- **Leave the records at deletion and hide them on read by the floor.** Violates: bounded storage (every deleted workload leaves records forever) and the rule that a deleted workload holds no state. Build cost: none.
- **Retire a record together with its allocation row.** Violates: survival of retirement, the reason the family exists.
- **Delete by eviction when the next incarnation's records arrive.** Violates: bounded storage for workloads never redeclared, and leaves stale records visible until then.

## Consequences

Positive: deletion leaves no history; redeploy starts clean; one idempotent action and one stage.

Negative: deletion gains a store method and a stage with a store read in its hydration; if terminal-alloc-retirement lands first, its retiring stage and this one are two stages that may be adjacent, and DELIVER of the later feature adapts the order; the history of a deleted workload is not recoverable.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0427, ADR-0428, ADR-0434, ADR-0384, ADR-0383; `docs/feature/terminal-alloc-retirement/feature-delta.md`.
