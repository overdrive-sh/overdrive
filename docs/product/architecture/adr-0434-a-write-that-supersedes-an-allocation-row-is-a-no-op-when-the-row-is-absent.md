# ADR-0434: A write that supersedes an allocation row is a no-op when the row is absent

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320, decision D5). Not accepted until the user approves it; the user also rules whether to keep it at all (feature-delta section 2a: keep K or remove R). **D8 (ADR-0420) is coupled to this ruling and is offered only with K.** It was proposed first by `restart-history-across-replacement` (ruling Y2, 2026-12-30) and moved here, because the state it defends is created only by row retirement. It must land before or with the first allocation-row deletion.

## Context

Every allocation row reaches the store through `write_alloc_lifecycle`. Most writers (the exit observer, the stop and finalise arms, reclamation, the boot closer, `EndLaunch`) read the allocation's prior row and write over it. The exit observer is the only writer asynchronous to the workload's target; every other writer runs inside an awaited dispatch the scheduler serialises with the retiring evaluation (`vm-reclamation` and the stop arm exclude each other through the VM supervision slot). The observer reads at `exit_observer.rs:506` and writes at `:592`, and each retry re-runs the whole attempt.

**Re-traced at HEAD (design review round 1, finding S-H2).** An operator stop or a delete emits no `ExitEvent`: `VmDriver::stop` moves the entry to `EndingInFlight` (`vm_driver.rs:2157`), the watcher sends only when `try_begin_ending` still finds it `Live` (`:2725`), and the only send is `:2750`, after `cleanup_driver_artifacts` (`:2730`). The observer therefore writes only for a natural exit, and the delete path has no observer write (0 of 54 stops, `spike/findings-p2-late-writers.md`). The residual interleaving is a natural exit racing a delete: the observer reads, a terminal write and a whole retiring evaluation land, then the observer writes. No guard orders retirement after the observer's read, because the scope is removed and the lease released before the event is sent; the exclusion is timing only (one attempt's read-to-write interval against two fsyncs and a node-wide scan), so the window needs an observer stall. Reachable by code, narrow, unmeasured.

**Under restart-history D13 and R27 as that artifact records them** (every exit, including a stop's, is reported and recorded by the observer, which retains the exit and retries the row write until durable, holding the claim) the window is a store outage: a retained write pending while another writer ended the row and a retirement committed. Without this decision the retry would recreate the row and ADR-0427 would append a second termination record for the allocation, a duplicate that feature forbids (its R3). Those rulings are open from the user's position; the recommendation below holds under either.

## Decision

`write_alloc_lifecycle` takes a required write basis, `Create` or `Supersede`, decided by whether the writer holds a row for that allocation id (it read one, or wrote one earlier in the same dispatch). A `Supersede` write over an absent row changes nothing (no row, occurrence, termination record or event) and returns the shape of a last-write-wins loser, `Ok(None)`; the check and the write are one store mutation. A `Create` write behaves as an allocation with no row does today. There is one write route. The assignment for every caller and the signature are in `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.2.

## Alternatives considered

- **Remove this decision (R).** Violates "a `Deleted` workload holds no rows" and, under restart-history R27, the no-duplicate-record property, in the window above; correct only if the observer's window stays milliseconds. Removes the required parameter.
- **Nothing: an absent superseded row reads as a first write.** Same as R.
- **Append a termination record only when the row's ordinal exceeds every retained record's.** Violates the same boundary when no record is retained (after the history is retired), and still recreates the row.
- **A second write method for supersession.** Violates the single-route property that lets every terminal row be shown to carry its record.
- **Refuse every terminal write over an absent row.** Violates the launch with no guest lease, whose first row is legitimately terminal.
- **Derive the basis from `find_prior_alloc_row` alone.** Violates the start arms' final write, which would pass `Create` over its own `Pending` row.
- **Retire only when no asynchronous writer can be in flight.** Not observable: the observer's window is not visible to the reconciler.

## Consequences

Positive: a retired allocation is not recreated by a late write under either observer behaviour; ADR-0427's record rule needs no knowledge of retirement. Negative: a required parameter on every caller (about twelve production call sites, the test callers and both adapters); an absent row and a last-write-wins loss are indistinguishable to the caller (both `Ok(None)`), which the observer maps to its existing retry that re-reads.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 2a, 3.2, 4 (G-4); `docs/feature/restart-history-across-replacement/feature-delta.md` (Interaction); ADR-0415, ADR-0420, ADR-0427.
