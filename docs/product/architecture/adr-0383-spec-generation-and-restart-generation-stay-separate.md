# ADR-0383: The spec generation and the restart generation stay separate counters

## Status

Accepted (2026-12-06, user approval of DD-3). DESIGN of `workload-deletion`, GH #211, #397. Closes DISCUSS OQ5.

## Context

The head carries a monotone spec `generation` (one per revision). `workloads/<id>/generation` is the desired-run counter bumped by `workload restart` (ADR-0073, amended by ADR-0335: the reconciler compares it with the `issued_generation` ledger keyed by allocation id). ADR-0073 anticipated folding the restart counter into the `current` pointer when #180 lands. D10 removes live siblings, including `/generation`, when a workload is deleted; US-WD-2 wants a redeploy's generation not to regress.

## Decision

They remain two counters. The head's spec generation is the lineage ordinal and never regresses while the id exists (the head is never evicted). `/generation` stays the restart counter, an `IncrementU64` key, and is removed with the other live siblings at completion; a new incarnation starts it at 0. No regression is observable: `issued_generation` and `restart_counts` are keyed by allocation id, the restart gate reads the in-scope current allocation only, and the alloc floor (ADR-0384) puts every new allocation above all earlier ones.

## Alternatives considered

- **Fold restart into the head now** (restart bumps `head.generation`). Rejected: the head is an rkyv record, so `IncrementU64` no longer applies; restart would become a read-modify-write under `Require` with retry, rewriting the accepted and implemented ADR-0073/0335 path for no reachable failure.
- **Never delete `/generation`.** Rejected: violates the structural removal rule (D10) and leaves a per-id key forever.

## Consequences

Two fields named "generation" exist until #180 unifies them (feature-delta and code name them "spec generation" and "restart generation"). Fold-in remains #180's single-cut migration, as ADR-0073 says.

Links: ADR-0073, ADR-0335, ADR-0381, ADR-0384.
