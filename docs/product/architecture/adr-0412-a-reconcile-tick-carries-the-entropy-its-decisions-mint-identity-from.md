# ADR-0412: A reconcile tick carries the entropy its decisions mint identity from

## Status

Proposed (DESIGN of `random-allocation-identity`). Not accepted until the user approves decision D2. Amends ADR-0104 D2 and ADR-0108 (the issued-id ledger no longer reserves identity). The optional boot probe (D5) is a proposal the user adds or declines.

## Context

`reconcile` is pure and synchronous; `TickContext` (`now`, `now_unix`, `tick`, `deadline`) and `HydrationContext` carry no entropy. A random id must come from somewhere that keeps DST replay bit-identical and cannot create two allocations or lose one when a crash falls between issuing and starting. The runtime fsyncs the View before it dispatches actions (ADR-0035).

## Decision

The runtime draws one `TickNonce` (16 random bytes) from its injected `Entropy` port per evaluation and places it in `TickContext`. `reconcile` mints the successor's id from that nonce. A nonce is never reused: the next evaluation draws a new one. At most one id is minted per `reconcile` evaluation. Nothing about the id is derived from persisted state, so no counter or reservation is needed. Crash outcomes: before the View fsync nothing dispatches and the nonce is discarded; after the fsync and before the first row the View holds entries for an id that never existed and the next evaluation issues a new one from the held rows; after the first row that row is current. At most one allocation is created per issued id.

Proposal D5: at composition the runtime draws two nonces and refuses to start with a structured `health.startup.refused` event if they are equal or all-zero, because identity uniqueness now rests on the entropy source being honest (Earned Trust). Cost: two draws at boot. It is not required by a reachable production failure on the supported OS (getrandom blocks until seeded); the user decides.

## Alternatives considered

- **Hydrate a pre-drawn id** (entropy in `HydrationContext`, id placed in `actual`). Rejected: puts a random draw on a read path whose contract is read-only facts, and an evaluation that never mints still draws.
- **The shim mints and the reconciler observes it back.** Rejected: the budget carried to the successor and the `issued_generation` entry are written under the successor id before dispatch (ADR-0104 D3); an unknown id breaks that ordering and makes `StartAllocation` not self-describing.
- **A lazily drawn nonce (a callback on `TickContext`).** Rejected: `reconcile` would call an effect, which breaks the twin-invocation purity test and ADR-0035.

## Consequences

Positive: `reconcile` stays a pure function of its inputs (twin invocation with equal ticks gives equal output); DST is bit-identical under `SimEntropy`. Negative: one 16-byte `Entropy::fill` per evaluation (unmeasured, negligible against hydration; a benchmark request is not made), and every `TickContext` constructor supplies a nonce.

Links: `docs/feature/random-allocation-identity/feature-delta.md` sections 3.1, 3.2, 8; ADR-0035, ADR-0086, ADR-0411.
