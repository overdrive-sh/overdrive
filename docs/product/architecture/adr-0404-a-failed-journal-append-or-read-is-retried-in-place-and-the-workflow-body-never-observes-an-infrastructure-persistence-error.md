# ADR-0404 — A failed journal append or read is retried in place; the workflow body never observes an infrastructure persistence error

## Status

Accepted. User rulings: T1, 2026-12-17 (a failed `Terminal` append is retried in place with capped backoff, never given up); T2, 2026-12-17 (a failed append of a step result is retried the same way, and the body never sees an infrastructure persistence error); R-READ, 2026-12-18 (the same for a failed journal reload on re-drive); R-API, 2026-12-18 (the public surface the retry needs is approved). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Workflow terminal publication". Ruling 2026-12-18 (redb recovery): the retry is idempotent after a failure that may have committed (ADR-0407), and the adapter heals by dropping and lazily reopening its database (ADR-0406). Model: `specs/quint/workflow-terminal/` (hazard `wt-hazard-infra-terminal`). Amends ADR-0065 (see its Amendment 2026-12); composes with ADR-0403 and ADR-0066 § 4.

## Context

A `ctx` await-op appends its result to the journal before it returns. When the append fails, the op returns an error that the ctx boundary projects to `TerminalError::explicit` (ADR-0065 amendment 2026-06-07, point 4), so the body's `?` ends the workflow as `Failed { Explicit }`. A failed `RetryAttempted` append and a failed journal reload on re-drive end the instance the same way.

A transient fault of the node's own disk therefore becomes a permanent business outcome. A re-drive of the same journal after the disk heals would decide differently, and under ADR-0403 the first status that reaches the journal is final. An instance whose body would have succeeded is reported failed forever because the disk was briefly unwritable. The body cannot repair the fault, and a terminal that depends on the disk's health is not a property of the workflow.

## Decision

An infrastructure failure of an instance's journal is retried in place, holding the instance's claim, and is never surfaced to the body. This covers every journal append the engine or `ctx` makes for the instance, including the `Terminal`, and the journal reload a re-drive performs.

- **One mechanism.** Capped exponential backoff with jitter on the injected `Clock`, no attempt limit and no deadline, a rate-limited error event naming what to check, and a cooperative stop when the engine requests shutdown. The parameters are pinned in the feature-delta. The jitter draws from an entropy stream separate from the one the workflow body sees, so fault-dependent retry counts never change body-visible randomness.
- **Only deterministic never-succeed errors end the instance as a terminal.** The journal adapter distinguishes retryable infrastructure errors from errors that can never succeed on retry; only the latter are terminal. The classification is pinned at the port contract in the feature-delta.
- **The body sees a slow await.** The parked op or drive looks to the body like a slow await. No `TerminalErrorKind` variant is added. The time spent waiting in the retry is not counted against a step's `max_duration`, within one process lifetime; across a restart during an outage the pre-crash wait counts (residual: the subtraction is held in memory, and the persisted retry window is not changed by this decision).
- **Shutdown.** On engine shutdown the instance ends at the retry's sleep boundary with no terminal, no row and no journal change made by the shutdown; the next process re-drives it from the journal as for any crashed instance. The public surface this needs is pinned in the feature-delta (R-API).
- **A retry is idempotent** (ADR-0407): a failed append may have committed, so the retry reloads and compares lengths before it re-attempts. How the journal adapter makes a later call succeed after a failed storage call is ADR-0406.
- **Excluded: the `Started` append in `start`.** It runs on the caller's task before any task exists: a failure returns the error to the caller and releases the claim, and the reconciler's resync pass re-issues `StartWorkflow`.

## Alternatives considered

- **Project the append failure to a terminal (the current behaviour).** Rejected: the terminal then depends on the disk's health.
- **Release the claim and let the reconciler re-drive.** Rejected for the reason in ADR-0403: each re-drive repeats the external effect of every step whose result did not reach the journal.
- **Give the body a retryable infrastructure error to handle.** Rejected: the body cannot repair the journal, and ADR-0065 invariant 1 keeps retryable failures off the body's return type.
- **Retry a bounded number of times, then project to a terminal.** Rejected: it keeps the defect for faults longer than the bound.

## Consequences

- ADR-0065 amendment 2026-06-07 point 4 no longer projects an infrastructure journal failure; it projects only deterministic never-succeed errors.
- While an append or read fails, an instance reads as running and holds its claim; the fault surfaces as a rate-limited error event. A persistently failing disk is a failed node.
- The reload retry is not a re-drive: it consumes none of the ADR-0065 § 4 retry budget, and its wait is excluded from `max_duration`.
- `join_all` does not return while an instance waits in a retry, and it holds the engine's task-set mutex across its joins; tests and oracles do not await it while a fault is injected and settle through the paused runtime instead.
- The `JournalStore` contract no longer promises that a failed append is unobservable: ADR-0066 § 4 promised it, and the port contract (feature-delta) now says a failed append leaves no partial entry and may have committed (ADR-0407 makes the retry safe).
- No persisted or wire format changes.
