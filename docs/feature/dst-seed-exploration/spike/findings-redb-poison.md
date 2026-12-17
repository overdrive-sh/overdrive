# Findings — redb poison and reopen recovery

**Verdict: in-process retry on one redb `Database` cannot heal; dropping and reopening the database heals with committed data intact.** Metal run `0cfae28795b553b337b6a543`, `substrate=native`, kernel `7.0.0-48-generic`, rustc 1.95.0, redb 2.6.3. Probe: `spike-scratch/dst-redb-poison-recovery/` — a failing `StorageBackend` wrapping redb's own `FileBackend` (real `flock`), via `Builder::create_with_backend`; the k-th matching operation fails once, then storage is healthy. Fault kinds: write, sync_data, partial write, set_len, read.

## Results

```
SUMMARY total=52 triggered=13 same_db_write_PreviousIo=13/13 same_db_read ok=13 PreviousIo=0 other=0
  reopen_ok=13/13 repair_callback_fired=13/13 committed_all_intact=13/13 failed_txn absent=11 present_whole=2 TORN=0 next_append_ok_and_clean_reopen=13/13
Q1b (read failure, cache off):
  read with injected EIO: begin_read: Storage(Io(... "injected EIO"))
  same-db read after storage healthy: Err(begin_read: Storage(PreviousIo))
  same-db write after storage healthy: begin_write: Storage(PreviousIo)
  reopen: 300 rows, all equal=true repair_cb=0 open_time=1.11ms ; write after reopen: true
```

- Poison is sticky: after one backend I/O error every later `begin_write` returns `PreviousIo` although storage is healthy (13/13). A failed read poisons too. Cached reads after a write-side failure still succeed (no backend I/O) — not evidence of health.
- Reopen heals: 13/13 reopened, all committed entries intact, no torn transaction, next append OK, clean second reopen.
- **`commit` returning `Err` does not mean "not durable"**: in 2/13 (a sync failure, a torn partial write) the failed transaction was fully present after reopen. Retry after reopen must be idempotent (identical entry already present = success).

Reopen cost (repair after a poisoned drop is a full scan, ~0.8 ms/MiB):
```
entries=  10000 file=  16.6MiB  reopen_after_clean_drop=497µs  reopen_after_poison=10.35ms
entries= 100000 file= 129.0MiB  reopen_after_clean_drop=625µs  reopen_after_poison=109.36ms
entries= 400000 file= 514.5MiB  reopen_after_clean_drop=595µs  reopen_after_poison=422.01ms
```

Exclusivity:
```
(a) second open while first Database alive:                   DatabaseAlreadyOpen
(b) reopen after drop(db) but a ReadTransaction still alive:  DatabaseAlreadyOpen
(c) reopen after the ReadTransaction is dropped:              OK
(d) drop(Database) while a WriteTransaction is outstanding:   BLOCKS (Drop waits for the write lock)
(e) reopen while an Arc<Database> clone is alive:             DatabaseAlreadyOpen
```

## redb 2.6.3 source (`~/.cargo/registry/src/*/redb-2.6.3/src/`)

- Poison flag `CheckedBackend { io_failed: AtomicBool }` — `tree_store/page_store/cached_file.rs:110-133`; `check_failure` → `PreviousIo` (`:129-135`); every backend call sets it on `Err` (`:140-179`); nothing clears it.
- `begin_write` checks early (`db.rs:1027`); `begin_read` (`db.rs:1043-1048`) does not. redb's own test: `db.rs:1424-1433`.
- Repair on reopen: `Database::drop` (`db.rs:1067-1078`) cannot commit allocator state on a poisoned db; next open sees `recovery_required` (`page_manager.rs:350`, `:379`) and repairs (`db.rs:897-905`).
- File lock: `flock(LOCK_EX|LOCK_NB)` → `DatabaseAlreadyOpen` (`file_backend/unix.rs:34-45`), released in `Drop` (`:90-95`); held while any transaction or `Arc<Database>` clone lives.
- No API clears the failure (`set_failure` private; `set_irrecoverable_io_error` only from `upgrade_to_v3`, `page_manager.rs:304`). Reopen is the only recovery.

## Error classification

| Variant | Class | Reopen heals |
|---|---|---|
| `StorageError::Io` (backend call) | disk fault, poisons | yes, if the disk heals |
| `StorageError::PreviousIo` | poisoned handle | yes |
| `StorageError::Corrupted` | deterministic | no |
| `StorageError::ValueTooLarge` | deterministic (caller bug) | no |
| `StorageError::LockPoisoned` | after a panic elsewhere | treat as fail-stop |
| `TableTypeMismatch`, `TypeDefinitionChanged`, `TableIsMultimap`, `TableIsNotMultimap`, `TableExists`, `TableAlreadyOpen` | deterministic | no |
| `TableDoesNotExist` | state (no entries yet), not a fault | n/a |
| `ReadTransactionStillInUse` | programming error | no |
| `DatabaseAlreadyOpen` | own handles still alive | after dropping every handle |
| `UpgradeRequired`, `RepairAborted` | deterministic | no |
| non-redb file on open | deterministic, but surfaces as `StorageError::Io(InvalidData)` (`page_manager.rs:161,166`) | no |

Adapter hazards in `crates/overdrive-control-plane/src/journal/redb.rs`: every redb error maps to `JournalStoreError::Io` (~:280-294), and the u32 entry-count overflow (~:131) is raised as `Io` though deterministic. An 8000-byte mid-file corruption opened and scanned without error: redb checks structure, not page contents, so real corruption is not reliably surfaced as `Corrupted`.

## Design implication

- Retry in place must reopen the database: on `Io`/`PreviousIo` the adapter drops its `Database` (no transaction or clone may outlive it; never drop with a write transaction open) and opens a fresh one; a failed reopen is itself `Io` and the retry continues.
- Re-drive after reopen reads the last durable step first; an identical entry already present is success.
- Classify before retrying: `Io`/`PreviousIo` retry via reopen; deterministic variants (incl. `InvalidData` on open and the u32 overflow) are terminal.
- Alternative: fail-stop the process on the first `Io`; the next boot's open performs the same repair, but every unrelated workflow and reconciler in the process restarts.

## Limits

13/52 seeds triggered a fault (write 6, sync 1, partial write 6); `set_len` never triggered; no power loss simulated ("present or absent, never torn" rests on redb's two-slot commit); faults were one-shot — a persistent fault makes every reopen fail, which the retry loop's backoff absorbs. Spike evidence only.
