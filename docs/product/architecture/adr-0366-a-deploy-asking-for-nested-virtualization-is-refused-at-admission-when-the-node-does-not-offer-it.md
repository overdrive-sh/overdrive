# ADR-0366 — A deploy that asks for nested virtualization is refused at admission when the node configuration does not declare it, and its launch is refused if the declaration is later withdrawn

## Status

**Accepted (user, 2026-11-29)** (decisions ND-3 and ND-8, GH #347). The user rejected the first proposal, a `VmDriver::start` refusal as the only mechanism, and ruled: reject at
admission; and, for a declaration withdrawn by a node restart, do not launch admitted opted-in workloads. Gates G-1 and G-2 and their counterexamples:
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Lifecycle Gate Ownership".

## Context

A workload that asks for nesting on a node that does not offer it must not reach `Running` and must not be started (AC-8, AC-10, AC-19). Phase 1 is single-node, so the control plane
that admits the spec holds its own node's configuration (ADR-0365), read from the node configuration file at boot (ADR-0370). Admission is the existing place where a deploy request is
refused before any intent exists (`submit_workload`, `ControlPlaneError`, `to_response`), and node-state-dependent refusals already use a dedicated typed variant (`GatewayDisabled`,
HTTP 409). The declaration can change between admission and launch only through a node restart with a changed file; the opt-in is persisted workload intent and survives it.

## Decision

**`POST /v1/workloads` (`overdrive deploy`) refuses a spec whose `[vm]` sets `nested_virtualization = true` when the node configuration does not declare nested support,
before the intent is committed.** The refusal is a new typed `ControlPlaneError` variant mapped to HTTP 409 with its own error code, rendered by the CLI through the existing
`HttpStatus` path. No intent, VIP, frontend address or allocation exists for a refused deploy.

**`VmDriver::start` applies the same pure check as its first step and, when the node does not declare nested support, ends the start with a named cause
(`VmStartFailure::NestedNotOffered`, shown as `TransitionReason::VmNestedNotOffered`) through the existing failed-start recording.** It exists for a workload admitted while the
declaration was on and started after a restart that withdrew it. It is one decision function with two sites, not a second policy.

## Alternatives considered

- **The launch refusal as the only mechanism (first proposal).** Rejected by the user. It leaves a committed intent and a charged, retrying failed allocation for a request that can never succeed on a new deploy.
- **Admission only, admitted workloads keep launching with `nested=on`.** Rejected by the user's ND-8 ruling: the guest would nest while the node's configuration says it offers nothing.
- **The launcher drops `nested=on` when the node does not offer it.** Rejected: a silent fallback that hides the mismatch from the guest's author.
- **A reconciler or sweep that stops admitted workloads when the declaration is withdrawn.** Rejected: a second policy and more mechanism; the start path already refuses the launch.
- **`Validation` (HTTP 400) with a field.** Rejected: the spec is valid; its refusal depends on node state, the same shape as `GatewayDisabled`, which has its own variant and 409.
- **Placement by node nesting support.** Not in this feature (P-3); with several nodes it filters before placement and this admission check stays the single-node guard.
- **Refuse node boot when nesting is not declared.** Rejected: breaks plain VMs on a node that legitimately does not offer nesting.

## Consequences

- Admission: one typed core error, one `ControlPlaneError` variant, one `to_response` arm. The check runs before the VIP allocate and frontend assign, so a refusal cannot strand durable state.
- Launch: one `VmStartFailure` variant and one `TransitionReason` variant (appended, unit, no archived size change), each with one arm in the existing total matches; `VmDriver` takes the declaration as a required constructor input. The restart budget charges it like any start failure.
- Withdrawing the declaration takes effect at the next node start; no guest of the previous process survives a restart (ADR-0218).
