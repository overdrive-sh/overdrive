# ADR-0428: A restart is counted when an allocation that ran is replaced

## Status

**Proposed 2026-12-29, awaiting user approval** (decision D2 of `restart-history-across-replacement`). On approval it amends ADR-0078 D1's `restart_count` postcondition (ADR-0078 is implemented; the amendment is recorded there with a date).

## Context

ADR-0078 incremented `restart_count` when a terminal row was superseded by a `Running` row at the same key. With fresh ids (ADR-0105) there is no such supersession, so the increment point must move. The choice decides what the operator's `Restarts` number means: which causes count, and whether a replacement that never ran counts. Three things bound it. ADR-0078 ruled that a crash is a crash and that the occurrence must stay observable; ADR-0078's reclamation amendment says reclamation must count. The reconciler's restart budget (`WorkloadLifecycleView.restart_counts`, ADR-0087) is a different quantity: attempts charged against a ceiling, exempt for operator restart and platform reclamation, and never read from the row. Totals under ADR-0078's same-key rule were: one count per recovery to `Running`, none for a driver-rejected attempt.

## Decision

**A restart is counted once, on the first row of the replacement of an allocation that ran.** "Ran" is the replaced row's own `started_at` being present (it reached `Running`). Every cause of replacement counts: crash, liveness or startup-probe kill, platform reclamation and operator `workload restart`. A replacement of an allocation that never ran (driver-rejected start, provision failure, launch abandoned at boot) does not count again. A fresh placement (`StartAllocation`) has no predecessor and starts at zero, so a new incarnation after a delete, and a fresh start after an operator stop, begin at zero.

## Alternatives considered

- **Count every replacement allocation created.** Rejected: a workload whose launch is rejected five times shows five restarts when none ran, and a control-plane crash that abandons a launch adds a restart. It also differs from ADR-0078's totals for the same history.
- **Count only when the replacement reaches `Running`.** Rejected: needs a pending-increment marker or a rewrite of the `Pending` row, which is new state for the same totals the chosen rule gives from the predecessor row alone.
- **Exclude operator restart and platform reclamation (mirror the budget's exemptions).** Rejected: both are restarts that happened, and excluding them makes `Restarts` under-report occurrences, which is the failure ADR-0078 exists to prevent. The distinction between budget-charged and other restarts stays in the reconciler's View, and ADR-0078 D3 already records that the two quantities diverge.
- **Carry history across a fresh placement.** Rejected: no predecessor link exists to read from, and a new incarnation after delete is a new workload.

## Consequences

Positive: one rule, computed from one already-read row, with no new state; totals match ADR-0078's same-key totals except for the one case named below.

Negative: `Restarts` can exceed the reconciler's budget attempts (operator restarts, reclamations) and can be lower than the number of launch attempts (rejected launches). A failed first launch followed by a successful retry shows `Restarts 0` with a `last terminated:` block naming the rejection; ADR-0078's same-key rule would have shown 1 there. The count on a successor is visible while the successor is still `Pending`.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md`; ADR-0078, ADR-0081, ADR-0087, ADR-0105, ADR-0427.
