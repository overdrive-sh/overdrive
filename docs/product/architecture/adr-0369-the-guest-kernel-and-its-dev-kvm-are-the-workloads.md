# ADR-0369 — The guest kernel and its `/dev/kvm` are the workload's: the platform ships no KVM in the guest and does not inspect a bring-your-own kernel

## Status

**Accepted (user, 2026-11-29)** (decision ND-6, GH #347). Relates to #259 (image factory), which owns real guest image contents.

## Context

The `[vm]` kernel and rootfs are operator-supplied (BYO). `overdrive-init` has no `/dev/kvm` or module handling for KVM. The platform's admission check (ADR-0366) and the node's declaration (ADR-0365) can only promise
that the guest CPU carries VMX/SVM; whether the guest kernel has KVM, and whether `/dev/kvm` appears (kernel `CONFIG_KVM` plus `CONFIG_KVM_AMD` or `CONFIG_KVM_INTEL`,
built in or loaded, and `devtmpfs`), is a property of the kernel the operator chose.

## Decision

**The platform does not add KVM to the guest, does not load KVM modules for it, does not read the BYO kernel's configuration, and adds nothing to `overdrive-init`.**
A guest kernel without KVM shows as the workload's own failure; the operator docs list the kernel options.

## Alternatives considered

- **`overdrive-init` loads `kvm` and `kvm_{amd,intel}` when the opt-in is set.** Rejected: needs module files matched to the BYO kernel's release; that coupling is what
  built-in avoids (ADR-0068 §4) and the real answer is #259's image contents.
- **Read the kernel's embedded config and refuse a kernel without KVM.** Rejected: a heuristic over an artifact format (not every kernel embeds its config) for a failure the
  guest reports itself.
- **Ship a platform guest kernel.** Out of this feature; #259.

## Consequences

- The DISTILL probe fixture brings its own KVM-capable kernel.
- No new code in the guest path.
