# ADR-0438: A probe-kill stop is re-emitted on the teardown backoff, from `ServiceLifecycle`'s own retry memory

## Status

**Accepted 2026-12-30** (decision D12 of `restart-history-across-replacement`; kept by the user's ruling R25 of 2026-12-31 over the act-once markers, and extended on 2026-12-31 by ADR-0446 with the paced withdrawal of a probe kill). It supersedes in part ADR-0191 decision 5 and D-1 (the retry of a failed liveness stop on the next newer crossed row, and the same rule for the startup stop). The interface contract, gate and scenarios are in the feature delta (§ 3.4b, Gate G-4).

## Context

`ServiceLifecycle` detects two probe verdicts that end an allocation: a liveness probe crossing its failure threshold (`StopAllocation` with `Stopped { by: LivenessProbe }`) and a startup probe spending its attempts past the deadline (`Stopped { by: StartupProbe }`). The shim's `StopAllocation` arm cleans up first and writes the terminal row only when every step converged, so a failing cleanup leaves the row `Running` and the allocation still owed its stop. ADR-0433 and ADR-0087 give `WorkloadLifecycle` the restart authority and the pacing of its own stops; the probe-kill emissions are `ServiceLifecycle`'s and are not in `WorkloadLifecycle`'s View.

Today each emission is gated by a View marker keyed to the observed probe row's run sequence (ADR-0191 D-1): an action already emitted for a row is not emitted again for it, and a newer row reopens the decision. A failed stop is therefore retried only when the probe runner writes another row, at the probe's period, on no retry schedule, and only while the probe runner keeps producing rows. A persistent cleanup failure is retried at whatever rate the probe happens to run, unrelated to the backoff every other stop of the platform follows.

## Decision

**`ServiceLifecycle` paces the re-emission of its two probe-kill `StopAllocation` actions with retry memory in its own View, one entry per allocation naming the cause, on the same backoff schedule `WorkloadLifecycle` uses for its stops.**

1. What is owed is decided from observed rows alone: an allocation is owed a probe kill in an evaluation exactly when `reconcile` plans the stop for it before pacing. The run-sequence markers no longer gate planning and are deleted; they could not coexist with pacing, because a marker that suppresses a planned action for a row it has already acted on drops the retry entry at the next tick and restarts the backoff from an immediate emission.
2. The first emission is immediate, as is the first emission of a different cause for an allocation whose entry names another. A re-emission of the same cause for the allocation waits the backoff recomputed from the persisted emission count and the last emission instant (the existing `PacedEmission`); an entry whose instant is after `now` is past its deadline; the entry is dropped when the action is no longer planned. A newer probe row does not reset it. The schedule is the teardown schedule, one definition shared with `WorkloadLifecycle`.
3. The hook `next_evaluation_at` includes the earliest held deadline, so a tick that held the stop back is re-evaluated when it falls due.
4. The pacing is a timing input of one emission. It never gives up, charges nothing, and is read by no other reconciler. `WorkloadLifecycle` remains the sole owner of the restart budget and reads the landed `Terminated` row's `Stopped { by: LivenessProbe | StartupProbe }` terminal (ADR-0087, `.claude/rules/reconcilers.md` § "Single restart authority").
5. A probe kill is owed only while no committed intent stands for the allocation and its verdict holds. A `Recorded` probe intent that `ServiceLifecycle` itself left standing (the arm erred or the process died between the record and the commit) is `ServiceLifecycle`'s: while its verdict holds it re-emits the kill, and when its verdict has lapsed it emits a withdrawal of that intent (ADR-0446). The withdrawal is paced by the same entry, keyed by the kind of emission (a kill or a withdrawal), so a switch between them emits at once and a persistent failure of either backs off on the teardown schedule. Once an intent is committed `ServiceLifecycle` owes nothing and `WorkloadLifecycle` completes the stop (ADR-0443).
6. Both reconcilers can be owed a stop of one allocation. The broker admits one evaluation per target across reconcilers and each evaluation awaits its dispatch, so the two stops are sequential, never concurrent; the first stop to land records the cause and the one termination record, and the other reconciler then reads a non-`Running` row, plans nothing and drops its entry.

## Alternatives considered

- **Keep the run-sequence markers and pace nothing (status quo, ADR-0191 D-1).** Violates: a bounded, uniform retry of a failing cleanup, and observed ownership: the retry rate is the probe period and depends on the probe runner producing rows; a persistent failure is retried at probe cadence with no schedule. Build cost: none.
- **Pace while keeping the markers as the planning gate.** Violates: the pacing itself. A held-back emission marks its row acted, the next tick plans nothing, the entry drops, and the next probe row re-plans with an immediate emission, so no backoff ever applies. Build cost: lower than the chosen option.
- **Keep each marker as a gate on the first emission only, with the paced entry re-emitting while owed.** Violates none of the requirements, and carries a mechanism that never decides an outcome: a marker changes an outcome only when a stop is planned for a row it records as acted on and no entry exists, and an entry is dropped only when the stop landed or the verdict was withdrawn, after which any later crossing is a newer row than the marker records. Rejected on fewer mechanisms at equal correctness. Build cost: two View fields and two spec variables kept.
- **Move the probe-kill emission into `WorkloadLifecycle`'s `cleanup_emissions`.** Violates: the single-owner split of ADR-0087 as it stands for detection (`ServiceLifecycle` detects the probe verdict from probe rows it hydrates) and would make `WorkloadLifecycle` hydrate probe rows to plan a stop it does not otherwise own; a View shared across two reconcilers is the cross-reconciler read the rule forbids. Build cost: one hydration surface.
- **Share one retry map across both reconcilers through the runtime.** Violates: the rule that a reconciler's View is private to it and written only by its own reconcile. Build cost: a new runtime surface.

## Consequences

Positive: every stop the platform emits for a failing allocation follows one backoff; the retry no longer depends on the probe runner; `ServiceLifecycle`'s View loses two marker maps and gains one.

Negative: ADR-0191's act-once-per-row rule is gone for these two emissions, so an owed kill is planned every evaluation while the condition holds and the pacing alone limits it; the View is written on each emission and once on the entry's drop (at most one fsync more per probe kill than today, none on a held-back tick). Under a persistent failure the paced schedule emits at most 3 more attempts than today's per-row rate in the first minute for a 10 s liveness probe and fewer after it (feature delta § 3.4b gives the comparison); a stale last row of a stopped probe runner no longer strands a failed kill.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4b, Gate G-4); ADR-0087, ADR-0191, ADR-0433, ADR-0055; `.claude/rules/reconcilers.md`.
