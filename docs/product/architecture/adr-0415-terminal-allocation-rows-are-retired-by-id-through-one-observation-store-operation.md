# ADR-0415: Terminal allocation rows are retired by id through one observation-store operation

## Status

Accepted 2026-12-31 (DESIGN of `terminal-alloc-retirement`, GH #320, decision D4, approved by the user as recommended). The probe write that follows the allocation row is its own decision, ADR-0448.

## Context

The observation store has no delete: the only `remove` on any observation table is the per-allocation occurrence eviction inside `write_alloc_lifecycle`. An allocation leaves four row families: its `alloc_status` row, its `alloc_lifecycle_occurrences`, its probe-result rows and its `workload_svid_issue_status` row. Allocation ids are random and never reused (ADR-0411), so a retired id cannot come back by minting. The rows of one allocation live in one redb database, so one write transaction can remove them together. Writers of these families other than the exit observer and the probe runner run inside an awaited dispatch of the workload's target, which the scheduler serialises with the evaluation that retires. The planner (ADR-0416, ADR-0417) names only terminal rows; no writer moves an allocation from a terminal state back to a non-terminal one.

## Decision

`ObservationStore` gains `retire_allocations(alloc_ids)`. For each named allocation it removes the four row families in one atomic mutation. An id with no row is skipped; repeating the call changes nothing; the empty set opens no transaction; no subscription event is emitted. The same mutation folds the removed status rows' SVID issue-failure counts into the per-workload total of ADR-0449. Naming only terminal rows is the planner's promise; the store does not check it. The exact signature and contract are in `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.1.

## Alternatives considered

- **A per-workload monotone retirement watermark that rejects writes below it.** Violates nothing required but defends a failure that does not exist: ids are never reused, and the one late creator of a probe row is made conditional (ADR-0448). It would add a persisted table and an envelope and pin newer rows behind an old blocker.
- **Per-allocation tombstones with a reaper.** Violates the no-clock property: age-based tombstone expiry is the Cassandra `gc_grace` and Corrosion reaper failure mode (research F13), and it needs a clock in the retention rule.
- **Retire inside `write_alloc_lifecycle` as an eviction of the oldest rows (as the occurrence ring does).** Violates the guards: the store knows no lease, scope or count basis, so it would delete rows other owners still read.
- **Keep a store-side terminal check (refuse the whole call with a typed error when a named row is non-terminal).** Violates "no more than correct" (`design.md`): it defends only a planner defect, because no writer produces a terminal-to-non-terminal transition; the planner's named set is a subset of terminal rows by its own definition and by a proptest. It is the more defensive option; its cost is one state read per id inside the transaction, a new error variant and a refusal path with its own failure projection. The exposure of dropping it is stated in feature-delta section 3.1: a planner defect that names a live row removes it and orphans its VM or lease, and the gate against that defect is the planner proptest. The user ruled against the check (D4).

## Consequences

Positive: one operation, no persisted state, no new envelope, no new error variant. Negative: all 20 `ObservationStore` implementers gain a required method (2 adapters, 18 forwarders); retirement is single-node: deleting rows under gossip merge is GH #337's question (a never-reused id makes a per-id delete marker sufficient there, but merge behaviour is unproven).

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.1, 4 (G-1); ADR-0411, ADR-0416, ADR-0434, ADR-0448; GH #337.
