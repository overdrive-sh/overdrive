# ADR-0413: An allocation row carries its ordinal and the current allocation is the highest ordinal

## Status

Accepted 2026-12-28 (decision D3 of `random-allocation-identity`, approved by the user). Amends ADR-0073 ("current allocation is the highest attempt suffix") and ADR-0104 D3 ("current and lineage are derived from retained rows by suffix").

## Context

With opaque ids (ADR-0411) nothing in the id orders allocations. `AllocStatusRow` carries `workload_id` and a per-key `updated_at` only, so cross-allocation order of one workload rests on the suffix (`current_alloc`). The `updated_at` counter is a last-writer-wins stamp derived from the same key's prior row; it orders writes of one allocation, not allocations. Several consumers rely on id order or that counter as "newest": `start_rules`, `restart_budget_from_rows`, the streaming terminal projections, the Job Attempt column (a position), `tunnel/select.rs`.

## Decision

`AllocStatusRow` carries `ordinal`, the workload's nth allocation, numbered from 1 and continuing above the incarnation floor after a redeclare (ADR-0414). `WorkloadLifecycle`, the single issuer (ADR-0087), assigns it at issue as one more than the highest in-scope held ordinal, never below the incarnation floor, and the action carries it to the shim, which stamps the first row; every later row of the allocation carries the same ordinal. The current allocation is the row with the highest ordinal. Every consumer that selects "the newest" or displays an attempt number uses the ordinal; id order and the `updated_at` counter are never the order of allocations. The row field is added in place (greenfield single cut, no envelope version).

Ordinals are unique within an incarnation. Three facts establish it: `WorkloadLifecycle::reconcile` is the only constructor of `StartAllocation` and `RestartAllocation`; the convergence scheduler admits at most one evaluation per target and holds the target until the evaluation, dispatch included, completes, so the next evaluation hydrates every row the previous one wrote; and one evaluation issues at most one allocation. A crash that loses an unrowed issue reuses its ordinal for the next issue, and no row ever held it. No tie-break between equal ordinals exists because none is reachable.

## Alternatives considered

- **Predecessor link (Nomad `PreviousAllocation`, Kubernetes owner references).** Rejected: the current row is the unreferenced tip, which is ambiguous when rows of a prior incarnation remain, needs a defined tie-break for a fork, and gives operators no number.
- **A current-allocation pointer** (observation row or View field). Rejected: a second write beside the row (crash window between them), and a View field cannot be read by `ServiceLifecycle`, `vm_reclamation` or the handlers without a cross-reconciler View read.
- **Order by row `updated_at`.** Rejected: see Context.
- **Keep the order in the View ledger.** Rejected: only the owner reads it, and a ledger that sheds entries would reintroduce a counter.

## Consequences

Positive: one explicit, durable, readable fact; the lexical-order latent defect at ten or more attempts disappears. Negative: `AllocStatusRow` and `Action::StartAllocation`/`RestartAllocation` gain a field, and every writer of a row forwards or stamps it (feature-delta section 3.4); the observation redb file of an older build is discarded. The counter is derived from surviving rows, so an operation that removes rows must retain the highest-ordinal row while the workload is declared; that is a precondition on such an operation, not a mechanism of this decision. A workload with no ordinal left to issue (its floor or highest ordinal is `u32::MAX`) is withheld from starting, observably, and is otherwise evaluated as usual, so it can still be stopped and deleted; it is never panicked on or wrapped (feature-delta sections 3.1, 3.3; approved by the user 2026-12-30). The ordinal is not exposed on the wire (user ruling 2026-12-29, feature-delta section 3.6): the server sorts the rows of `GET /v1/allocs` (one workload's rows per response) by `ordinal` and operators see a positional Attempt number (`i + 1` over the sorted rows), stable while rows are not removed. The sibling feature `terminal-alloc-retirement` revisits the Attempt column when it starts removing rows.

Links: `docs/feature/random-allocation-identity/feature-delta.md` sections 3.1-3.5; ADR-0411, ADR-0414.
