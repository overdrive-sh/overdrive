# Slice 02: proof under load: byte-exact bulk transfer, half-close, concurrent sessions, herdr attach

Story: US-OTT-2. Job: J-OPS-006. Persona: Ana Moreno.

## Goal

Ana copies 512 MiB files both ways at once with `scp`, runs a second session alongside her shell, and attaches `herdr --remote herdr-box`, and every byte checks out.

## In scope

- Duplex correctness under load: both directions active at once without stalling (D3).
- Half-close: stdin EOF reaches the guest; the guest's close reaches stdout EOF.
- Two or more simultaneous tunnels to one Service.
- The motivating tool: `herdr --remote` attach, captured as EDD expectation E21. Conditional on an operator-supplied guest image containing sshd and herdr; not delivered by this feature (#259).

The relay itself (DD-3 framing, DD-4 duplex split) is built in slice 01; this slice adds no relay mechanism and proves it under load, including the early-responder case (a stdin that cannot drain does not stall stdout, and the reverse).

## Out of scope

Teardown causes (03); instance/port selection (04). Latency or throughput numbers (a benchmark, not this feature). Disk persistence of the herdr box (#348).

## Production entry points (D9)

Same as slice 01: real `serve`, `deploy`, the verb. `scp`/`rsync` over `ssh` as clients. No test-installed plumbing. In-process conformance uses injected duplex stdio against a real in-process `serve` composition; real `scp`/`herdr` runs are EDD captures.

## Carpaccio taste tests

- End-to-end: yes, file in one end, file out the other.
- Demonstrable: `sha256sum` match is visible in one sitting.
- Not infrastructure-only: operator-visible transfer.
- Thin: no new verb surface and no new mechanism; it proves the slice-01 relay under load. If a stall shows, the fix is part of this slice (V1 is evidence, not coverage: the early-responder case and bulk sha256 need their own tests).
- Single outcome: trustworthy bulk data.

## Acceptance (from US-OTT-2)

512 MiB each way byte-exact simultaneously; half-close completes a `cat >` command; two sessions independent; herdr attaches (EDD E21, conditional on the operator-supplied image).

## Dependencies

Slice 01 (includes DD-3 and DD-4). V1 ran in DESIGN. For herdr only: an operator-supplied guest image containing sshd and herdr (#259 is the image factory). herdr's disk-survives-restart claim waits for #348 (not landed; 23 of 28 steps done).

## KPIs

K2; K6 (conditional on the image, E21).

## Effort

About 1 day: tests and EDD captures over the slice-01 relay; more only if a stall is found.
