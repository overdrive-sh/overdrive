# Slice 01 — An opted-in guest gets a working `/dev/kvm` and boots a microVM; a plain guest does not

> Feature: `nested-virtualization-for-vm-workloads`. Story: **US-NV-1**. Job: J-OPS-006. Walking skeleton. (Former slice 02, the inner microVM boot, is merged in; its ID is not reused.)

## Goal

A VM workload that opts in is deployed through `overdrive serve` + `overdrive deploy`;
its guest passes the KVM API and create-VM probe and its own Cloud Hypervisor boots a
microVM to a reported exit; a workload that did not opt in keeps today's CPU feature set.

## Learning hypothesis

A launch-time opt-in plus an image configuration that keeps the node's KVM modules
nested is enough to give an opted-in guest a create-VM-capable `/dev/kvm` on which an
inner VMM runs a guest to completion, without changing any other guest. Falsified if the
probe still fails with the opt-in set (CPUID or guest kernel gap), if the probe passes
but the inner boot fails or hangs, or if a plain guest gains a virtualization flag.

## Serve + deploy loop

`overdrive serve --node-config node.toml` -> `overdrive deploy nested-probe.toml` -> `overdrive workload
describe nested-probe` shows the guest's exit 0 (probe passed, inner microVM exited 0). `overdrive deploy plain-probe.toml`
on the same node -> non-zero exit and no `vmx`/`svm` flag in the guest.

## IN scope

- The nested opt-in being accepted by the spec parser and reaching the launch (shape: ADR-0364).
- The VMM exposing VMX/SVM only to opted-in guests (grounding finding 1).
- The image configuration statement for nested KVM (D-8, ADR-0068 § 8).
- A guest kernel and `/dev/kvm` for the probe fixture, and an inner CH boot from inside the opted-in guest.

## OUT of scope

- A third nesting level; inner-VM networking, volumes or performance.
- A node that does not offer nesting (slice 03).
- The `kvm-tests` probe (slice 04).
- Multi-node placement.

## Carpaccio taste tests

- End-to-end value: yes, an operator can ask for and get `/dev/kvm`.
- Thinnest: one opt-in, one probe, one contrast workload.
- Production data: the probe runs in a real guest on the real node; no synthetic CPUID.
- No test-only wiring: no test installs a CPU flag, module parameter or device node.
- Dogfood moment: the herdr dev box is the first consumer, the same day.

## Acceptance

AC-4 to AC-6 of US-NV-1.

## Dependencies

Slice 00 (the node's nested declaration is `[node] nested_virtualization` in the node configuration file `serve` loads). The inner kernel, rootfs and CH binary fixture is DISTILL's. Evidence limit:
AMD only (grounding finding 9).

## Effort and reference class

About 3 to 4 days. Reference class: adding a typed `[vm]` option and one launcher argument
(compare the volume field's path through parser, aggregate and launch config), plus fixture work for the inner boot.

## Pre-slice spike

Done in DESIGN: V-1 (`spike/findings-nested-launch.md`).
