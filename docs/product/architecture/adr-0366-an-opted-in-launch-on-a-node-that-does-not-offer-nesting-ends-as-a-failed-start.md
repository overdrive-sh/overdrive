# ADR-0366 — An opted-in launch on a node that does not offer nesting ends as a failed start with its own named cause, decided by the VM driver before it stages anything

## Status

**Proposed** 2026-11-29 (decision ND-3, GH #347). Not accepted until the user rules. Gate G-1 and its counterexamples:
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Lifecycle Gate Ownership".

## Context

An allocation that asked for nesting on a node whose KVM does not offer it must not reach `Running` and must not be started (AC-8, AC-10). Phase 1 is single-node;
the control plane holds no node facts and `schedule` places on capacity only (`crates/overdrive-core/src/scheduler.rs:87-133`). Start-time failures already project
to typed causes (ADR-0083 §D5, `TransitionReason`).

## Decision

**`VmDriver::start` refuses an allocation whose opt-in is `On` when the node's recorded support is `NotOffered`, as its first step, with a new start-time cause
`VmNestedVirtualizationUnavailable`. The allocation ends `Failed` under the existing start-failure rules.** The gate reads the value the composition root recorded at
boot (ADR-0365). It adds no admission check and no placement filter.

## Alternatives considered

- **Reject at admission (`deploy`).** Rejected: the control plane has no node facts; the same spec would be valid or invalid by where it is submitted, which is
  placement's job; and it would put node state into a persistence-free handler.
- **Placement by node nesting support.** Rejected for this feature by the user's ruling P-3; needs a node-capability model across nodes (tracked separately once
  this decision is ruled). When it lands, it filters before this gate and this gate stays the node-local guard.
- **Refuse node boot when nesting is off.** Rejected: breaks plain VMs on a node that legitimately does not offer nesting (design.md gate-placement rules).
- **Gate at the READY beacon.** Rejected: starts a guest that cannot do what was asked.

## Consequences

- One appended `VmStartFailure` and `TransitionReason` variant; the conversion stays total and compile-checked.
- The refusal is charged like other start failures and repeats until the budget is exhausted with the same named cause; no guest ever starts.
- Nothing is staged, so there is nothing to clean up.
