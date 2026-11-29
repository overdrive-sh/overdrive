# Slice 00 — `overdrive serve` loads the node configuration file

> Feature: `nested-virtualization-for-vm-workloads`. Story: **US-NV-0**. Job: J-OPS-006. Closes GH #327. Added 2026-11-29 (user ruling ND-9).

## Goal

An operator's `[node]`, `[dataplane]` and `[vsock]` settings in the node configuration
file take effect on `overdrive serve`, and a malformed section refuses boot naming the
section. Today no production path reads the file: ADR-0025, ADR-0049 and ADR-0218 define
its sections and their parsers are reached only from tests.

## Learning hypothesis

The existing section parsers, fed from one file `serve` reads, close the production loop
with no new setting. Falsified if a setting in the file does not change the booted node,
or if a bad section lets the node boot.

## Serve + deploy loop

`overdrive serve --node-config node.toml` with `[node] id = "edge-1"`, `region = "eu-west-1"` and `[vsock]`
ports set -> the node boots with that id, region and those ports (the server reports the bound
vsock ports). `overdrive serve` with `[vsock] beacon_port = 80` -> boot refused, the error
names `[vsock]` and `beacon_port`, and nothing is bound.

## Grounded producers of the state

- Every `overdrive serve` start: `serve` boots on `ServerConfig::new()` defaults, so the file is
  the first way an operator sets these values at all (#327 body).

## IN scope

- `serve` reads the node configuration file named by `--node-config` (no default path; feature-delta, "Node configuration file").
- `[node]` (ADR-0025), `[dataplane]` and `[dataplane.vip_allocator]` (ADR-0049), `[vsock]` (ADR-0218) applied through their parsers.
- `[node] id` is the node's one id, default `local` (ND-10).
- A malformed or invalid section refuses boot before any boot effect, naming the section.
- One source per value: the `serve` vsock-port argument is replaced by the file.

## OUT of scope

- The nested declaration itself (slice 01 reads `[node] nested_virtualization`; slice 03 refuses on it).
- Re-reading the file while the node runs; a change takes effect at the next restart.
- Operator-config trust triple (`<config_dir>/.overdrive/config`), which `serve` writes and is not this file.

## Carpaccio taste tests

- End-to-end value: yes, Ana's settings stop being silently ignored.
- Thinnest: one file, the sections whose parsers exist, one new `[node]`/`[vsock]` parse.
- Production data: the file is the operator's own; tests write a file and call `serve`.
- No test-only wiring: ports and region reach the node through `serve`, not through `ServerConfig`.
- Dogfood moment: the first node booted with a `[vsock]` section.

## Acceptance

AC-1 to AC-3 of US-NV-0.

## Dependencies

None. Feeds slice 01 (the declaration is read from `[node]`) and slice 03 (the refusing fixture is a file without it).

## Effort and reference class

About 2 days. Reference class: the gateway flags' path through `ServeArgs` to `ServerConfig`, plus one parse per section.

## Pre-slice spike

None.
