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

## Out of scope (later slices)

Bulk/concurrent correctness and herdr (02); teardown on Service stop/serve restart (03); undeclared-port/non-VM refusal, replacement, replica choice (04). Authentication limit: #81.

## Production entry points (D9)

Real `overdrive serve`, real `overdrive deploy herdr-box.toml` (BYO image with sshd, listener on 22), the new verb. No test-installed rule, route, map entry or listener. Evidence: EDD capture of real `ssh` (tests never spawn the binary); in-process conformance drives the verb with injected stdio.

## Carpaccio taste tests

- End-to-end: yes, ssh to sshd and back.
- Demonstrable in one sitting: yes, `ssh herdr-box`, `uname -r`, `exit`.
- Not infrastructure-only: Ana sees a shell prompt.
- Independently shippable: yes; the box is usable even if slices 02-04 never land (small files work; teardown is the OS default of a dead stream).
- Single outcome: reach a shell.
- Valuable on its own: yes, replaces the "no way in" state.

## Acceptance (from US-OTT-1)

Shell reached with one ProxyCommand line; stdout bytes only; zero listener delta; three distinguishable refusals; clean exit status.

## DESIGN inputs (open, not locked)

Verb shape; transport (research: HTTP/1.1 Upgrade, server dials first); dial purpose/quota; any-declared-vs-opted-in listener; which instance when several run.

## Dependencies

None unmet. #348 not needed.

## KPIs

K1, K4, K5 (three of six failure classes).

## Effort

About 2 days across CLI, operator route and server relay, plus the EDD capture.
