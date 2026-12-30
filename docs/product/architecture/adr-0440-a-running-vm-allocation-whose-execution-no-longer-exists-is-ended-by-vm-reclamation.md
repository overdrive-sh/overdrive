# ADR-0440: A running VM allocation whose execution no longer exists is ended by `VmReclamation`

## Status

**Proposed** (decision D14 of `restart-history-across-replacement`, awaiting the user's ruling). The interface contract, gate and failure projection are in the feature delta (§ 3.4d, Gate G-5). It extends the platform-reclamation ending of ADR-0082 § D4 and ADR-0083 § D7 to a row whose host surfaces are already gone.

## Context

`VmReclamation` ends a non-terminal VM allocation only when a host surface (cgroup scope, run directory, clone) names it. `Driver::stop` ends with `cleanup_driver_artifacts`, which removes all three. An allocation whose VM was stopped and whose terminal row was not written therefore has no VMM, no host surface and a `Running` row, and nothing in the platform ends it: its guest-address lease, CID, volume claim and backend membership stay held, and the termination history has no record of it. Boot's `close_lost_launches` ends only `Pending` rows.

Three paths leave that state, all reachable on the production path:

- the two fail-closed launch helpers (`fail_closed_on_mtls_install_with_guest`, `fail_closed_on_guest_network_activation`) stop the VM and then write `Failed`; a write failure, or a process death between the stop and the write, leaves the `Running` row, and no reconciler owes the helper's end;
- a reconciler-planned stop (`StopAllocation`) whose row write failed or whose process died is owed again from rows and intent, so it ends with the stopper's cause; this path needs nothing new;
- any stopper added later that stops a `Running` allocation outside a reconciler.

## Decision

**A `Running` (or otherwise active, not `Pending`) VM allocation row with no host surface and no live supervision claim is ended by `VmReclamation` with the existing `ReclaimAllocation` action and the existing `Stopped { by: PlatformReclaimed }` cause.**

1. The planner adds the case to the diff: an allocation that `desired` holds active, that no host surface names, and whose supervision claim is absent (the existing `reclamation_authorised` predicate; an unavailable supervision enumeration authorises nothing).
2. The executor is unchanged in its guards (the supervision slot is taken before any effect, a terminal or absent row is a total no-op). Its host steps are idempotent over the absent surfaces. After its row write it calls `Driver::on_alloc_terminal` for the allocation, so a probe supervisor still registered for it is released in ADR-0266's order (effects, row, hook).
3. `Pending` rows are not in the case: a launch in flight holds its claim, and a launch whose dispatch returned is ended by `EndLaunch` (ADR-0433). One owner per ending.
4. The row's `detail` states that no execution was found, so the history shows the observation.

## Alternatives considered

The requirement is that every non-terminal row whose execution no longer exists is ended exactly once, with a cause true for what the platform observed, without racing a stopper that is still working.

- **A durable intended end recorded before `Driver::stop`** (a `Draining` row carrying the stopper's claim). Violates: the existing meaning of `Draining`, which no writer produces today and the start rules read as "nothing owed"; it adds an `fsync` to every stop; and it still needs the rule above for a stopper that is no longer owed. It gains only the stopper's cause on a process death inside the stop window, which ADR-0439 already states as the exposure.
- **Re-owing from rows only (the stopper's reconciler).** Violates: R1 and R3 for the fail-closed helpers, which no reconciler owes.
- **A new action and a new cause for a lost execution.** Violates: nothing in R1, and adds a `TransitionReason` that the restart authority's classification predicates must be taught; the existing cause already carries the authorship the platform asserts, and `detail` carries the observation.
- **Boot-only convergence.** Violates: a node that does not restart keeps the allocation's leases until it does.

The chosen option violates none on the single-node store. Build cost, stated and not weighed: one planner case, one fact discriminator, one hook call in the executor.

## Consequences

Positive: every non-terminal VM row whose execution is gone ends once; the stopper's own end, when it lands first, stands; a boot after a death inside the stop window ends the row.

Negative: a row ended by this rule carries the platform-reclamation cause in place of a stopper's cause when no stopper is owed (the fail-closed helpers on a write failure, a stopper whose owed condition lapsed); the restart authority restarts a platform-reclaimed row whatever the attempt count (`restart_decision`'s reclaimed input), so a fail-closed launch whose own `Failed` write was lost is not held to the restart budget. The end lands within one resync period (30 s) of the claim being released.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4d, Gate G-5); ADR-0082, ADR-0083, ADR-0266, ADR-0427, ADR-0433, ADR-0439; `.claude/rules/reconcilers.md`.
