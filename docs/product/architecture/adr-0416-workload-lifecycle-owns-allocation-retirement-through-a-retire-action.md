# ADR-0416: WorkloadLifecycle owns allocation retirement through a retire action

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320). Not accepted until the user approves decision D7. Extends ADR-0087 (single restart authority) with retirement; changes none of its decisions.

## Context

`WorkloadLifecycle` already owns minting, restart budget and lease reclaim for a workload's allocations and reads the leases (`guest_attachments.leases`) that decide whether a row may go. A reconciler's `reconcile` is pure; its effects are actions. Retirement must be level-triggered and must not leave a marker the View consults to decide whether the effect is in place (`reconcilers.md`).

## Decision

`WorkloadLifecycle` plans retirement and emits `Action::RetireAllocations { alloc_ids }`; the action shim executes it by calling the store operation of ADR-0415 and returns any error as the dispatch error. A row is eligible when it is terminal and holds no guest-network lease. The decision is recomputed from the hydrated rows on every evaluation; no View field records that retirement was requested. Wakeup is row-backed (`interests()` over `AllocStatus`) with the resync pass over `managed_targets` as the periodic backstop; no new reconciler and no sweeper exist.

## Alternatives considered

- **The exit observer or the shim retires at the terminal write.** Rejected: neither knows the successor, the lease, or the window, and retiring before a successor exists removes the current allocation.
- **A dedicated retention reconciler.** Rejected: a second owner of the same rows and a cross-reconciler read of leases and restart state (`reconcilers.md` single authority).
- **`ServiceLifecycle` retires.** Rejected: it owns backend membership, not allocations, and runs only for Service kinds.

## Consequences

Positive: one owner, observe-diff-converge, restart-safe by construction (a plan emitted before a crash is recomputed). Negative: a lease released after the terminal write changes no row, so the row waits for the next resync pass (30 s); `WorkloadLifecycle`'s planner gains one more branch-wide augmentation.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.2, 3.3 and Gate G-1; ADR-0087, ADR-0415, ADR-0417.
