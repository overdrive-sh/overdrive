# ADR-0375 — A guest stream can be split into independent read and write halves

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-4; approved by the user 2026-11-29). Interface contract: feature-delta C4. Evidence: spike V1 (`docs/feature/operator-tcp-tunnel/spike/findings-duplex.md`).

## Context

`GuestStream` is move-only with `&mut self` `read`, `write` and `shutdown_write`. The one existing relay over it (leg-S, `crates/overdrive-dataplane/src/mtls/inbound.rs`) is a single task that selects on both reads and awaits each write inline. While that task awaits a write to the guest it reads nothing from the guest. A guest application that writes a large reply and stops reading (an HTTP server answering early) then blocks the client's remaining bytes and the reply never reaches the client; over direct TCP the client would read the reply concurrently and recover. Measured on the 7.0 metal kernel over a real vsock stream: with a 64 MiB reply and a guest that stops reading, the serial relay delivered 0 bytes (leg-S's biased select) or 64 KiB (fair select) in 20 s while the client kept sending; two independent pumps delivered all 64 MiB by the first 1 s sample. A generic tunnel to any declared TCP listener turns that into a deadlock the direct connection does not have. OpenSSH does not trigger it; other protocols can.

## Decision

`GuestStream` gains an owned-halves split: a read half and a write half that progress independently, with the guest-stream contract (error mapping, cancel-safety, owner-abort wakeup of the calls pending on either half, close on last drop) carried unchanged. The tunnel pumps each direction in its own task.

## Alternatives considered

- **Reuse the leg-S serial relay** (research first cut). No contract change. Couples the directions: the stall above is permanent while the client sends. Under 512 MiB both ways it is sha256-equal; the biased leg-S select finishes the reply direction about 0.8-0.9 s later (about 1.7x) than two pumps, the fair serial form within 0-20% (n=2, within noise). Rejected.
- **A mutex around the stream with separate reader and writer tasks.** A write that blocks holds the lock, which stops the reader again. Same coupling. Rejected.
- **An adapter that exposes `AsyncRead + AsyncWrite` with an internal two-task shuttle.** Recreates the split privately inside the tunnel while leaving the real stream unsplit, adding a copy and two channels; the owner-abort and slot-release semantics would have to be re-derived outside the owner. Rejected.

## Consequences

- Positive: independent directions, as a TCP socket gives; the split carries the existing contract, so the owner's quota and watch semantics are unchanged; leg-S and the probe runner stay as they are (not migrated by this decision).
- Negative: a pinned public type changes: `GuestStreamIo` gains a method and three implementations (host, sim, owner wrapper) plus the sim dial must implement it.
- Leg-S carries the same latent coupling; it is not changed by this decision.
- The owner abort wakes only calls pending on the stream. It does not signal an idle or half-closed stream; that signal is the owner's lease fact (ADR-0377), consumed by the tunnel conductor, so the split contract adds no wake of its own (user-approved 2026-11-30, DD-10).
