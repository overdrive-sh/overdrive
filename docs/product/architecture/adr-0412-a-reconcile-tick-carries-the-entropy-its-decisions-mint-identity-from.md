# ADR-0412: A reconcile tick carries the entropy its decisions mint identity from

## Status

Accepted 2026-12-28 (decision D2 of `random-allocation-identity`, approved by the user). Amends ADR-0104 D2 and ADR-0108 (the issued-id ledger no longer reserves identity).

## Context

`reconcile` is pure and synchronous; `TickContext` (`now`, `now_unix`, `tick`, `deadline`) and `HydrationContext` carry no entropy. A random id must come from somewhere that keeps DST replay bit-identical and cannot create two allocations or lose one when a crash falls between issuing and starting. The runtime fsyncs the View before it dispatches actions (ADR-0035).

## Decision

The runtime draws one `TickNonce` (16 random bytes) from an `Entropy` port per evaluation and places it in `TickContext`, at the point the `TickContext` is built and before the evaluation's first `.await`. The port is a required constructor parameter of `ReconcilerRuntime` and is the boot's one `Entropy` instance, the same one the composition root gives the certificate authority. Every evaluation draws, whichever reconciler runs; no reconciler declares whether it mints. `reconcile` mints the successor's id from that nonce. A nonce is never reused: the next evaluation draws a new one, and an all-zero draw is a valid nonce. At most one id is minted per `reconcile` evaluation. Nothing about the id is derived from persisted state, so no counter or reservation is needed. Crash outcomes: before the View fsync nothing dispatches and the nonce is discarded; after the fsync and before the first row the View holds entries for an id that never existed and the next evaluation issues a new one from the held rows; after the first row that row is current. At most one allocation is created per issued id.

A `TickContext` built outside the runtime's evaluation path (the workflow-emit drain, tests) carries a nonce drawn from an injected `Entropy` or, in tests, a fixed value from a constructor that exists only under test; no zero or default nonce constructor exists.

## Alternatives considered

- **Hydrate a pre-drawn id** (entropy in `HydrationContext`, id placed in `actual`). Rejected: puts a random draw on a read path whose contract is read-only facts, and an evaluation that never mints still draws.
- **The shim mints and the reconciler observes it back.** Rejected: the budget carried to the successor and the `issued_generation` entry are written under the successor id before dispatch (ADR-0104 D3); an unknown id breaks that ordering and makes `StartAllocation` not self-describing.
- **A lazily drawn nonce (a callback on `TickContext`).** Rejected: `reconcile` would call an effect, which breaks the twin-invocation purity test and ADR-0035.
- **Draw only for reconcilers that mint (a trait constant).** Rejected: adds a trait member every reconciler and the type-erasing enum must carry, to save one 16-byte fill per non-minting evaluation. The fill is small against the View write-through fsync every evaluation already pays; the saving is not measured and a benchmark is not requested.
- **A narrower tick type for the action shim** (so the workflow-emit drain, which forwards an action the shim will never mint from, builds no nonce). Rejected: the shim reads only `tick.tick`, `tick.now` and `tick.now_unix`, but about twenty shim functions and every test that builds a `TickContext` to dispatch would change signature, to save one 16-byte fill on a rare path. One added `Entropy` parameter on the drain's constructor is less surface.
- **Entropy on `AppState`, drawn by the drain through the state.** Rejected: widens a struct constructed at many sites for one consumer; a parameter on the one function that needs it is narrower.
- **A separate `Entropy` instance for the runtime.** Rejected: a second seed knob in every simulated composition, and a second instance in the boot adapters, to avoid a one-time regeneration of goldens that print minted ids.

## Consequences

Positive: `reconcile` stays a pure function of its inputs (twin invocation with equal ticks gives equal output); DST is bit-identical under `SimEntropy`. The draw point puts the draw before any `.await`, so the draw order across concurrent evaluations is fixed by the scheduler's poll order and the seeded clock. Negative: one 16-byte `Entropy::fill` per evaluation (unmeasured); every `TickContext` constructor supplies a nonce; every `ReconcilerRuntime` constructor call supplies an `Entropy`; in a simulated composition the runtime and the other consumers of the shared `SimEntropy` each advance one stream, so values drawn after the first evaluation differ from earlier runs of the same seed (the run remains reproducible), and goldens that print minted ids or entropy-derived values are regenerated.

Links: `docs/feature/random-allocation-identity/feature-delta.md` sections 3.2, 3.3, 8, 10; ADR-0035, ADR-0086, ADR-0411.
