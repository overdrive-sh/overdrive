# Slice 03 — An opted-in deploy on a node that does not offer nesting is refused with a named cause

> Feature: `nested-virtualization-for-vm-workloads`. Story: **US-NV-3**. Job: J-OPS-006. Builds on slices 00 and 01.

## Goal

`overdrive deploy` of an opted-in workload on a node whose configuration file does not
declare nested virtualization is refused with a named cause and writes no intent;
plain workloads on that node are unaffected. An opted-in workload admitted earlier does not
launch after a restart that withdrew the declaration; `workload describe` names the cause.
(Reworded 2026-11-29 to user rulings ND-3 and ND-8; see the feature-delta CA-4.)

## Learning hypothesis

A node that does not declare nesting can refuse an opted-in deploy before any
intent exists, and refuse the launch of one admitted before the declaration was
withdrawn. (Settled by DESIGN: the node configuration file is the declaration.)

## Serve + deploy loop

`overdrive serve` with a node configuration file that does not declare nested
virtualization (the default) -> `overdrive deploy nested-probe.toml` fails with an
error naming the missing declaration and creates nothing. `overdrive deploy
plain-probe.toml` on the same node reaches Running. Restart: a node that offered nesting
is restarted with the declaration removed -> the admitted `nested-probe` does not launch and
`overdrive workload describe nested-probe` shows the named cause.

## Grounded producers of the state

- Every node started without the declaration: the default node configuration does not declare nested virtualization (ADR-0365).
- A restart with a changed file: the operator edits the file and restarts `serve`.

## IN scope

- The named, honest outcome for the opted-in workload, at deploy and at launch.
- Plain workloads unaffected.
- No guest started that was asked to nest on a node that does not declare it.

## OUT of scope

- Multi-node placement by node capability (see Scope limitations in the feature-delta).
- A guest kernel lacking KVM on a capable node (DESIGN question 3 decides who reports it).
- Operator health conditions or alerting.

## Carpaccio taste tests

- End-to-end value: yes, the operator learns the cause from the deploy error or from `describe`, not from a guest error.
- Thinnest: one node file without the declaration, two workloads, one restart.
- Production data: the refusing state is the default node configuration, not a fabricated flag.
- No test-only wiring: the declaration comes through the node file `serve` loads.
- Dogfood moment: Ana runs `serve` without the declaration and deploys the opted-in spec.

## Acceptance

AC-8 to AC-10 and AC-19 of US-NV-3.

## Dependencies

Slices 00 and 01.

## Effort and reference class

About 2 days. Reference class: the existing named VM boot failures (kernel artifact
missing, confinement unavailable) and their `describe` rendering.

## Pre-slice spike

None.
