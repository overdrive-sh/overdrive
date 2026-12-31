# ADR-0442: A running VM allocation whose execution no longer exists is ended as lost, with its standing stop intent alongside

## Status

**Proposed** (decision D16 of `restart-history-across-replacement`, awaiting the user's ruling). The interface contract, gate and failure projection are in the feature delta (§ 3.4f, Gate G-7). It extends the platform-reclamation ending of ADR-0082 § D4 and ADR-0083 § D7 to a row whose host surfaces are already gone, and makes `VmReclamation` the exit writer for executions no watcher observes.

## Context

`VmReclamation` ends a non-terminal VM allocation only when a host surface (cgroup scope, run directory, clone) names it. `Driver::stop` ends in `cleanup_driver_artifacts`, which removes all three, and a watcher dies with the process. An allocation whose execution is destroyed and whose exit was never written therefore has no VMM, no surface and a non-terminal row, and nothing ends it: its guest-address lease, CID, volume claim and backend membership stay held and the history has no record. The paths are the exit observer's write failing after its bounded retries, a process death between the kill and the write, and a stop of an allocation whose watcher is gone. This is reachable today.

Prior art ends a vanished execution by a local observer that records an unexplained vanish as a failure with an unknown reason (the kubelet's `StatusUnknown`, exit code 137; containerd running the exit handler for a missing task); cluster-level verdicts from a remote observer use windows and fences (Borg, Nomad `unknown` then `lost`). The verdict here is local: a spike (V-10) showed that a live VMM always has its cgroup scope and that its supervision claim is held from `Driver::start` until `release_supervision`, so a `Running` row with a free claim and no surface names no live VM.

## Decision

**A `Running` VM allocation row with no host surface and no live supervision claim is ended `Failed` with `TransitionReason::ExecutionLost`, carrying its standing stop intent when one exists. The platform's own kills record `PlatformReclaimed` as the stop intent before they destroy, and write their observed end through the same join as the exit observer.**

1. The planner adds one case to `plan_reclamation`: a `Running` VM allocation that no surface names and whose claim is absent (`reclamation_authorised`; an unavailable supervision enumeration authorises nothing) emits `ReclaimAllocation`. `Pending` rows are `EndLaunch`'s and boot's closer's; terminal rows are ended.
2. The executor keeps its guards: the slot is taken before any effect, the row is re-read after taking it, and a terminal or absent row is a total no-op. It writes `Failed` / `ExecutionLost` with the standing intent alongside (ADR-0441), stamped exactly one above the row it read; `Ok(None)` is re-read and never read as written. Once the re-read has found the row non-terminal and the end is established (the kill confirmed, or the execution found vanished) and before the row write, it calls `Driver::on_alloc_terminal`, as the exit observer does on consuming an exit (ADR-0255: the component that observes an allocation's end fires the hook; ADR-0439); after the write it broadcasts the end on the lifecycle bus.
3. For an allocation that a surface names (the host-surface case), the executor records `PlatformReclaimed` as the stop intent when none stands, destroys the scope (`kill_scope`, idempotent), and writes the end only after the scope kill returned `Ok`: the kill is confirmed before the row is written, and the row is the standing intent's explained end.
4. `ExecutionLost` is a failure-class reason appended to `TransitionReason`. The restart authority restarts the allocation under its budget like any failure.

## Alternatives considered

The requirement is that every non-terminal row whose execution is gone ends once, with the cause recorded when one exists, without racing a live stopper (R1).

- **Re-own the row from the stopper's reconciler only.** Violates R1 after a process death (boot's reclamation drive runs before the reconcilers' first evaluation) and for a watcher that never emitted.
- **End every such row `Stopped { by: PlatformReclaimed }`.** Violates: a vanished execution is not a stop, and a recorded intent is hidden.
- **Reclamation yields to any stopper a reconciler would still owe.** Violates single authority: `VmReclamation` would read other reconcilers' decisions.
- **Boot-only convergence.** Violates: a node that does not restart keeps the leases until it does.

The chosen option violates none on the single-node store. Build cost, stated and not weighed: one planner case, one fact discriminator (`VmAllocPhase` replacing the terminal flag), one hook call and one broadcast in the executor, one appended reason.

## Consequences

Positive: every non-terminal VM row whose execution is gone ends once, within one resync period or at boot; the standing intent is on the end; a lost execution is a failure with an unknown cause, in prior-art vocabulary.

Negative: a stopped allocation whose exit was never written ends `Failed` / `ExecutionLost` with its intent alongside, charged as a failure; the end lands within one resync period (30 s) of the claim being released. The node's boot drive and the supervision claim remain process-local.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4f, Gate G-7); ADR-0082, ADR-0083, ADR-0439, ADR-0440, ADR-0441; `.claude/rules/reconcilers.md`.
