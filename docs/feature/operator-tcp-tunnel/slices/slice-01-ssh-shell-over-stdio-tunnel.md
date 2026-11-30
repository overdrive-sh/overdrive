# Slice 01: ssh shell over a stdio tunnel (walking skeleton)

Story: US-OTT-1. Job: J-OPS-006. Persona: Ana Moreno.

## Goal

Ana runs `ssh herdr-box` with `ProxyCommand overdrive tunnel herdr-box 22` and gets an interactive shell in a VM Service she deployed, with no new listener on the node.

## Why this is the walking skeleton

Brownfield: `serve`, `deploy`, the operator HTTPS surface, the CLI client and the guest stream dial already run in production. The thinnest live loop that touches every layer is one stdio byte stream from `ssh` through the CLI verb, the operator surface and the guest dial into sshd. It tests the riskiest assumption first: the operator connection can carry a raw bidirectional stream into a guest.

## In scope

- The CLI verb in stdio mode (D2): stdin to the guest, guest to stdout, diagnostics on stderr, non-zero exit on failure.
- One tunnel per invocation to a declared TCP listener of a Running VM Service.
- Three refusal classes with distinct messages: unknown service, no running instance, guest refused the connection.
- Normal end: ssh exit ends the tunnel with status 0.
- DD-3 framing: after the upgrade the stream carries `DATA` / `HALF_CLOSE` / `END{cause}` frames, so the client learns the classified end from the server (the end-cause frame exists from the first slice; the slice-03 causes are produced by it).
- DD-4 `GuestStream` owned-halves split: each direction is pumped independently from the start. Building the skeleton on a serial relay and replacing it in slice 02 would be rework.

## Out of scope (later slices)

Proof of the relay under load (02: 512 MiB both ways, half-close, concurrent sessions, herdr); the supervised teardown on Service stop/serve shutdown with its bounds (03); undeclared-port/non-VM refusal, replacement, replica choice (04). Authentication limit: #81. Local-listener mode: #391.

## Production entry points (D9)

Real `overdrive serve`, real `overdrive deploy herdr-box.toml` (BYO image with sshd, listener on 22), the new verb. No test-installed rule, route, map entry or listener. Evidence: EDD capture of real `ssh` (tests never spawn the binary); in-process conformance drives the verb with injected stdio.

## Carpaccio taste tests

- End-to-end: yes, ssh to sshd and back.
- Demonstrable in one sitting: yes, `ssh herdr-box`, `uname -r`, `exit`.
- Not infrastructure-only: Ana sees a shell prompt.
- Independently shippable: yes; the box is usable even if slices 02-04 never land (shell and small files work through the framed, split relay; endings are still classified by the `END` frame, only the supervised bounds of slice 03 are missing).
- Single outcome: reach a shell.
- Valuable on its own: yes, replaces the "no way in" state.

## Acceptance (from US-OTT-1)

Shell reached with one ProxyCommand line; stdout bytes only; zero listener delta; three distinguishable refusals; clean exit status.

## DESIGN decisions this slice needs (approved 2026-11-29)

DD-1 (verb), DD-2 (HTTP/1.1 upgrade), DD-3 (framing), DD-4 (stream split), DD-6 (dial by allocation, selection), DD-7 (any declared listener).

## Dependencies

None unmet. #348 not needed.

## KPIs

K1, K4, K5 (three of six failure classes).

## Effort

About 3 days across CLI, operator route, server relay, the DD-3 frame codec and the DD-4 stream split (three `GuestStreamIo` impls), plus the EDD capture. The upper end of the 1-3 day band; if it overruns, the split is the first candidate to carve out as a precursor step, not the framing.
