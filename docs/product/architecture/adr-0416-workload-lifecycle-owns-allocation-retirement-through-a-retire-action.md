# ADR-0416: WorkloadLifecycle owns allocation retirement through a retire action

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320, decision D3). Not accepted until the user approves it.

## Context

Someone must decide when an allocation's rows may go. Three facts bound the answer. `WorkloadLifecycle` is the sole restart authority and the only issuer of allocations (ADR-0087, ADR-0411), and its evaluation of `workload/<id>` is held from admit through dispatch, across every reconciler of that target, so a retirement it decides cannot overlap a launch, a stop or a `ServiceLifecycle` evaluation of the same workload. Terminal rows are still read after the terminal write: the guest-network lease is reclaimed by an action that iterates rows (`reclaimable_allocations`), and `vm-reclamation` reclaims a stranded cgroup scope of a terminal allocation only through its row (`plan_reclamation` ignores a scope with no row). The SVID needs no row: `SvidLifecycle` drops `held and not running`, and a held identity keeps its target managed.

## Decision

`WorkloadLifecycle` retires allocations by emitting `Action::RetireAllocations { alloc_ids }`, executed by the action shim through `ObservationStore::retire_allocations` (ADR-0415). It names only rows that the retention rule (ADR-0417) does not retain and that hold no guest-network lease and no host artifact (cgroup scope, VM run directory or rootfs clone). Hydration reads the host through the existing `VmHostState` only when the rows contain a candidate. An SVID hold is not a guard. The action is level-triggered, recomputed from rows every evaluation, writes no View marker, and runs on every branch of `reconcile`.

## Alternatives considered

- **The exit observer or the action shim retires on supersession.** Violates crash safety and the guards: an executor holds no convergence logic, a crash between the supersession and the retire is never repaired, and it cannot see leases or host artifacts.
- **A new host-backed retirement reconciler on a `node/<id>` target.** Violates serialisation: it would run concurrently with launches and with `ServiceLifecycle` for the same workload, which is the race the requirement forbids; it also re-derives hydration the owner already has.
- **`ServiceLifecycle` retires.** Violates "converge only on what you author" (`reconcilers.md`, ADR-0079): it authors `service_backends` health, not allocation rows, and `WorkloadLifecycle` also reads them.
- **Guard on an SVID hold as well.** Not adopted: `DropSvid` is emitted from the held set and the running set and needs no row, so retiring a row whose SVID is held leaks nothing. The guard would add a hydration read and a state field for a failure that cannot occur. The requirement text lists the SVID; the user may overrule.

## Consequences

Positive: one owner, no marker, restart-safe by construction (converge-on-boot is the first resync pass); the action names no row another action of the same tick names. Negative: `WorkloadLifecycleState` gains `host_artifacts`; a lease or artifact released after the terminal write changes no row, so retirement waits for the lease reclaim's own re-evaluation or the 30 s resync pass; a blocker that never releases pins only itself.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.3, 3.4, 4 (G-1); ADR-0087, ADR-0079, ADR-0415, ADR-0417.
