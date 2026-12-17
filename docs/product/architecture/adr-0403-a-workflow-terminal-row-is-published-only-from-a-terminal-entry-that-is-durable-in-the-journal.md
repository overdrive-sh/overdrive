# ADR-0403 — A workflow's terminal observation row is published only from a Terminal entry that is already durable in its journal

## Status

Accepted. User ruling 2026-12-11: "a reported workflow terminal outcome never changes" (option b). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Workflow terminal publication". Model: `specs/quint/workflow-terminal/` (hazard `wt-hazard-publish-before-append`). Amends ADR-0065 (see its Amendment 2026-12); composes with ADR-0064 § 5, ADR-0066 § 4, ADR-0404 (the retry) and ADR-0405 (the order inside `start`).

## Context

The engine decides an instance's `WorkflowStatus` in memory, appends it as the journal's `Terminal` entry, then writes the `WorkflowTerminal` observation row. A failed append is logged and the row is written anyway. The row index is process-local and the journal is the durable record. After a restart the row is gone and the journal holds no `Terminal`, so the lifecycle reconciler re-emits `StartWorkflow` and the engine re-drives the body. The re-drive can decide a different status and write it over the one an observer already saw. A reported terminal changes.

The failed-append state is produced by the node's own disk failing or filling under `workflow-journal.redb`, or by the process dying between the append and the row write. Both are Overdrive's own failures on the appliance. No workflow is registered in production today, so this is an engine contract that holds for the first workflow that ships.

## Decision

The engine writes an instance's `WorkflowTerminal` row only from a `Terminal` entry that is already durable in that instance's journal, and never re-drives an instance whose journal holds a `Terminal`; it republishes the journaled status.

An instance whose decided terminal cannot yet be appended stays live, holds its claim and publishes nothing; the append is retried as ADR-0404 decides.

## Alternatives considered

- **Keep the order; re-publish the row on re-drive.** Rejected: an observer still sees a terminal that the re-drive then replaces.
- **Release the claim on a failed append and let the reconciler re-drive.** Rejected: each re-drive re-runs every step whose result did not reach the journal, repeating its external effect on every resync pass while the disk fails, to reach a status already decided.
- **First-write-wins or a conditional write in the observation store** (DBOS `WHERE status = PENDING`, the Kubernetes terminal-condition guard). Rejected: the row is a process-local projection written only by the task holding the instance claim, which appends at most one `Terminal` (ADR-0405) and writes exactly the journaled status. No second writer with a different status exists, so the guard defends no reachable failure and duplicates the claim. It also cannot cross a restart (the index is process-local) and would keep the first row, which is the non-durable one. DBOS and Kubernetes need it because their status row is the durable record with several writers; here the journal is the record and the claim is the single writer.
- **Persist the row.** Rejected: the journal is the single durable record of an instance's progress (ADR-0066); a second durable terminal record is a second source of truth.

## Consequences

- While the `Terminal` cannot be appended the instance reads as running (live claim, no terminal row). A persistently failing disk is a failed node; this decision keeps the instance un-terminal and does not mask it.
- A terminal journaled under this ADR is immutable.
- No persisted or wire format changes. The terminal-then-remove claim ordering (ADR-0064 § 5) is unchanged.
