# ADR-0411: An allocation id is an opaque random value and is never reused

## Status

Accepted 2026-12-28 (decision D1 of `random-allocation-identity`, prerequisite of GH #320, approved by the user). Amends the "deterministic `alloc-<workload>-<N>`" premise of ADR-0073, ADR-0104 and ADR-0384; no ADR chose that form.

## Context

Allocation ids are `alloc-<workload>-<N>` and the suffix carries three facts: which row is current, which rows belong to the current incarnation, and that an id is never reused (the counter survives because the highest row survives). Any operation that removes terminal rows would let a counter derived from surviving rows regress. The id is also embedded in OS names (cgroup scope, VM run-dir socket, rootfs clone) whose limits are smaller than the 253-byte label ceiling, and a long workload name already overflows them. One reader recovers the workload from the id (`extract_job_id_or_unknown` in the exit observer); with an opaque id that fact must come from a row.

## Decision

An allocation id is `alloc-` followed by 32 lowercase hexadecimal characters encoding 128 random bits. It is opaque: no component parses it, orders by it, or derives the workload from it. It is unique by construction and never reused. The label grammar of `AllocationId` is unchanged, so existing literal ids remain valid. Order, currentness and incarnation membership are explicit row facts (ADR-0413, ADR-0414); the workload of an allocation is read from its row.

## Alternatives considered

- **Keep `alloc-<workload>-<N>` and add a durable counter.** Rejected: a second durable fact whose loss reuses ids, and the OS-name overflow stays.
- **UUID v4 or ULID.** Rejected: the same 128 random bits with a longer or time-bearing encoding; ULID would make an id depend on the clock and imply an order the design must not rely on.
- **`alloc-<workload>-<random>`.** Rejected: keeps the unbounded-length hazard and the workload is already on every row (`workload_id`).
- **Deterministic `alloc-<workload>-<ordinal>` (the ordinal of ADR-0413 as the suffix).** Safe in this decision's own scope: the ordinal rule issues above every held row and no row is removed, so a live row's id is never re-offered. Rejected because its safety rests on the surviving rows. Once any operation removes terminal rows, the next ordinal can repeat a removed one and re-offer an id that View entries, observation facts and logs still name. An issue lost between the View write and the first row also re-offers an id that never existed, which is benign only while nothing else records it. A random id carries its uniqueness with it and needs no counter and no case analysis.

## Consequences

Positive: no id reuse regardless of which rows survive, no counter, fixed 38-byte id, OS-name limits met. Negative: ids are not human-ordered; operators read the ordinal (ADR-0413). There is no collision-detection mechanism: a collision of two 128-bit draws is not a reachable failure, and the randomness source is covered by ADR-0412.

Links: `docs/feature/random-allocation-identity/feature-delta.md` sections 1 and 3; ADR-0412, ADR-0413, ADR-0414.
