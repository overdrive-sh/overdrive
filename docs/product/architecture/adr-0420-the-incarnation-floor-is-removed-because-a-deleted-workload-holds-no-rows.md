# ADR-0420: The incarnation floor is removed because a deleted workload holds no rows

## Status

Accepted 2026-12-31 (DESIGN of `terminal-alloc-retirement`, GH #320, decision D8, approved by the user as recommended; not a requirement of #320). **Coupled to D5 (ADR-0434): valid only with D5 = K (keep the write basis), which the user ruled the same day.** It supersedes ADR-0384 (the floor in the head) and ADR-0414 (the floor over the ordinal), both operative since `random-allocation-identity`, in the clauses quoted in feature-delta section 4 (Changed assumptions). Sequencing: lands with or after ADR-0419.

## Context

ADR-0384 scopes a same-id redeploy by an `alloc_floor` in the workload head because the previous incarnation's rows remained after deletion. Its Decision reads: "Completion raises the floor above every row of the deleted incarnation; the next create copies the head's floor." ADR-0414 rejected removing the floor in these words: "Remove the old incarnation's rows at deletion and drop the floor. Rejected here: it needs a row-removal operation and a teardown stage that this decision does not introduce, and this decision changes only the floor's unit." D4 (ADR-0415) and D7 (ADR-0419) introduce exactly those two things, so the premise of that rejection no longer holds (`design.md` "Re-test an inherited deferral").

After ADR-0419 no row survives deletion, ids are never reused (ADR-0411), and, **if D5 = K**, no late writer can recreate a row (ADR-0415, ADR-0434, ADR-0448). The floor then guards a state that cannot occur, and completion has no surviving row to compute it from: the floor stays at its initial value in production. **The floor does not replace D5**: completion raises the floor from the rows that survive, none survive at completion, so a row recreated after completion by a late writer (possible under D5 = R) sits above the floor and is in scope for a same-id redeploy. With D5 = R the floor therefore protects nothing, and removing it changes nothing about that exposure; the exposure itself (G-3 broken, the redeploy fenced or vetoed by a stale row) is the cost of R (feature-delta section 2a, the coupling table).

It is still read by `in_scope_alloc_rows` (about ten readers), hydrated into `WorkloadLifecycleState` and threaded through `issued_ordinal`, `launch_decision`, `start_decision` and two public predicates. `restart-history-across-replacement` keeps the floor "for now" and offers its removal to this feature (its ADR-0437, option X3): its history is scoped by `IncarnationId`, not by the floor.

## Decision

Remove `AllocFloor`, the head's `alloc_floor` (the head changes in place, greenfield single cut), the floor term of the ordinal rule and the floor predicate in `in_scope_alloc_rows` (readers filter by `workload_id`). A redeclared id issues ordinal 1. Completion computes no floor.

## Alternatives considered

- **Keep the floor (option K).** Violates "no more than correct": a persisted fact, a hydrated field and about ten predicates that defend a state the teardown stage makes unreachable; it stays at its initial value. Safe and harmless, and it leaves the head and ADR-0384/0414 untouched. The right choice if the user prefers not to rely on the teardown guarantee, and the only choice compatible with D5 = R (where it is inert).
- **Keep the floor and scope rows by `IncarnationId` as well.** Violates the same count, with a second scope mechanism. It is the one combination that would make a recreated row invisible to a redeploy under D5 = R, but it leaves the recreated row in the store (G-3 broken) and needs `restart-history` to have landed.
- **Scope rows by `IncarnationId` and remove the floor.** Not needed: no row of another incarnation exists when a redeploy starts under D5 = K; the identity stays the scope of the history records.

## Consequences

Positive: one persisted fact and about ten predicates fewer; "the next ordinal is the current's plus one" is the whole rule; `AllocFloor::first_ordinal` is `1` for every incarnation if `restart-history` has landed (the feature that lands second edits the other). **A redeploy inherits no reconciler state:** the `WorkloadLifecycle` per-allocation maps are empty after the completion tick (its prune runs on a hydration with no row, before persist and dispatch); `ServiceLifecycle` keys of retired ids remain in the persisted View, inert because allocation ids never recur and never match a new allocation (the residue is tracked in feature-delta section 11, item 3). Negative: the head changes in place and its fixtures regenerate; correctness rests on ADR-0419's stage and on D5 = K (a path that reaches `Deleted` without the stage leaves rows a redeploy would see, which the Quint hazard `bugCompleteBeforeRetire` pins against `OrdinalNeverRegresses`); ADR-0384 and ADR-0414, operative, are superseded in part.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 2a, 3.6, 4 (G-3, Changed assumptions); ADR-0384, ADR-0414, ADR-0419, ADR-0434, ADR-0437.
