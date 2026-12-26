# ADR-0420: The incarnation floor is removed because a deleted workload holds no rows

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320). Not accepted until the user approves decision D11, which is a recommendation, not a requirement of #320. Supersedes ADR-0384 and the sibling ADR-0414 (the floor over the ordinal) once ADR-0419 is implemented.

## Context

ADR-0384 scopes a same-id redeploy by a floor in the workload head because the old incarnation's rows remained. ADR-0419 retires every row before `Deleted`; ids are never reused (ADR-0411) and a late probe write cannot recreate a row (ADR-0415), so no row of an old incarnation can exist when a same-id redeploy starts. The floor, its hydration into `WorkloadLifecycleState`, the floor term in the ordinal rule and the `in_scope_alloc_rows` predicate then guard a state that cannot occur.

## Decision

Remove `AllocFloor`, the head's `alloc_floor` (`WorkloadHeadV2` appended to the head envelope), the floor term of the ordinal rule, and the floor predicate in `in_scope_alloc_rows` (readers filter by `workload_id` alone). A redeclared id issues ordinal 1. Completion no longer computes a floor.

## Alternatives considered

- **Keep the floor.** Safe and harmless, but it is a mechanism whose failure cannot be reached after ADR-0419, plus a floor read at every scoped reader. Chosen only if the user prefers not to rely on the teardown guarantee.
- **Keep the floor and also retire rows.** The same, with more code; the floor would defend a state that no longer exists.

## Consequences

Positive: one less persisted fact and one less predicate in about ten readers; the "ordinal is derived from surviving rows" rule is the whole rule. Negative: a head envelope bump (`WorkloadHeadV2`, fixture retained) and a dependence on the teardown stage: a path that reaches `Deleted` without `RetiringAllocations` leaves rows that a redeploy would see. The Quint hazard `bugCompleteBeforeRetire` pins that dependence.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` section 2, D11; ADR-0384, ADR-0414, ADR-0419.
