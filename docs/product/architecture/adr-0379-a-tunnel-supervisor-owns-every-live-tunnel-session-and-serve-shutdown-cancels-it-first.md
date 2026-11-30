# ADR-0379 — A tunnel supervisor owns every live tunnel session and serve shutdown cancels it first

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-8; approved by the user 2026-11-29). Interface contract: feature-delta C5, C6. Evidence: spike V3 (`docs/feature/operator-tcp-tunnel/spike/findings-upgrade.md`).

## Context

`ServerHandle::shutdown` cancels the convergence loop and others, then `graceful_shutdown(deadline)`, then joins one tracker token per accepted connection (`crates/overdrive-control-plane/src/lib.rs:3055-3138`). A connection that has been upgraded no longer runs inside a request, so neither the graceful deadline nor the tracker token covers the task that pumps it. Measured: neither the tracker token nor `graceful_shutdown` ends an upgraded tunnel (`docs/feature/operator-tcp-tunnel/spike/findings-upgrade.md`). Shutdown is cooperative, never `abort()` (`.claude/rules/rust.md` § "Concurrency & async"); cancelling in-flight work at shutdown is the sanctioned exception to running superseded work to its bound (`.claude/rules/reconcilers.md` § "Superseded in-flight work runs to its bound"). A Service stop already aborts the guest stream through the owner (ADR-0173), and the guest-flow owner stops after the tunnel's users if the tunnel stage runs first.

## Decision

A `TunnelSupervisor` on the server state admits each session before the dial (the permit is held until the session ends) and tracks it under one cancellation token. `ServerHandle::shutdown` gains a first stage, beside the gateway stage and before the convergence cancel, that closes admission, cancels every session (a dial in flight included), and returns when none is live, subtracting its elapsed time from the deadline passed to axum. The stage has no timeout that could leave a session live: each session's end is bounded by construction (cancel observed at every await; the end-frame flush deadline of feature-delta C3 rule 5). A Service stop, replacement or VM exit needs no tunnel-specific code: the owner abort or reset reaches the pumps through the stream.

## Alternatives considered

- **Rely on axum's graceful shutdown and the connection tracker.** Measured not to cover upgraded connections, and cannot send a classified end. Rejected.
- **A drain bound after which remaining sessions are force-dropped or left to the owner stop.** Needs a rule for the sessions still live at the bound (force-drop skips the classified end; leaving them gives `AllocationEnded` instead of `ServeShutdown`), and the bound only exists to cover a session whose end is not already bounded. Rejected.
- **`abort()` the session tasks.** Does not stop a task blocked in I/O and skips the end frame (`.claude/rules/rust.md`). Rejected.
- **Subscribe tunnels to `lifecycle_events` to learn of a Service stop.** Duplicates the owner abort that already ends the stream, and the broadcast channel is best-effort. Rejected.

## Consequences

- Session end bounds are stated once, in feature-delta C3 rule 5 and C6.
- A pending guest write is dropped at cancellation (cancel-safe); the guest sees an abort, which is acceptable because `serve` is going away.
- One server-state type and one shutdown stage are added; nothing is persisted.
