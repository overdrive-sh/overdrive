# ADR-0430: A workload keeps its newest termination records and bounds their text

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D3 of `restart-history-across-replacement`). The numeric bounds are the user's to approve.

## Context

A crash loop must not grow storage without bound, and must not lose the "how many, how often" signal. The count is exact independently of retention (ADR-0428). Text in a record is authored by the guest and the driver: the capture seam bounds raw guest bytes (`BoundedCapture`), but a lossy decode can expand them about threefold, and host-authored `detail` has no cap in tree.

## Decision

1. **A workload retains its newest `TERMINATION_RECORDS_PER_WORKLOAD` termination records, proposed 10, ordered by ordinal.** The write that appends a record deletes, in the same mutation, the oldest records beyond the bound. The deletion is by the record's own writer and never crosses a writer's key, the shape the ADR-0078 research approved. The record being appended is never the one deleted: an allocation ends for the first time while it is the highest allocation of the incarnation (a replacement exists only after its predecessor ended), so its ordinal exceeds every retained ordinal. The newest retained record is therefore the highest ended allocation, which is what the count (ADR-0428) reads.
2. **A record's `detail` and `stderr_tail` are each truncated to `TERMINATION_TEXT_MAX_BYTES`, proposed 4096, keeping the end, on a character boundary; a flag on the record states that either was truncated.** The row keeps its own text unchanged.
3. The "how often" signal is the retained records' end times together with the exact count. Nothing is collapsed or merged.

Worst-case storage per workload is the bound times two capped texts plus the typed reason, about 85 KiB at the proposed values; a typical record is under 1 KiB. A workload that crash-loops ten thousand times holds ten records and a count of ten thousand.

## Alternatives considered

- **Collapse identical consecutive terminations into one run record with a repeat count and first and last time (Kubernetes' EventSeries).** Violates: merge-safety (the run record is rewritten by every repeat; a concurrent write discards repeats); also hides which repeat carried which text. Build cost: a mutable record and run-boundary rules.
- **Keep every record.** Violates: bounded per-incarnation storage.
- **Keep only the newest record.** Violates: showing a history (it restates the earlier depth-one limit).
- **Store the row's text uncapped.** Violates: bounded storage and bounded guest-controlled text; the cap on the capture seam does not bound the decoded text or host `detail`.
- **Render-time grouping of identical records in the CLI.** Not proposed: it adds no requirement; the user may add it as a separate rendering decision.

## Consequences

Positive: fixed per-workload bound; no mutation after write; the count and the retained set can be checked against each other.

Negative: the 11th-oldest termination's detail is gone from the store (its occurrence is counted); truncated text is flagged, not hidden; neither bound has a configuration surface (the feature delta surfaces this as a scope limitation). Typed-reason payload strings are carried as the row carries them; the feature delta's validation item V-5 checks that every producer bounds them.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0427, ADR-0428, ADR-0429, ADR-0078.
