# ADR-0406 — The redb journal adapter recovers from a failed storage call by dropping its database and reopening it lazily

## Status

Accepted. User ruling 2026-12-18, "redb recovery", option (a); lazy-reopen form is a design-review fix inside that ruling (2026-12-18, `design/wave-decisions.md`). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Journal port contract and redb recovery". Evidence: `docs/feature/dst-seed-exploration/spike/findings-redb-poison.md`. Composes with ADR-0404 (the engine retries a retryable journal failure in place), ADR-0407 (the retry is idempotent) and ADR-0066 (the journal's redb layout).

## Context

ADR-0404 has the engine call the journal again after a retryable failure, for as long as the fault lasts. That only works if the adapter can succeed on a later call once the disk heals. The spike shows that on one redb `Database` it cannot: after one backend I/O error every later write returns a poisoned-handle error although storage is healthy again, and a failed read poisons it too. No API clears the flag. Dropping the `Database` and opening a fresh one heals it with every committed entry intact, and the next open repairs the file. A reopen is refused while any handle, transaction or `Arc<Database>` clone of the old database is alive, and dropping a `Database` blocks while a write transaction is open.

## Decision

`RedbJournalStore` owns its `Database` exclusively. When a storage call fails with an I/O error or a poisoned-handle error, the adapter drops its `Database` (the guarded slot becomes empty) and returns the error as retryable. Every call first opens the database when the slot is empty; a failed open is another retryable error. The engine's backoff (ADR-0404) is the only retry, and a call is never re-run inside the adapter. Errors that reopening cannot change are classified deterministic and never retried; the classification is a rule pinned in the feature-delta.

The adapter has no handle shared with another store: the journal has its own file, and no `Arc<Database>` leaves the adapter. The guard, the ordering of drop and open, the classification and the construction surface are pinned in the feature-delta.

## Alternatives considered

- **Retry on the same `Database`.** Rejected: poison is sticky, so every retry fails for ever (spike).
- **Fail-stop the process on the first I/O error.** Rejected: the next boot performs the same repair, but every unrelated workflow and reconciler in the process restarts for a fault one store can recover from.
- **Open a second `Database` before dropping the old one.** Rejected: the file lock refuses it.
- **Drop and reopen eagerly inside the failing call.** Rejected: it needs the same drop plus a second failure path in one call (a failed reopen returning a different error than the one being reported), a bound on reopens per call, and it attempts a reopen against a disk that has just failed. Lazy reopen has one rule, drop on failure and open when empty, and a failed open is just another failed attempt. The poisoned handle is gone as soon as the call fails, so none is alive between calls.

## Consequences

- The adapter serialises every append, load and open behind one guard, so loads no longer run concurrently with appends. Loads happen on `start` and re-drive only, and redb already serialises writers.
- The repair a poisoned drop forces is paid by the first call after the failure, inside the engine's backoff. While a repair runs, other callers of the same store wait on the guard inside blocking-pool threads; the journal is small and only that store's callers wait.
- `RedbJournalStore::new(Arc<Database>)` goes away; callers construct the store from the journal's path. This is a single-cut change with no migration.
- The reopen heals only if the disk heals. A persistently failing disk is a failed node (ADR-0403).
- Residual: real corruption is not reliably surfaced by redb as a corruption error (it checks structure, not page contents), so a deterministic classification is claimed only for what redb reports.
- No persisted or wire format changes.
