# Slice 02 — A guest runs Cloud Hypervisor and boots a microVM inside itself

> Feature: `nested-virtualization-for-vm-workloads`. Story: **US-NV-2**. Job: J-OPS-006. Builds on slice 01.

## Goal

An opted-in guest launches Cloud Hypervisor and boots a microVM to a reported exit
through the production launch path, with a bring-your-own `[vm]` kernel.

## Learning hypothesis

Passing the create-VM probe does not prove a VMM can run a guest to completion in a
production guest. Falsified if the probe passes but the inner boot fails or hangs
(a missing guest kernel option, a CPU feature the inner VMM needs, a hypervisor
limit). Confirmed if the inner exit is the outer exit, for both 0 and 3.

## Serve + deploy loop

`overdrive serve` -> `overdrive deploy nested-vmm.toml` (command launches CH with a
1 vCPU, 128 MiB inner guest) -> `overdrive workload describe nested-vmm` shows the
inner guest's exit status. Inner exit 3 shows as 3.

## IN scope

- An inner CH boot from inside an opted-in production-path guest.
- Exit-status honesty across two guest boundaries.
- A non-opted contrast that ends non-zero without hanging.

## OUT of scope

- A third nesting level.
- Inner-VM networking, volumes or performance.
- Running the `kvm-tests` lane (slice 04).

## Carpaccio taste tests

- End-to-end value: yes, the motivating case (developing a VMM inside a box) becomes demonstrable.
- Thinnest: one inner guest, two exit codes, one contrast.
- Production data: the guest kernel and launcher are the production ones, not the test guest kit's kernel (compare #375).
- No test-only wiring: the fixture supplies inner artifacts inside the guest rootfs, as an operator would.
- Dogfood moment: Marcus boots a microVM in `herdr-box` the same day.

## Acceptance

AC-5 to AC-7 of US-NV-2.

## Dependencies

Slice 01. DESIGN question 3 (guest kernel). The inner kernel, rootfs and CH binary
fixture is DISTILL's.

## Effort and reference class

About 1 to 2 days, mostly fixture work. Reference class: the existing nested test-kit
boot, re-run through the production launcher.

## Pre-slice spike

Recommended if DESIGN doubts the production kernel: a probe that boots an inner CH
guest in a hand-launched opted-in VM, under `spike-scratch/`, run on the metal box.
Prior evidence is the test guest kit on AMD, which is evidence, not coverage.
