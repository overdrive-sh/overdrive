# ADR-0436: A placement refused at guest-network admission is counted, uncharged, on its own line, with its newest cause

## Status

**Accepted 2026-12-30** (decision D6 of `restart-history-across-replacement`, option X2a; user ruling 1 of 2026-12-30: R1 is read as "every refusal counted, the newest shown", with no per-refusal record family). The consequences paragraph of ADR-0338 is rewritten in place (ADR-0338 is not implemented): its decision stands, its sentence "nothing depends on its occurrence" is replaced by this decision.

## Context

ADR-0338 decides that a placement the guest-network pool refuses writes no allocation row and charges no restart attempt, because no allocation exists and the refusal is a lost capacity race that the reconciler's occupancy check paces. It records the refusal only as the log event `guest_network.admission_refused`, on the premise that nothing depends on its occurrence. The requirement that every termination of an allocation, including a rejected or failed launch, is observable, none hidden, filtered or uncounted, is read to include a refused placement: the operator cannot see from `describe` that a workload keeps losing placement races. That overturns the premise for observability. A refusal is reached at the `StartAllocation` arm before any row and in the `RestartAllocation` arm through `finish_restart`; each placement carries a freshly minted, never-reused `AllocationId`, and the lifecycle actions are dispatched once (the reconciler re-derives a new action with a new id on the next evaluation).

R2 asks for a termination history to an approved bound. It names no history for refusals; R1 asks that each refusal is observable and counted.

## Decision

**Each refusal is counted exactly per incarnation in a per-node tally cell that also holds the newest refusal's cause and time. The tally is uncharged, outside the termination count, and shown on its own line.**

1. The cell is a tally of refusals for one workload, incarnation (the issuing action's, ADR-0437) and refusing node. It holds the exact count and the newest refusal's cause (the admission cap reached, with the occupancy the refusal saw: the one refusal a production node produces) and time. The vocabulary holds only causes a production node can produce, so a refusal that production cannot reach (a lease still retiring, the address pool exhausted) is not a variant and records nothing; the refusal is returned as ADR-0338 decides. It has no free text and no list; every field is fixed-size, so no text cap applies. It is keyed by workload, incarnation and node. The fields and the byte layout are pinned in the feature delta § 3.1.
2. `record_placement_refusal` is one atomic read-modify-write of the writer node's cell: created at `count` 1 when absent, else `count + 1`, with the new cause and time. A cell is written only by its own node and its `count` is monotone for its whole life (a cell exists per incarnation, so none is reset), so a whole-row last-write-wins merge cannot lose an increment (the later write has the larger count and carries the newest cause and time). The count shown is the sum of the cells of the current incarnation; the cause and time shown are those of the cell with the newest `last_refused_at`.
3. A refusal occurs only where a mint would be issued (head `Declared`, intent `Run`, no in-scope row or a terminal current row). It writes no allocation row, occurrence, termination record or event, consumes no ordinal (an issue that wrote no row reuses its ordinal), charges no restart attempt, and does not change `terminations`, `restarts`, `restart_budget` or the capacity wait. ADR-0338's decision is unchanged.
4. The cells are reclaimed after deletion's head transaction (ADR-0431) and are read through ADR-0435's visibility rule: a cell of an earlier incarnation is invisible to the current one by its identity, whether or not any allocation existed.
5. `describe` shows `Refused placements N` and, when N is positive, the newest refusal's time, node and cause on that line. The wire carries `node_id` as the validated `NodeId` newtype and the cause as the enum; it carries no free text, so ADR-0429's neutraliser has nothing to neutralise on this line and the sink list is unchanged.
6. If the arm's own store write fails the arm returns the store error and the log event stands; the refusal is not replayed. The exposure is one count per observation-store write failure at that instant, a state in which every other write of the node also fails.
7. Pacing. A refusal is a lost race that the occupancy check paces: the next hydration reads the pool occupancy, and at the attachment cap the planner withholds the launch (`start_decision`, `BlockedOnlyByCapacity`), so a refusal is followed by a write only after a lease frees and the race is lost again. The other pool refusals the gate does not see are not produced on the production node: `PoolExhausted` requires a free-offset search failing after the cap check passed, and the production pool holds 65,533 offsets against a cap of 16,384 (feature delta V-9); `LeaseRetiring` requires a retiring lease under the same allocation id, which a freshly minted id never has. No pacing mechanism is added for them. `AdmissionCapReached` is the lost race: hydration read the pool below the cap, another launch took the last slot before this dispatch, and the next hydration reads the pool at the cap, so `start_decision` withholds the launch until a lease frees. Each refusal write is one cell read-modify-write and one fsync, on that lost-race path only.

## Alternatives considered

Ranked by requirement violations only; build cost decides nothing.

- **A per-refusal record family beside the tally (the newest 10 refusals with time, node and cause, keyed `(workload, incarnation, alloc_id)`).** Violates nothing under the reading of R1 that the user ruled out: it would be the option only if R1 required each of the last N refusals to be individually visible. The user ruled R1 as "every refusal counted, the newest shown" (2026-12-30), so it is not taken; the cell needs no second family, no retained-list bound, no ordering key and no reclaim inside the write.
- **Record a charged `Failed` row (X1).** Violates: ADR-0338's budget protection (a persistently full node exhausts the restart budget and finalises `BackoffExhausted` for a sound spec, a reachable failure), and consumes an ordinal, so the ordinal-derived count (ADR-0428) changes. Build cost: reverse an accepted ADR.
- **Leave it a log event (X3).** Violates: the observability requirement for a refused or failed launch: the occurrence is hidden from `describe`. Build cost: none.
- **A cause vocabulary of all three pool refusals.** Violates: the persisted and wire vocabulary names two states that no production path produces (feature delta V-9), so a reader and a fixture would pin states nothing can reach. Rejected because the variants have no producer, not on cost; a variant is added with its producer.
- **A count with no cause.** Violates nothing in R1 (every refusal counted); the cause is what the operator needs to tell a full node from a retiring lease, and the cell holds it at no extra family.
- **A tally cell per node that resets when the incarnation changes.** Violates: monotonicity (a reset is a lower count written over a higher one, which a last-write-wins merge cannot tell from a stale cell), and scoping by an ordinal the refusal never consumed.
- **A single per-workload counter row.** Violates: merge-safety (several nodes increment one row; a last-write-wins merge loses increments).
- **Count refusals as terminations.** Violates: the ordinal-derived count and the one-allocation-one-termination rule, since no allocation existed.

## Consequences

Positive: the occurrence is counted exactly and its newest cause is visible; the budget and the capacity wait are untouched; the cell is single-writer and monotone, so it merges safely; one fixed-size cell per node per incarnation is the whole storage.

Negative: a second persisted shape, one write method, one read accessor, one render line and one reclaim clause; the arm writes on a lost-race path; the refusal takes its incarnation from the issuing action, so the arm reads no head; only the newest cause is kept; a refusal whose own write fails is not replayed (above); the cell is exact on the single-node store only until the replicated-store work of GH #337 lands (ADR-0435).

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (D6, V-9); ADR-0338, ADR-0336, ADR-0427, ADR-0428, ADR-0431, ADR-0435, ADR-0437.
