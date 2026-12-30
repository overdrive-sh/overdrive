# ADR-0436: A placement refused at guest-network admission is recorded, uncharged, and counted on its own line

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D6 of `restart-history-across-replacement`). On approval the consequences paragraph of ADR-0338 is rewritten in place (ADR-0338 is not implemented): its decision stands, its sentence "nothing depends on its occurrence" is replaced by this decision.

## Context

ADR-0338 decides that a placement the guest-network pool refuses writes no allocation row and charges no restart attempt, because no allocation exists and the refusal is a lost capacity race that the reconciler's occupancy check paces. It records the refusal only as the log event `guest_network.admission_refused`, on the premise that nothing depends on its occurrence. The requirement that every termination of an allocation, including a rejected or failed launch, is observable, none hidden, filtered or uncounted, is read to include a refused placement: the operator cannot see from `describe` that a workload keeps losing placement races. That overturns the premise for observability. A refusal is reached at the `StartAllocation` arm before any row (`action_shim/mod.rs:2263-2268`) and in the `RestartAllocation` arm through `finish_restart` (`:2838-2850`); each placement carries a freshly minted, never-reused `AllocationId`.

## Decision

**Each refusal is recorded as its own non-allocation record beside the termination history, with an exact per-incarnation count, uncharged, outside the termination count, and shown on its own line.**

1. `PlacementRefusalRecord` (`workload_id`, `incarnation` of the issuing action (ADR-0437), `alloc_id` of the refused placement, `node_id` of the refusing pool, `cause` = `AdmissionCapReached { held, retiring, cap } | LeaseRetiring | PoolExhausted`, `refused_at`) is keyed `(workload, incarnation, alloc_id)`. It has no free text, so no text cap applies. It carries no ordinal: a refusal consumes none, and no reader needs the one it would have taken.
2. `record_placement_refusal` is one atomic mutation: insert the record if its key is absent; only then bump the writer node's tally cell `(workload, node, incarnation) -> count` (created at 1 when absent, never reset); reclaim records of the same incarnation beyond `PLACEMENT_REFUSALS_PER_WORKLOAD` (proposed 10), oldest first by `(refused_at, alloc_id)`. Re-delivery of the same action changes nothing. The count shown is the sum of the cells for the current incarnation.
3. A refusal occurs only where a mint would be issued (head `Declared`, intent `Run`, no in-scope row or a terminal current row). It writes no allocation row, occurrence, termination record or event, consumes no ordinal (an issue that wrote no row reuses its ordinal), charges no restart attempt, and does not change `terminations`, `restarts`, `restart_budget` or the capacity wait. ADR-0338's decision is unchanged.
4. Both families are deleted by deletion's completion (ADR-0431) and are read through ADR-0435's visibility rule: a refusal record or cell of an earlier incarnation is invisible to the current one by its identity, whether or not any allocation existed.
5. `describe` shows `Refused placements N` and, when N is positive, a block of the newest entries (time, node, cause). The wire carries no allocation id for a refusal.
6. If the arm's own store write fails the arm returns the store error and the log event stands; the refusal is not replayed. The exposure is one record per observation-store write failure at that instant, a state in which every other write of the node also fails.

## Alternatives considered

- **Record a charged `Failed` row (X1).** Violates: ADR-0338's budget protection (a persistently full node exhausts the restart budget and finalises `BackoffExhausted` for a sound spec, a reachable failure), and consumes an ordinal, so the ordinal-derived count (ADR-0428) changes. Build cost: reverse an accepted ADR.
- **Leave it a log event (X3).** Violates: the observability requirement for a refused or failed launch: the occurrence is hidden from `describe`. Build cost: none.
- **Store records only, no tally.** Violates: an exact count beyond the retained records, and fixed storage (growth is unbounded or the count is lost on eviction).
- **A tally cell per node that resets when the incarnation changes.** Violates: monotonicity (a reset is a lower count written over a higher one, which a last-write-wins merge cannot tell from a stale cell), and scoping by an ordinal the refusal never consumed. Build cost: none.
- **A single per-workload counter row.** Violates: merge-safety (several nodes increment one row; a last-write-wins merge loses increments). Build cost: one row.
- **Count refusals as terminations.** Violates: the ordinal-derived count and the one-allocation-one-termination rule, since no allocation existed.

## Consequences

Positive: the occurrence is visible and exact; the budget and the capacity wait are untouched; the tally is single-writer and monotone, so it merges safely.

Negative: a second record family, a tally cell, one write method, one read accessor, one render block and one retirement clause; the arm writes on a lost-race path; the refusal takes its incarnation from the issuing action, so the arm reads no head; a refusal whose own write fails is not replayed (above); bounded storage on a replicated store depends on ADR-0435's unbuilt mechanism.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (D6); ADR-0338, ADR-0336, ADR-0427, ADR-0428, ADR-0431, ADR-0435, ADR-0437.
