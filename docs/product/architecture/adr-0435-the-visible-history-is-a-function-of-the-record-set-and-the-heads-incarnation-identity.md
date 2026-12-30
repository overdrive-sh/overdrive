# ADR-0435: The visible history is a function of the record set and the head's incarnation identity; physical deletion is local reclamation

## Status

**Accepted 2026-12-30** (decision D10 of `restart-history-across-replacement`, option Z2; user ruling 3 of 2026-12-30). The visibility rule below is accepted for the single-node `LocalObservationStore`. Replica correctness is a tracked scope limitation, GH #337 (watermark pruning of never-reused-id rows under gossip, widened to the termination-record family and the tally cell, with the checks that must hold) and GH #69 (owner-writer authorship): **a replicated observation store must not be enabled before #337 lands.**

## Context

The termination family (ADR-0427) is immutable records written by one node per key; the placement-refusal tally (ADR-0436) is a single-writer cell per node and incarnation. Two operations delete them: eviction beyond the bound (ADR-0430) and reclamation after workload deletion (ADR-0431). The production store is single-node (`LocalObservationStore`, redb), so no peer exists.

The identity is load-bearing on the single node for one reason: the history and the head are in two stores, so completion's head transaction and its reclaim are two mutations with a crash possible between them. After a crash in that gap the finished incarnation's records and cells are on disk while the workload may be redeclared. The head carries the identity of the current incarnation (ADR-0437), and every record and cell carries the identity it was written under, so no ordinal is needed to tell one incarnation's records from another's and the crash gap shows nothing wrong.

## Decision

**What a reader sees is a pure function of the records it holds and the head's incarnation identity: the newest `N` records whose identity equals the head's, and for refusals the sum of the tally cells whose identity equals the head's. Deleting a record, by eviction or by reclamation after deletion, is local storage reclamation; it is never an input to what is visible.**

1. The read accessors take the identity and return only that incarnation's records, at most `N`. A record or cell of a finished incarnation that is still on disk carries an earlier identity, so it is invisible, whether or not it consumed an ordinal and whether or not its incarnation held an allocation.
2. Eviction (ADR-0430) deletes in the writer's own mutation; reclamation (ADR-0431) deletes after the head transaction, and again at boot.
3. A tally cell is written only by its own node and is monotone for its whole life (a cell exists per incarnation, so none is reset).
4. Deletion completion never waits on the physical absence of records: it advances the head's identity first (ADR-0431), which makes every record of the finished incarnation invisible at once, and reclaims afterwards.

**Scope limitation (user ruling 2026-12-30; GH #337, GH #69).** On a replicated store this decision claims nothing: R4 (correct under gossip) and R5 (bounded storage under replicated deletion) hold on the single-node store only. The checks #337 must add before a replicated store is enabled are listed in the feature delta § D10. Record authorship on a replicated store is #69.

## Alternatives considered

- **Scope by ordinal at or above the incarnation's first ordinal (the allocation floor).** Violates: R6 for the refusal tally (a refusal consumes no ordinal, so an incarnation with refusals and no row never raises the floor, and its cell shows in the next incarnation after the crash gap), and it is a proxy that disappears if the floor is removed. Build cost: none beyond the floor.
- **Delete the finished incarnation's history before the head transaction.** Violates R2 in the crash gap (ADR-0431).
- **Visibility as a function of the record set and the head's identity (chosen).** Violations: none for R1 to R3 and R6 to R8 on the single-node store; R4 and R5 on a replicated store are deferred (above). Build cost: the accessors take the identity.

## Consequences

Positive: the single-node store, the only one that exists, is exact and bounded; the rule is a pure function, so one property (a record of another incarnation is invisible for any ordinals) is checkable by proptest; deletion completion depends on no physical state.

Negative: R4 is not claimed and R5 is not claimed on a replicated store until GH #337 lands; a record of an earlier incarnation that has not been reclaimed occupies storage until it is.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (D10, § Approvals); ADR-0427, ADR-0428, ADR-0430, ADR-0431, ADR-0436, ADR-0437; GH #69, #337.
