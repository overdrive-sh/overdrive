# ADR-0428: A restart is counted when an allocation that ran is replaced

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D2 of `restart-history-across-replacement`). On approval it amends ADR-0078 D1's `restart_count` postcondition (ADR-0078 is implemented; the amendment is recorded there with a date).

## Context

ADR-0078 incremented `restart_count` when a terminal row was superseded by a `Running` row at the same key. With fresh ids (ADR-0105) there is no such supersession, so the increment point must move. The choice decides what the operator's `Restarts` number means: which causes count, and whether a replacement that never ran counts. Three things bound it. ADR-0078 ruled that a crash is a crash and that the occurrence must stay observable; ADR-0078's reclamation amendment says reclamation must count. The reconciler's restart budget (`WorkloadLifecycleView.restart_counts`, ADR-0087) is a different quantity: attempts charged against a ceiling, exempt for operator restart and platform reclamation, and never read from the row. Totals under ADR-0078's same-key rule were: one count per recovery to `Running`, none for a driver-rejected attempt.

## Decision

**A restart is counted once, on the first row of the replacement of an allocation that ran.** "Ran" is the replaced row's own `started_at` being present: the allocation reached `Running`, whether or not it later failed closed (mTLS install, guest activation) or crashed. Every cause of replacement counts: crash, liveness or startup-probe kill, platform reclamation and operator `workload restart`. A replacement of an allocation that never reached `Running` (driver-rejected start, provision failure, launch abandoned at boot, a `Pending` launch reclaimed) does not count. A fresh placement (`StartAllocation`) has no predecessor and starts at zero, so a new incarnation after a delete, and a fresh start after an operator stop, begin at zero.

This "ran" is not the reconciler's. The restart budget's count basis (`last_ran_alloc`, ADR-0355 RB-13) takes the newest row for which `is_launch_abandoned` is false, so a driver-rejected `Failed` row counts as having run: it consumed a launch attempt and is charged. For `Restarts` that same row did not run, because it never reached `Running`. The two predicates answer different questions (attempts charged against a ceiling; occurrences of a running allocation being replaced) and stay separate; `Restarts` can therefore be lower than the budget's attempts and higher than them (operator restart and reclamation are exempt from the budget).

## Alternatives considered

- **Count every replacement allocation created.** Rejected: a workload whose launch is rejected five times shows five restarts when none ran, and a control-plane crash that abandons a launch adds a restart. It also differs from ADR-0078's totals for the same history.
- **Count only when the replacement reaches `Running`.** Rejected: needs a pending-increment marker or a rewrite of the `Pending` row, which is new state for the same totals the chosen rule gives from the predecessor row alone.
- **Exclude operator restart and platform reclamation (mirror the budget's exemptions).** Rejected: both are restarts that happened, and excluding them makes `Restarts` under-report occurrences, which is the failure ADR-0078 exists to prevent. The distinction between budget-charged and other restarts stays in the reconciler's View, and ADR-0078 D3 already records that the two quantities diverge.
- **Carry history across a fresh placement.** Rejected: no predecessor link exists to read from, and a new incarnation after delete is a new workload.
- **Use the reconciler's count basis as "ran".** Rejected: it counts a rejected launch as ran, which brings back the over-count of the first alternative.

## Consequences

Positive: one rule, computed from one already-read row, with no new state; totals match ADR-0078's same-key totals except for the case named below.

Negative: `Restarts` can exceed the reconciler's budget attempts (operator restarts, reclamations) and can be lower than the number of launch attempts (rejected launches). This is a behaviour change from ADR-0078: a failed first launch followed by a successful retry shows `Restarts 0` and no `last terminated:` block (a replaced allocation that never ran passes its inherited history through, and here there is none), where ADR-0078's same-key rule showed `Restarts 1` and the rejection. ADR-0427 lists the alternative that keeps the rejection visible. "Ran" means the row reached `Running`, which precedes mTLS install and guest-network activation: a guest that exits before its command is released (`VmGuestExitedBeforeCommand`) writes its failed row with the `Running` row's `started_at` (`fail_closed_on_guest_network_activation`), so its replacement counts. A launch that never reaches `Running` is never counted, however often it exits; the restart budget governs that loop. The count on a successor is visible while the successor is still `Pending`, and the `alloc.restart.observed` event fires at that first row, so its message names a replaced allocation that had run rather than a recovery.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0078, ADR-0081, ADR-0087, ADR-0105, ADR-0355, ADR-0427.
