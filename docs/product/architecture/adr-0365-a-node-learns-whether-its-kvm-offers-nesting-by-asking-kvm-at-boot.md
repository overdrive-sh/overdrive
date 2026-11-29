# ADR-0365 — A node learns whether its KVM offers nested virtualization by asking KVM once at boot, through a `Vmm` port method

## Status

**Proposed** 2026-11-29 (decision ND-2, GH #347). Not accepted until the user rules. Depends on validation V-2 (feature-delta § "Validation items"). Contract:
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Port method".

## Context

An opted-in launch needs VMX/SVM in the guest. Cloud Hypervisor can only stop hiding the bit; it cannot create it. KVM offers the bit to guests only when its
vendor module's `nested` parameter is on: the vendor sets the capability under `if (nested)` (`arch/x86/kvm/vmx/vmx.c:8194-8195`,
`arch/x86/kvm/svm/svm.c:5320-5321` @ v7.0) and `KVM_GET_SUPPORTED_CPUID` returns it only then (`arch/x86/kvm/cpuid.c:857,1103` @ v7.0, `VENDOR_F`). The
parameter defaults on (`vmx.c:126`, `svm.c:139` @ v7.0) and is read-only at runtime (`vmx.c:127`, `svm.c:140`, mode 0444). The reachable "off" state is an image
or host configuration that turns it off. A node without VMX/SVM has no `/dev/kvm` and never reaches this question (the boot probe refuses or marks the VM driver
unavailable, `compose_vm_driver`).

## Decision

**At boot, after `Vmm::probe()`, the composition root calls a new `Vmm` method that asks KVM for the guest CPU features it supports and reports `Offered` when
the VMX or SVM bit is present, `NotOffered` otherwise. The value is held for the process lifetime.** A failed ioctl is a typed probe error handled like any
`probe()` failure; it is never read as `NotOffered`.

## Alternatives considered

- **Read `/sys/module/kvm_{amd,intel}/parameters/nested`.** Rejected: it reads a declared value rather than the fact Cloud Hypervisor consumes, needs a vendor
  branch, and depends on how the module is built or loaded. The ioctl is the same call Cloud Hypervisor makes (`hypervisor/src/kvm/mod.rs:1585-1588` @ fork).
- **Infer from `/proc/cpuinfo` flags.** Rejected: those report the node's own CPU, which carries `svm` with `nested=0`; it answers a different question.
- **Do not ask; start the guest and let it fail.** Rejected: the failure surfaces as a bare program error inside a Running guest (AC-8, AC-10).
- **Create a VM and a nested VM at boot.** Rejected as more than required: the capability bit is the contract; booting a guest at boot costs seconds and adds a
  failure surface for nothing the bit does not already say.

## Consequences

- One additional method on the `Vmm` port, a `Sim` counterpart with scripted support, and one `VmmProbeError` variant.
- Read-only, idempotent, no residue.
- If V-2 shows CH refuses `nested=on` clearly when the host lacks it, this decision narrows to classifying that refusal; V-2 decides it before approval.
