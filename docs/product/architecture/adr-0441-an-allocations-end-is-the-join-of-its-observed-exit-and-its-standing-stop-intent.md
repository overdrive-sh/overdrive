# ADR-0441: An allocation's end is the join of its observed exit and its standing stop intent

## Status

**Accepted 2026-12-31** (decision D15 of `restart-history-across-replacement`; the user's rulings R19 (option O3) and R23 of 2026-12-31). The interface contract, the explained-exit table, the join table, gate and failure projection are in the feature delta (§ 3.4c, Gate G-5). It defines what the row and the termination record of ADR-0427 carry when an execution ends under a recorded stop.

## Context

ADR-0439 records every exit as observed; ADR-0440 records the stop intent beside it; ADR-0444 reports, with each guest exit, how the workload ended and which stop signal had reached it. The row and the record are one fact per allocation (ADR-0427), and the readers that exist read the row's `state`, `reason` and `terminal` claim: the restart budget, the operator-stop veto, the Job natural-exit rules, the stream verdicts. A stopped execution's row has to keep the shape those readers expect, and a crash that lands during a stop has to stay a crash.

A status number cannot do this. The same statuses are what an unrelated SIGTERM or SIGKILL death reports: a workload that exits 143 on its own, a non-`exec` shell wrapper that reports 143 for its child's SIGTERM, a guest OOM kill (137) and the agent's own escalation (137) are indistinguishable by number. systemd draws the line by signal class and by whether the exit followed the stop (a daemon that dies of the SIGTERM the stop sent is a success; an exit code is a failure unless configured otherwise), and Kubernetes keeps the exit code and the cause beside a `Failed` phase.

## Decision

**The end of an allocation is a pure function of the observed end (an exit, a kill the platform confirmed, or a vanished execution) and the standing stop intent. An intent explains an exit only when the guest reports that the stop reached the workload before the exit and the exit is the stop's own; any other exit is a crash that happened during the stop, or an exit before the stop. The row and the record carry the standing intent and the observed exit alongside.**

1. With no standing intent the observed exit is classified as at HEAD (`Terminated` / `Stopped { by: Process }` for a clean exit, `Failed` for a crash, with the OOM, exit code, signal and stderr-tail reasons).
2. With a standing committed intent (ADR-0446), an exit is explained by it when the guest reported the stop signal delivered and the exit is not a death by a signal the stop did not send and not an OOM kill: the workload ended cleanly, ended by the stop's own signal (SIGTERM, or SIGKILL after the agent's escalation), or exited voluntarily with a nonzero code after the stop reached it; or when the guest sent no report and the VMM died of the host's own terminate with a clear OOM read. A `Recorded` intent is not a stop that reached the workload and explains nothing. The row then carries the end the stopper intended, exactly as the stop arm writes it at HEAD: `Terminated` with the intent's reason and terminal claim for a stop, `Failed` with the intent's reason and detail for a fail-closed end. Readers see the row they read today.
3. With a standing intent, an exit before the stop reached the workload is the exit's own end, classified as with no intent; a death by a signal the stop did not send, an OOM kill and an exit whose OOM observation is unreadable are crashes: the row is `Failed` with the observed classification and no terminal claim.
4. A voluntary nonzero exit after the stop reached the workload has the stop's class, and its code is on the row and the record (`observed_exit`): an application failure at shutdown is visible without being reclassified as a crash of the stop. A death by a signal the stop did not send is a crash (item 3).
5. A kill the platform's reclamation confirmed over an occupied scope is explained by the standing intent; an execution whose scope holds no live task is `Failed` / `ExecutionLost` (ADR-0442).
6. Whatever the observed end, the row and the termination record carry the standing intent and the observed exit beside it, so `describe` shows "stopped by X", "crashed while being stopped by X" or the exit code of a stopped workload. The record copies the row (ADR-0427), with the intent's strings capped by the record constructor.
7. The restart budget charges what the row says: an explained stop as the stopper's cause is charged today; a crash during a stop is a `Failed` row, charged like any crash. The planner honours the workload's own stop intent over any row.

## Alternatives considered

The requirement is that a stopped allocation carries its stopper's cause (R1) and that a crash is never reclassified as a stop (R1), with the readers of the row unchanged.

- **Any exit under a standing intent is the stop.** Violates R1: a crash that lands during a stop is hidden, and an exit is reclassified because a stop was requested.
- **Classify by status numbers (0, 143, 137).** Violates R1 in both directions: a nonzero exit in a SIGTERM handler is a crash at every stop of that workload, and a real crash that exits 143 or 137, or a guest OOM kill, is the stop.
- **A voluntary nonzero exit after delivery is a crash during the stop (systemd's rule: an exit code is a failure).** Violates R1 the other way, deterministically: a non-`exec` shell wrapper that relays the stop's SIGTERM as exit status 143, and every handler that exits nonzero on SIGTERM, would be recorded `Failed`, charged to the restart budget and shown without the stopper's claim at every stop of such a workload, contradicting evidence the guest reports (the stop reached the workload and the exit followed it).
- **Classify by exit facts alone and attach no intent.** Violates R1: every stop of a workload that dies of SIGTERM is recorded as a crash and charged, and the stopper's cause is lost.
- **Two records per allocation (an exit and a stop).** Violates ADR-0427's one record per ended allocation.
- **A driver-set flag on the exit.** Violates ADR-0439: it is a claim, not an observed fact.

The chosen option has exposures that every option has, because the evidence that would separate the cases is on no observable: an exit or SIGTERM from something other than the stop in the instant after the stop reached the workload is read as the stop's; a SIGKILL in the same supervision poll as the agent's escalation is read as the escalation; a wrapper process that reports its child's death as its own exit is a voluntary exit. An application failure at shutdown has the stop's class (its code is on the row); a spontaneous crash by voluntary exit in the instant after delivery is read as the stop, because the evidence that would separate it is on no observable. Build cost, stated and not weighed: one pure function with two tables, three appended fields (`stop_intent` and `observed_exit` on the row and the record, in place per the greenfield ruling), one appended `TransitionReason`.

## Consequences

Positive: the stopper's cause is on the row and the record whichever path writes it; a crash during a stop is a crash with the intent alongside; an exit before the stop reaches the workload is its own end; the readers of `state`, `reason` and `terminal` keep their rules; no status number appears in the join.

Negative: the row, the record and the wire gain two fields; the budget consequence of a crash during a probe kill or a replacement stop is a charged `Failed` where an explained stop is not; a crash row for a signal death reports the signal where it reported `128 + signal` as an exit code; the exposures above.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4c, Gate G-5); ADR-0427, ADR-0432, ADR-0439, ADR-0440, ADR-0442, ADR-0444; `crates/overdrive-init/src/main.rs` (`supervise_command`, `begin_group_termination`, `exit_status_to_wire`); `docs/research/orchestration/termination-attribution-and-stop-ownership-comprehensive-research.md` (S1 to S3).
