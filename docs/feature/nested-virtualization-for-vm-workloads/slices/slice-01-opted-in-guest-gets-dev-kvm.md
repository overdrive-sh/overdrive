# Slice 01 — An opted-in guest gets a working `/dev/kvm`; a plain guest does not

> Feature: `nested-virtualization-for-vm-workloads`. Story: **US-NV-1**. Job: J-OPS-006. Walking skeleton.

## Goal

A VM workload that opts in is deployed through `overdrive serve` + `overdrive deploy`
and its guest passes the KVM API and create-VM probe; a workload that did not opt in
keeps today's CPU feature set.

## Learning hypothesis

A launch-time opt-in plus an image configuration that keeps the node's KVM modules
nested is enough to give an opted-in guest a create-VM-capable `/dev/kvm`, without
changing any other guest. Falsified if the probe still fails with the opt-in set
(CPUID or guest kernel gap), or if a plain guest gains a virtualization flag.

## Serve + deploy loop

`overdrive serve` -> `overdrive deploy nested-probe.toml` -> `overdrive workload
describe nested-probe` shows the guest's exit 0. `overdrive deploy plain-probe.toml`
on the same node -> non-zero exit and no `vmx`/`svm` flag in the guest.

## IN scope

- The nested opt-in being accepted by the spec parser and reaching the launch (shape: DESIGN question 1).
- The VMM exposing VMX/SVM only to opted-in guests (grounding finding 1).
- The image configuration statement for nested KVM (D-8, precursor commit inside this slice, ADR amendment through the architect).
- A guest kernel and `/dev/kvm` for the probe fixture (DESIGN question 3).

## OUT of scope

- Booting an inner microVM (slice 02).
- A node that cannot nest (slice 03).
- The `kvm-tests` probe (slice 04).
- Multi-node placement.

## Carpaccio taste tests

- End-to-end value: yes, an operator can ask for and get `/dev/kvm`.
- Thinnest: one opt-in, one probe, one contrast workload.
- Production data: the probe runs in a real guest on the real node; no synthetic CPUID.
- No test-only wiring: no test installs a CPU flag, module parameter or device node.
- Dogfood moment: the herdr dev box is the first consumer, the same day.

## Acceptance

AC-1 to AC-4 of US-NV-1.

## Dependencies

Slice 00 (the node's nested declaration is `[node] nested_virtualization` in the node configuration file `serve` loads). Needs DESIGN questions 1, 3 and 5 answered. Evidence limit:
AMD only (grounding finding 9).

## Effort and reference class

About 2 days. Reference class: adding a typed `[vm]` option and one launcher argument
(compare the volume field's path through parser, aggregate and launch config).

## Pre-slice spike

None required: Linux 7.0's nested default and CH's `nested` option are source-verified.
DESIGN may still run a probe of the production-kernel path before accepting the contract.
