# ADR-0382: Lifecycle transitions are conditional transactions

## Status

Accepted (2026-12-06, user approval of DD-2). DESIGN of `workload-deletion`, GH #211.

## Context

Create, stop, restart, delete and completion each read the head and then write several keys. The intent store's transaction offers blind puts and deletes and an atomic increment; `put_if_absent` is a separate call. Between a handler's read and its write another transition can commit: a `stop` that read `Declared` can write `/stop` after the workload was completed and its siblings removed, so the next create inherits a pre-stopped workload (US-WD-2). `rust.md` § "Check-and-act must be atomic" forbids the split. Today's submit also writes the body and the kind byte in two calls, so a crash between them leaves a body that reads as a Service.

## Decision

The intent store's transaction gains a **require operation**: a key and the value it must hold (or absent). All requires are checked inside the store's write transaction before any write; if one fails the whole batch returns the existing `Conflict` outcome with no write and no watch event. Every lifecycle transition is one transaction led by a require on the head. A handler that gets `Conflict` re-reads and re-decides; it never retries the same write. The exact operation shape and its trait contract are in the feature-delta.

## Alternatives considered

- **A per-workload mutex in `AppState`.** Rejected: correct only for one process; the HA store path (ADR-0020 lineage) would reintroduce the race and the contract would live in handlers instead of the store.
- **Stamp `/stop` and `/generation` with the incarnation so strays are inert.** Rejected: leaves strays on disk, does not cover the head transitions, changes the `/stop` value format.
- **`put_if_absent` only.** Rejected: cannot condition a write on a different key.

## Consequences

Positive: one primitive makes every transition atomic; `Conflict`, unproduced until now (ADR-0073), gets its first producer; create becomes one transaction. Negative: `stop` and `restart` become guarded transactions; every non-production store implementation (the in-tree wrappers and test doubles) gains the arm; the store trait's contract is rewritten.

Links: feature-delta § DESIGN head-transition table; ADR-0073 (`IncrementU64` precedent), ADR-0381, ADR-0389.
