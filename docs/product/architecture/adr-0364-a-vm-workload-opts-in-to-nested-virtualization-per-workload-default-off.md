# ADR-0364 — A VM workload opts in to nested virtualization per workload, default off, and the VMM gets `nested=on` only for that workload

## Status

**Accepted (user, 2026-11-29)** (decision ND-1 of the nested-virtualization-for-vm-workloads feature, GH #347). The exact contract (TOML, wire and persisted shape, `VmConfig` carrier, launcher rendering) is in
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Interface contract".

## Context

Today `overdrive deploy` of any VM yields a guest with VMX/SVM hidden: Cloud Hypervisor clears the bit unless `--cpus` carries `nested=on`
(`arch/src/x86_64/mod.rs:1233-1245` in the fork), and `build_confined_command` passes only `--cpus boot=N`
(`crates/overdrive-host/src/vmm.rs:277-278`). A workload that must run virtual machines (a dev box that builds and tests a VMM) cannot declare it.
Exposing nested virtualization to a guest adds host-kernel attack surface, so it must be a deliberate per-workload act.

## Decision

**`[vm]` carries an optional boolean `nested_virtualization`, absent meaning false. It is part of the persisted workload intent, and the launcher renders
`nested=on` in `--cpus` for a launch only when it is true.** A workload that did not opt in launches with the same arguments as today.

## Alternatives considered

- **Always pass `nested=on`.** Rejected: widens the host-kernel surface for every guest, against the default-off containment (feature-delta § Security).
- **A node-wide switch that gives every guest nesting.** Rejected: the need belongs to one workload; a node switch cannot tell the herdr box from its neighbours. The node configuration declares what the node *offers* (ADR-0365); the workload still has to ask.
- **A launch-time inference from the guest command or kernel.** Rejected: a heuristic about a fact the operator can state.

## Consequences

- The persisted `Vm` gains a field, so the intent types fork one version (ADR-0048); the greenfield single-cut is the upgrade path.
- Workload `describe` shows the field.
- The rendering is a pure function of `VmConfig`.
- Both must hold for a guest to nest: the node declares the offer (ADR-0365) and the workload asks; a deploy that asks of a node that does not offer is refused at admission (ADR-0366).
