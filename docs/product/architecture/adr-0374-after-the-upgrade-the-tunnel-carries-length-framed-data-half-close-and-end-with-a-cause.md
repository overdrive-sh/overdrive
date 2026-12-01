# ADR-0374 — After the upgrade the tunnel carries length-framed data, half-close and an end with a cause

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-3; approved by the user 2026-11-29). Interface contract: feature-delta C3. Evidence: spike V2b (`docs/feature/operator-tcp-tunnel/spike/findings-upgrade.md`).

## Context

After `101` there is no out-of-band channel. The operator must be told why a session ended (D7): the Service was stopped or replaced, the guest connection reset, `serve` shut down, or the guest closed cleanly. The server knows the cause exactly, from the right source: the owner's lease fact says whether the allocation ended; the guest stream reports `ConnectionReset` for a guest abort; the supervisor knows its own cancellation (`crates/overdrive-core/src/guest_transport/dial.rs:100-130`). The guest-stream events alone cannot carry the allocation cause: the owner abort wakes only calls pending on the stream, and a stop makes the guest close or reset the vsock before any abort (feature-delta C6). Half-close must also cross the hop (D3): stdin EOF must reach the guest as a half-close.

## Decision

The upgraded connection carries frames: `DATA` (length-prefixed payload), `HALF_CLOSE`, and, server to client only, a terminal `END` carrying one of four causes (completed, guest reset, allocation ended, serve shutdown). Half-close and the end cause are protocol facts, not inferred from how TLS closes. A client that sees the connection end with no `END` reports that the connection to `serve` was lost. After writing `END` the server closes with a lingering close inside the same 1 s deadline (shut down the write side, discard the operator's input until EOF or the deadline, then close), because closing with unread received data makes the kernel send RST and can destroy the `END`.

The allocation-ended cause comes from the owner's authoritative fact, "this allocation's lease is no longer Active" (ADR-0377), not from which guest-stream event arrives first. The session conductor selects on that fact even with no stream call pending, and on any guest terminal event samples it: lease non-Active gives `AllocationEnded`; lease still Active gives the guest's own cause (a crash stays `GuestReset`, a clean close stays `Completed`). Approved by the user 2026-11-30 (DD-10); the precedence is feature-delta C3 rule 4.

## Alternatives considered

- **Raw bytes after 101** (research recommendation; zero framing). Half-close would ride TLS `close_notify`, and the cause would be inferred from whether the server closed gracefully or abruptly. Measured: only an explicit server `shutdown()` is a clean EOF; a dropped task, SIGKILL and process exit all surface as `UnexpectedEof` without `close_notify`, and a drop with unread client bytes surfaces as `ConnectionReset`. The cause cannot be recovered from how the connection closes, and inference from a downstream symptom is a fallback the design rules reject (`.claude/rules/design.md`). Rejected. Half-close itself works over a raw stream, so the framing earns its cost on the cause, not on half-close.
- **Raw bytes plus the CLI re-reading `/v1/allocs` after an abnormal end to classify.** Racy against the observation row's lag, and a second request on the failure path. Rejected.
- **Take the cause from the first guest-stream event (`ConnectionAborted` is allocation ended, `ConnectionReset` is guest reset).** Inference from a downstream symptom: a stop reaches the guest before the owner abort, so a mid-transfer tunnel sees a reset and misreports a stop as a guest crash, and an idle or half-closed tunnel sees nothing and hangs. Rejected (DD-10).
- **WebSocket close codes.** Adds a framing layer and a client crate (see ADR-0373). Rejected.

## Consequences

- Positive: byte-exact transfer is a codec property (round-trips under any chunking); half-close and cause survive any intermediary; the cause is deterministic in seeded simulation.
- Negative: a small parser on both ends and five bytes of overhead per frame of up to 64 KiB.
- The cause "allocation ended" does not distinguish a stop from a replacement, a quiescence or a control-session loss, because the owner reports them all as one fact, the lease no longer being Active; the CLI message says so.
