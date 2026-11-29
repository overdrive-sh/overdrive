# ADR-0368 — The metal runner admits a virtualized host for ordinary runs when its KVM works, records the substrate, and keeps exclusive runs native-only

## Status

**Proposed** 2026-11-29 (decision ND-5, GH #347; user ruling O-1: nested runs are not delivery evidence). Not accepted until the user rules. Contract:
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Probe contract for the lane". Relates to ADR-0325 (benchmarks need a native host).

## Context

`infra/metal/native-preflight.sh` refuses any host that `systemd-detect-virt` calls virtualized, whose cpuinfo carries `hypervisor`, or whose
`/sys/hypervisor/type` is non-empty (lines 19-29). A guest that opted in to nesting trips all three, so Marcus cannot run the `kvm-tests` lane from the herdr box. The
rule exists so native evidence stays honest. The script already proves a working `/dev/kvm` (API version 12 and `KVM_CREATE_VM`, lines 34-52).

## Decision

**For an ordinary run the preflight classifies the three virtualization signals instead of failing on them, and admits the host when every other check, including the
existing KVM API and create-VM probe, passes; it prints `OVERDRIVE_METAL_SUBSTRATE substrate=<native|virtualized>` into the run's retained log. An exclusive run (expectation
captures, benchmarks, physical maintenance) keeps every check and requires `native`.** `provision.sh` keeps demanding a native host.

## Alternatives considered

- **Keep refusing virtualized hosts.** Rejected: contradicts the feature's purpose (the dev box runs the lane).
- **Admit virtualized hosts for every class.** Rejected: a nested capture or benchmark would read as native evidence (ADR-0325, guest-benchmark-substrate).
- **Replace the three signals with the KVM probe alone for all classes.** Rejected: loses the native/virtualized distinction the record must state.
- **Add a Rust substrate probe.** Rejected as unrequested scope: the check is shell today and the distinction needs no new tool.

## Consequences

- One new `substrate=` line; run-record schemas unchanged.
- `testing.md`, `native-preflight.sh` and `provision.sh` text are edited together in DELIVER (AC-15).
- Guest-placed lane tests need a further nesting level in a virtualized dev box; validation V-4 measures whether that works (change ND-7).
