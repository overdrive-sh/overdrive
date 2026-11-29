# ADR-0371 — An opted-in launch is refused, with a named cause, when the node configuration no longer declares nested virtualization

## Status

**Accepted (user ruling ND-8, 2026-11-29)** (GH #347). Gate G-2 and its counterexamples:
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Lifecycle Gate Ownership"; the contract is § "Launch refusal".

## Context

The declaration is read at boot (ADR-0365, ADR-0370) and the opt-in is persisted workload intent (ADR-0364), so a workload admitted while the node declared nesting can meet a node whose file no longer declares it, after a restart with a changed file. No guest of the previous process survives a restart (ADR-0218).

## Decision

**When a VM start is requested for an opted-in workload and the node configuration does not declare nested virtualization, the start ends as a failed start with a named cause, before anything is claimed, created or spawned.** It is the same condition admission applies (ADR-0366), checked a second time at the one component that decides whether a guest launches; it is not a second policy. The failure rides the existing failed-start recording and `describe` rendering, and the restart budget charges it like any start failure.

## Alternatives considered

- **Admission only; admitted workloads keep launching with `nested=on`.** Rejected by the user: the guest would nest while the node's configuration says it offers nothing.
- **The launcher drops `nested=on` when the node does not offer it.** Rejected: a silent fallback that hides the mismatch from the guest's author.
- **A reconciler or sweep that stops admitted workloads when the declaration is withdrawn.** Rejected: a second policy and more mechanism; the start path already refuses the launch.

## Consequences

- Withdrawing the declaration takes effect at the next node start; plain workloads on the node are unaffected.
- Multi-node (P-3, #389): a spec admitted by one node and placed on a node that does not offer nesting is refused here.
