# ADR-0428: The terminations of an incarnation are counted from the allocation ordinals, not stored

## Status

**Accepted 2026-12-30** (decision D2 of `restart-history-across-replacement`; user ruling 4: sequencing approved). Its dependency, validation item V-1 of the feature delta, is **Held** at origin/main 452f302d8, where random-allocation-identity has landed (row-derived mint `issued_ordinal`, ordinal-unit floor); the trace and its stated premise (one allocation slot per workload while replica placement is unimplemented) are recorded in the feature delta. `AllocFloor::first_ordinal()` is new pub API in `overdrive-core` that this decision adds.

## Context

The count shown to the operator must be exact however many terminations occurred, while the retained records are bounded (ADR-0430). A stored count needs a writer that increments it; every writer of a terminal row is a different task, and the store merges rows by last-write-wins now and by gossip later.

The workload's allocations are numbered by `AllocationOrdinal` (random-allocation-identity): minted by `WorkloadLifecycle` as the highest held in-scope ordinal plus one, never below the incarnation's first ordinal; a replacement is created only from a terminal predecessor (ADR-0433 makes that hold for a `Pending` predecessor too); the current allocation is never retired while the workload is declared. So the allocations of an incarnation are ordinals first, first+1, …, latest, and every one below the latest has ended. Every ended allocation has a record (ADR-0427) and the newest records are kept (ADR-0430), so the highest ended ordinal is always the ordinal of a retained record.

Allocation rows are retired at deletion (terminal-alloc-retirement, accepted), and a workload that is `Deleting` can hold no current row. A count read from the current row falls to zero then, while the history it sits beside is still shown.

## Decision

**The number of terminations of the current incarnation is computed on read from the incarnation's first ordinal and the ordinal of the newest retained termination record. No count is stored.**

`terminations = (newest_record - first_ordinal) + 1`, where `newest_record` is the highest ordinal among the visible records of the head's incarnation (ADR-0435, ADR-0437) and `first_ordinal` is the incarnation's first ordinal as the mint defines it, `AllocFloor::first_ordinal()` (`max(floor, 1)` of the head's floor while the floor exists, 1 if it is removed); it is `0` when no record is visible. `restarts = latest_allocation - first_ordinal`, `0` when no allocation row is in scope: under V-1 the incarnation's allocations are `first_ordinal..=latest` and every one after the first is a restart. `restarts` reads no record, so it has no second formula to keep equal to the count's. It is read while the workload is `Declared` and is absent while it is `Deleting`, because it needs the latest allocation row that retirement removes. The operator-facing `Restarts` is `restarts`; the history shows every termination including the newest.

The count is independent of how many records are retained (ADR-0430), of retirement of allocation rows, and of the writer that ended each allocation. It reads the same source as the history, so the two cannot disagree: after the history is retired at deletion (ADR-0431) both are empty.

## Alternatives considered

- **A counter on a per-workload mutable row.** Violates: merge-safety (a concurrent merge discards an increment permanently) and no loss or double count (each writer reads, increments and writes a shared row). Build cost: one row.
- **A sequence number stored on each record, one more than the newest retained record's.** Violates: merge-safety when writers on different nodes assign concurrently (two records can take the same number and the maximum undercounts). Build cost: a field and a chained read in the write.
- **Count the retained records.** Violates: exact count beyond the retention bound, or the storage bound if nothing is evicted.
- **Collapse identical repeats into run rows with a repeat count (the EventSeries shape).** Violates: merge-safety (a run row is mutated by every repeat). Build cost: a mutable row plus run-boundary rules.
- **Derive from the current allocation row and the first ordinal.** Violates: showing the count of the current incarnation while the workload is `Deleting` (retirement removes the current row, so the count falls while the history is still shown); and a late write over a retired row cannot be told from the current. Build cost: none, and it needs no record read.
- **Derive from the newest retained record's ordinal (chosen).** Violations: none, given V-1. Its dependencies are stated: the count is exact only while ordinals are dense, every allocation below the latest has ended, and the newest ended allocation's record is retained. The first two are properties of the mint and the replacement fence (random-allocation-identity, ADR-0433); the third follows from the atomic record write (ADR-0427) and the newest-kept bound (ADR-0430). A gap or a live lower allocation would make the count wrong without any visible error, so the Quint model of this feature restates the mint and fence and checks the count against a ghost tally of terminations (hazard: a mint that skips an ordinal).

## Consequences

Positive: no stored state to lose, double count or merge; a crash at any point leaves the count unchanged because it is a pure function of records that are written atomically with their rows; the count is exact while the workload is `Deleting`.

Negative: the count is coupled to the ordinal's contract and to the record family. When terminal-alloc-retirement removes the floor (ADR-0420, accepted; delivered after this decision's slice), `first_ordinal` becomes 1 and nothing else changes, because records are scoped by the incarnation identity, not by ordinal (ADR-0437); if a path ever creates an allocation while a lower one is live, this ADR is reopened. The count excludes launches refused at guest-network admission, which write no allocation and are recorded and counted separately (ADR-0338, ADR-0436). `Restarts` is not shown for a `Deleting` workload. On a replicated store the count would be eventually exact (a node that has not merged the newest record under-counts until it does); that claim is deferred to the replicated-store design (ADR-0435, GH #337).

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0427, ADR-0430, ADR-0431, ADR-0433, ADR-0435, ADR-0436, ADR-0338, ADR-0384, ADR-0411; `docs/feature/random-allocation-identity/feature-delta.md`.
