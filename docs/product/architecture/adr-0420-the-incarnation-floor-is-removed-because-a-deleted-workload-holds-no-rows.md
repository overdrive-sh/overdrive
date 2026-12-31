# ADR-0420: The incarnation floor is removed because a deleted workload holds no rows

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320, decision D8). A recommendation, not a requirement of #320; not accepted until the user approves it. If approved it supersedes ADR-0384 (the floor in the head) and ADR-0414 (the floor over the ordinal), both operative since `random-allocation-identity`. Sequencing: lands with or after ADR-0419.

## Context

ADR-0384 scopes a same-id redeploy by an `alloc_floor` in the workload head because the previous incarnation's rows remained after deletion; completion raised the floor above the greatest surviving ordinal. After ADR-0419 no row survives deletion, ids are never reused (ADR-0411), and a late writer cannot recreate a row (ADR-0415, ADR-0434). The floor then guards a state that cannot occur, and completion has no surviving row to compute it from: the floor stays at its initial value in production. It is still read by `in_scope_alloc_rows` (about ten readers), hydrated into `WorkloadLifecycleState` and threaded through `issued_ordinal`, `launch_decision`, `start_decision` and two public predicates. `restart-history-across-replacement` keeps the floor "for now" and offers its removal to this feature (its ADR-0437, option X3): its history is scoped by `IncarnationId`, not by the floor, so its keys and visibility need no change.

## Decision

Remove `AllocFloor`, the head's `alloc_floor` (the head changes in place, greenfield single cut), the floor term of the ordinal rule and the floor predicate in `in_scope_alloc_rows` (readers filter by `workload_id`). A redeclared id issues ordinal 1. Completion computes no floor.

## Alternatives considered

- **Keep the floor (option K).** Violates "no more than correct": a persisted fact, a hydrated field and about ten predicates that defend a state the teardown stage makes unreachable; it is permanently at its initial value. Safe and harmless, and it leaves the head and ADR-0384/0414 untouched. The right choice if the user prefers not to rely on the teardown guarantee.
- **Keep the floor and scope rows by `IncarnationId` as well.** Violates the same count, with a second scope mechanism.
- **Scope rows by `IncarnationId` and remove the floor.** Not needed: no row of another incarnation exists when a redeploy starts; the identity stays the scope of the history records.

## Consequences

Positive: one persisted fact and about ten predicates fewer; "the next ordinal is the current's plus one" is the whole rule; `AllocFloor::first_ordinal` is `1` for every incarnation if `restart-history` has landed (the feature that lands second edits the other). Negative: the head changes in place and its fixtures regenerate; correctness rests on ADR-0419's stage (a path that reaches `Deleted` without it leaves rows a redeploy would see, which the Quint hazard `bugCompleteBeforeRetire` pins); ADR-0384 and ADR-0414, operative, are superseded in part.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.6, 4 (G-3); ADR-0384, ADR-0414, ADR-0419, ADR-0437.
