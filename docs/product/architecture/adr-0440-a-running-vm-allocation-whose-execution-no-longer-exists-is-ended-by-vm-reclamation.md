# ADR-0440: A running VM allocation whose execution no longer exists is ended by `VmReclamation`

## Status

**Proposed** (decision D14 of `restart-history-across-replacement`, awaiting the user's ruling). The interface contract, gate and failure projection are in the feature delta (§ 3.4d, Gate G-5). It extends the platform-reclamation ending of ADR-0082 § D4 and ADR-0083 § D7 to a row whose host surfaces are already gone. The cause it writes is the recorded end of ADR-0441 when one exists.

## Context

`VmReclamation` ends a non-terminal VM allocation only when a host surface (cgroup scope, run directory, clone) names it. `Driver::stop` ends with `cleanup_driver_artifacts`, which removes all three. An allocation whose VM was stopped and whose terminal row was not written therefore has no VMM, no host surface and a non-terminal row, and nothing in the platform ends it: its guest-address lease, CID, volume claim and backend membership stay held, and the termination history has no record of it. Boot's `close_lost_launches` ends only `Pending` rows.

Three paths leave that state, all reachable on the production path:

- a reconciler-planned stop (`StopAllocation`) whose row write failed or whose process died after `Driver::stop`;
- the two fail-closed launch helpers (`fail_closed_on_mtls_install_with_guest`, `fail_closed_on_guest_network_activation`), which stop the VM and then write `Failed`; no reconciler owes the helper's end;
- any stopper added later that stops an active allocation outside a reconciler.

Who ends the row and which cause it carries are two questions. The ender can be the stopper's retry or `VmReclamation`, and either can land first. The cause is the stopper's own (R1) only if it is durable before the execution is destroyed, so ADR-0441 records it on the row first and this decision ends the row by it.

## Decision

**A `Running` VM allocation row with no host surface and no live supervision claim is ended by `VmReclamation` with the existing `ReclaimAllocation` action.** A `Draining` row without a surface is not in the case: its end belongs to `WorkloadLifecycle`'s stop arm (ADR-0441 item 4), which owes it in every intent and phase and runs the full cleanup, so one owner ends it and no precedence between two enders is needed.

1. The planner adds the case to the diff: an allocation that `desired` holds `Running`, that no host surface names, and whose supervision claim is absent (the existing `reclamation_authorised` predicate; an unavailable supervision enumeration authorises nothing).
2. The executor is unchanged in its guards (the supervision slot is taken before any effect, a terminal or absent row is a total no-op; the row re-read behind that no-op is load-bearing, because a stale desired read can plan a reclaim of a row already ended). Its host steps are idempotent over the absent surfaces. After its row write it calls `Driver::on_alloc_terminal` for the allocation, so a probe supervisor still registered for it is released in ADR-0266's order (effects, row, hook), and it broadcasts the end on the lifecycle bus, so an open deploy stream receives a verdict that is already durable.
3. **The row it writes carries the allocation's recorded end.** In order: the end a `Draining` row records (ADR-0441); else the end the shim's intended-end index holds for the allocation (a fail-closed helper whose recording write failed); else `Stopped { by: PlatformReclaimed }` with `detail` stating that no execution was found. The same precedence applies to the host-surface reclamation of a `Draining` row, which a surface names while the execution may still exist.
4. `Pending` rows are not in the case: a launch in flight holds its claim, and a launch whose dispatch returned is ended by `EndLaunch` (ADR-0433). One owner per ending.

## Alternatives considered

The requirement is that every non-terminal row whose execution no longer exists is ended exactly once, with the cause of the stop or failure that destroyed it, without racing a stopper that is still working.

- **Re-owing from rows only (the stopper's reconciler).** Violates: R1 after a process death, because boot's reclamation drive runs before the reconcilers' first evaluation and would end the row under a platform cause; R3 for the fail-closed helpers, which no reconciler owes.
- **Reclamation yields to any stopper a reconciler would still owe.** Violates: single authority (`.claude/rules/reconcilers.md`), because `VmReclamation` would have to read `WorkloadLifecycle`'s and `ServiceLifecycle`'s decisions to know it.
- **Reclamation ends every such row as `PlatformReclaimed`.** Violates: R1 whenever a stopper's cause existed (a stop that lands second is recorded under the platform cause).
- **A new action and a new cause for a lost execution.** Violates: nothing in R1, and adds a `TransitionReason` that the restart authority's classification predicates must be taught; the recorded end and `detail` carry the cause and the observation.
- **Boot-only convergence.** Violates: a node that does not restart keeps the allocation's leases until it does.

The chosen option violates none on the single-node store. Build cost, stated and not weighed: one planner case, one fact discriminator, one hook call and one precedence rule in the executor.

## Consequences

Positive: every non-terminal VM row whose execution is gone ends once; the cause is the stopper's own whichever of the stopper's retry and reclamation lands first, in process and after a process death; the stopper's own end, when it lands first, stands; a boot after a death inside the stop window ends the row with the recorded cause, by the boot drive when a surface remains and by the first evaluation after boot otherwise.

Negative: a row ends under `PlatformReclaimed` only when no end was recorded: an execution that vanished with no stopper, or a fail-closed helper whose recording write failed and whose process then died before the store recovered (ADR-0441 § Consequences). The restart authority restarts a platform-reclaimed row whatever the attempt count (`restart_decision`'s reclaimed input). The end lands within one resync period (30 s) of the claim being released.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4d, Gate G-5); ADR-0082, ADR-0083, ADR-0266, ADR-0427, ADR-0433, ADR-0439, ADR-0441; `.claude/rules/reconcilers.md`.
