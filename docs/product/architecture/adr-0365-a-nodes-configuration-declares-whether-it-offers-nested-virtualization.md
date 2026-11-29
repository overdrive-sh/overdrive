# ADR-0365 — A node's configuration declares whether it offers nested virtualization, and the declaration is the single source of that fact

## Status

**Accepted (user, 2026-11-29)** (decision ND-2, GH #347). The user rejected the first proposal, a new `Vmm` port method that probes
`KVM_GET_SUPPORTED_CPUID` at boot, with: "why would this need a new port? the node configuration itself should determine if it supports nested virtualization or
not." Exact contract (field, type, node configuration file surface, how the control plane reads it):
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Interface contract".

## Context

An opted-in guest gets VMX/SVM only when two things hold: Cloud Hypervisor stops hiding the bit (`nested=on`, ADR-0364) and the host KVM offers it. KVM offers it only
when the vendor module's `nested` parameter is on (`arch/x86/kvm/vmx/vmx.c:8194-8195`, `arch/x86/kvm/svm/svm.c:5320-5321` @ v7.0). The parameter defaults on
(`vmx.c:126`, `svm.c:139` @ v7.0) and is read-only at runtime (mode 0444, `vmx.c:127`, `svm.c:140`), so it is fixed for the life of the node. Validation V-2 measured that
Cloud Hypervisor accepts `nested=on` silently when the parameter is off and the guest then lacks `svm` (`spike/findings-nested-fact.md`).

Overdrive runs on its own appliance OS; the image sets the module parameter and ships the node's `serve` configuration (ADR-0068 § 8). A node declares what it offers
the same way it declares everything else it offers (region, capacity, gateway enablement); GH #267 (open) moves node capabilities from implicit inference to explicit
enablement in node configuration, and this decision points the same way.

## Decision

**The node configuration declares whether the node offers nested virtualization to workloads; that declaration is the SSOT.** It is a required, defaulted field of the
node configuration (`NodeConfig`), default "not offered", set by `[node] nested_virtualization` in the node configuration file that `overdrive serve` loads (ADR-0370); there is no
`serve` flag for it. The control plane reads it from its own configuration at boot and holds it for the process lifetime, so withdrawing it takes a node restart. No port, probe or
runtime query reads the kernel to confirm it.

**On an Overdrive node the declaration and the kernel cannot disagree**, because one image writes both: the image runs the KVM vendor module with `nested` on and never sets
`nested=0`, and ships the node configuration file with `[node] nested_virtualization = true` (ADR-0068 § 8). A node configuration may withhold the offer on a kernel that has nesting on; it can
never offer what the image's kernel lacks.

**Stated exposure.** A declaration of "offered" on a node whose KVM has `nested` off is reachable only off the appliance (a development or metal host whose distribution or
kernel command line turned it off, with an operator who declared the offer anyway). Then an opted-in guest boots without `svm`/`vmx` and fails inside with its own KVM
error. This is not defended at runtime: Overdrive does not run on such a node, and the defence would be a probe duplicating a fact the declaration already owns.

## Alternatives considered

- **A new `Vmm` method asking KVM (`KVM_GET_SUPPORTED_CPUID`) at boot.** Rejected by the user: the node configuration is the declaration; a second source invites two answers.
- **Read `/sys/module/kvm_{amd,intel}/parameters/nested`.** Rejected: a vendor-branching read of a second source; it would only confirm what the image already fixes.
- **Infer from `/proc/cpuinfo`.** Rejected: reports the node's own CPU, which carries `svm` with `nested=0`.
- **Node configuration drives the module parameter.** Rejected: the parameter is 0444 and set before `serve` starts (kernel command line or module option, an image concern), so `serve` cannot set it; making the configuration author the kernel setting would move image build into `serve`.

## Consequences

- `NodeConfig` gains one field, read from `[node]` of the node configuration file (ADR-0370). No new port, no new `Vmm` method, no new probe error.
- The declaration is the input to admission and to the launch check (ADR-0366).
- Evidence about the kernel parameter (V-2, V-3) bounds the stated exposure; it is not consulted at runtime.
- Multi-node: each node's declaration will be published and respected by placement under P-3 (tracked, #389 in the feature-delta).
