# ADR-0417: A workload keeps only the allocation rows its decisions and holders read

## Status

Accepted 2026-12-31 (DESIGN of `terminal-alloc-retirement`, GH #320, decision D2, approved by the user as recommended). Depends on D1 (approved the same day): the occurrence-bearing facts of a retired allocation survive in the termination records of `restart-history-across-replacement` (ADR-0427, ADR-0428, ADR-0432; accepted 2026-12-30), the newest 10 per workload incarnation with the count exact beyond them (GH #429). Delivery order is enforced by the gate of feature-delta section 12.1.

## Context

A retired row must change no decision. `start_rules` reads: the count basis (`last_ran_alloc`, the greatest-ordinal row that is not an abandoned launch), the current allocation (greatest ordinal), every non-terminal row (`find(Running)`, `Draining`), for a Job the highest-ordinal natural-exit row, `job_attempt_fenced(ran)`, `operator_stop_vetoes(ran)`, `basis_attempts(view, ran)` and `generation_replacement_pending(view, ran)`. A `Pending` successor is the count basis from the moment it is issued, and `close_lost_launches` ends a `Pending` row at boot as an abandoned launch, after which the basis falls back to the row below it. The Quint model of this design found that retiring that row resets the restart budget for a crash loop that restarts the control plane between issue and launch outcome. The end cause and count of every ended allocation are kept in the termination records (newest 10 per workload incarnation), so a window of rows would be a second bound on the same history. Kubernetes keeps a per-owner count of old ReplicaSets and Nomad keeps history by age; Overdrive already bounds history by record count (GH #429).

## Decision

A row is retained iff it is non-terminal; or the current allocation; or the **settled count basis** (the greatest-ordinal row that is neither an abandoned launch nor `Pending`); or, for a Job, the highest-ordinal natural-exit row; or it holds a guest-network lease. Every other row is retired as soon as the owner evaluates it. There is no window, no constant and no configuration. Retirement preserves every answer of the start decision, the restart-after-failure predicate, the lease reclaim, the capacity and ordinal predicates and the teardown stages, over the rows and over every set reached by resolving any subset of the `Pending` rows to an abandoned launch, a failure or `Running`. The answers are the same actions, including the predecessor a `RestartAllocation` names: it names only the current allocation, and every other read is of the count basis, whose resolved value is either a row that was `Pending` (non-terminal, retained) or the settled basis (retained). Rows per workload after convergence: the current allocation, the settled basis, at most one Job natural-exit row, every non-terminal row and every row a lease pins (pinned rows are at most 16,384 node-wide, the guest-network admission cap, because a Retiring lease still counts toward it).

## Alternatives considered

- **Keep the current allocation and N superseded rows (a count window).** Violates "no more than correct": a second bound on history already bounded by termination records, and a hardcoded constant with no configuration surface, which needs a tracked scope limitation. It would keep per-row probe results for N attempts.
- **Retain by age.** Violates determinism and the bound: it needs a clock in the retention rule and does not bound rows in a crash loop faster than the age.
- **Retain the count basis (`last_ran_alloc`) rather than the settled basis.** Violates restart-budget preservation (the model's counterexample, hazard `bugRetireCountBasis`).
- **Keep only the current allocation.** Violates the budget carrier and the Job fence: the count basis can sit below an abandoned current row.

## Consequences

Positive: View keys and rows follow the retained set; the bound is stated by the decision, not a number. Negative: a retired allocation's per-row probe results and per-row SVID issue-failure detail leave `GET /v1/allocs` and `workload describe` (its end cause, state, time and count remain in the termination records). The probe results are convergent current state; the occurrence ring has no production reader; the SVID issue-failure count is an operator-visible occurrence count that no other record carries, so it is folded into a bounded per-workload total (D12, ADR-0449) and only its latest-failure snapshot is discarded; `restart_budget_from_rows` reads the retained rows, so after a successful restart a Service that had exhausted its budget no longer reports "exhausted" through a superseded row's claim (the display at HEAD stays exhausted); a Job's attempts table lists retained rows only. The Job natural-exit rule and the Job-kind closure are not modelled in Quint; DISTILL's decision-equivalence test covers them (feature-delta section 3.4).

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.4, 5; `specs/quint/terminal-alloc-retirement/` (`tar-hazard-retire-count-basis`); ADR-0413, ADR-0416, ADR-0427, ADR-0432.
