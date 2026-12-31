# ADR-0416: WorkloadLifecycle owns allocation retirement through a retire action

## Status

Accepted 2026-12-31 (DESIGN of `terminal-alloc-retirement`, GH #320, decision D3, approved by the user as recommended). D10 (no scope guard, the lease is the only guard; option A) was ruled the same day and is recorded below as rejected alternatives; it has no ADR and no interface contract of its own. If a future `Driver` creates a scope without a lease, the guard is re-opened as its own decision.

## Context

Someone must decide when an allocation's rows may go. Three facts bound the answer. `WorkloadLifecycle` is the sole restart authority and the only issuer of allocations (ADR-0087, ADR-0411), and its evaluation of `workload/<id>` is held from admit through dispatch, across every reconciler of that target, so a retirement it decides cannot overlap a launch, a stop or a `ServiceLifecycle` evaluation of the same workload. Terminal rows are still read after the terminal write: the guest-network lease is reclaimed by an action that iterates rows (`reclaimable_allocations`), and `vm-reclamation` reclaims a stranded cgroup scope of a terminal allocation only through its row (`plan_reclamation` ignores a scope with no row). Run directories and rootfs clones need no row: `plan_reclamation` discards them with or without one. The SVID needs no row: `SvidLifecycle` drops `held and not running`, and a held identity keeps its target managed. On the production composition a scope stands only while its guest-address lease is held: `VmDriver` is the only creator of a scope, the lease is assigned before any VMM, and it is released only once the scope is observed absent (`teardown_guest_network`).

## Decision

`WorkloadLifecycle` retires allocations by emitting `Action::RetireAllocations`, executed by the action shim through `ObservationStore::retire_allocations` (ADR-0415). It names only rows that the retention rule (ADR-0417) does not retain, which includes every row that holds a guest-network lease. An SVID hold is not a guard; a run directory or clone is not a guard; a scope is not a separate guard because the lease already covers it. The action is level-triggered, recomputed from rows every evaluation and writes no View marker. The action's shape is in `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.3.

## Alternatives considered

- **The exit observer or the action shim retires on supersession.** Violates crash safety and the guards: an executor holds no convergence logic, a crash between the supersession and the retire is never repaired, and it cannot see leases.
- **A new host-backed retirement reconciler on a `node/<id>` target.** Violates serialisation: it would run concurrently with launches and with `ServiceLifecycle` for the same workload; it also re-derives hydration the owner already has.
- **`ServiceLifecycle` retires.** Violates "converge only on what you author" (`reconcilers.md`, ADR-0079): it authors `service_backends` health, not allocation rows.
- **Guard on an SVID hold as well.** Not adopted: `DropSvid` is emitted from the held set and the running set and needs no row.
- **Guard on every host artifact (scope, run directory, clone).** Violates "no more than correct": run directories and clones are discarded by `vm-reclamation` without a row, so guarding them only delays deletion.
- **A separate scope guard (D10 options B and C), rejected by the user's ruling A.** B: a per-candidate scope probe on `VmHostState`; C: `VmHostState::observe()` narrowed to its scopes. The guarded state, a terminal row with a scope and no lease, has no production producer (V-12). B costs a new required port method with six implementers, a hydrated set and a host-read failure mode (22 to 57 microseconds at six candidates with `std::fs::metadata`, 120 to 180 with `tokio::fs::metadata`); C costs one `cgroup.procs` read per node scope on every candidate evaluation (46 ms at 1,000 scopes, `spike/findings-s1-scope-presence-read.md`, which stays as the evidence for C's rejection). Neither buys a reachable property. If a driver that creates a scope without a lease is introduced, the guard returns as a per-candidate probe in its own ADR.

## Consequences

Positive: one owner, no marker, no new hydration input or port, restart-safe by construction (converge-on-boot is the first resync pass); the action names no row another action of the same tick names. Negative: a lease released after the terminal write changes no row, so retirement waits for the lease reclaim's own re-evaluation (immediate) or the 30 s resync pass; a blocker that never releases pins only itself (and, on the delete path, the deletion: ADR-0419); if a future driver creates scopes without a lease, a scope-only terminal row would be retired and its scope left for good, so that driver re-opens this decision.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 2b, 3.3, 3.4, 4 (G-1); ADR-0087, ADR-0079, ADR-0415, ADR-0417.
