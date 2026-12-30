# ADR-0434: A write that supersedes an allocation row is a no-op when the row is absent

## Status

**Proposed, owned by `terminal-alloc-retirement`; moved out of `restart-history-across-replacement` (user ruling Y2, 2026-12-30). Not accepted by that feature, which neither carries nor depends on it.** The state this decision defends is created only by row retirement, so the basis, its model and its checks belong to the feature that creates the state. Obligation on terminal-alloc-retirement: this decision (the required basis on `write_alloc_lifecycle`, both adapters, every caller, the `StopAllocation` re-read) must land before or with that feature's first allocation-row deletion; that feature's owner accepts or revises it with its own decision record. That feature is not edited here. Tracked in GH #320 (terminal-alloc-retirement); the obligation is stated once, in the feature delta § Interaction with terminal-alloc-retirement.

## Context

Every allocation row reaches the store through `write_alloc_lifecycle`. Most writers (the exit observer, the stop and finalise arms, reclamation, the boot closer, `EndLaunch`) read the allocation's prior row and write over it; the first-row writers (the `Pending` launch record, and the first `Running` or `Failed` row of a launch that holds no guest lease and so has no `Pending` row) hold none. The start arms' final `Running`/`Failed` write follows a `Pending` write the same writer made, so it holds that row although the prior it read is `None`.

The termination record (ADR-0427) is appended when a write is the first terminal write of an allocation, and an absent superseded row reads as "first". Terminal-alloc-retirement (proposed) deletes terminal allocation rows, all of them at workload deletion. A superseding writer whose read precedes the retirement and whose write follows it would recreate the retired row and, with ADR-0427 in place, append a termination record to a deleted workload. At HEAD no row is deleted, so the state is production-reachable only once retirement lands, and it is retirement that creates it.

## Decision

**`write_alloc_lifecycle` takes a required write basis, `Create` or `Supersede`, decided by the row the writer holds. A `Supersede` write over an absent row writes nothing and returns `Ok(None)`.**

1. The writer states its basis: `Supersede` when it read a row for the allocation or wrote one earlier in the same dispatch (the `Pending` row), `Create` only when it holds none. The basis is a parameter of the one write route; there is no second route.
2. A `Supersede` over an absent row changes nothing (no row, occurrence, record or event) and returns the shape of a last-write-wins loser. The check and the write are one store mutation.
3. A `Create` write behaves as `write_alloc_lifecycle` does for an allocation with no row: a terminal first row appends its record.
4. A writer's own arm treats an absent prior as "retired, nothing to write".
5. A `Create` writer cannot land after the workload's deletion has begun to retire history: its write happens inside a dispatch, the delete handler ends an in-flight launch through its lane signal inside that evaluation, and the teardown evaluation of the same target is admitted only after that evaluation completes (one evaluation per target).

## Alternatives considered

- **Nothing: an absent superseded row reads as a first write.** Violates: no duplicate or foreign record, and the incarnation boundary: a late write recreates a retired row and appends a record to a deleted workload. Build cost: none.
- **Append a record only when the row's ordinal exceeds every retained record's.** Violates: the same boundary after the history is retired, when none is retained and a late write passes the comparison; the row is still recreated.
- **A second write method for supersession.** Violates nothing in the requirements, but makes the sole write route two routes, and the single route is what lets every terminal row be shown to carry its record.
- **Refuse every terminal write over an absent row.** Violates: a launch with no guest lease has no `Pending` row, so its first row is legitimately terminal, and that termination would go unrecorded.
- **Derive the basis from `find_prior_alloc_row` alone.** Violates: the start arms' final write would pass `Create` over its own `Pending` row, so a late write cannot be told from a first one.

## Consequences

Positive: a retired allocation is not recreated by a late write, which is the property terminal-alloc-retirement states for allocation rows; D1's record rule needs no knowledge of retirement.

Negative: a required parameter on every caller of the write route (about twelve production call sites, the test callers and both adapters); an absent row and a last-write-wins loss are indistinguishable to the caller (both `Ok(None)`). Retirement lands it before its first row deletion; `restart-history-across-replacement` ships without it and its ADR-0427 rule reads an absent superseded row as a first write, which is exact while no row is deleted.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ Interaction with terminal-alloc-retirement); ADR-0427; `docs/feature/terminal-alloc-retirement/feature-delta.md`.
