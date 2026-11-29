# Slice 04 — The `kvm-tests` lane runs inside a nested guest and says it did

> Feature: `nested-virtualization-for-vm-workloads`. Story: **US-NV-4**. Job: J-OPS-006. Builds on slices 01 and 02.

## Goal

A nested guest with a working `/dev/kvm` passes the lane's substrate probe and runs
the lane, the run record states the substrate is nested, and native-evidence runs
still demand a native host.

## Learning hypothesis

The substrate probe can admit a nested guest without weakening native evidence.
Falsified if admitting nested guests lets an expectation capture or benchmark run
on a virtualized host, or if the probe's three signals cannot be told apart
cleanly for a guest versus a bare host.

## Serve + deploy loop

`overdrive serve` -> `overdrive deploy herdr-box.toml` (opted in) -> in the guest,
`cargo xtask metal run -- cargo nextest run -p overdrive-cli --features
integration-tests,kvm-tests` with the guest as the Metal target -> the lane's tests
start and the run record says nested. A plain VM without a working `/dev/kvm` is
refused before any test.

## IN scope

- The probe change (all three signals: `systemd-detect-virt`, the CPU `hypervisor` flag, `/sys/hypervisor/type`).
- The retained record stating nested versus native.
- Expectation captures and benchmarks still native-only.
- `testing.md`, `native-preflight.sh` and `provision.sh` text.

## OUT of scope

- Treating a nested run as delivery evidence (user ruling O-1: no).
- Provisioning a nested guest as a new Metal box.

## Carpaccio taste tests

- End-to-end value: yes, Marcus can iterate on VM-driver work without waiting for the metal box.
- Test tooling attached to a value slice: it carries Marcus's user-visible outcome, per the slice composition gate.
- Production data: the lane runs against a guest produced by slice 01's production path.
- No test-only wiring: the guest is a deployed VM, not a hand-built fixture.
- Dogfood moment: the first nested lane run from `herdr-box`.

## Acceptance

AC-11 to AC-15 of US-NV-4.

## Dependencies

Slices 01 and 02. User ruling O-1. DESIGN questions 7 and 8.

## Effort and reference class

About 1 to 2 days. Reference class: the existing preflight probe changes
(`metal-run-isolation`), and the `testing.md` edits that accompanied them.

## Pre-slice spike

None.
