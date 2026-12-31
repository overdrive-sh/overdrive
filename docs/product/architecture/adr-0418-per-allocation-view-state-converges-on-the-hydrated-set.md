# ADR-0418: Per-allocation View state converges on the hydrated set

## Status

Accepted 2026-12-31 (DESIGN of `terminal-alloc-retirement`, GH #320, decision D6, approved by the user as recommended). Supersedes nothing operative. The issued-id ledger role that ADR-0104 gave `restart_counts` keys was already ended by ADR-0411 to ADR-0413: ADR-0104's Status note reads "the View no longer reserves identity". A key therefore no longer reserves an id, and an orphan key is only residue. (Whether ADR-0108's reservation wording needs the same note is DELIVER's re-read, not a decision here.)

## Context

Per-allocation View collections are insert-only: `restart_counts`, `issued_generation` and (partly) `last_failure_seen_at` in `WorkloadLifecycleView`; `observed`, `terminal_announced`, `startup_last_acted_run` and `liveness_last_acted_run` in `ServiceLifecycleView`. `WorkloadLifecycle` inserts a successor's keys at issuance and the View is fsynced before dispatch, so a dispatch lost after the fsync leaves keys with no row. A View entry dedups an emission for a row that is still hydrated; for a terminal row `ServiceLifecycle` emits nothing and re-inserts its marker, so only the markers of live allocations gate emission. A hydrate failure ends the evaluation with no View write and no dispatch, so a `reconcile` call always holds a complete listing. `ServiceLifecycle` hydrates an empty `allocs` for an absent Service spec, but that state is unreachable with live View entries: a kind change of a declared id is a 409, the body is deleted only in the transaction that sets `Deleted`, and completion needs no `Running`, `Pending` or `Draining` row (the `WorkloadLifecycle` branch that stops rows of a withdrawn intent has no production producer; feature-delta V-5).

## Decision

Each reconciler retains, in every collection keyed by `AllocationId`, only the keys whose allocation is in the hydrated set of the tick. `WorkloadLifecycle` prunes at the start of the computation of `next_view`, before the tick's own issuance inserts, so a successor issued this tick keeps its keys and the predecessor, still current, carries the budget under its own key. `ServiceLifecycle` prunes at the end of `reconcile`, after every dedup read. No completeness flag is added to the state. A collection added later that is keyed by `AllocationId` follows the same rule.

## Alternatives considered

- **Gate the prune on a listing-completeness flag (`Complete` / `Unread`) on `ServiceLifecycleState`.** Violates "no more than correct": it defends an empty listing with live entries, which production does not reach; it adds a public field and a state to every constructor.
- **Prune on "terminal" rather than on "hydrated".** Violates dedup: a marker of a live allocation that is still hydrated would be dropped and its stop re-emitted.
- **Bound the View with a cap or an LRU.** Violates the bound's meaning: inert while rows are held, and an LRU can drop a live allocation's marker.
- **Delete the persisted View of a retired allocation through `ViewStore::delete`.** Not applicable: `delete` is per `(reconciler, target)`, not per entry.

## Consequences

Positive: View size follows the retained rows; an orphan key from a lost dispatch is dropped at the next evaluation; a retired allocation's keys follow its retirement by one evaluation. Negative: the Views of a deleted workload keep the entries last written, because the target is no longer evaluated (bounded by the rows retained at the last evaluation; GH proposal in the feature delta section 11, item 3). When `restart-history-across-replacement` lands, `probe_kill_emissions` (rebuilt each evaluation from the planned set) needs no prune and `cleanup_emissions` follows this rule; an evaluation that returns early with the View unchanged must not rebuild them.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.4, 3.5, 4 (G-2); ADR-0411, ADR-0416, ADR-0417; ADR-0433, ADR-0438.
