# ADR-0374 — After the upgrade the tunnel carries length-framed data, half-close and an end with a cause

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-3; approved by the user 2026-11-29). Interface contract: feature-delta C3. Evidence: spike V2b (`docs/feature/operator-tcp-tunnel/spike/findings-upgrade.md`).

## Context

After `101` there is no out-of-band channel. The operator must be told why a session ended (D7): the Service was stopped or replaced, the guest connection reset, `serve` shut down, or the guest closed cleanly. The server knows the cause exactly: the guest stream reports `ConnectionAborted` for an owner abort and `ConnectionReset` for a guest abort, and the supervisor knows its own cancellation (`crates/overdrive-core/src/guest_transport/dial.rs:100-130`). Half-close must also cross the hop (D3): stdin EOF must reach the guest as a half-close.

## Decision

The upgraded connection carries frames: `DATA` (length-prefixed payload), `HALF_CLOSE`, and, server to client only, a terminal `END` carrying one of four causes (completed, guest reset, allocation ended, serve shutdown). Half-close and the end cause are protocol facts, not inferred from how TLS closes. A client that sees the connection end with no `END` reports that the connection to `serve` was lost.

## Alternatives considered

- **Raw bytes after 101** (research recommendation; zero framing). Half-close would ride TLS `close_notify`, and the cause would be inferred from whether the server closed gracefully or abruptly. Measured: only an explicit server `shutdown()` is a clean EOF; a dropped task, SIGKILL and process exit all surface as `UnexpectedEof` without `close_notify`, and a drop with unread client bytes surfaces as `ConnectionReset`. The cause cannot be recovered from how the connection closes, and inference from a downstream symptom is a fallback the design rules reject (`.claude/rules/design.md`). Rejected. Half-close itself works over a raw stream, so the framing earns its cost on the cause, not on half-close.
- **Raw bytes plus the CLI re-reading `/v1/allocs` after an abnormal end to classify.** Racy against the observation row's lag, and a second request on the failure path. Rejected.
- **WebSocket close codes.** Adds a framing layer and a client crate (see ADR-0373). Rejected.

## Consequences

- Positive: byte-exact transfer is a codec property (round-trips under any chunking); half-close and cause survive any intermediary; the cause is deterministic in seeded simulation.
- Negative: a small parser on both ends and five bytes of overhead per frame of up to 64 KiB.
- The cause "allocation ended" does not distinguish a stop from a replacement, a quiescence or a control-session loss, because the owner reports them all as one abort; the CLI message says so.
