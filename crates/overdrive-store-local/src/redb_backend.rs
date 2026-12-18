//! redb-backed implementation of `IntentStore` for the single-node
//! `LocalIntentStore`.
//!
//! # Storage layout
//!
//! A single `entries: &[u8] -> &[u8]` table holds every key/value pair.
//! The stored row IS the caller-provided value — no inline framing, no
//! prefix, no transformation. `IntentStore::put(k, v)` followed by
//! `IntentStore::get(k)` returns `v` byte-for-byte.
//!
//! Secondary indexes are deliberately out of scope for Phase 1 —
//! reconcilers that need them will add them in Phase 2 alongside
//! `RaftStore`.
//!
//! # Watch: Phase 1 substitute
//!
//! Per the roadmap note for step 03-01, the current `watch` implementation
//! is a `tokio::sync::broadcast` channel behind a `parking_lot::Mutex`.
//! Every `put` and `delete` writes to redb first and, once the redb commit
//! succeeds, emits a `(key, value)` event onto the broadcast channel.
//! Subscribers receive only their matching prefix through a per-stream
//! filter.
//!
//! This is an **in-process** notification surface: it is correct for a
//! single-node `LocalIntentStore` (the `mode = "single"` deployment per the
//! whitepaper §4), where every reader of `IntentStore` lives in the same
//! process as the writer. **Phase 2 replaces this with a Raft-log-driven
//! change notification** once `RaftStore` lands — at that point,
//! subscribers on any node pick up changes through the replicated log
//! rather than through an in-process channel.
//!
//! Trade-offs of the Phase 1 substitute:
//!
//! * Subscribers that lag past the broadcast capacity miss events. The
//!   stream reports the gap as `IntentSubscriptionEvent::Lagged` with the
//!   nonzero count the channel reported (channel-wide: it may include
//!   events outside the subscriber's prefix), then resumes with the next
//!   committed change; the stream does not close. The Raft-driven replacement will recover via
//!   log catch-up.
//! * Events fire only after successful redb commit, so a subscriber
//!   never sees a phantom write that failed to persist.

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use async_trait::async_trait;
use bytes::Bytes;
use futures::Stream;
use overdrive_core::aggregate::IntentKey;
use overdrive_core::traits::intent_store::{
    IntentStore, IntentStoreError, IntentSubscriptionEvent, PutOutcome, StateSnapshot, TxnOp,
    TxnOutcome,
};
use redb::{Database, ReadableTable, TableDefinition};
use tokio::sync::broadcast;
use tokio_stream::StreamExt as _;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;

use crate::blocking::Rejoin as _;
use crate::snapshot_frame;

/// Single redb table holding every key/value pair written by the store.
/// Secondary indexes are deliberately out of scope for Phase 1 — reconcilers
/// that need them will add them in Phase 2.
const ENTRIES_TABLE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("entries");

/// Capacity of the in-process change-notification broadcast channel.
/// Big enough to absorb a short-lived reader stall without dropping
/// events on a single-node workload; small enough that an infinite lag
/// in a subscriber doesn't balloon memory. Subscribers that lag past
/// this are told the channel-reported missed count via `Lagged` (it may
/// include events outside the subscriber's prefix) and keep receiving
/// subsequent events — the stream does not close on lag (see module docs).
const WATCH_CHANNEL_CAPACITY: usize = 1024;

/// The path an in-memory store names in diagnostics.
const IN_MEMORY_PATH: &str = "<in-memory>";

#[derive(Debug, Clone)]
struct WatchEvent {
    key: Bytes,
    /// `None` for a committed delete, `Some(bytes)` for a committed put
    /// (empty bytes are a legitimate value) — matching the
    /// `IntentStore::watch` trait docstring.
    value: Option<Bytes>,
}

/// Redb-backed `IntentStore`. Cheap to clone via `Arc`; safe to share
/// across tasks and threads.
pub struct LocalIntentStore {
    inner: Arc<Inner>,
}

struct Inner {
    /// `redb::Database` handles its own internal locking — `begin_read`
    /// and `begin_write` both take `&self`, and the crate is documented
    /// as safe to share across threads. No external mutex is required.
    db: Database,
    /// Retained for diagnostic events (`health.startup.refused`) that
    /// need to name the redb file in operator-facing messages.
    path: PathBuf,
    watch_tx: broadcast::Sender<WatchEvent>,
}

impl LocalIntentStore {
    /// Open (or create) a redb-backed `LocalIntentStore` at `path`.
    ///
    /// The parent directory is created if missing — mirrors
    /// `LocalObservationStore::open` so the boot path does not depend
    /// on caller ordering or sibling-store side effects to satisfy a
    /// "parent must exist" precondition. Initializes the single
    /// `entries` table so that the first read doesn't need to take a
    /// write transaction.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, IntentStoreError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(IntentStoreError::Io)?;
        }
        let db = Database::create(path).map_err(map_database_error)?;
        Self::from_database(db, path)
    }

    /// A `LocalIntentStore` over redb's `InMemoryBackend`. Same `entries` table, same
    /// boot-validation walk (over an empty table), same envelope codec, same `watch`, same
    /// `IntentStore` behaviour as [`Self::open`]; nothing is created on disk and the contents end
    /// with the value. The diagnostic path the store names in `health.startup.refused` is the
    /// literal `<in-memory>`.
    pub fn open_in_memory() -> Result<Self, IntentStoreError> {
        let db = Database::builder()
            .create_with_backend(redb::backends::InMemoryBackend::new())
            .map_err(map_database_error)?;
        Self::from_database(db, Path::new(IN_MEMORY_PATH))
    }

    /// Materialize the table, run the boot-validation walk and wire the change channel over an
    /// opened database. `path` is the name diagnostics give the store.
    fn from_database(db: Database, path: &Path) -> Result<Self, IntentStoreError> {
        // Materialize the table on open so the first read doesn't have
        // to open a write transaction to create it.
        {
            let write = db.begin_write().map_err(map_transaction_error)?;
            {
                let _ = write.open_table(ENTRIES_TABLE).map_err(map_table_error)?;
            }
            write.commit().map_err(map_commit_error)?;
        }

        // Intent envelope recovery walk per ADR-0048 § "Intent
        // persistence boundary" + ADR-0050 (single-cut migration to
        // `workloads/<id>` keying) + § 3 (refuse-to-start on
        // malformed/unknown envelopes). Iterate every key with the
        // `workloads/` prefix and attempt to decode via the typed
        // `WorkloadIntent::from_store_bytes` codec. The first decode
        // failure surfaces a structured `health.startup.refused`
        // event and aborts boot with `IntentStoreError::Envelope`.
        // Sub-keys — every `workloads/<id>/<subkey>` sibling (`/stop`,
        // `/kind`, `/generation`, …) — are skipped via the shared
        // `IntentKey::is_canonical_workload_record` predicate (the SSOT
        // for "which workload keys carry an aggregate body"); they carry
        // sentinel / scalar bytes, not aggregate envelope bytes. Sharing
        // the predicate rather than re-spelling a `/stop`+`/kind` suffix
        // list here is what keeps this walk from drifting behind a
        // newly-added sub-key — the ADR-0073 `/generation` key was
        // exactly such a drift.
        {
            let workload_prefix = IntentKey::workload_prefix();
            let read = db.begin_read().map_err(map_transaction_error)?;
            let table = read.open_table(ENTRIES_TABLE).map_err(map_table_error)?;
            let range = table.range::<&[u8]>(workload_prefix..).map_err(map_storage_error)?;
            for entry in range {
                let (key, value) = entry.map_err(map_storage_error)?;
                let key_bytes = key.value();
                if !key_bytes.starts_with(workload_prefix) {
                    break;
                }
                if !IntentKey::is_canonical_workload_record(key_bytes) {
                    continue;
                }
                let key_hex = hex::encode(key_bytes);
                overdrive_core::aggregate::WorkloadIntent::from_store_bytes(
                    value.value(),
                    path,
                    Some(&key_hex),
                )?;
            }
        }

        let (watch_tx, _) = broadcast::channel(WATCH_CHANNEL_CAPACITY);

        Ok(Self { inner: Arc::new(Inner { db, path: path.to_path_buf(), watch_tx }) })
    }

    fn emit(&self, key: Bytes, value: Option<Bytes>) {
        // `send` returns `Err` only when there are no active
        // subscribers — that's not a failure for us.
        let _ = self.inner.watch_tx.send(WatchEvent { key, value });
    }
}

#[async_trait]
impl IntentStore for LocalIntentStore {
    async fn get(&self, key: &[u8]) -> Result<Option<Bytes>, IntentStoreError> {
        let inner = Arc::clone(&self.inner);
        let key = key.to_vec();

        tokio::task::spawn_blocking(move || {
            let read = inner.db.begin_read().map_err(map_transaction_error)?;
            let table = read.open_table(ENTRIES_TABLE).map_err(map_table_error)?;
            let got = table.get(key.as_slice()).map_err(map_storage_error)?;
            // The stored row IS the caller-provided value — no
            // framing, no prefix, no transformation (ADR-0020 §Decision §2).
            Ok(got.map(|v| Bytes::copy_from_slice(v.value())))
        })
        .await
        .rejoin()
    }

    async fn put(&self, key: &[u8], value: &[u8]) -> Result<(), IntentStoreError> {
        let key_vec = key.to_vec();
        let value_vec = value.to_vec();
        let inner = Arc::clone(&self.inner);

        let (emit_key, emit_value) = tokio::task::spawn_blocking(move || {
            let write = inner.db.begin_write().map_err(map_transaction_error)?;
            {
                let mut table = write.open_table(ENTRIES_TABLE).map_err(map_table_error)?;
                // Store the caller-provided bytes verbatim. ADR-0020
                // §Decision §2: `IntentStore::put(k, v)` followed by
                // `IntentStore::get(k)` returns `v` byte-for-byte.
                table
                    .insert(key_vec.as_slice(), value_vec.as_slice())
                    .map_err(map_storage_error)?;
            }
            write.commit().map_err(map_commit_error)?;
            Ok::<_, IntentStoreError>((key_vec, value_vec))
        })
        .await
        .rejoin()?;

        self.emit(Bytes::from(emit_key), Some(Bytes::from(emit_value)));
        Ok(())
    }

    /// Atomic compare-and-set backed by a single redb write
    /// transaction. The `get` + `insert` pair executes inside one
    /// `begin_write` / `commit` cycle; redb serialises write
    /// transactions, so two concurrent `put_if_absent` calls for the
    /// same key cannot both observe the key as absent.
    ///
    /// This closes the TOCTOU window that opens when a caller does a
    /// separate `get` (read txn) followed by a `put` (write txn):
    /// another writer can interleave between the two and silently
    /// overwrite the first write.
    ///
    /// On the `KeyExists` branch, `existing` carries the bytes that
    /// currently occupy the key — used by handlers to distinguish
    /// idempotent re-submission from genuine conflict.
    async fn put_if_absent(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<PutOutcome, IntentStoreError> {
        let key_vec = key.to_vec();
        let value_vec = value.to_vec();
        let inner = Arc::clone(&self.inner);

        let (outcome, emit) = tokio::task::spawn_blocking(move || {
            let write = inner.db.begin_write().map_err(map_transaction_error)?;
            let (outcome, emit) = {
                let mut table = write.open_table(ENTRIES_TABLE).map_err(map_table_error)?;
                // `get` inside the write transaction sees a consistent
                // view with the subsequent `insert` — this is what makes
                // the check-and-set atomic.
                if let Some(existing) = table.get(key_vec.as_slice()).map_err(map_storage_error)? {
                    let existing_bytes = Bytes::copy_from_slice(existing.value());
                    (PutOutcome::KeyExists { existing: existing_bytes }, None)
                } else {
                    table
                        .insert(key_vec.as_slice(), value_vec.as_slice())
                        .map_err(map_storage_error)?;
                    (PutOutcome::Inserted, Some((key_vec, value_vec)))
                }
            };
            write.commit().map_err(map_commit_error)?;
            Ok::<_, IntentStoreError>((outcome, emit))
        })
        .await
        .rejoin()?;

        // Watch events only fire on the insert branch — a `KeyExists`
        // return is a no-op commit, semantically.
        if let Some((emit_key, emit_value)) = emit {
            self.emit(Bytes::from(emit_key), Some(Bytes::from(emit_value)));
        }
        Ok(outcome)
    }

    async fn delete(&self, key: &[u8]) -> Result<(), IntentStoreError> {
        let key_vec = key.to_vec();
        let inner = Arc::clone(&self.inner);

        // `delete` is idempotent for absent keys: `redb::Table::remove`
        // returns `Ok(None)` when the key is not present. Without
        // gating on that return, the watch emit fires for a row that
        // never existed — `watch(prefix)` subscribers would see a
        // phantom `(key, empty)` event. The emit is therefore
        // conditional on the remove having actually removed.
        let emit_key = tokio::task::spawn_blocking(move || {
            let write = inner.db.begin_write().map_err(map_transaction_error)?;
            let removed = {
                let mut table = write.open_table(ENTRIES_TABLE).map_err(map_table_error)?;
                table.remove(key_vec.as_slice()).map_err(map_storage_error)?.is_some()
            };
            write.commit().map_err(map_commit_error)?;
            Ok::<_, IntentStoreError>(removed.then_some(key_vec))
        })
        .await
        .rejoin()?;

        // Delete events carry an empty value per the trait docstring.
        // Emit only when the row actually existed pre-delete — a
        // phantom event for an absent key is the bug this gate closes.
        if let Some(key) = emit_key {
            self.emit(Bytes::from(key), None);
        }
        Ok(())
    }

    async fn txn(&self, ops: Vec<TxnOp>) -> Result<TxnOutcome, IntentStoreError> {
        // An empty `txn` has nothing to commit. Short-circuit before
        // any I/O — opening a write transaction for it is wasted work.
        if ops.is_empty() {
            return Ok(TxnOutcome::Committed);
        }

        let inner = Arc::clone(&self.inner);

        // For each op, record the `(key, value)` to emit on the
        // post-commit watch path — or `None` when the op had no
        // observable effect. A `Put` always emits its value; a `Delete`
        // emits an empty value only when `redb::Table::remove` returned
        // `Some(_)` (phantom delete events for absent keys never reach
        // `watch(prefix)` subscribers — the same gate as the standalone
        // `delete` path); an `IncrementU64` emits the *new* BE-u64 bytes
        // that actually landed. Carrying the emit payload out of the
        // transaction keeps the post-commit loop a clean iteration with
        // no second match over `TxnOp`.
        let emits = tokio::task::spawn_blocking(move || {
            let write = inner.db.begin_write().map_err(map_transaction_error)?;
            let mut emits: Vec<Option<(Bytes, Option<Bytes>)>> = Vec::with_capacity(ops.len());
            {
                let mut table = write.open_table(ENTRIES_TABLE).map_err(map_table_error)?;
                // Evaluate every `Require` before the first write, so a guard
                // sees the state at transaction begin and never the batch's own
                // writes. redb write transactions are serial, so the guards and
                // the writes they protect are one atomic operation. A failed
                // guard returns before `commit`: the dropped transaction rolls
                // back and nothing is written or emitted.
                for op in &ops {
                    if let TxnOp::Require { key, expected } = op {
                        let held = table.get(key.as_ref()).map_err(map_storage_error)?;
                        let holds = match (held.as_ref(), expected) {
                            (None, None) => true,
                            (Some(value), Some(want)) => value.value() == want.as_ref(),
                            _ => false,
                        };
                        if !holds {
                            return Ok::<_, IntentStoreError>(None);
                        }
                    }
                }
                for op in &ops {
                    match op {
                        TxnOp::Put { key, value } => {
                            table
                                .insert(key.as_ref(), value.as_ref())
                                .map_err(map_storage_error)?;
                            emits.push(Some((key.clone(), Some(value.clone()))));
                        }
                        TxnOp::Delete { key } => {
                            let removed =
                                table.remove(key.as_ref()).map_err(map_storage_error)?.is_some();
                            emits.push(removed.then(|| (key.clone(), None)));
                        }
                        // Already evaluated before the first write.
                        TxnOp::Require { .. } => emits.push(None),
                        TxnOp::IncrementU64 { key } => {
                            // Read-modify-write of the big-endian u64 at
                            // `key` inside THIS same begin_write/commit
                            // span. redb holds the exclusive write lock
                            // for the whole transaction, so a concurrent
                            // `txn` cannot interleave between this read
                            // and the insert — that serialisation is what
                            // makes concurrent bumps monotonic with no
                            // lost increment (ADR-0073 § item 4).
                            //
                            // The read is corruption-tolerant per
                            // development.md § "Safe byte-slice access":
                            // an absent row or a row whose length is not
                            // exactly 8 decodes as 0 (length-checked
                            // `<[u8; 8]>::try_from`, never `bytes[0..8]`
                            // indexing, never a panic). The write path
                            // always emits canonical 8-byte BE, so a
                            // corrupt row is healed on the next bump.
                            let current = table
                                .get(key.as_ref())
                                .map_err(map_storage_error)?
                                .and_then(|v| <[u8; 8]>::try_from(v.value()).ok())
                                .map_or(0u64, u64::from_be_bytes);
                            let next = current.saturating_add(1);
                            let next_bytes = next.to_be_bytes();
                            table
                                .insert(key.as_ref(), next_bytes.as_slice())
                                .map_err(map_storage_error)?;
                            emits.push(Some((
                                key.clone(),
                                Some(Bytes::copy_from_slice(next_bytes.as_slice())),
                            )));
                        }
                    }
                }
            }
            write.commit().map_err(map_commit_error)?;
            Ok::<_, IntentStoreError>(Some(emits))
        })
        .await
        .rejoin()?;
        let Some(emits) = emits else {
            return Ok(TxnOutcome::Conflict);
        };

        // Emit per-op events *after* the commit succeeds so subscribers
        // never see a phantom write — and only for ops that actually
        // changed state.
        for emit in emits.into_iter().flatten() {
            self.emit(emit.0, emit.1);
        }

        Ok(TxnOutcome::Committed)
    }

    async fn watch(
        &self,
        prefix: &[u8],
    ) -> Result<Box<dyn Stream<Item = IntentSubscriptionEvent> + Send + Unpin>, IntentStoreError>
    {
        let prefix = Bytes::copy_from_slice(prefix);
        let rx = self.inner.watch_tx.subscribe();

        // Every broadcast event is a committed change, reported as
        // `Changed`. A receiver that fell behind the channel capacity is told
        // the number of events the channel reported dropped for it, then
        // resumes with the next committed change. The count is channel-wide:
        // the one change channel carries every prefix, so it may include
        // events that would not have matched this prefix. A gap is never
        // treated as nothing, so a zero count is reported as the minimum
        // nonzero count.
        let stream = BroadcastStream::new(rx).filter_map(move |evt| match evt {
            Ok(event) => {
                if event.key.starts_with(&prefix) {
                    Some(IntentSubscriptionEvent::Changed { key: event.key, value: event.value })
                } else {
                    None
                }
            }
            Err(BroadcastStreamRecvError::Lagged(skipped)) => {
                Some(IntentSubscriptionEvent::Lagged {
                    skipped: NonZeroU64::new(skipped).unwrap_or(NonZeroU64::MIN),
                })
            }
        });

        Ok(Box::new(Box::pin(PrefixWatchStream { inner: Box::pin(stream) })))
    }

    /// Read every `(key, value)` row whose key starts with `prefix`,
    /// in ascending lexicographic order, via a single redb read
    /// transaction.
    ///
    /// Uses `redb::ReadableTable::range(prefix..)` to start the
    /// iteration at the first key `>= prefix`, then breaks once a
    /// key is observed that no longer starts with `prefix`. This is
    /// O(matched rows) — redb does not have to walk past the prefix
    /// range.
    async fn scan_prefix(&self, prefix: &[u8]) -> Result<Vec<(Bytes, Bytes)>, IntentStoreError> {
        let prefix_vec = prefix.to_vec();
        let inner = Arc::clone(&self.inner);

        tokio::task::spawn_blocking(move || {
            let read = inner.db.begin_read().map_err(map_transaction_error)?;
            let table = read.open_table(ENTRIES_TABLE).map_err(map_table_error)?;

            let mut rows: Vec<(Bytes, Bytes)> = Vec::new();
            let iter = table.range(prefix_vec.as_slice()..).map_err(map_storage_error)?;
            for item in iter {
                let (k, v) = item.map_err(map_storage_error)?;
                let key_bytes = k.value();
                if !key_bytes.starts_with(prefix_vec.as_slice()) {
                    // redb iterates in key order; once we observe a
                    // key that no longer starts with prefix, no
                    // subsequent key can either.
                    break;
                }
                rows.push((Bytes::copy_from_slice(key_bytes), Bytes::copy_from_slice(v.value())));
            }
            Ok::<_, IntentStoreError>(rows)
        })
        .await
        .rejoin()
    }

    /// Export a full-state snapshot of this `LocalIntentStore`.
    ///
    /// Reads every `(key, value)` pair in a single redb read
    /// transaction, sorts them by key via [`snapshot_frame::encode`],
    /// and returns a [`StateSnapshot`] whose `bytes()` slice is
    /// canonical — two semantically-equal stores produce byte-identical
    /// exports. The frame format is v1 (key + value, no per-entry
    /// `commit_index` per ADR-0020 §Decision §3); see `snapshot_frame.rs`
    /// for the byte layout. The same frame format is consumed by
    /// [`Self::bootstrap_from`] and will be consumed by
    /// `RaftStore::bootstrap_from` in Phase 2.
    async fn export_snapshot(&self) -> Result<StateSnapshot, IntentStoreError> {
        let inner = Arc::clone(&self.inner);

        tokio::task::spawn_blocking(move || {
            let read = inner.db.begin_read().map_err(map_transaction_error)?;
            let table = read.open_table(ENTRIES_TABLE).map_err(map_table_error)?;

            let mut entries: Vec<(Bytes, Bytes)> = Vec::new();
            let iter = table.iter().map_err(map_storage_error)?;
            for item in iter {
                let (k, v) = item.map_err(map_storage_error)?;
                entries
                    .push((Bytes::copy_from_slice(k.value()), Bytes::copy_from_slice(v.value())));
            }

            let bytes = snapshot_frame::encode(&entries)
                .map_err(|e| IntentStoreError::SnapshotImport(e.to_string()))?;
            // `encode` sorts internally on an owned copy, so we sort
            // the caller-visible view here as well to keep the two
            // projections consistent.
            entries.sort_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()));

            Ok::<_, IntentStoreError>(StateSnapshot::from_parts(
                u32::from(snapshot_frame::VERSION),
                entries,
                bytes,
            ))
        })
        .await
        .rejoin()
    }

    /// Replay a snapshot as the initial state of this `LocalIntentStore`.
    ///
    /// Decodes the framed byte slice via [`snapshot_frame::decode`],
    /// then, inside a single redb write transaction, clears every
    /// pre-existing row before inserting the snapshot entries. Pre-
    /// existing rows do NOT survive — the trait docstring specifies
    /// that this replays a *full-state* snapshot as the initial state,
    /// and preserving leftover keys would silently violate that
    /// contract.
    ///
    /// The clear-then-insert sequence happens inside a single
    /// `begin_write` / `commit` pair so the operation remains atomic:
    /// concurrent readers observe either the pre-bootstrap state or
    /// the fully-replayed state, never an intermediate view. Returns a
    /// typed [`IntentStoreError::SnapshotImport`] on any frame-level
    /// corruption — step 03-03 covers the specific corruption
    /// scenarios.
    async fn bootstrap_from(&self, snapshot: StateSnapshot) -> Result<(), IntentStoreError> {
        let inner = Arc::clone(&self.inner);
        // Clone out of the snapshot so the spawn_blocking closure owns
        // its input — the frame bytes are the authoritative source,
        // not the decoded `entries` view.
        let frame = snapshot.bytes().to_vec();

        tokio::task::spawn_blocking(move || {
            // Decode BEFORE opening the write transaction. This is what
            // makes `bootstrap_from` atomic across corruption: a frame
            // that fails to decode never touches the target store, so
            // the post-failure `export_snapshot` is byte-identical to
            // the export of a fresh never-bootstrapped store.
            let entries = snapshot_frame::decode(&frame)
                .map_err(|e| IntentStoreError::SnapshotCorrupt { offset: e.offset() })?;

            // Intent envelope validation walk — same discipline as
            // `LocalIntentStore::open`. Every canonical `workloads/<id>`
            // aggregate-body entry is decoded through the typed
            // `WorkloadIntent::from_store_bytes` codec BEFORE any write;
            // every `workloads/<id>/<subkey>` sibling (`/stop`, `/kind`,
            // `/generation`, …) and every non-`workloads/` key is skipped
            // via the shared `IntentKey::is_canonical_workload_record`
            // predicate (the SSOT for that rule — the same one
            // `LocalIntentStore::open` uses). A snapshot containing an
            // unknown or malformed envelope surfaces
            // `health.startup.refused` and aborts here — the target store
            // is never touched.
            {
                for (k, v) in &entries {
                    let key_bytes = k.as_ref();
                    if !IntentKey::is_canonical_workload_record(key_bytes) {
                        continue;
                    }
                    let key_hex = hex::encode(key_bytes);
                    overdrive_core::aggregate::WorkloadIntent::from_store_bytes(
                        v.as_ref(),
                        &inner.path,
                        Some(&key_hex),
                    )?;
                }
            }

            let write = inner.db.begin_write().map_err(map_transaction_error)?;
            {
                let mut table = write.open_table(ENTRIES_TABLE).map_err(map_table_error)?;
                // Drop every pre-existing row so bootstrap replaces
                // state rather than merging into it. `retain` with a
                // `false` predicate is redb's idiomatic full-table
                // clear and keeps the whole operation inside the same
                // write transaction as the subsequent inserts.
                table.retain(|_, _| false).map_err(map_storage_error)?;
                for (k, v) in &entries {
                    table.insert(k.as_ref(), v.as_ref()).map_err(map_storage_error)?;
                }
            }
            write.commit().map_err(map_commit_error)?;

            Ok::<_, IntentStoreError>(())
        })
        .await
        .rejoin()
    }
}

/// Thin newtype wrapper so that `watch` can return a `Box<dyn Stream +
/// Unpin>` — `futures::stream::FilterMap` isn't `Unpin` on its own
/// because it holds a user-supplied `FnMut`.
struct PrefixWatchStream {
    inner: Pin<Box<dyn Stream<Item = IntentSubscriptionEvent> + Send>>,
}

impl Stream for PrefixWatchStream {
    type Item = IntentSubscriptionEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

// -----------------------------------------------------------------------------
// Error mapping helpers — map every redb error class onto a single
// `IntentStoreError` variant. redb's error hierarchy is deeper than
// Phase 1 reconcilers need to distinguish; Phase 2 may split these out
// if a reconciler grows a branch on a specific redb error class.
// -----------------------------------------------------------------------------

fn map_database_error(err: redb::DatabaseError) -> IntentStoreError {
    IntentStoreError::Io(std::io::Error::other(err))
}

fn map_transaction_error(err: redb::TransactionError) -> IntentStoreError {
    IntentStoreError::Io(std::io::Error::other(err))
}

fn map_table_error(err: redb::TableError) -> IntentStoreError {
    IntentStoreError::Io(std::io::Error::other(err))
}

fn map_storage_error(err: redb::StorageError) -> IntentStoreError {
    IntentStoreError::Io(std::io::Error::other(err))
}

fn map_commit_error(err: redb::CommitError) -> IntentStoreError {
    IntentStoreError::Io(std::io::Error::other(err))
}
