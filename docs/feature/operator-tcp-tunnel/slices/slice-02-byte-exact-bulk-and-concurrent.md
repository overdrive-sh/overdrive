# Slice 02: byte-exact bulk transfer, concurrent sessions, herdr attach

Story: US-OTT-2. Job: J-OPS-006. Persona: Ana Moreno.

## Goal

Ana copies 512 MiB files both ways at once with `scp`, runs a second session alongside her shell, and attaches `herdr --remote herdr-box`, and every byte checks out.

## In scope

- Duplex correctness under load: both directions active at once without stalling (D3).
- Half-close: stdin EOF reaches the guest; the guest's close reaches stdout EOF.
- Two or more simultaneous tunnels to one Service.
- The motivating tool: `herdr --remote` attach on a real image, captured as an EDD expectation.

## Out of scope

Teardown causes (03); instance/port selection (04). Latency or throughput numbers (a benchmark, not this feature). Disk persistence of the herdr box (#348).

## Production entry points (D9)

Same as slice 01: real `serve`, `deploy`, the verb. `scp`/`rsync` over `ssh` as clients. No test-installed plumbing. In-process conformance uses injected duplex stdio against a real in-process `serve` composition; real `scp`/`herdr` runs are EDD captures.

## Carpaccio taste tests

- End-to-end: yes, file in one end, file out the other.
- Demonstrable: `sha256sum` match is visible in one sitting.
- Not infrastructure-only: operator-visible transfer.
- Thin: no new verb surface; hardens the same path. If a duplex stall shows, the fix is part of this slice (research V1: the leg-S-style relay may stall one direction while the other write blocks; a `GuestStream` split, if needed, is a DESIGN decision made before this slice runs).
- Single outcome: trustworthy bulk data.

## Acceptance (from US-OTT-2)

512 MiB each way byte-exact simultaneously; half-close completes a `cat >` command; two sessions independent; herdr attaches (EDD).

## Dependencies

Slice 01. Research validation item V1 (duplex stall on Linux 7.0 metal) must be run in DESIGN. A guest image containing sshd and herdr (operator-built; #259 is the image factory). herdr's disk-survives-restart claim waits for #348 (not landed; 23 of 28 steps done).

## KPIs

K2, K6.

## Effort

About 1-2 days, more if a duplex split is required.
