# ADR-0434: A write that supersedes an allocation row is a no-op when the row is absent

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320, decision D5). Not accepted until the user approves it; the user also rules whether to keep it at all (feature-delta section 2a: keep K or remove R). It was proposed first by `restart-history-across-replacement` (ruling Y2, 2026-12-30) and moved here, because the state it defends is created only by row retirement. It must land before or with the first allocation-row deletion.

## Context

Every allocation row reaches the store through `write_alloc_lifecycle`. Most writers (the exit observer, the stop and finalise arms, reclamation, the boot closer, `EndLaunch`) read the allocation's prior row and write over it. The exit observer is the only writer asynchronous to the workload's target (every other writer runs inside an awaited dispatch the scheduler serialises with the retiring evaluation). It can apply an exit over a **terminal Service row** (`allocation_attempt_transition` returns `NoChange` only for a finished Job) and re-reads the row on every retry, so its exposed window is one attempt's read-to-write interval, milliseconds. Production runs only the VM driver; in 54 real stops (kernel 7.0.0-48) the observer wrote nothing after a stop and never wrote over a terminal row, so the premise is reachable by code and not observed (`spike/findings-p2-late-writers.md`). A retirement that lands between the observer's read and its write, on the delete path where retirement follows the terminal write immediately, would find the write recreating the row (and, with ADR-0427 in place, an absent superseded row reads as a first write and appends a termination record for a retired allocation). First-row writers (the `Pending` launch record, and the first row of a launch with no guest transport) hold no prior; the start arms' final write follows a `Pending` row the same dispatch wrote, though the prior it read is `None`.

## Decision

`write_alloc_lifecycle` takes a required write basis, `Create` or `Supersede`, decided by whether the writer holds a row for that allocation id (it read one, or wrote one earlier in the same dispatch). A `Supersede` write over an absent row changes nothing (no row, occurrence, termination record or event) and returns the shape of a last-write-wins loser, `Ok(None)`; the check and the write are one store mutation. A `Create` write behaves as an allocation with no row does today. There is one write route. The assignment for every caller and the signature are in `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.2.

## Alternatives considered

- **Nothing: an absent superseded row reads as a first write.** Violates `NoResurrection`: a late observer write recreates a retired row, which no one retires until a later evaluation names it, and ADR-0427 appends a record for it.
- **Append a termination record only when the row's ordinal exceeds every retained record's.** Violates the same boundary when no record is retained (after the history is retired), and still recreates the row.
- **A second write method for supersession.** Violates the single-route property that lets every terminal row be shown to carry its record.
- **Refuse every terminal write over an absent row.** Violates the launch with no guest lease, whose first row is legitimately terminal.
- **Derive the basis from `find_prior_alloc_row` alone.** Violates the start arms' final write, which would pass `Create` over its own `Pending` row.
- **Retire only when no asynchronous writer can be in flight.** Not observable: the observer's window is not visible to the reconciler.

## Consequences

Positive: a retired allocation is not recreated by a late write; ADR-0427's record rule needs no knowledge of retirement. Negative: a required parameter on every caller (about twelve production call sites, the test callers and both adapters); an absent row and a last-write-wins loss are indistinguishable to the caller (both `Ok(None)`), which the observer maps to its existing retry that re-reads.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.2, 4 (G-4); `docs/feature/restart-history-across-replacement/feature-delta.md` (Interaction); ADR-0415, ADR-0427.
