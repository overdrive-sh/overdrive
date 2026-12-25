# ADR-0407 — A retried journal append is idempotent: after a retryable failure the engine reloads the journal and compares its length with the entries it has written

## Status

Accepted. User ruling 2026-12-18, "redb recovery" (a failed commit may have landed, so the retry is idempotent); the length-based form is a design-review fix inside that ruling (2026-12-18, `design/wave-decisions.md`). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Journal port contract and redb recovery". Model: `specs/quint/workflow-terminal/` (hazard `wt-hazard-retry-not-idempotent`). Evidence: `docs/feature/dst-seed-exploration/spike/findings-redb-poison.md`. Composes with ADR-0404 (the retry), ADR-0405 (the claim), ADR-0406 (the adapter).

## Context

ADR-0404 retries a failed append in place. A failed append is not proof that the entry is absent: redb can report a failed commit that was in fact durable (spike). A blind retry would write a second copy of an entry, including a second `Terminal` (ADR-0403), which the journal store does not deduplicate.

## Decision

The engine holds one count `p` of the entries in the instance's journal: the length it loaded plus every append it or `ctx` made for the instance, of any kind (an op result, `RetryAttempted`, a notification, the `Terminal`). It is not the `ctx` command cursor. After a retryable append error and before each re-attempt, the engine reloads the journal (the reload retries the same way) and compares its length with `p`:

- length `p`: the entry is absent; append again.
- length `p + 1`: the earlier attempt committed; treat it as success and write nothing.
- any other length: the retry ends as a deterministic `JournalStoreError::Unusable` with the `workflow.journal.retry_failed` event. The instance's claim makes the engine the sole writer of its journal (ADR-0405), so no concurrent writer produces such a length; it is reachable only when the journal file is replaced or lost. The length is persisted state and is never a panic.

The first attempt of an append does not reload.

## Alternatives considered

- **Blind retry.** Rejected: appends a second entry when the failed commit landed (hazard `wt-hazard-retry-not-idempotent`).
- **Compare the entry at step `p` for equality with the entry being written.** Rejected: with a sole writer the length already tells whether the append landed, and equality needs decoded-entry comparison on every retry for no additional safety.
- **A conditional append on the port** (append only if the journal holds exactly `p` entries). Independently reversible and would make the check atomic with the write, but it changes the `JournalStore` signature on both adapters to defend a race the claim already makes unreachable. Rejected; it is the alternative to adopt if a second writer of an instance's journal ever exists.

## Consequences

- A retried attempt costs one journal load, on a path that already waits at least one second between attempts.
- The engine and the cursor share one entry count per instance; the exact form is the crafter's.
- Residual: correctness rests on the claim. A second writer of the same journal ends the retry as `Unusable`. `RedbJournalStore::open` creates the file only on the first open (mode 0600); a reopen after an `Io` failure does not create, so a vanished file is a retryable `Io` (NotFound), not a fresh empty journal.
- No persisted or wire format changes.
