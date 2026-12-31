# ADR-0449: Retirement folds a retired allocation's SVID issue failures into a bounded per-workload total

## Status

Accepted 2026-12-31 (DESIGN of `terminal-alloc-retirement`, GH #320, decision D12, option O3, approved by the user as recommended).

## Context

`workload describe` renders, per allocation row, the monotone count of failed workload SVID issuances (`workload_svid_issue_status.issue_failures`, "never cleared by a success"). The count is an occurrence fact: an operator debugging a CA outage that spanned several restarts reads it to see how often an allocation failed to obtain its identity. The status row lives and dies with its allocation row, and retirement (ADR-0415, ADR-0417) removes every superseded terminal row. The termination record of `restart-history-across-replacement` carries an end cause, not a count of SVID failures, so after retirement nothing would record that the failures happened (`development.md` "A convergent record cannot answer did it happen"). The occurrence ring of an allocation has no production reader and needs no such treatment. `record_workload_svid_issue_failure` runs only inside an awaited dispatch of the workload's target and only for a `Running` row, which retirement never names (V-3), so no failure is recorded for an allocation after its row is retired.

## Decision

`retire_allocations` folds, in the one transaction that removes an allocation's rows, that allocation's `issue_failures` into a per-workload retired-failures total, held as one cell per `(workload, incarnation, node)` in a new observation row family; the incarnation is the one the removed allocation row carries (restart-history D11, ADR-0437). The total is a saturating count; it carries no cause, instant or allocation. `workload describe` and `GET /v1/allocs` report the head's incarnation's total at workload level (`retired_svid_issue_failures`, omitted when zero). Deletion's completion advances the head's incarnation in its head transaction, so a `Deleted` workload's visible total is zero and a redeclared id starts at zero; restart-history's `retire_workload_history` reclaims the finished incarnation's cells with its other history. The executor gains no step. The exact row, accessors, wire field and reclaim clause are in `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.1b.

## Alternatives considered

- **Accept the loss (O1).** Violates "an operator-visible occurrence survives" for every superseded allocation.
- **Exempt rows with failures from retirement (O2).** Violates the bound: under a persistent CA failure every allocation of a crash loop would keep its row, so the growth #320 removes returns for exactly the workloads in trouble.
- **Fold the count into the termination record of restart-history.** Violates ownership and delivery independence: the record is appended at the allocation's first terminal write, before retirement and often before any later issuance failure of the same allocation could be recorded, and it would make this feature wait on that family's final shape. The fold also needs the same transaction as the removal.
- **Fold into a single per-node counter, not per workload.** Violates "the occurrence belongs to what the operator describes": `describe` is per workload, and deleting the workload could not remove its share.
- **Persist the total on the workload head (intent store).** Violates the state-layer split (`development.md`): an observed fact written into intent, in a different store from the rows, so the fold and the removal could not be one atomic mutation.
- **Delete the cell by a teardown stage.** Violates "no more than correct": a stage would wait on a value no decision or holder reads.
- **Key the cell by workload and node only and delete it in the completion executor.** Violates the visibility rule restart-history chose for every per-incarnation fact: it needs a new delete method on every implementer, an executor step ordered before the head transaction (the reverse order would orphan the cell of a `Deleted` workload that nothing evaluates again), and leaves a window in which `describe` of a `Deleting` workload reads zero. Keying by incarnation, which the removed row already carries, makes visibility switch in the head transaction and reuses the existing reclaim.
- **Keep the latest-failure snapshot (cause, instant) as well as the count.** Not requested; the count is the occurrence fact, and a snapshot per workload needs a rule for which allocation's failure wins. It is discarded with the row.

## Consequences

Positive: the occurrence count survives retirement exactly once (the fold and the removal are one atomic mutation, so a retry or a repeat cannot lose or double it); one fixed-size cell per workload incarnation and node bounds it; no new decision input for any reconciler; no executor change and no delete method. Negative: every `ObservationStore` implementer gains one required read method (`retired_svid_issue_failures`) beside `retire_allocations`; a new versioned envelope with a golden-bytes fixture; one additive wire field and OpenAPI regeneration; the latest-failure snapshot of a retired allocation is discarded; the cell's reclamation is a clause on a method `restart-history-across-replacement` delivers, which this feature's delivery gate already requires to land first; retirement is single-node (replicated merge is GH #337; one cell per node keeps each node the sole writer of its cell). Verified by the Quint invariant `SvidFailuresConserved` and its hazard `bugRetireDropsFailureCount` (`specs/quint/terminal-alloc-retirement/`, failure count bounded at one per allocation as an environment bound for the model).

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 2c, 3.1b, 4, 8; ADR-0415, ADR-0417, ADR-0419.
