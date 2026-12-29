# ADR-0432: The allocation row no longer carries `last_terminated` and `restart_count`

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D5 of `restart-history-across-replacement`). On approval it supersedes ADR-0078 D1 to D5 in the parts that define `last_terminated`, `restart_count`, `CrashFacts` and their wire and CLI projections; ADR-0078's problem statement and its ruling that a crash must be observable stand. ADR-0078 is implemented, so the supersession is recorded there with a date.

## Context

With ADR-0427 the history and its count come from the termination records and the ordinals. The two row fields then restate the same facts from a different source. They are never populated in production (a restart creates a new key, so the same-key derivation has no producer), so the row shows `restart_count 0` beside a history that shows terminations, and the `Restarts` column and the `last terminated:` block would contradict the history.

## Decision

**`AllocStatusRow` drops `last_terminated` and `restart_count` and gains `ended_at` (ADR-0427). `LastTerminated`, `CrashFacts`, the snapshot constructor, `LastTerminatedBody`, the per-row `restart_count` on the wire and the per-row `Restarts` column are deleted.** The history and the restart count are read from the termination history of the workload (the feature delta's wire contract).

The layout change is one version bump of `AllocStatusRowEnvelope` per ADR-0048, in one commit, with the golden-bytes fixture for the prior version unchanged except as that ADR's documented regeneration procedure requires. The prior version converts by dropping the two fields and setting `ended_at` to `None`. A converted terminal row has no end time and no record; the store's end-time rule applies to writes that append a record, and a terminal-to-terminal write forwards the stored value, so a converted row is never refused (ADR-0427).

## Alternatives considered

- **Keep both fields, populated from the record chain.** Violates: a single source for the count and the history (two stores of one fact that can drift) and the rule against persisting derived state. Build cost: none beyond a writer.
- **Keep them and leave them as they are.** Violates: the count shown to the operator (a literal zero beside a non-empty history).
- **Edit the current layout in place and reset the stored data.** Violates: ADR-0048's rule that a layout change takes a new envelope version; the redb file of any existing node is unreadable. Build cost: lower.

## Consequences

Positive: one source for crash facts; the wire and the CLI have no field that production never populates.

Negative: an envelope version bump with its fixtures; the wire contract changes (the OpenAPI schema loses `restart_count` and `last_terminated` on the row body and gains `terminations` on the response); roughly the blast radius ADR-0078 D4 measured (struct literals across the tests); the acceptance tests that encode the same-key rule are deleted with the code they defended.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0078, ADR-0048, ADR-0427.
