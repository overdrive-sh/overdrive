# ADR-0418: Per-allocation View state converges on the hydrated set

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320). Not accepted until the user approves decision D9. Amends ADR-0101 D2 (it pins `ServiceLifecycleState` to three fields; this adds a fourth) and the issued-id ledger role of ADR-0104 and ADR-0108 (a key no longer reserves an id).

## Context

Per-allocation View maps are insert-only (`restart_counts`, `last_failure_seen_at`, `issued_generation`, `cleanup_emissions` in `WorkloadLifecycleView`; `observed`, `terminal_announced`, `probe_kill_emissions` in `ServiceLifecycleView`), so they grow with every allocation even once its rows are retired. Pruning to the hydrated set is the prior-art pattern (kubelet pod workers, status manager) and every site gates it on a complete listing (research F11). `ServiceLifecycle`'s hydration returns an empty state for an absent spec or a non-Service workload, indistinguishable from a complete empty listing.

## Decision

`liveness_last_acted_run` and `startup_last_acted_run` no longer exist: ADR-0438 (accepted 2026-12-30) deletes them and replaces them with `probe_kill_emissions`, and ADR-0433 gives `WorkloadLifecycle` `cleanup_emissions`. The prune list therefore names `cleanup_emissions` and `probe_kill_emissions`, not the two markers.

Each reconciler retains only the per-allocation View keys whose allocation is in the hydrated set, and only when the listing is complete. `WorkloadLifecycle`'s evaluation is complete by construction (a hydration failure ends the evaluation with no View write); it prunes before the tick's own issuance inserts so a successor issued this tick keeps its entries. `ServiceLifecycle` gains `listing: AllocationListing { Complete, Unread }` on its state, set `Complete` only when the spec and every observation read succeeded; on `Unread` it emits nothing new and returns the View unchanged.

## Alternatives considered

- **Prune on any empty hydration, never on an empty listing.** Rejected: conflates "no rows" with "unknown", and leaves a retired workload's entries forever.
- **Bound the View alone** (an LRU or a cap). Rejected: inert while rows are held; the next tick re-inserts (RCA section 4.3).
- **Make an absent spec an error.** Rejected: an absent Service spec is a steady state that must still run `reconcile` (it withdraws backend rows).
- **Prune `ServiceLifecycle` on `service_dataplane` presence.** Rejected: a heuristic standing in for a fact the state can carry.

## Consequences

Positive: View size follows the retained rows. Negative: one new public field on `ServiceLifecycleState` and its constructors; an issued id that never got a row loses its entries at the next evaluation (the predecessor row still carries the budget under its own key).

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.3, 3.4 and Gate G-2; ADR-0416.
