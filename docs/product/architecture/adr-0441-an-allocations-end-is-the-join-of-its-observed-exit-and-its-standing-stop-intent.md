# ADR-0441: An allocation's end is the join of its observed exit and its standing stop intent

## Status

**Proposed** (decision D15 of `restart-history-across-replacement`, awaiting the user's ruling). The interface contract, the join table, gate and failure projection are in the feature delta (§ 3.4c, Gate G-5). It defines what the row and the termination record of ADR-0427 carry when an execution ends under a recorded stop.

## Context

ADR-0439 records every exit as observed; ADR-0440 records the stop intent beside it. The row and the record are one fact per allocation (ADR-0427), and the readers that exist read the row's `state`, `reason` and `terminal` claim: the restart budget, the operator-stop veto, the Job natural-exit rules, the stream verdicts. A stopped execution's row has to keep the shape those readers expect, and a crash that lands during a stop has to stay a crash.

The exit facts a VM stop produces are fixed by the guest agent: on `SHUTDOWN` it sends SIGTERM to the workload's process group and, after a 5 s grace, SIGKILL; it reports the workload's own exit code, `128 + signal` for a death by signal, or `0` for a clean exit. A workload that dies of the stop's SIGTERM reports `143`; one killed after the grace reports `137`; a VMM killed with no guest report ends with a SIGKILL signal. The same statuses are what an unrelated SIGTERM or SIGKILL death would report; systemd draws the same line by signal class, and Kubernetes keeps the `DisruptionTarget` cause beside a `Failed` phase.

## Decision

**The end of an allocation is a pure function of the observed end (an exit, a kill the platform confirmed, or a vanished execution) and the standing stop intent. An intent explains an exit only when the exit's facts are the stop's own; any other exit is a crash that happened during the stop. The row and the record carry the standing intent alongside the observed end.**

1. With no standing intent the observed exit is classified as at HEAD (`Terminated` / `Stopped { by: Process }` for a clean exit, `Failed` for a crash, with the OOM, exit code, signal and stderr-tail reasons).
2. With a standing intent, an exit is explained by it when it is a clean exit, an exit status of `128 + SIGTERM` or `128 + SIGKILL`, or a VMM killed by SIGTERM or SIGKILL with no guest report and no OOM facts. The row then carries the end the stopper intended, exactly as the stop arm writes it at HEAD: `Terminated` with the intent's reason and terminal claim for a stop, `Failed` with the intent's reason and detail for a fail-closed end. Readers see the row they read today.
3. With a standing intent, any other exit (another status, another signal, OOM facts) is not explained: the row is `Failed` with the observed crash classification and no terminal claim; the crash stays visible.
4. A kill the platform's reclamation confirmed over an occupied scope is explained by the standing intent; an execution whose scope holds no live task is `Failed` / `ExecutionLost` (ADR-0442).
5. Whatever the observed end, the row and the termination record carry the standing intent (`stop_intent`) beside it, so `describe` shows "crashed while being stopped by X" or "stopped by X". The record copies the row (ADR-0427), with the intent's strings capped by the record constructor.
6. The restart budget charges what the row says: an explained stop as the stopper's cause is charged today; a crash during a stop is a `Failed` row, charged like any crash. The planner honours the workload's own stop intent over any row.

## Alternatives considered

The requirement is that a stopped allocation carries its stopper's cause (R1) and that a crash is never reclassified as a stop (R1), with the readers of the row unchanged.

- **Any exit under a standing intent is the stop.** Violates R1: a crash that lands during a stop is hidden (the earlier exposure of ADR-0439, now removed).
- **Classify by exit facts alone and attach no intent.** Violates R1: every stop of a workload that dies of SIGTERM is recorded as a crash and charged, and the stopper's cause is lost.
- **Two records per allocation (an exit and a stop).** Violates ADR-0427's one record per ended allocation.
- **A driver-set flag on the exit.** Violates ADR-0439: it is a claim, not an observed fact.

The chosen option violates none. Residual, stated: a workload that crashes with exactly status `143` or `137` during a stop, or is killed by the guest kernel's OOM killer during it, is indistinguishable from the stop's own signal and is recorded as the stop; it is bounded to an execution already being destroyed and charges what the stop charges. Build cost, stated and not weighed: one pure function with a table, two appended fields (`stop_intent` on the row and the record, in place per the greenfield ruling), one appended `TransitionReason`.

## Consequences

Positive: the stopper's cause is on the row and the record whichever path writes it; a crash during a stop is a crash with the intent alongside; the readers of `state`, `reason` and `terminal` keep their rules.

Negative: the row, the record and the wire gain one field; the budget consequence of a crash during a probe kill or a replacement stop is a charged `Failed` where an explained stop is not; the residual above.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4c, Gate G-5); ADR-0427, ADR-0432, ADR-0439, ADR-0440, ADR-0442; `crates/overdrive-init/src/main.rs` (`begin_group_termination`, `exit_status_to_wire`).
