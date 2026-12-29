# ADR-0435: The visible termination history is a function of the record set and the incarnation floor; physical deletion is local reclamation

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D10 of `restart-history-across-replacement`). It states what it does not claim for a replicated store; the sequencing consequence is the user's to rule on.

## Context

The termination family (ADR-0427) and the placement-refusal family (ADR-0436) are immutable records written by one node per key, plus a single-writer tally cell. Two operations delete them: eviction beyond the bound (ADR-0430) and retirement at workload deletion (ADR-0431). The production observation store is single-node (`LocalObservationStore`, redb); the replicated `CorrosionStore` is open work (#68, #69). The platform's deletion rule for a replicated store (ADR-0007) is a tombstone swept by age, with `alloc_status` excluded and physical removal of terminated-allocation rows left out of scope; #337 (open, no comments) is the unresolved spike on watermark pruning of never-reused-id rows under gossip. Under gossip a plain delete is re-delivered by any peer holding an older copy.

Ordinals are monotone across incarnations of one workload id: the floor at deletion completion is one more than the highest in-scope ordinal, and the mint never goes below it. So a record whose ordinal is below the current `first_ordinal` belongs to an earlier incarnation by construction.

## Decision

**What a reader sees is a pure function of the union of the records it holds and the incarnation's `first_ordinal`: the newest `N` records with `ordinal >= first_ordinal`, and for refusals the sum of the tally cells whose `first_ordinal` equals the current one. Deleting a record, by eviction or by retirement, is local storage reclamation; it is never an input to what is visible.**

1. The read accessors take `from` (`first_ordinal`) and return only records at or above it, at most `N`. An evicted old record that returns from a peer is below the newest `N`, so invisible; a record of a deleted incarnation that returns is below `first_ordinal`, so invisible.
2. Eviction (ADR-0430) and retirement (ADR-0431) delete locally, in the writer's or the teardown's own mutation, and emit no replicated delete.
3. A tally cell is written only by its own node and is monotone within one `first_ordinal`; a later write of the cell has the larger count, so a last-write-wins merge cannot lose an increment. A cell of an earlier incarnation is ignored on read.
4. Counts are eventually exact: a node that has not yet merged the newest record reads a lower count until it does, as it shows the row itself late.

**Not claimed.** Bounded storage on a replicated store (R5): reclamation by one node and re-delivery by another can repeat without end unless the store's replicated-deletion mechanism covers these families. That mechanism does not exist (#68 `CorrosionStore`, ADR-0007's `TombstoneSweeper`, #337). On today's single-node store R5 holds exactly.

## Alternatives considered

- **Per-record tombstones swept by age (ADR-0007).** Violates: bounded storage once a node is partitioned longer than the sweep window (ADR-0007's own limit); depends on the unbuilt sweeper and on a new sweep class for these families. Build cost: a tombstone column, a policy and a read filter.
- **A replicated per-workload max-register watermark that prunes at merge (the #337 shape).** Violates: nothing proven; #337 is open and asks whether CR-SQLite can do it, and ADR-0415 rejected the watermark for allocation rows. It would depend on the spike's result.
- **Deletion as a replicated fact (a delete row per record).** Violates: the same resurrection window, plus a second family to bound.
- **Visibility as a function of the record set and the floor (chosen).** Violations: none for R1 to R4 and R6 to R8 on any store; R5 on a replicated store is not claimed (above). Build cost: the accessors take `from`; the deletion stage reads a physical "held" fact.

## Consequences

Positive: correctness does not wait for the unbuilt mechanism; the single-node store, the only one that exists, is exact and bounded; one property (union order independence, an old record's return changes nothing) is checkable by proptest without a gossip model.

Negative: on a replicated store the history may be briefly stale and its storage is bounded only once replicated deletion exists for these families; a record below `first_ordinal` that has not been reclaimed occupies storage until it is. The row and its record are two replicated facts and may arrive in either order.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (D10, § User decisions); ADR-0427, ADR-0428, ADR-0430, ADR-0431, ADR-0436, ADR-0007, ADR-0415; GH #68, #69, #337.
