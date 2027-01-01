# ADR-0427: A termination of an allocation is an immutable record written in the same write that ends it

## Status

**Accepted 2026-12-30** (decision D1 of `restart-history-across-replacement`; user ruling 2026-12-30: D1 approved unchanged). It is the family and the write rule; the count (ADR-0428), the retention bound (ADR-0430), the incarnation scope (ADR-0431) and the removal of the old row fields (ADR-0432) are separate decisions. It takes over the part of ADR-0078 that makes a crash durably observable, and ADR-0078's rejected Alt-C is taken in the bounded form its research approved.

## Context

ADR-0078 made a crash observable by carrying `last_terminated` and `restart_count` on the allocation row, derived from the row a write supersedes at the same key. It rejected an append-only crash table "on cost and sequencing, not correctness", on the premise that two additive fields close the gap with no new primitive, and named a falsifiable revisit trigger: an operator needs the cause of crash N-1 while crash N is current.

The premise no longer holds. ADR-0105 and ADR-0411 give every replacement a fresh, never-reused allocation id, so the same-key supersession never occurs in production: a successor's first row has no prior row and `describe` shows `Restarts 0` and no `last terminated:` after a crash. The only record of each past crash is its own predecessor row, and the sibling feature `terminal-alloc-retirement` (accepted) deletes terminal rows outside a window of the six newest. The trigger is met: the requirement is that the history of the current incarnation is shown, not only its last crash.

The accepted occurrence table (`alloc_lifecycle_occurrences`) is keyed by allocation, bounded at 64 per allocation, carries no wall-clock time and no `stderr_tail` field, and is deleted with the allocation by retirement. It cannot carry a per-workload history.

Requirements: every termination of an allocation is observable (crashes, probe kills, operator restarts, platform reclamation, rejected and failed launches, launches abandoned by a control-plane crash); the history survives row retirement, control-plane restart and crash at any point; nothing a concurrent merge can silently discard (ADR-0078 disqualified a last-N blob under whole-row last-write-wins).

## Decision

**Each termination of an allocation is one immutable record, keyed by the workload, the incarnation and the allocation's ordinal, appended by the same store mutation that writes the allocation's first terminal row.**

1. `ObservationStore::write_alloc_lifecycle`, the sole authoring route for `AllocStatusRow`, appends one termination record in the same atomic mutation that installs the row and its occurrence, when and only when the write is the first terminal write of that allocation: the row's state is terminal and the row it supersedes is non-terminal, unreadable or absent. An absent superseded row reads as a first write, which is exact while no allocation row is ever deleted (HEAD); when terminal-alloc-retirement begins deleting rows it first lands the write basis that makes a late write over a retired row a no-op (ADR-0434, accepted, owned by that feature); a `Supersede` write over an absent row installs no row and so appends no record. A terminal-to-terminal write (the reconciler's re-stamp with a terminal claim) appends nothing. A write that does not dominate the stored row changes nothing, including the record set. For an allocation that a stopper ends, the first terminal write is the exit observer's, joined with the standing stop intent, so the record carries the observed end and the stopper's cause beside it (ADR-0439, ADR-0441, both accepted 2026-12-31).
2. The record is keyed `(workload, incarnation, ordinal)`; the incarnation is the allocation row's (ADR-0437), fixed when the allocation was issued. The ordinal is unique within an incarnation (random-allocation-identity), so one allocation yields at most one record; an existing record at the key is never replaced, and a record of another incarnation can never occupy the key.
3. The record carries what a reader needs and nothing beyond this list: terminal state, typed reason, driver or OS text, terminal claim (the wire `exit_code` and stop cause derive from it), `stderr_tail`, the generation's `started_at`, and `ended_at`; and, copied from the row, the standing stop intent and the observed exit (`stop_intent`, `observed_exit`; ADR-0441, feature delta § 3.1 and § 3.4c). It carries no `node_id`: no reader needs it and a single node writes each ordinal. Free text, including the typed reason's strings, is bounded by the record constructor (ADR-0430).
4. **This ADR owns `ended_at`.** It is a field of the terminal row, supplied by every terminal writer from its injected clock and forwarded unchanged by a terminal-to-terminal write. A write that would append a record from a terminal row without it returns the record constructor's typed error (`MissingEndTime`, passed through) and writes nothing; there is no separate store error variant. The record's time is the row's.
5. The record family is read through an accessor, not a subscription: it is not an `ObservationRow` variant, like the occurrence family. What a reader sees is decided by ADR-0435.

Every path that ends an allocation passes through the sole write route, so no writer can end an allocation without recording it, and no writer can record without ending. There is no window between row and record for a crash to fall into.

## Alternatives considered

Each lists the requirements it violates.

- **Inherit the two row fields at the first row of the replacement (the earlier proposal).** Violates: every-termination-observable (an allocation that never ran either overwrites the inherited crash or is not counted; an operator stop followed by a fresh placement resets the count), history to a bound (depth one), and merge-safety (the count rides a whole-row write and a lost write loses the increment forever, ADR-0078 D3). Build cost: lowest.
- **Derive at read time from the allocation rows and their occurrences.** Violates: survival of retirement (retirement deletes both), exact count beyond the retained rows. Build cost: no new storage.
- **One mutable per-workload history row with a counter and the last N entries.** Violates: merge-safety (the disqualified blob; a concurrent write discards the whole list), no loss or double count across writers (every writer must read-modify-write one row). Build cost: one row type.
- **Immutable per-termination records written by a separate call after the terminal row.** Violates: every-termination-observable and crash safety (a crash between the two writes leaves a terminated allocation with no record, and the next write never revisits it). Build cost: one more call per writer.
- **Re-key the occurrence table by workload and exempt terminal occurrences from retirement.** Violates: bounded history (the table holds every transition, so a window of N holds roughly N/3 terminations), time and `stderr_tail` (absent from the occurrence), and the retirement contract it would have to amend. Build cost: an amendment to a proposal.

The chosen option violates none. Build cost, stated and not weighed: a new accessor-only row family with its envelope, two read/retire methods on a trait with about twenty implementers, two row fields (`ended_at`, `incarnation`), a bounded eviction, and a conformance extension.

## Consequences

Positive: the history is stored once, each fact has one writer for its lifetime, and a merge cannot lose a record that a different key holds; the sole write route makes an unrecorded termination unrepresentable.

Negative: the terminal row gains `ended_at`, so every terminal writer needs a wall clock (the exit observer and the boot launch-closer thread theirs in); reclamation of the oldest record happens in the writer's mutation, the same local reclamation the occurrence family performs, and is not a correctness input (ADR-0435); an undecodable record is skipped with a warning, as for every observation row. On a replicated store the row and its record are two replicated facts that would agree once merged; that is deferred to the replicated-store design (ADR-0435, GH #337).

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0078, ADR-0105, ADR-0411, ADR-0428, ADR-0430, ADR-0431, ADR-0432, ADR-0433, ADR-0435, ADR-0437; ADR-0434 (owned by terminal-alloc-retirement); `docs/feature/random-allocation-identity/feature-delta.md`; `docs/feature/terminal-alloc-retirement/feature-delta.md`.
