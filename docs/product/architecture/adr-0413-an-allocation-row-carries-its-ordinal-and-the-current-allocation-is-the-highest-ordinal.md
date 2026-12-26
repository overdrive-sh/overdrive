# ADR-0413: An allocation row carries its ordinal and the current allocation is the highest ordinal

## Status

Proposed (DESIGN of `random-allocation-identity`). Not accepted until the user approves decision D3. Amends ADR-0073 ("current allocation is the highest attempt suffix") and ADR-0104 D3 ("current and lineage are derived from retained rows by suffix").

## Context

With opaque ids (ADR-0411) nothing in the id orders allocations. `AllocStatusRow` carries `workload_id` and a per-key `updated_at` only, so cross-allocation order of one workload rests on the suffix (`current_alloc`). Several consumers also rely on id order as "newest": `start_rules`, `restart_budget_from_rows`, the Job Attempt column (a position), `tunnel/select.rs`.

## Decision

`AllocStatusRow` carries `ordinal`, the workload's nth allocation in the current incarnation, starting at 1. `WorkloadLifecycle`, the single issuer (ADR-0087), assigns it at issue as one more than the highest in-scope held ordinal, never below the incarnation floor (ADR-0414), and the action carries it to the shim, which stamps the first row; later rows forward it. The current allocation is the row with the highest ordinal. Every consumer that selects "the newest" or displays an attempt number uses the ordinal; id order is never semantic. Ordinals are unique within an incarnation because one evaluation per target issues at most one allocation and the current (highest) row is never absent while the workload exists; a crash that loses an unrowed issue reuses its ordinal for the next issue, and no row ever held it.

## Alternatives considered

- **Predecessor link (Nomad `PreviousAllocation`, Kubernetes owner references).** Rejected: the current row is the unreferenced tip, which is ambiguous when rows of a prior incarnation remain, needs a defined tie-break for a fork, and gives operators no number.
- **A current-allocation pointer** (observation row or View field). Rejected: a second write beside the row (crash window between them), and a View field cannot be read by `ServiceLifecycle`, `vm_reclamation` or the handlers without a cross-reconciler View read.
- **Order by row `updated_at`.** Rejected: a per-key LWW stamp derived from the same key's prior row; it orders writes of one allocation, not allocations.
- **Keep the order in the View ledger.** Rejected: only the owner reads it, and retirement of ledger entries would reintroduce a counter.

## Consequences

Positive: one explicit, durable, readable fact; operators see a stable "allocation #n" that survives retirement of older rows; the lexical-order latent defect at ten or more attempts disappears. Negative: an `AllocStatusRowV2` envelope bump (ADR-0048) and an `ordinal` on `Action::StartAllocation`/`RestartAllocation` and the wire row; the counter is derived from surviving rows, so the highest-ordinal row must never be removed while the workload exists (retention keeps it, ADR-0417).

Links: `docs/feature/random-allocation-identity/feature-delta.md` sections 3.1-3.3; ADR-0411, ADR-0414.
