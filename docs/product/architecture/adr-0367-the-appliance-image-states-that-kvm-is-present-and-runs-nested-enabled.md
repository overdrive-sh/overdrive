# ADR-0367 — The appliance image states that KVM is present and runs nested-enabled (proposed amendment of ADR-0068)

## Status

**Proposed** 2026-11-29 (decision ND-4, GH #347). Not accepted until the user rules. ADR-0068 is operative; its text is **not** edited by this proposal. On
acceptance, ADR-0068 gets a new section that cites this ADR.

## Context

ADR-0068 pins the appliance kernel (Linux 7.0) and states image kernel-configuration requirements (vsock built in, `CONFIG_NET_HANDSHAKE`, no module unloading). It
never mentions KVM or `nested`, although every VM workload needs `/dev/kvm`. Linux 7.0 defaults nested on for both vendors (`arch/x86/kvm/vmx/vmx.c:126`,
`arch/x86/kvm/svm/svm.c:139` @ v7.0), so the requirement is satisfied today by default and could be lost by a later image change (a `nested=0` option on the kernel
command line or in a module option file).

## Decision

**The appliance image kernel configuration includes KVM with the vendor module(s) for its CPU target, built in or as modules, and runs them with `nested`
enabled: the image sets no `nested=0` for `kvm_amd` or `kvm_intel`.** The state is held by the boot-time query of ADR-0365: a node whose image broke it reports
`NotOffered`, and opted-in launches fail with the named cause (ADR-0366). It is not asserted at image build because the value is a runtime parameter. Evidence is
AMD only; the requirement is vendor-neutral.

## Alternatives considered

- **Leave it implicit (the default is on).** Rejected: an unstated requirement is how a later image change removes it silently.
- **Assert the parameter in the image build.** Rejected: the parameter is a runtime value, not a `.config` option; the boot query measures the effective state.
- **Refuse node boot when nested is off.** Rejected for the reasons in ADR-0366 (plain VMs must still run).

## Consequences

- ADR-0068 gains a section on acceptance; this ADR does not alter it before then.
- Module versus built-in is the image's choice; both yield the same query result.
