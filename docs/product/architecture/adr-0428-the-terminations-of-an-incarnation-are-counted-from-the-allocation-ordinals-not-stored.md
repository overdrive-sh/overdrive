# ADR-0428: The terminations of an incarnation are counted from the allocation ordinals, not stored

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D2 of `restart-history-across-replacement`). The recommendation is conditional on validation item V-1 of the feature delta (contract-shaping, to be run before approval): if V-1 is falsified, no evaluated option is free of violations and the decision returns to the user.

## Context

The count shown to the operator must be exact however many terminations occurred, while the retained records are bounded (ADR-0430). A stored count needs a writer that increments it; every writer of a terminal row is a different task, and the store merges rows by last-write-wins now and by gossip later.

The workload's allocations are numbered by `AllocationOrdinal` (random-allocation-identity): minted by `WorkloadLifecycle` as the highest held in-scope ordinal plus one, never below the incarnation's first ordinal; a replacement is created only from a terminal predecessor; the current allocation is never retired while the workload is declared. So the allocations of an incarnation are ordinals first, first+1, …, current, and every one below the current has ended.

## Decision

**The number of terminations of the current incarnation is computed on read from the incarnation's first ordinal and the current allocation. No count is stored.**

`terminations = (current.ordinal - first_ordinal) + (1 if current is terminal, else 0)`, where `current` is the in-scope allocation row of the highest ordinal, `first_ordinal` is `max(floor, 1)` of the workload head's floor, and an incarnation with no allocation has zero. `restarts` is `terminations` minus one when the current allocation is terminal: the terminations that a later allocation followed. The operator-facing `Restarts` is `restarts`; the history shows every termination including the current one.

The count is independent of which termination records remain (ADR-0430), of retirement of old rows, and of the writer that ended each allocation.

## Alternatives considered

- **A counter on a per-workload mutable row.** Violates: merge-safety (a concurrent merge discards an increment permanently) and no loss or double count (each writer reads, increments and writes a shared row). Build cost: one row.
- **A sequence number stored on each record, one more than the newest retained record's.** Violates: merge-safety when writers on different nodes assign concurrently (two records can take the same number and the maximum undercounts). Build cost: a field and a chained read in the write.
- **Count the retained records.** Violates: exact count beyond the retention bound, or the storage bound if nothing is evicted.
- **Collapse identical repeats into run rows with a repeat count (the EventSeries shape).** Violates: merge-safety (a run row is mutated by every repeat). Build cost: a mutable row plus run-boundary rules.
- **Derive from ordinals (chosen).** Violations: none, given V-1. Its dependency is stated: the count is exact only while ordinals are dense and every allocation below the current has ended, which is a property of the mint and the replacement fence in random-allocation-identity. A gap or a live lower allocation would make it wrong without any visible error, so the Quint model of this feature includes the mint and fence rules and checks the count against a ghost tally of terminations (hazard: a mint that skips an ordinal).

## Consequences

Positive: no stored state to lose, double count or merge; a crash at any point leaves the count unchanged because it is a pure function of rows that are written atomically.

Negative: the count is coupled to the ordinal's contract. If terminal-alloc-retirement lands its proposed removal of the floor, `first_ordinal` becomes 1 and nothing else changes; if a path ever creates an allocation while a lower one is live, this ADR is reopened. The count excludes launches refused at guest-network admission, which write no allocation (ADR-0338; the feature delta's decision D6).

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0427, ADR-0431, ADR-0338, ADR-0384, ADR-0411; `docs/feature/random-allocation-identity/feature-delta.md`.
