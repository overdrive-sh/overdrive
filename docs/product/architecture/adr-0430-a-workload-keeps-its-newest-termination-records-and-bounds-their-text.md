# ADR-0430: A workload keeps its newest termination records and bounds their text

## Status

**Accepted 2026-12-30** (decision D3 of `restart-history-across-replacement`; user ruling 8: the bounds are 10 records per workload and 4096 bytes per text). The bounds have no configuration surface; making them configurable is tracked in GH #429.

## Context

A crash loop must not grow storage without bound, and must not lose the "how many, how often" signal. The count is exact independently of retention (ADR-0428). Text in a record is authored by the guest and the driver: the capture seam bounds raw guest bytes (`BoundedCapture`), but a lossy decode can expand them about threefold, and host-authored text has no cap in tree: `DriverInternalError.detail`, `MtlsInterceptInstallFailed`, `WorkloadNetnsProvisionFailed` and the `Vm*` path and detail strings carry uncapped strings, and `VmHypervisorAbsent.searched` is an unbounded list.

## Decision

1. **The visible history of a workload is the newest `TERMINATION_RECORDS_PER_WORKLOAD` termination records, 10 (GH #429), of its current incarnation, ordered by ordinal** (ADR-0435 states how visibility is decided). The write that appends a record reclaims, in the same mutation, the oldest records beyond the bound. The reclamation is by the record's own writer and never crosses a writer's key. The record being appended is never the one reclaimed: an allocation ends for the first time while it is the highest allocation of the incarnation, so its ordinal exceeds every retained ordinal.
2. **Every text a record carries is bounded by the record constructor, `TerminationRecord::from_ended_row`, to `TERMINATION_TEXT_MAX_BYTES`, 4096 (GH #429), per string.** This covers `detail`, `stderr_tail` and every `String` payload of the typed `reason` (through a pure, exhaustive `TransitionReason::capped`, so a new reason variant does not compile until it declares its strings); a `Vec<String>` payload keeps whole leading elements up to the bound in total. The record's `terminal` claim is bounded the same way: every closed variant carries only fixed-size fields, and a `TerminalCondition::Custom` claim (no producer at HEAD) has its `type_name` cut as text and its `detail` bytes cut to the bound, flagged in `text_truncated`; it is never dropped. The cut keeps the end of the text and is made at a `char` boundary: the cut point moves forward to the next boundary, never panics for any input including a zero bound, a multibyte character or a lossy-decode U+FFFD straddling the cut is an ordinary character, and the record's `text_truncated` flag is computed after the boundary adjustment and is true exactly when any string came out shorter than it went in. The row keeps its own text unchanged. Producers are not trusted to cap: the constructor is the single choke point.
3. The "how often" signal is the visible records' end times together with the exact count. Nothing is collapsed or merged.

Worst-case storage per workload is the bound times seven capped strings (two texts, at most three strings in a reason variant at HEAD, and the two fields of a `Custom` terminal claim, which has no producer at HEAD) plus fixed fields: about 29 KiB per record and about 290 KiB per workload at the approved values (about 205 KiB with the five strings every producer at HEAD can fill); a typical record is under 1 KiB. A workload that crash-loops ten thousand times holds ten records and a count of ten thousand.

## Alternatives considered

- **Collapse identical consecutive terminations into one run record with a repeat count (Kubernetes' EventSeries).** Violates: merge-safety (the run record is rewritten by every repeat; a concurrent write discards repeats); also hides which repeat carried which text. Build cost: a mutable record and run-boundary rules.
- **Keep every record.** Violates: bounded per-incarnation storage.
- **Keep only the newest record.** Violates: showing a history (it restates the earlier depth-one limit).
- **Store the row's text uncapped, or cap only `detail` and `stderr_tail`.** Violates: bounded storage and bounded guest-controlled text: the typed reason's strings are uncapped at HEAD and the capture cap does not bound decoded text or host text.
- **Cap at each producer.** Violates: bounded storage as soon as one producer or one new reason variant is missed; there are more than ten producers and the reason enum grows. Build cost: the same caps at every site.
- **Render-time grouping of identical records in the CLI.** Not proposed: it adds no requirement; the user may add it as a separate rendering decision.

## Consequences

Positive: fixed per-workload bound; no mutation after write; the count and the visible set can be checked against each other; one function owns every cap, with proptest obligations (valid UTF-8, at most the bound, a suffix of the input, flagged iff shorter, idempotent, multibyte and U+FFFD inputs, a bound smaller than one character).

Negative: the 11th-oldest termination's detail is gone from the store (its occurrence is counted); truncated text is flagged, not hidden; the bounds have no configuration surface (a scope limitation tracked in GH #429); `TransitionReason::capped` is an exhaustive match that every new variant touches.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0427, ADR-0428, ADR-0429, ADR-0435, ADR-0078.
