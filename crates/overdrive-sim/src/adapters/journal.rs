//! `SimJournalStore` — in-memory `JournalStore` implementation for DST.
//!
//! Sibling to `RedbJournalStore` (production, step 01-04). Stores
//! pre-encoded CBOR `Vec<u8>` blobs keyed on `(WorkflowId, u32)` so the
//! sim has byte-for-byte storage parity with the production redb adapter
//! (ADR-0066 §3) — append round-trips through the same `ciborium` codec
//! the production path uses, catching any codec skew at the sim layer.
//!
//! Ordering: the storage map is `BTreeMap`, not `HashMap`. `load_journal`
//! is a range scan over `(id, *)` and DST reproducibility requires a
//! deterministic iteration order (`.claude/rules/development.md`
//! § "Ordered-collection choice"). The `(WorkflowId, u32)` tuple key
//! gives the ascending-step ordering for free, mirroring redb's tuple-key
//! range-scan shape.
//!
//! # Failure injection (ADR-0404, ADR-0407)
//!
//! [`SimJournalStore::inject_fsync_failure`] arms a sticky fault (until
//! [`SimJournalStore::clear_fsync_failure`]) that models a failing disk the way
//! real redb behaves (`spike/findings-redb-poison.md`):
//!
//! - every `append` returns the retryable [`JournalStoreError::Io`] (an
//!   `io::Error` whose message says the fsync failed);
//! - every `load_journal` returns `Io` too (a poisoned handle cannot read), so a
//!   `Terminal` that landed is not observable, and so not published, before the
//!   heal;
//! - each failing append independently either LANDED (the entry is durable
//!   exactly as a successful append would store it) or did not. The outcome is
//!   drawn per failing append from a seeded stream
//!   (`ChaCha8Rng`, ADR-0392) seeded by
//!   [`SimJournalStore::with_landing`]; [`SimJournalStore::new`] constructs the
//!   store with landing off (a failing append never lands, nothing is drawn);
//! - `probe` refuses with no residue.
//!
//! `clear_fsync_failure` restores normal appends and loads and keeps entries
//! that landed.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use parking_lot::Mutex;
use rand::{Rng as _, SeedableRng as _};
use rand_chacha::ChaCha8Rng;

use overdrive_control_plane::journal::{
    JournalCommand, JournalStore, JournalStoreError, LoadedEntry, ProbeError, Result as JsResult,
    WorkflowId,
};
use overdrive_core::workflow::WorkflowStatus;

/// Reserved workflow id the Earned-Trust probe writes its sentinel entry
/// under. Validated by `WorkflowId::new` at construction so any future
/// tightening of that validator regresses this constant at compile time
/// (caught by the `probe_sentinel_id_is_valid` unit test).
const PROBE_WORKFLOW_ID: &str = "probe-wf-earned-trust";

/// In-memory `JournalStore` for DST.
///
/// Construct via [`SimJournalStore::new`]; the constructor returns an
/// empty store (no entries, no failure flag). All operations serialise
/// behind a single `parking_lot::Mutex` — per-test cardinality
/// (single-digit instances, low-tens of entries) makes contention a
/// non-concern, matching `SimViewStore`.
pub struct SimJournalStore {
    /// Storage map keyed on `(WorkflowId, step)` with pre-encoded CBOR
    /// bytes as values. `BTreeMap` for the deterministic ascending-step
    /// range scan `load_journal` relies on
    /// (`.claude/rules/development.md` § "Ordered-collection choice").
    storage: Mutex<BTreeMap<(WorkflowId, u32), Vec<u8>>>,

    /// Sticky fsync-failure injection flag. When set, the next (and every
    /// subsequent) `append` / `probe` call returns
    /// `Err(JournalStoreError::Io)` (landing per `landing`),
    /// until `clear_fsync_failure` resets it. Wrapped in
    /// `Arc<AtomicBool>` so cloned references stay coherent across tasks.
    inject_fsync_failure_flag: Arc<AtomicBool>,

    /// Landing draw for failing appends: `None` = landing off (a failing
    /// append never lands); `Some(rng)` = each failing append lands with
    /// probability 1/2, drawn from this stream.
    landing: Mutex<Option<ChaCha8Rng>>,
}

impl SimJournalStore {
    /// Construct an empty `SimJournalStore` with no failure injection
    /// configured.
    #[must_use]
    pub fn new() -> Self {
        Self {
            storage: Mutex::new(BTreeMap::new()),
            inject_fsync_failure_flag: Arc::new(AtomicBool::new(false)),
            landing: Mutex::new(None),
        }
    }

    /// Construct a store whose failing appends may land: each failing append
    /// independently lands or not, drawn from a seeded `ChaCha8Rng` (ADR-0392) seeded by
    /// `journal_landing_seed` (the schedule file's `[draws]` key), so a sweep
    /// exercises both outcomes and a replay reproduces them.
    #[must_use]
    pub fn with_landing(journal_landing_seed: u64) -> Self {
        let store = Self::new();
        *store.landing.lock() = Some(ChaCha8Rng::seed_from_u64(journal_landing_seed));
        store
    }

    fn injected_io(what: &str) -> JournalStoreError {
        JournalStoreError::Io(std::io::Error::other(format!(
            "injected fsync failure (SimJournalStore {what})"
        )))
    }

    /// Arm fsync-failure injection: the next `append` (and `probe`)
    /// returns the retryable `Err(JournalStoreError::Io)`,
    /// until [`clear_fsync_failure`](Self::clear_fsync_failure) resets
    /// it. Used by the `WorkflowJournalWriteOrdering` invariant (step
    /// 01-06) to assert a failed append leaves the journal
    /// unobservable.
    pub fn inject_fsync_failure(&self) {
        self.inject_fsync_failure_flag.store(true, Ordering::SeqCst);
    }

    /// Clear a previously-armed fsync failure, restoring normal
    /// success behaviour for subsequent `append` / `probe` calls.
    pub fn clear_fsync_failure(&self) {
        self.inject_fsync_failure_flag.store(false, Ordering::SeqCst);
    }

    /// Encode an entry to CBOR bytes via `ciborium` — the same codec the
    /// production redb adapter uses, so the sim catches codec skew.
    fn encode(entry: &LoadedEntry) -> JsResult<Vec<u8>> {
        let mut buf: Vec<u8> = Vec::new();
        ciborium::into_writer(entry, &mut buf)
            .map_err(|e| JournalStoreError::Encode(e.to_string()))?;
        Ok(buf)
    }

    /// Decode CBOR bytes back into a `LoadedEntry`.
    fn decode(bytes: &[u8]) -> JsResult<LoadedEntry> {
        ciborium::from_reader(bytes).map_err(|e| JournalStoreError::Decode(e.to_string()))
    }

    /// The next step index for `workflow_id`. Append order maps 1:1 to
    /// ascending step per the [`JournalStore::append`] contract, and an
    /// instance's steps are contiguous from 0 (`append` is the sole writer;
    /// no real instance deletes entries), so the next step is
    /// `last_step + 1`. Derived by a reverse peek at the back of the
    /// `(id, 0)..=(id, u32::MAX)` `BTreeMap` range — `.next_back()` is an
    /// O(log N) reverse cursor seek, mirroring the production redb adapter's
    /// `Range::next_back` derivation for DST contract parity. An empty range
    /// yields step 0.
    fn next_step(storage: &BTreeMap<(WorkflowId, u32), Vec<u8>>, workflow_id: &WorkflowId) -> u32 {
        let lo = (workflow_id.clone(), 0u32);
        let hi = (workflow_id.clone(), u32::MAX);
        match storage.range(lo..=hi).next_back() {
            None => 0,
            Some(((_id, last_step), _value)) => last_step.checked_add(1).unwrap_or_else(|| {
                unreachable!("a single instance cannot exceed u32::MAX entries")
            }),
        }
    }
}

impl Default for SimJournalStore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl JournalStore for SimJournalStore {
    async fn append(&self, workflow_id: &WorkflowId, entry: &LoadedEntry) -> JsResult<()> {
        // Encode BEFORE taking the lock / checking injection so an encode
        // failure surfaces cleanly without mutating any state.
        let bytes = Self::encode(entry)?;

        // Injection: fail the append WITHOUT persisting. Per ADR-0066 §4
        // the entry must not become observable when fsync fails.
        if self.inject_fsync_failure_flag.load(Ordering::SeqCst) {
            let landed = self.landing.lock().as_mut().is_some_and(|rng| rng.gen_bool(0.5));
            if landed {
                let mut storage = self.storage.lock();
                let step = Self::next_step(&storage, workflow_id);
                storage.insert((workflow_id.clone(), step), bytes);
            }
            return Err(Self::injected_io("append"));
        }

        let mut storage = self.storage.lock();
        let step = Self::next_step(&storage, workflow_id);
        storage.insert((workflow_id.clone(), step), bytes);
        drop(storage);
        Ok(())
    }

    async fn load_journal(&self, workflow_id: &WorkflowId) -> JsResult<Vec<LoadedEntry>> {
        // A poisoned handle cannot read (spike/findings-redb-poison.md): while an
        // append fault is armed the load fails retryably, whatever landed.
        if self.inject_fsync_failure_flag.load(Ordering::SeqCst) {
            return Err(Self::injected_io("load"));
        }
        let lo = (workflow_id.clone(), 0u32);
        let hi = (workflow_id.clone(), u32::MAX);
        let storage = self.storage.lock();
        // BTreeMap range scan yields keys in ascending `(id, step)` order;
        // filtered to this instance, that IS ascending step order. Decode
        // into an owned Vec, then drop the guard before returning so the
        // lock is held only for the scan (significant_drop_tightening).
        let mut out = Vec::with_capacity(storage.range(lo.clone()..=hi.clone()).count());
        for (_key, bytes) in storage.range(lo..=hi) {
            out.push(Self::decode(bytes)?);
        }
        drop(storage);
        Ok(out)
    }

    async fn probe(&self) -> std::result::Result<(), ProbeError> {
        // Honour the injection flag — a sim probe under injected failure
        // refuses startup exactly as the real adapter would on a
        // read-only / broken substrate.
        if self.inject_fsync_failure_flag.load(Ordering::SeqCst) {
            return Err(ProbeError::WriteFailed { source: Self::injected_io("probe") });
        }

        let probe_id = WorkflowId::new(PROBE_WORKFLOW_ID)
            .unwrap_or_else(|_| unreachable!("PROBE_WORKFLOW_ID is a valid instance id"));
        let sentinel = LoadedEntry::Command(JournalCommand::Terminal {
            status: WorkflowStatus::Completed { output: Vec::new() },
        });
        let wrote = Self::encode(&sentinel).map_err(|source| ProbeError::WriteFailed { source })?;

        // Write → read back byte-equal → delete, all under one lock so
        // no concurrent op can interleave with the sentinel. The guard is
        // dropped explicitly before each return (significant_drop_tightening).
        let key = (probe_id, 0u32);
        let mut storage = self.storage.lock();
        storage.insert(key.clone(), wrote.clone());
        let got = storage
            .get(&key)
            .cloned()
            .unwrap_or_else(|| unreachable!("sentinel was just inserted under the same lock"));
        storage.remove(&key);
        drop(storage);
        if got != wrote {
            return Err(ProbeError::RoundTripMismatch { wrote, got });
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use overdrive_control_plane::journal::JournalNotification;
    use overdrive_core::id::ContentHash;
    use overdrive_core::workflow::{SignalKey, SignalValue, TerminalError};
    use proptest::prelude::*;

    /// Strategy for a 32-byte digest wrapped as `ContentHash`.
    fn content_hash_strategy() -> impl Strategy<Value = ContentHash> {
        proptest::array::uniform32(any::<u8>()).prop_map(ContentHash::from_bytes)
    }

    /// Strategy for an arbitrary `SignalKey`. The grammar is
    /// `^[a-z][a-z0-9-]{0,126}$` — lead char MUST be `[a-z]`.
    fn signal_key_strategy() -> impl Strategy<Value = SignalKey> {
        "[a-z][a-z0-9-]{0,31}"
            .prop_map(|raw| SignalKey::new(&raw).expect("kebab body is a valid SignalKey"))
    }

    /// Strategy for an arbitrary [`WorkflowStatus`] — the real terminal
    /// payload the journal `Terminal` command now carries (ADR-0065 §3; not
    /// a lossy label). Exercises every variant: `Completed` with an
    /// arbitrary opaque `output` byte vector (the erased `Output`),
    /// `Failed` with a structured [`TerminalError`] carrying an arbitrary
    /// detail, plus the engine-authored `Cancelled` / `TimedOut`. The CBOR
    /// roundtrip proptest proves the full payload (including the structured
    /// terminal cause) survives serialize→deserialize.
    fn workflow_status_strategy() -> impl Strategy<Value = WorkflowStatus> {
        prop_oneof![
            proptest::collection::vec(any::<u8>(), 0..32)
                .prop_map(|output| WorkflowStatus::Completed { output }),
            "[a-zA-Z0-9 ]{0,32}".prop_map(|detail| WorkflowStatus::Failed {
                terminal: TerminalError::explicit(&detail)
            }),
            Just(WorkflowStatus::Cancelled),
            Just(WorkflowStatus::TimedOut),
        ]
    }

    /// Strategy for one arbitrary [`LoadedEntry`] — emits BOTH
    /// `Command(...)` (every replayable, cursor-advancing variant) and
    /// `Notification(...)` (the sole `SignalSeen` notification) so the
    /// roundtrip exercises the interleaved on-disk stream the store must
    /// preserve (D1/D2). NO `step` generator — identity is structural, the
    /// in-entry `step` was dropped (D5).
    fn loaded_entry_strategy() -> impl Strategy<Value = LoadedEntry> {
        let command = prop_oneof![
            (content_hash_strategy(), content_hash_strategy()).prop_map(
                |(spec_digest, input_digest)| JournalCommand::Started { spec_digest, input_digest }
            ),
            (
                "[a-z0-9-]{1,32}",
                content_hash_strategy(),
                proptest::collection::vec(any::<u8>(), 0..32)
            )
                .prop_map(|(name, result_digest, result_bytes)| {
                    JournalCommand::RunResult { name, result_digest, result_bytes }
                }),
            (0u64..u64::from(u32::MAX)).prop_map(|secs| JournalCommand::SleepArmed {
                deadline_unix: std::time::Duration::from_secs(secs),
            }),
            signal_key_strategy()
                .prop_map(|signal_key| JournalCommand::SignalAwaited { signal_key }),
            content_hash_strategy()
                .prop_map(|action_digest| JournalCommand::ActionEmitted { action_digest }),
            // `RetryAttempted` carries an additive `started_at_unix:
            // Option<Duration>` (ADR-0065 Gap 2); generate BOTH arms so the
            // CBOR round-trip exercises the field's presence and absence.
            (content_hash_strategy(), proptest::option::of(0u64..u64::from(u32::MAX))).prop_map(
                |(attempt_digest, secs)| JournalCommand::RetryAttempted {
                    attempt_digest,
                    started_at_unix: secs.map(std::time::Duration::from_secs),
                }
            ),
            workflow_status_strategy().prop_map(|status| JournalCommand::Terminal { status }),
        ]
        .prop_map(LoadedEntry::Command);

        let notification = (signal_key_strategy(), content_hash_strategy(), "[a-zA-Z ]{0,32}")
            .prop_map(|(signal_key, value_digest, value)| {
                LoadedEntry::Notification(JournalNotification::SignalSeen {
                    signal_key,
                    value_digest,
                    value: SignalValue::new(value),
                })
            });

        prop_oneof![command, notification]
    }

    fn workflow_id() -> WorkflowId {
        WorkflowId::new("wf-test-0001").expect("valid id")
    }

    proptest! {
        /// Round-trip property (ADR-0066 §3): an arbitrary INTERLEAVED run
        /// of commands and notifications appended to a fresh instance
        /// loads back byte-equal and in append order. The
        /// `Symmetric`/`Roundtrip` Hebert-ch.3 pattern over the
        /// `Vec<LoadedEntry>` boundary representation (D1/D2) — the store
        /// is a dumb ordered log that preserves the interleave verbatim.
        #[test]
        fn append_then_load_round_trips_losslessly_and_in_order(
            entries in proptest::collection::vec(loaded_entry_strategy(), 0..16)
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            rt.block_on(async {
                let store = SimJournalStore::new();
                let id = workflow_id();
                for entry in &entries {
                    store.append(&id, entry).await.expect("append");
                }
                let loaded = store.load_journal(&id).await.expect("load");
                prop_assert_eq!(loaded, entries);
                Ok(())
            })?;
        }
    }

    #[tokio::test]
    async fn load_journal_for_unknown_instance_is_empty_not_error() {
        let store = SimJournalStore::new();
        let id = WorkflowId::new("wf-never-started").expect("valid id");
        let loaded = store.load_journal(&id).await.expect("load empty");
        assert!(loaded.is_empty(), "an instance with no entries loads as an empty run");
    }

    /// A `RunResult` command varied by `nonce` so successive entries in a
    /// run are distinct — a collision / overwrite is then observable as a
    /// missing or duplicated entry on load.
    fn run_result(nonce: &str) -> LoadedEntry {
        LoadedEntry::Command(JournalCommand::RunResult {
            name: "provision-write".to_string(),
            result_digest: ContentHash::of(nonce.as_bytes()),
            result_bytes: nonce.as_bytes().to_vec(),
        })
    }

    /// Regression guard mirroring the redb adapter's: the O(1) `next_step`
    /// reverse-peek must assign a fresh, non-colliding step on every append
    /// across a long contiguous run. A broken `next_step` returning a
    /// colliding step would make `append` overwrite a prior `BTreeMap`
    /// entry, so `load_journal` would return fewer distinct entries than
    /// were appended — observable through the public API. (The sim storage
    /// map is private, so unlike the redb test there is no raw-key
    /// assertion; the public-API distinctness check is the pin.)
    #[tokio::test]
    async fn next_step_assigns_contiguous_non_colliding_steps_across_a_long_run() {
        const K: u32 = 64;
        let store = SimJournalStore::new();
        let id = workflow_id();

        let expected: Vec<LoadedEntry> =
            (0..K).map(|n| run_result(&format!("entry-{n}"))).collect();
        for entry in &expected {
            store.append(&id, entry).await.expect("append");
        }

        let loaded = store.load_journal(&id).await.expect("load");
        assert_eq!(loaded.len(), K as usize, "every append must yield a distinct stored entry");
        assert_eq!(loaded, expected, "no collision, no overwrite, preserved append order");
    }

    #[tokio::test]
    async fn injected_fsync_failure_makes_append_fail_without_persisting() {
        let store = SimJournalStore::new();
        let id = workflow_id();
        let entry = LoadedEntry::Command(JournalCommand::Started {
            spec_digest: ContentHash::of(b"provision-record"),
            input_digest: ContentHash::of(b"provision-record"),
        });

        store.inject_fsync_failure();
        let err = store.append(&id, &entry).await.expect_err("injected append must fail");
        assert!(
            matches!(err, JournalStoreError::Io(_)),
            "injection surfaces as the retryable Io, got {err:?}"
        );

        // A failed append with landing off left NO entry (observable after the heal).
        store.clear_fsync_failure();
        let loaded = store.load_journal(&id).await.expect("load after failed append");
        assert!(loaded.is_empty(), "a failed append with landing off must not be durable");
        store.inject_fsync_failure();

        // After clearing, append succeeds and is observable.
        store.clear_fsync_failure();
        store.append(&id, &entry).await.expect("append after clear");
        let loaded = store.load_journal(&id).await.expect("load after clear");
        assert_eq!(loaded, vec![entry], "cleared failure restores normal append");
    }

    #[tokio::test]
    async fn probe_succeeds_clean_and_leaves_no_residue() {
        let store = SimJournalStore::new();
        store.probe().await.expect("clean probe succeeds");

        // The probe's sentinel must not leak into a real instance's run
        // nor remain under the probe id.
        let probe_id = WorkflowId::new(PROBE_WORKFLOW_ID).expect("valid probe id");
        let residue = store.load_journal(&probe_id).await.expect("load probe id");
        assert!(residue.is_empty(), "probe must delete its sentinel, leaving no residue");
    }

    #[tokio::test]
    async fn probe_under_injected_failure_refuses_and_leaves_no_residue() {
        let store = SimJournalStore::with_landing(7);
        let id = workflow_id();
        let kept = run_result("kept-before-the-fault");
        store.append(&id, &kept).await.expect("a healthy append");

        store.inject_fsync_failure();
        let err = store.probe().await.expect_err("probe must fail under injection");
        assert!(
            matches!(err, ProbeError::WriteFailed { .. }),
            "injected probe failure surfaces as WriteFailed, got {err:?}"
        );

        store.clear_fsync_failure();
        let probe_id = WorkflowId::new(PROBE_WORKFLOW_ID).expect("valid probe id");
        assert!(
            store.load_journal(&probe_id).await.expect("load probe id").is_empty(),
            "a refused probe leaves no sentinel under the probe id"
        );
        assert_eq!(
            store.load_journal(&id).await.expect("load the real instance"),
            vec![kept],
            "a refused probe does not touch an instance's journal"
        );
    }

    // ----- the failing-disk contract (ADR-0404, ADR-0407) ---------------------------------------

    fn is_retryable_io(err: &JournalStoreError) -> bool {
        matches!(err, JournalStoreError::Io(_))
    }

    /// Arm the fault on `store`, attempt `entry` for `id`, clear the fault, and report whether the
    /// failed append landed: the number of entries the journal then holds for `id`.
    async fn failing_append_then_stored_len(
        store: &SimJournalStore,
        id: &WorkflowId,
        entry: &LoadedEntry,
    ) -> usize {
        store.inject_fsync_failure();
        let err = store.append(id, entry).await.expect_err("an armed append fails");
        assert!(is_retryable_io(&err), "the armed append fails with the retryable Io, got {err:?}");
        store.clear_fsync_failure();
        store.load_journal(id).await.expect("a healthy load").len()
    }

    /// The first seed in `0..256` whose first failing append lands (or does not).
    async fn seed_whose_first_failing_append(lands: bool) -> u64 {
        let id = workflow_id();
        let entry = run_result("probe-the-landing-draw");
        for seed in 0..256_u64 {
            let landed =
                failing_append_then_stored_len(&SimJournalStore::with_landing(seed), &id, &entry)
                    .await
                    == 1;
            if landed == lands {
                return seed;
            }
        }
        panic!("256 seeds must exercise both landing outcomes (lands = {lands})");
    }

    /// Contract: while the fault is armed `append` and `load_journal` both fail with the
    /// retryable `Io`, whose message says the fsync failed, for any journal content and whether
    /// landing is on or off. Oracle: the error kind and message of each call.
    #[tokio::test]
    async fn while_the_fault_is_armed_append_and_load_journal_return_the_retryable_io_error() {
        for store in [SimJournalStore::new(), SimJournalStore::with_landing(11)] {
            let id = workflow_id();
            store.append(&id, &run_result("before")).await.expect("healthy append");

            store.inject_fsync_failure();
            let append = store.append(&id, &run_result("during")).await.expect_err("append fails");
            let load = store.load_journal(&id).await.expect_err("a poisoned handle cannot read");
            let unknown = WorkflowId::new("wf-never-started").expect("valid id");
            let load_unknown =
                store.load_journal(&unknown).await.expect_err("nor read an empty run");

            for err in [&append, &load, &load_unknown] {
                assert!(is_retryable_io(err), "the armed fault is the retryable Io, got {err:?}");
                assert!(
                    err.to_string().to_lowercase().contains("fsync"),
                    "the message says the fsync failed: {err}"
                );
            }
        }
    }

    /// Contract: a landed entry is durable exactly as a successful append would store it, is not
    /// observable while the fault is armed, is present after `clear_fsync_failure`, and later
    /// appends follow it in order. Oracle: load results while armed and after the clear, compared
    /// with a store that appended the same entries healthily.
    #[tokio::test]
    async fn a_landed_entry_is_invisible_while_armed_and_present_after_the_clear() {
        let seed = seed_whose_first_failing_append(true).await;
        let store = SimJournalStore::with_landing(seed);
        let id = workflow_id();
        let landed = run_result("landed-during-the-fault");

        store.inject_fsync_failure();
        let err = store.append(&id, &landed).await.expect_err("the append fails");
        assert!(is_retryable_io(&err));
        assert!(
            is_retryable_io(&store.load_journal(&id).await.expect_err("armed loads fail")),
            "a landed entry cannot be observed while the fault is armed"
        );

        store.clear_fsync_failure();
        store.append(&id, &run_result("after-the-heal")).await.expect("a healed append");

        let reference = SimJournalStore::new();
        reference.append(&id, &landed).await.expect("reference append");
        reference.append(&id, &run_result("after-the-heal")).await.expect("reference append");
        assert_eq!(
            store.load_journal(&id).await.expect("healed load"),
            reference.load_journal(&id).await.expect("reference load"),
            "the landed entry is stored exactly as a successful append stores it, in order"
        );
    }

    /// Contract: a failing append that did not land leaves nothing, and the next append takes the
    /// first step. Oracle: the journal after the heal.
    #[tokio::test]
    async fn a_failing_append_that_did_not_land_leaves_nothing_and_the_next_append_takes_step_zero()
    {
        let seed = seed_whose_first_failing_append(false).await;
        let store = SimJournalStore::with_landing(seed);
        let id = workflow_id();

        assert_eq!(failing_append_then_stored_len(&store, &id, &run_result("lost")).await, 0);

        let next = run_result("first-real-entry");
        store.append(&id, &next).await.expect("a healed append");
        assert_eq!(store.load_journal(&id).await.expect("load"), vec![next]);
    }

    #[test]
    fn probe_sentinel_id_is_valid() {
        // The const must satisfy the WorkflowId validator — guards against
        // a future validator tightening silently breaking the probe.
        assert!(WorkflowId::new(PROBE_WORKFLOW_ID).is_ok());
    }
}
