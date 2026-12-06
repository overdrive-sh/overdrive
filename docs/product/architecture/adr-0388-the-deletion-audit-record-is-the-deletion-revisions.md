# ADR-0388: The deletion audit record is the deletion revision

## Status

Accepted (2026-12-06, user approval of DD-8). DESIGN of `workload-deletion`, GH #211, #265, #81; R4, D16. Closes DISCUSS OQ9.

## Context

R4 requires a bounded deletion record separate from state rows, designed with #265, with actor `unattributed` until #81. An LWW-convergent row cannot answer "did it happen" (`development.md` § "A convergent record cannot answer did it happen"), so the occurrence needs its own durable surface. #265 (a durable occurrence surface in the `ObservationStore`) is open with no ruling and must not be built here.

## Decision

The `DeletionRequested` revision (actor, request time, `--volumes`, the declared revision it withdraws) is the audit record; the completion time is recorded on the head's `Deleted` phase. The revision is intent-side, immutable, appended in the same transaction as the head change, and retained under the lineage bound (ADR-0381). The actor is an extensible enum with one variant today, `Unattributed`; #81 adds the attributed variant. The fields are the payload a `WorkloadDeleted` occurrence would carry, so #265 emits it from the revision without redesign.

## Alternatives considered

- **A separate audit key family now.** Rejected: a second bounded store holding the same facts, with its own retention, before #265 decides the surface.
- **Wait for #265.** Rejected: R4 requires the record now.
- **A tracing event only.** Rejected: not durable across restarts.

## Consequences

The record lives as long as the revision bound allows; the head keeps the deletion time until the next create overwrites it. Any endpoint client can delete until #81 and #269.

Links: ADR-0381; GH #265, #81, #269.
