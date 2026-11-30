# ADR-0379 — A tunnel supervisor owns every live tunnel session and serve shutdown cancels it first

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-8; approved by the user 2026-11-29). Interface contract: feature-delta C5, C6. Evidence: spike V3 (`docs/feature/operator-tcp-tunnel/spike/findings-upgrade.md`).

## Context

`ServerHandle::shutdown` cancels the convergence loop and others, then `graceful_shutdown(deadline)`, then joins one tracker token per accepted connection (`crates/overdrive-control-plane/src/lib.rs:3055-3138`). A connection that has been upgraded no longer runs inside a request, so neither the graceful deadline nor the tracker token covers the task that pumps it. Measured: neither the tracker token nor `graceful_shutdown` ends an upgraded tunnel (`docs/feature/operator-tcp-tunnel/spike/findings-upgrade.md`). Shutdown is cooperative, never `abort()` (`.claude/rules/rust.md` § "Concurrency & async"); cancelling in-flight work at shutdown is the sanctioned exception to running superseded work to its bound (`.claude/rules/reconcilers.md` § "Superseded in-flight work runs to its bound"). A Service stop already aborts the guest stream through the owner (ADR-0173), and the guest-flow owner stops after the tunnel's users if the tunnel stage runs first.

## Decision

A `TunnelSupervisor` on the server state admits each session before the dial (the permit is held until the session ends) and tracks it under one cancellation token. `ServerHandle::shutdown` gains a first stage, beside the gateway stage and before the convergence cancel, that closes admission, cancels every session (a dial in flight included), and returns when none is live, subtracting its elapsed time from the deadline passed to axum. The stage has no timeout that could leave a session live: each session's end is bounded by construction (cancel observed at every await; the end-frame flush deadline of feature-delta C3 rule 5). A Service stop needs no tunnel-specific code, only an order: every stop path retires the allocation's guest-network lease before `driver.stop` (the `StopAllocation` arm and the sibling terminal arms, as `reclaim_guest_network` already does), so the lease fact (ADR-0377) changes before any guest event the stop causes and the session ends `AllocationEnded` within its `END` deadline, idle, half-closed or mid-transfer. Teardown, release and terminal-row order are otherwise unchanged; a stopping instance also refuses new tunnel dials (`NotServing`). Approved by the user 2026-11-30 (DD-11); the order and its gate record are feature-delta C6 and G-2. Replacement, quiescence and VM exit reach the session through the same lease fact or the stream's own reset.

## Alternatives considered

- **Rely on axum's graceful shutdown and the connection tracker.** Measured not to cover upgraded connections, and cannot send a classified end. Rejected.
- **A drain bound after which remaining sessions are force-dropped or left to the owner stop.** Needs a rule for the sessions still live at the bound (force-drop skips the classified end; leaving them gives `AllocationEnded` instead of `ServeShutdown`), and the bound only exists to cover a session whose end is not already bounded. Rejected.
- **Leave the stop order (`driver.stop`, then retire, then owner abort) and rely on the owner abort.** The abort wakes only calls pending on the stream: an idle or half-closed tunnel is never woken, and a mid-transfer one sees the guest's reset first and reports `GuestReset`. Rejected (DD-11).
- **`abort()` the session tasks.** Does not stop a task blocked in I/O and skips the end frame (`.claude/rules/rust.md`). Rejected.
- **Subscribe tunnels to `lifecycle_events` to learn of a Service stop.** Duplicates the owner abort that already ends the stream, and the broadcast channel is best-effort. Rejected.

## Consequences

- Session end bounds are stated once, in feature-delta C3 rule 5 and C6.
- A pending guest write is dropped at cancellation (cancel-safe); the guest sees an abort, which is acceptable because `serve` is going away.
- One server-state type and one shutdown stage are added; nothing is persisted.
- A `driver.stop` that fails after the lease retire leaves the instance undialable; this is the exposure `reclaim_guest_network` already carries. Mesh and probe-runner dials to a stopping instance answer `NotServing` from the retire instead of from the VMM exit.
