# ADR-0443: A stop is completed level-driven by `WorkloadLifecycle`, and the terminal row follows observed destruction

## Status

**Proposed** (decision D17 of `restart-history-across-replacement`; request R21, awaiting the user's ruling). The interface contract, gate and failure projection are in the feature delta (§ 3.4e, Gate G-6). On the user's ruling it supersedes the stop arm of ADR-0266 (the arm writes no row and fires no hook; the hook fires where the end is observed, ADR-0439) and refines the pacing of ADR-0433.

## Context

With ADR-0439 the exit observer writes the terminal row of every exit, and with ADR-0440 the stop intent stands before the kill. What remains is who completes a recorded stop and when the row ends. Prior art: terminal state follows observed destruction (the kubelet delays the terminal phase and the final delete until termination finished; containerd waits for the exit event; systemd enters DEAD after the processes are gone); a failed kill is retried by the periodic sync or by re-issuing an idempotent stop, never by an act-once marker (containerd's `StopContainer` is idempotent; the kubelet's full sync retries finalisation); and a stop that cannot observe destruction records an unknown failure (ADR-0442) rather than trusting the stop call.

At HEAD a retried `Driver::stop` over a VM entry that is already ending answers `NotFound`, which the arm ignores, so a retry does not re-drive the kill; the `KilledNotReaped` interval keeps the scope and the entry while `stop` returns `Ok`; and the arm releases its supervision claim on its row-error returns.

## Decision

**`WorkloadLifecycle` owes the destruction of every non-terminal allocation that has a standing stop intent, in every intent and phase. The stop arm records the intent, destroys, re-drives the kill every pass and writes no row. The terminal row is written when the destruction is observed.**

1. The planner emits `StopAllocation` for every allocation whose row is `Running` and for which a standing intent exists, before `start_decision` and before every start gate, in every intent and phase, as it emits `EndLaunch` for `Pending`. The emission is paced by `cleanup_emissions` (ADR-0433), keyed by allocation. No successor is minted over a non-terminal allocation (as at HEAD).
2. The arm, in order: read the row (terminal or absent: re-run the idempotent cleanup only); record or read the standing intent (an error returns before anything is destroyed); re-read the row (terminal: clear the intent and run the idempotent cleanup only, ADR-0445); the destroying effects; for a VM allocation `kill_scope` every pass, whatever `Driver::stop` answered; an error returns. The arm writes no row, calls neither `on_alloc_terminal` nor `release_supervision` for the execution it stopped, and releases no claim on an error return.
3. The row ends when the destruction is observed: the observer on the stop's exit event (ADR-0439), the reclamation executor after its confirmed `kill_scope` (ADR-0442), or the lost-execution case. The supervision claim stays held from the stop until the observer releases it after its write, so reclamation never preempts a stopper in process. A stop over an execution that is already destroyed finds nothing to destroy and writes no row; the reclamation executor is the one writer of that row, `Failed` / `ExecutionLost` with the intent alongside (ADR-0442), and the arm's later emission over the ended row is the idempotent cleanup only.
4. Backend membership leaves at the intent: `ServiceLifecycle` excludes an allocation with a standing intent from the backend row and plans no probe kill over it. Capacity is reserved and the SVID is held until the terminal row, because the row stays `Running` until then.
5. The retry of a failed destruction is level-driven and idempotent: the allocation stays owed while its row is non-terminal and its intent stands, and the pacing delays an emission and never decides that an effect is in place. There is no act-once marker and no give-up.

## Alternatives considered

The requirement is that a recorded stop is completed under every failure and every process death, the row ends only after the destruction is observed, and no mechanism strands an allocation (R1, R3).

- **The arm writes the end after its cleanup (HEAD).** Violates the one writer of ADR-0439 and R1 for a crash during the stop.
- **A new `Draining` row owed by `WorkloadLifecycle` (the earlier D15).** Violates the layering and costs ten reader changes; the owed completion is the same planner rule keyed on the intent instead.
- **`ServiceLifecycle` completes its own probe kills.** Violates single authority after the intent is recorded: the recorded kill's owner must not depend on a probe verdict that may have recovered.
- **Trust `Driver::stop`'s answer as destruction.** Violates the observed-destruction rule: `NotFound` carries no information about the VMM, and `KilledNotReaped` returns `Ok`.
- **A bounded retry that gives up.** Violates: giving up leaves a destroyed-or-not execution with a standing intent and no ender; the bound is a scope limitation (§ Scope limitations item 9).

The chosen option has one stated violation: with no give-up, a stop whose VMM cannot be reaped holds its allocation's resources and leaves its workload unreplaceable and undeletable for as long as the VMM lives, with no operator-visible signal (feature delta § Scope limitations item 9, proposed, not filed); the bounded alternative has the violation above. Build cost, stated and not weighed: one planner case in four emission sites, the arm's reordering, a read of the standing intent in two reconcilers' hydration through the read-only port (ADR-0440), the `kill_scope` re-drive.

## Consequences

Positive: a stop is completed after a failed cleanup, a failed write and a process death; the stopped allocation ends once, with the observed facts and the stopper's cause; reclamation and the observer cannot preempt one another.

Negative: the arm no longer returns with the row ended, so a stop is observed complete one evaluation or one observer event later; a stop whose VMM cannot be reaped stays owed at the 60 s steady state of the pacing with the row `Running` and no give-up (§ Scope limitations item 9, proposed, not filed).

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4e, Gate G-6); ADR-0266, ADR-0433, ADR-0438, ADR-0439, ADR-0440, ADR-0442; `vendors/linux/kernel/cgroup/cgroup.c:6168-6169 @ v7.0` (`rmdir` of a populated cgroup returns `EBUSY`).
