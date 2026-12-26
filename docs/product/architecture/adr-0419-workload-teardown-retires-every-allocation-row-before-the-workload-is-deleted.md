# ADR-0419: Workload teardown retires every allocation row before the workload is deleted

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320). Not accepted until the user approves decision D10. Amends the workload-deletion teardown contract (ADR-0381 family; ADR-0384 D15 "no row deleted at deletion", whose reason was that #320 owned reclaim).

## Context

Deletion completes by flipping the head to `Deleted` and deleting the intent; it touches no observation row. `managed_targets` drops a `Deleted` head from its rows-derived half, so after `Deleted` nothing evaluates the workload and its rows are never retired. Teardown already runs ordered stages (`EndingAllocations`, `PurgingService`, `ReleasingAddresses`, `ErasingVolume`) planned by `WorkloadLifecycle` and gated on observed state.

## Decision

Teardown gains a stage `RetiringAllocations` ordered after `ReleasingAddresses`. It is remaining while the workload holds any allocation row; its action retires every held id; `CompleteWorkloadDeletion` is emitted only when no stage remains. At `Deleted` the workload holds no allocation, occurrence or probe row. The stage's preconditions are met by the stages before it: every row is terminal and every lease is released.

## Alternatives considered

- **The `CompleteWorkloadDeletion` executor purges rows in its arm.** Rejected: an unobserved side effect inside a completion action; the level-triggered stage is restartable and visible in the plan.
- **A sweeper that retires rows of `Deleted` workloads.** Rejected: a second owner, and `managed_targets` would have to enumerate deleted workloads again.
- **Leave the rows to the retention window.** Rejected: a deleted workload is never evaluated again, so the window never runs.

## Consequences

Positive: no leak per deleted workload; a same-id redeploy starts with an empty observation set. Negative: a stuck non-terminal row keeps deletion pending (as `EndingAllocations` already does); `TeardownStage` gains a variant (a persisted stage would need an envelope bump; not read in this design, V-4).

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` Gate G-3; ADR-0416, ADR-0420.
