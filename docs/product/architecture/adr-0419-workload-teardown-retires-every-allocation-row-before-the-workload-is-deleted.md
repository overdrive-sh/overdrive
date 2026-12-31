# ADR-0419: Workload teardown retires every allocation row before the workload is deleted

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320, decision D7). Not accepted until the user approves it. Amends the operative workload-deletion contract in two clauses, quoted verbatim in feature-delta section 4 (Changed assumptions): ADR-0384, Consequences, "no row deleted (D15)" and "terminal rows of deleted incarnations remain until #320". Deletion now deletes every row of the workload and completes only after the leases and scopes of its rows are released. ADR-0385's "emit `CompleteWorkloadDeletion` when every applicable stage is satisfied" is unchanged: the stage joins the set it ranges over.

## Context

`CompleteWorkloadDeletion` moves the head to `Deleted` and deletes the body in one intent transaction; it touches no observation row. A `Deleted` head is not a managed target, so after completion no reconciler evaluates the workload and its rows are never retired. Rows of a deleted workload fall below the head's floor, where the guest-network lease reclaim no longer sees them: a terminal row that held a lease at completion leaks it until the process restarts (measured on the production path: P-1 control, the delete completes in 245 ms and the lease and scope are still held 230 s later). Teardown is already staged and level-triggered: `EndingAllocations` (no row is `Pending`, `Running` or `Draining`), `PurgingService`, `ReleasingAddresses`, `ErasingVolume`, recomputed each tick from observed facts and not persisted. `append_reclaim_actions` already runs under a `Deleting` head.

## Decision

Teardown gains a stage `RetiringAllocations`, last in the decided order. It is remaining while the workload holds any allocation row. Once `EndingAllocations` is satisfied the plan names every held row that holds no lease and no cgroup scope in one `Action::RetireAllocations`; leased rows are reclaimed by the existing reclaim and named by a later evaluation. `CompleteWorkloadDeletion` is emitted only when no stage remains, so at `Deleted` the workload holds no allocation, occurrence, probe or SVID-status row. The stage withholds the completion and parks no action in the deleting evaluation: one evaluation per target runs at a time, so a parked action would stop the lease-reclaim retry of the same target. The stage appears in `remaining` on every surface that lists stages (`Progress`, the 409 body, `describe`).

## Alternatives considered

- **The `CompleteWorkloadDeletion` executor purges the rows in its arm.** Violates observability and restart safety: an unobserved side effect inside a completion action, and the intent and observation stores are two files, so a crash between them leaves rows no one evaluates again.
- **Complete first, then retire (head `Deleted`, then a sweep).** Violates "a `Deleted` workload holds no rows": rows survive until a boot step, with a same-id redeploy visible to them unless a floor or identity filter hides them.
- **A sweeper that retires rows of `Deleted` workloads.** A second owner, and `managed_targets` would have to enumerate deleted workloads again.
- **Do not wait for leases (retire leased rows too).** Violates the lease guard: the reclaim reads rows, so the lease would leak.

## Consequences

Positive: no row leaks per deleted workload; the lease leak of a deleted workload's terminal row is closed; a same-id redeploy starts with an empty observation set. Negative: deletion can now be pinned by a lease that is never released (as a stuck `Running` row already pins `EndingAllocations`); today the same fault completes the delete and leaks the lease and scope silently, so the failure shape changes from a silent leak to a visible pin (`Remaining` lists the stage), bounded node-wide by the 16,384 guest-network admission cap because a Retiring lease still counts toward it; whether a guest can cause a VMM that survives `cgroup.kill` is not proven, and the trigger is the one that leaks today; there is no operator action that completes a pinned deletion short of the holder releasing (the appliance has no shell), the alternative of completing after a bound would orphan the lease because the reclaim reads rows; `TeardownStage` gains a wire variant (OpenAPI enum, CLI `Remaining` line, the delete how-to and CLI reference pages); stage persistence is not read here (stages are recomputed, V-7). Proven on the production path (V-8, native metal, kernel 7.0.0-48, `docs/feature/terminal-alloc-retirement/spike/findings-p1-deletion-lease-reclaim.md`): under a `Deleting` head a terminal row whose scope survived the stop has its scope removed by `vm-reclamation` and its lease released by the `workload-lifecycle` reclaim retry. Release takes up to one `vm-reclamation` sweep (30 s) plus the reclaim pace (about 1 s); observed 17.7 s. Without the stage the same fault completes the delete in 245 ms and leaks the lease and scope permanently. What wakes the target at each step is in feature-delta section 3.4.

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.4, 4 (G-3), 9 (V-8, V-11); ADR-0381, ADR-0384, ADR-0416, ADR-0420.
