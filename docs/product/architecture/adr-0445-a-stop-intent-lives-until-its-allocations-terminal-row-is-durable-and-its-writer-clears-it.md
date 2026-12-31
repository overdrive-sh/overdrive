# ADR-0445: A stop intent lives until its allocation's terminal row is durable, and the writer of that row clears it

## Status

**Accepted 2026-12-31** (decision D19 of `restart-history-across-replacement`; the user's ruling R16 of 2026-12-31). The contract, the orphan sweep and the gate are in the feature delta (§ 3.4d, Gate G-6, V-18). It sets the lifetime of the key ADR-0440 records.

## Context

The stop intent is read by the join, by the owed completion of a stop, by the backend row and by the reclamation cause, and every one of those acts on a non-terminal allocation. The row and the termination record copy the intent when the end is written (ADR-0441), so the key has no reader once the row is durable. It lives under `workloads/<id>/`, whose whole-prefix scans copy every key and value in full: four per 30 s resync pass, plus the boot walks.

Kubernetes clears a cause when it no longer applies (KEP-3329). Kept until the workload is deleted, one key per destroyed allocation accumulates with the allocation rows (a crash loop of probe kills, or every ended launch, adds one), every scan copies it, and its removal waits on terminal-alloc-retirement (GH #320), whose scope is the terminal `alloc_status` and probe-result rows and the `ServiceLifecycleView` maps, not this key.

## Decision

**A stop intent is cleared by the writer of its allocation's first terminal row, after that row is durable. Boot and the workload's completion sweep any key a failed clear or a crash left.**

1. The writers are the exit observer, the reclamation executor, `EndLaunch` and boot's `close_lost_launches`; the `StopAllocation` arm clears a key it inserted when its re-read after the commit finds the row terminal. A writer whose row write is exhausted does not clear.
2. The clear is one idempotent delete. Its failure is logged and never fails the writer or the end. The row is written first and the clear follows, so a crash between them leaves a key over a terminal row that no reader consults.
3. At boot, before the node serves and after the reclamation drive, a sweep deletes every key whose allocation's row is terminal or absent; a key over a non-terminal row is an owed intent and stays. It is non-fatal. The completion of a workload removes every key under the workload structurally.
4. The key stays under `workloads/<id>/`: live keys are at most one per non-terminal allocation, so the scans copy at most one extra key per active stop.

## Alternatives considered

The requirement is that storage does not grow with crash loops (R5), that the intent is available to every reader while it can matter, and that no mechanism strands an allocation.

- **Keep the key until the workload is deleted.** Violates R5: one key per destroyed allocation, copied by every scan, reclaimed only with the workload.
- **A separate key prefix outside `workloads/`, kept until deletion.** Violates R5 for the same growth; only the scan copying is avoided.
- **Clearing with a separate prefix as well.** Adds a prefix literal guard, a classifier, a completion range delete and a sweep scan to save at most one key per active stop per scan, which defends no failure the clearing leaves.
- **Clear when the decider's condition lapses.** Not atomic with the first destroying effect without a commit state in the value; withdrawal before the commit is ADR-0446, not a lifetime rule. Every clear of this ADR is an unconditional delete after the row is durable.

The chosen option has one exposure that every option has, because the intent store and the observation store are two files that cannot commit atomically: a failed clear or a crash between the row write and the clear leaves one key over a terminal row, at most about 4.4 KiB, read by no one, removed by the next boot or completion. Build cost, stated and not weighed: one delete per stopped allocation after its row, one clear call in five writers, one boot sweep and one key classifier.

## Consequences

Positive: intent storage is bounded by the allocations in play; the scans copy no per-allocation growth; terminal-alloc-retirement owes no hand-off for the intent.

Negative: one more intent-store commit per stopped allocation, after the row and off the stop's critical path (a benchmark is requested, feature delta § Budgets); a key may outlive its row until the next boot or completion.

Links: `docs/feature/restart-history-across-replacement/feature-delta.md` (§ 3.4d, Gate G-6, V-18); ADR-0427, ADR-0431, ADR-0440, ADR-0441; `.claude/rules/rust.md` (§ "A key prefix and its record classifier are ONE SSOT").
