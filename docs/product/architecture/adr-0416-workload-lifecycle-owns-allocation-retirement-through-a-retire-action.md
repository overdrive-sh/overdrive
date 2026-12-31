# ADR-0416: WorkloadLifecycle owns allocation retirement through a retire action

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320, decisions D3 and D10). Not accepted until the user approves it. D10 (how the scope guard reads the host) is recorded here with options A, B and C; option B cannot be accepted before spike S-1 (feature-delta section 10).

## Context

Someone must decide when an allocation's rows may go. Three facts bound the answer. `WorkloadLifecycle` is the sole restart authority and the only issuer of allocations (ADR-0087, ADR-0411), and its evaluation of `workload/<id>` is held from admit through dispatch, across every reconciler of that target, so a retirement it decides cannot overlap a launch, a stop or a `ServiceLifecycle` evaluation of the same workload. Terminal rows are still read after the terminal write: the guest-network lease is reclaimed by an action that iterates rows (`reclaimable_allocations`), and `vm-reclamation` reclaims a stranded cgroup **scope** of a terminal allocation only through its row (`plan_reclamation` ignores a scope with no row). Run directories and rootfs clones need no row: `plan_reclamation` discards them with or without one, gated on the supervision claim, and its executor kills the scope and removes both. The SVID needs no row: `SvidLifecycle` drops `held and not running`, and a held identity keeps its target managed. A lease is released only once its scope is observed absent (`teardown_guest_network`), and the pool is composed unconditionally in production, so on the production composition a scope stands only while its lease is held.

## Decision

`WorkloadLifecycle` retires allocations by emitting `Action::RetireAllocations { alloc_ids }`, executed by the action shim through `ObservationStore::retire_allocations` (ADR-0415). It names only rows that the retention rule (ADR-0417) does not retain and that hold no guest-network lease and no cgroup scope. An SVID hold is not a guard; a run directory or clone is not a guard. The action is level-triggered, recomputed from rows every evaluation, writes no View marker, and is appended on every branch of `reconcile`.

**D10, the scope guard's host read (recommended B):** the scope fact is read per candidate: one lookup per candidate allocation id through a new `VmHostState::scopes_present(&BTreeSet<AllocationId>)`, only when the rows contain a candidate (feature-delta section 3.4a).

## Alternatives considered

- **The exit observer or the action shim retires on supersession.** Violates crash safety and the guards: an executor holds no convergence logic, a crash between the supersession and the retire is never repaired, and it cannot see leases or scopes.
- **A new host-backed retirement reconciler on a `node/<id>` target.** Violates serialisation: it would run concurrently with launches and with `ServiceLifecycle` for the same workload; it also re-derives hydration the owner already has.
- **`ServiceLifecycle` retires.** Violates "converge only on what you author" (`reconcilers.md`, ADR-0079): it authors `service_backends` health, not allocation rows.
- **Guard on an SVID hold as well.** Not adopted: `DropSvid` is emitted from the held set and the running set and needs no row. The requirement text lists the SVID; the user may overrule.
- **Guard on every host artifact (scope, run directory, clone), as draft 1.** Violates "no more than correct": run directories and clones are discarded by `vm-reclamation` without a row, so guarding them only delayed deletion by up to 60 s.
- **D10 option A, no scope guard (rely on the lease).** Cost zero; violates "a row is retained while its scope stands" in a state no production composition produces (V-12), and strands a scope for good if the lease-gated release ever stops implying scope absence. The user's choice if that state is judged out of scope.
- **D10 option C, `VmHostState::observe()` narrowed to its `scopes` field.** No violation, no port change; its cost per candidate evaluation is proportional to the node's scope count (one `cgroup.procs` read per scope, up to 16,384) where the need is about six ids. Kept as the choice if spike S-1 shows no material gap at production occupancy.

## Consequences

Positive: one owner, no marker, restart-safe by construction (converge-on-boot is the first resync pass); the action names no row another action of the same tick names; with B the host read costs in proportion to the candidates. Negative: `WorkloadLifecycleState` gains `scoped_allocations`; under B `VmHostState` gains one required method (6 implementers); a lease released after the terminal write changes no row, so retirement waits for the lease reclaim's own re-evaluation (immediate) or the 30 s resync pass; a blocker that never releases pins only itself (and, on the delete path, the deletion: ADR-0419).

Under restart-history R24 outcome (a) the retire executor additionally removes the named ids from the process-local intended-end index after the store call; under outcome (b) it does nothing further (feature-delta sections 2a and 3.3).

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 2b, 3.3, 3.4, 3.4a, 4 (G-1); ADR-0087, ADR-0079, ADR-0415, ADR-0417.
