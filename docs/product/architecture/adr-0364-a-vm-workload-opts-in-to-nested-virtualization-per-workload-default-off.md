# ADR-0364 — A VM workload opts in to nested virtualization per workload, default off, and the VMM gets `nested=on` only for that workload

## Status

**Accepted (user, 2026-11-29)** (decisions ND-1 and ND-6 of the nested-virtualization-for-vm-workloads feature, GH #347). The exact contract (TOML, wire and persisted shape, launcher rendering) is in
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Interface contract".

## Context

Today `overdrive deploy` of any VM yields a guest with VMX/SVM hidden: Cloud Hypervisor clears the bit unless `--cpus` carries `nested=on`
(`arch/src/x86_64/mod.rs:1233-1245` in the fork), and `build_confined_command` passes only `--cpus boot=N`
(`crates/overdrive-host/src/vmm.rs:277-278`). A workload that must run virtual machines (a dev box that builds and tests a VMM) cannot declare it.
Exposing nested virtualization to a guest adds host-kernel attack surface, so it must be a deliberate per-workload act.

The `[vm]` kernel and rootfs are operator-supplied. `overdrive-init` has no `/dev/kvm` or KVM module handling. The platform can promise only that the guest CPU carries
VMX/SVM; whether the guest kernel has KVM (`CONFIG_KVM` plus `CONFIG_KVM_AMD` or `CONFIG_KVM_INTEL`, built in or loaded, and `devtmpfs` for `/dev/kvm`) is a property of the kernel the operator chose.

## Decision

**`[vm]` carries an optional boolean `nested_virtualization`, absent meaning false. It is part of the persisted workload intent, and the launcher renders
`nested=on` in `--cpus` for a launch only when it is true.** A workload that did not opt in launches with the same arguments as today.

**The guest kernel and its `/dev/kvm` are the workload's.** The platform does not add KVM to the guest, load KVM modules for it, read the bring-your-own kernel's configuration, or add anything to `overdrive-init`. A guest kernel without KVM shows as the workload's own failure; the operator docs list the kernel options.

## Alternatives considered

- **Always pass `nested=on`.** Rejected: widens the host-kernel surface for every guest, against the default-off containment.
- **A node-wide switch that gives every guest nesting.** Rejected: the need belongs to one workload. The node configuration declares what the node *offers* (ADR-0365); the workload still has to ask.
- **A launch-time inference from the guest command or kernel.** Rejected: a heuristic about a fact the operator can state.
- **`overdrive-init` loads `kvm` and `kvm_{amd,intel}` when the opt-in is set.** Rejected: needs module files matched to the bring-your-own kernel's release, the coupling built-in avoids (ADR-0068 §4); the real answer is the image contents of #259.
- **Read the kernel's embedded config and refuse a kernel without KVM.** Rejected: a heuristic over an artifact format (not every kernel embeds its config) for a failure the guest reports itself.
- **Ship a platform guest kernel.** Out of this feature; #259.

## Consequences

- The persisted `Vm` gains a field, so the intent types fork one version (ADR-0048); the greenfield single-cut is the upgrade path.
- The rendering is a pure function of the launch configuration.
- Both must hold for a guest to nest: the node declares the offer (ADR-0365) and the workload asks; a deploy that asks of a node that does not offer is refused at admission (ADR-0366).
- The probe fixture brings its own KVM-capable kernel; no new code is added to the guest path.
