# ADR-0415: Terminal allocation rows are retired by id through one observation-store operation

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320). Not accepted until the user approves decision D6. Replaces the previous proposal of a per-workload retirement watermark: with never-reused ids (ADR-0411) a retired id cannot be re-issued, so no watermark or mint floor is needed.

## Context

The observation store has no delete. Allocation ids are unique and never reused, so the only way a retired allocation's rows come back is a late writer that creates a row from nothing. At HEAD only the probe runner does that: `write_probe_result` upserts and its caller does not read the allocation row. Every other late writer reads the prior allocation row first and carries or abstains, and the writer in flight targets one of the newest allocations, not one outside the retention window. Kubernetes and Nomad get the same property from update-only status paths on a unique id (research F5, F10), with no watermark.

## Decision

`ObservationStore` gains `retire_allocations`, which removes, for each named terminal allocation, its `alloc_status` row, lifecycle occurrences, probe-result rows and svid-issue-status row in one atomic mutation; a named row that is not terminal refuses the whole call; an absent id is skipped; repeating the call is a no-op; no subscription event is emitted. `write_probe_result` for an allocation with no `alloc_status` row is a no-op decided in the same transaction as the write. The terminal precondition is checked by the store because removing a live allocation's row orphans a live VM or lease and no operator can repair it on the appliance.

## Alternatives considered

- **A per-workload monotone retirement watermark that rejects writes below it.** Rejected: it exists to stop id reuse and late creators; ids are never reused and the one late creator is made update-only. It would also pin newer rows behind an old blocker (head-of-line) and add a persisted table with its own envelope. For future gossip it is not obviously right either: that is GH #337's question.
- **Per-allocation tombstones with a reaper.** Rejected: age-based tombstone expiry is the Cassandra `gc_grace` and Corrosion reaper failure mode (research F13) and needs a clock.
- **Update-only `write_alloc_lifecycle` (a separate create method).** Rejected for now: the writers that can reach a retired id do not exist at HEAD; adding a create/update split touches 19 implementers and about twelve call sites to defend a path no production code takes. The shim's first-row fences are unchanged.
- **Drop the store-side terminal check.** A subtractive option: the planner only names terminal rows. Kept because the check costs a state read inside a transaction that already reads the row, and the failure it prevents (deleting a live allocation's row) is unrecoverable; the user may drop it.

## Consequences

Positive: one operation, no persisted state, no new envelope; a retired probe cannot leak a probe row. Negative: all 19 `ObservationStore` implementers gain a required method (2 adapters, 17 forwarders); retirement is single-node: gossip semantics for deleting rows are GH #337's design (a never-reused id makes a per-id delete marker sufficient there, but merge behaviour is unproven).

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.1; ADR-0411, ADR-0416.
