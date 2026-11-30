# Slice 03: clean teardown on Service stop, serve restart and VM exit

Story: US-OTT-3. Job: J-OPS-007. Persona: Ana Moreno.

## Learning hypothesis

If the server-side supervisor ends every session on stop and on serve shutdown within the stated bounds, with the cause named by the server, then Ana never has to kill a tunnel by hand or guess why it ended; disproved if any ending leaves a live session, a tunnel process, or an unclassified message.

## Goal

With `ssh herdr-box` open, `overdrive job stop herdr-box` or a `serve` restart ends the session promptly with a one-line cause on stderr, and nothing is left running or recorded.

## In scope

- Service stop ends the tunnel with the `AllocationEnded` line (C1) and non-zero exit, within 10 s of the stop reaching Terminated (C6).
- `serve` shutdown ends the tunnel with the `ServeShutdown` line within the 1 s `END` deadline of the shutdown cancel (C3, C6); an abrupt loss is the distinct `ConnectionLost` line.
- A guest reset is the `GuestReset` line with non-zero exit; a guest clean close (sshd closing on poweroff) is exit 0 with no fault message.
- No state left: no tunnel process, listener or retained record on the node or on Ana's machine.

## Out of scope

Resuming a tunnel across a restart (a new tunnel is opened by the operator). Retry loops in the client. Per-session audit records (nothing persists, D7).

## Production entry points (D9)

Real `serve`, real `deploy`, the verb; the causes are produced by the existing `overdrive job stop` and a real `serve` stop/start, never a hand-fabricated close. Conformance: seeded `overdrive-sim` for ordering of stop vs in-flight bytes; EDD capture for the real endings.

## Carpaccio taste tests

- End-to-end: open session, cause, observed ending.
- Demonstrable: stop the Service while ssh is open and read the message.
- Not infrastructure-only: operator sees the cause and exit status.
- Independent: ships even if 04 never lands; hardens the failure side of the same path.
- Single outcome: trustworthy ending.

## Acceptance (from US-OTT-3)

Stop ends the tunnel within 10 s and serve shutdown within the 1 s `END` deadline, each with its distinguishable C1 stderr line; guest clean close exits 0 silently, guest reset is its own line; zero leftovers; a new tunnel works after `workload restart`.

## DESIGN decisions this slice needs (approved 2026-11-29)

DD-8 (`TunnelSupervisor`, cooperative cancellation, `ServerHandle::shutdown` stage); DD-3's `END{cause}` frame (built in slice 01) supplies the classification.

## Dependencies

Slice 01. #348 not needed.

## KPIs

K3, K5 (the remaining failure classes).

## Effort

About 1-2 days.
