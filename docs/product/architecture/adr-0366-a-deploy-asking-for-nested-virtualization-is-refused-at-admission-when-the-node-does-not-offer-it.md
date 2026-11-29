# ADR-0366 — A deploy that asks for nested virtualization is refused at admission when the node configuration does not declare it

## Status

**Accepted (user, 2026-11-29)** (decision ND-3, GH #347). The user rejected the first proposal, a `VmDriver::start` refusal as the only mechanism, and ruled: reject at
admission. Gate G-1 and its counterexamples:
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Lifecycle Gate Ownership". The launch-time backstop is ADR-0371.

## Context

A workload that asks for nesting on a node that does not offer it must not reach `Running` (AC-7, AC-9). Phase 1 is single-node, so the control plane
that admits the spec holds its own node's configuration (ADR-0365), read from the node configuration file at boot (ADR-0370). Admission is the existing place where a deploy request is
refused before any intent exists, and node-state-dependent refusals already use a dedicated typed error (`GatewayDisabled`, HTTP 409).

## Decision

**`POST /v1/workloads` (`overdrive deploy`) refuses a spec whose `[vm]` sets `nested_virtualization = true` when the node configuration does not declare nested support,
before any write.** The refusal is a typed error mapped to HTTP 409 with its own error code, rendered by the CLI through the existing HTTP-status path. No intent, VIP, frontend address or allocation exists for a refused deploy.

## Alternatives considered

- **The launch refusal as the only mechanism (first proposal).** Rejected by the user. It leaves a committed intent and a charged, retrying failed allocation for a request that can never succeed on a new deploy.
- **`Validation` (HTTP 400) with a field.** Rejected: the spec is valid; its refusal depends on node state, the same shape as `GatewayDisabled`, which has its own variant and 409.
- **Placement by node nesting support.** Not in this feature (P-3, #389); with several nodes it filters before placement and this check stays the single-node guard.
- **Refuse node boot when nesting is not declared.** Rejected: breaks plain VMs on a node that legitimately does not offer nesting.

## Consequences

- The check runs before the VIP allocate and frontend assign, so a refusal cannot strand durable state.
- The operator learns the cause from the deploy error, not from `describe`; `describe` reports the refused workload unknown.
