# Slice 03: clean teardown on Service stop, serve restart and VM exit

Story: US-OTT-3. Job: J-OPS-006. Persona: Ana Moreno.

## Goal

With `ssh herdr-box` open, `overdrive job stop herdr-box` or a `serve` restart ends the session promptly with a one-line cause on stderr, and nothing is left running or recorded.

## In scope

- Service stop ends the tunnel with a classified error and non-zero exit.
- `serve` shutdown or restart ends the tunnel with a different classified error.
- A guest-initiated close (poweroff, VM exit by the guest) is not reported as a platform fault.
- No state left: no tunnel process, listener or retained record on the node or on Ana's machine.
- A bound on how long an ending takes (proposed 10 s; DESIGN confirms or justifies another value).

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

Stop and serve shutdown each end the tunnel within the bound with a distinguishable stderr line; guest-initiated close is silent about the platform; zero leftovers; a new tunnel works after `workload restart`.

## DESIGN inputs (open)

Cooperative cancellation at serve shutdown (research Q6, V3); how the CLI classifies an ended stream and whether an in-band marker is needed after the stream is established (V2, open risk 4).

## Dependencies

Slice 01. #348 not needed.

## KPIs

K3, K5 (the remaining failure classes).

## Effort

About 1-2 days.
