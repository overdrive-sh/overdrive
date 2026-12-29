# ADR-0434: A write that supersedes an allocation row is a no-op when the row is absent

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D9 of `restart-history-across-replacement`).

## Context

Every allocation row reaches the store through `write_alloc_lifecycle`. Most writers (the exit observer, the stop and finalise arms, reclamation, the boot closer) read the allocation's prior row and write over it; the first-row writers (the `Pending` launch record, and the first `Running` or `Failed` row of a launch that holds no guest lease and so has no `Pending` row) have no prior. The termination record (ADR-0427) is appended when a write is the first terminal write of an allocation, and an absent superseded row has so far read as "first".

Terminal-alloc-retirement (proposed) deletes terminal allocation rows, all of them at workload deletion. A superseding writer whose read precedes the retirement and whose write follows it finds no row. Read as a first write, it recreates the retired row and appends a record, and after the history is retired at deletion that record belongs to a deleted workload and appears in the history of its redeclared successor.

## Decision

**`write_alloc_lifecycle` takes a required write basis, `Create` or `Supersede`. A `Supersede` write over an absent row writes nothing and returns `Ok(None)`.**

1. The writer states its basis: `Create` when it holds no prior row for the allocation, `Supersede` when it read one. The basis is a parameter of the one write route; there is no second route.
2. A `Supersede` over an absent row changes nothing (no row, occurrence, record or event) and returns the shape of a last-write-wins loser. The check and the write are one store mutation.
3. A `Create` write behaves as `write_alloc_lifecycle` does for an allocation with no row: a terminal first row appends its record.
4. A writer's own arm treats an absent prior as "retired, nothing to write".

## Alternatives considered

- **Nothing: an absent superseded row reads as a first write.** Violates: no duplicate or foreign record, and the incarnation boundary: a late write recreates a retired row and, after the history is retired, appends a record to a deleted workload. Build cost: none.
- **Append a record only when the row's ordinal exceeds every retained record's.** Violates: the same boundary after the history is retired, when no record is retained and a late write passes the comparison; the row is still recreated. Build cost: one comparison.
- **A second write method for supersession.** Violates: nothing in the requirements, but it makes the sole write route two routes, and the single route is what lets every terminal row be shown to carry its record. Build cost: a second method on a trait with about twenty implementers.
- **Refuse every terminal write over an absent row.** Violates: a launch with no guest lease has no `Pending` row, so its first row is legitimately terminal when the driver rejects it, and that termination would go unrecorded. Build cost: one check.

## Consequences

Positive: a retired allocation is not recreated by a late write, which is the property terminal-alloc-retirement states for allocation rows; D1's record rule needs no knowledge of retirement; the exposure of a late write after the whole teardown is closed.

Negative: a required parameter on every caller of the write route (about twelve production call sites and the test callers) and both adapters; an absent row and a last-write-wins loss are indistinguishable to the caller (both `Ok(None)`), which is the shape terminal-alloc-retirement already uses for probe writes.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.1); ADR-0427, ADR-0431, ADR-0433; `docs/feature/terminal-alloc-retirement/feature-delta.md`.
