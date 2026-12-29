# ADR-0427: A replacement allocation inherits the crash history of the allocation it replaces

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D1 of `restart-history-across-replacement`). On approval it amends ADR-0078 (D1 postconditions, D2 builder contract; ADR-0078 is implemented, so the amendment is recorded there with a date). It does not change ADR-0105, ADR-0411 or ADR-0413.

## Context

ADR-0078 made a crash durably observable by carrying `last_terminated` (a depth-1 snapshot of the terminal row) and a monotone `restart_count` on the allocation row, derived from the row a write supersedes at the same allocation key. That derivation assumed a restart writes the next row of the same key. ADR-0105 and ADR-0411 gave every replacement a fresh, never-reused allocation id, so a restart now creates a new key whose first row has no prior row. The successor therefore starts at `restart_count = 0` and `last_terminated = None`: after crash and recovery, `overdrive workload describe` shows `Restarts 0` and no `last terminated:` block on the running allocation. Each crash survives only as its own predecessor row, and the sibling feature `terminal-alloc-retirement` (proposed) retires those rows outside a window of six ordinals.

## Decision

**The first row of a replacement allocation carries the crash history of the allocation it replaces: its `last_terminated` is the snapshot of the terminal predecessor, and its `restart_count` continues the predecessor's count.** Every later row of the replacement forwards both fields from its own prior row. The current allocation's row is therefore self-sufficient: the crash history does not depend on any other row staying retained. The same-key recovery rule of ADR-0078 (snapshot and increment when a terminal row is superseded at the same key) has no producer since ids are never reused, and is removed rather than kept as a second path. The counting rule is ADR-0428.

## Alternatives considered

- **Derive at read time from ordinal-ordered predecessor rows, and remove ADR-0078's two fields.** Rejected. The result is capped by whatever rows are retained: with retirement's window of six the count cannot exceed six and every crash older than the window disappears, which is the defect this decision exists to remove. It also removes fields the operator surface already renders and needs a row-layout change.
- **A workload-level history record (a new observation row family).** Rejected. It survives retirement, but adds a row family, a writer with a read-modify-write race, store trait surface across every `ObservationStore` implementer, and a teardown stage to remove it with the workload; the two fields it would duplicate already exist on the row, already render, and are O(1).
- **Reuse the predecessor's allocation id on restart.** Rejected by ADR-0105 and ADR-0411.
- **Keep the same-key rule beside inheritance.** Rejected: no write supersedes a terminal row at the same key, so the rule defends a state Overdrive cannot reach.

## Consequences

Positive: the successor row shows the true `Restarts` and `last terminated:` immediately; the history survives retirement of every predecessor; no new store surface, no row-layout change, no wire or CLI change; storage stays O(1) in crash-loop depth.

Negative: the first-row writers of a restart successor must name the predecessor, which changes the row builder's contract (feature delta section 3.2) and flips test assertions that encode the zero reset. History is depth-1 as in ADR-0078: the detail of crash N-1 is lost once crash N is snapshotted. The `terminated_at` stamp in the snapshot names a row that may later be retired; it stays a coordinate, not a reference.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0078, ADR-0105, ADR-0411, ADR-0413, ADR-0428; `docs/feature/terminal-alloc-retirement/feature-delta.md`.
