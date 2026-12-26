# ADR-0411: An allocation id is an opaque random value and is never reused

## Status

Proposed (DESIGN of `random-allocation-identity`, prerequisite of GH #320). Not accepted until the user approves decision D1. Amends the "deterministic `alloc-<workload>-<N>`" premise of ADR-0073, ADR-0104 and ADR-0384; no ADR chose that form.

## Context

Allocation ids are `alloc-<workload>-<N>` and the suffix carries three facts: which row is current, which rows belong to the current incarnation, and that an id is never reused (the counter survives because the highest row survives). Retiring terminal rows would let the counter regress. The id is also embedded in OS names (cgroup scope, VM run-dir socket, rootfs clone) whose limits are smaller than the 253-byte label ceiling, and a long workload name already overflows them.

## Decision

An allocation id is `alloc-` followed by 32 lowercase hexadecimal characters encoding 128 random bits. It is opaque: no component parses it, orders by it, or derives the workload from it. It is unique by construction and never reused. The label grammar of `AllocationId` is unchanged, so existing literal ids remain valid. Order, currentness and incarnation membership are explicit row facts (ADR-0413, ADR-0414).

## Alternatives considered

- **Keep `alloc-<workload>-<N>` and add a durable counter.** Rejected: a second durable fact whose loss reuses ids, and the OS-name overflow stays.
- **UUID v4 or ULID.** Rejected: the same 128 random bits with a longer or time-bearing encoding; ULID would make an id depend on the clock and imply an order the design must not rely on.
- **`alloc-<workload>-<random>`.** Rejected: keeps the unbounded-length hazard and the workload is already on every row (`workload_id`).
- **Deterministic hash of (workload, ordinal).** Rejected: reuses an id after a retired ordinal is re-issued, which is the defect.

## Consequences

Positive: no id reuse after retirement, no counter, fixed 38-byte id, OS-name limits met. Negative: ids are not human-ordered; operators read the ordinal. There is no collision-detection mechanism: a collision of two 128-bit draws is not a reachable failure, and the randomness source is covered by ADR-0412.

Links: `docs/feature/random-allocation-identity/feature-delta.md` sections 1 and 3.1; ADR-0412, ADR-0413, ADR-0414.
