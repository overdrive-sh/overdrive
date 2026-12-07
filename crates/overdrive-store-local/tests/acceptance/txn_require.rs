//! Acceptance scenarios for `TxnOp::Require` against `LocalIntentStore` — the
//! check-and-act guard every workload lifecycle transition leads with
//! (feature `workload-deletion`, DD-2; ADR-0382).
//!
//! Contract (feature-delta § "Behavior contract"): every `Require` is
//! evaluated against the state visible when the write transaction begins,
//! before any write of the batch. One failed `Require` returns
//! `Ok(TxnOutcome::Conflict)` with NO write and no watch event. `expected:
//! None` requires the key to be absent. A batch with no `Require` behaves as
//! it did before.
//!
//! Port-to-port: every assertion drives the `IntentStore` trait (`txn`,
//! `get`, `scan_prefix`, `watch`). The universe of every state-mutating
//! assertion is every key in the store, read by `scan_prefix(b"")`.
//!
//! Strategy C per DWD-01: real redb over a `tempfile::TempDir`.
//!
//! Every test that needs `Require` to work asserts on the typed outcome with
//! its own message, so a store that does not implement `Require` fails the
//! assertion naming the property, never a fixture step.

#![allow(
    clippy::doc_markdown,
    clippy::missing_const_for_fn,
    clippy::unnecessary_trailing_comma,
    reason = "DISTILL test support: docs quote CONTRACT_SHAPE and key shapes; helpers read as plain functions"
)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures::StreamExt;
use overdrive_core::traits::intent_store::{
    IntentStore, IntentStoreError, IntentSubscriptionEvent, TxnOp, TxnOutcome,
};
use overdrive_store_local::LocalIntentStore;
use tempfile::TempDir;
use tokio::time::timeout;

const HEAD: &[u8] = b"workloads/payments/current";
const STOP: &[u8] = b"workloads/payments/stop";
const REVISION: &[u8] = b"workloads/payments/revisions/00ff";

type Universe = BTreeMap<Vec<u8>, Vec<u8>>;

fn open() -> (LocalIntentStore, TempDir) {
    let tmp = TempDir::new().expect("temp dir");
    let store = LocalIntentStore::open(tmp.path().join("intent.redb")).expect("open");
    (store, tmp)
}

fn b(raw: &[u8]) -> Bytes {
    Bytes::copy_from_slice(raw)
}

fn put(key: &[u8], value: &[u8]) -> TxnOp {
    TxnOp::Put { key: b(key), value: b(value) }
}

fn require(key: &[u8], expected: Option<&[u8]>) -> TxnOp {
    TxnOp::Require { key: b(key), expected: expected.map(b) }
}

/// Every key and value in the store.
async fn universe(store: &impl IntentStore) -> Universe {
    store
        .scan_prefix(b"")
        .await
        .expect("scan the whole store")
        .into_iter()
        .map(|(k, v)| (k.to_vec(), v.to_vec()))
        .collect()
}

fn describe(outcome: &Result<TxnOutcome, IntentStoreError>) -> String {
    format!("{outcome:?}")
}

fn is_committed(outcome: &Result<TxnOutcome, IntentStoreError>) -> bool {
    matches!(outcome, Ok(TxnOutcome::Committed))
}

fn is_conflict(outcome: &Result<TxnOutcome, IntentStoreError>) -> bool {
    matches!(outcome, Ok(TxnOutcome::Conflict))
}

// -----------------------------------------------------------------------------
// A satisfied Require commits every op of the batch atomically.
// -----------------------------------------------------------------------------

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN a head at `H1`, a stop sentinel and a restart counter
/// WHEN a batch leads with `Require(head == H1)` and then writes the next head
///      and a revision, deletes the sentinel and increments the counter
/// THEN the outcome is `Committed` and the store holds exactly the expected
///      universe: every op landed together.
#[tokio::test]
#[should_panic(expected = "a batch whose Require is satisfied must commit every op")]
async fn a_satisfied_require_commits_every_op_of_the_batch() {
    let (store, _tmp) = open();
    store.put(HEAD, b"H1").await.expect("seed head");
    store.put(STOP, b"").await.expect("seed stop");
    store.put(b"workloads/other/current", b"untouched").await.expect("seed another workload");

    let before = universe(&store).await;

    let outcome = store
        .txn(vec![
            require(HEAD, Some(b"H1")),
            put(HEAD, b"H2"),
            put(REVISION, b"R2"),
            TxnOp::Delete { key: b(STOP) },
            TxnOp::IncrementU64 { key: b(b"workloads/payments/generation") },
        ])
        .await;

    assert!(
        is_committed(&outcome),
        "a batch whose Require is satisfied must commit every op; got {}",
        describe(&outcome),
    );

    let mut expected = before;
    expected.insert(HEAD.to_vec(), b"H2".to_vec());
    expected.insert(REVISION.to_vec(), b"R2".to_vec());
    expected.remove(STOP);
    expected.insert(b"workloads/payments/generation".to_vec(), 1u64.to_be_bytes().to_vec());
    assert_eq!(
        universe(&store).await,
        expected,
        "a satisfied Require batch must land every op and touch no other key",
    );
}

// -----------------------------------------------------------------------------
// One failed Require: Conflict, no write, no watch event.
// -----------------------------------------------------------------------------

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN a head at `H1`
/// WHEN a batch writes keys on both sides of a `Require(head == H0)` that does
///      not hold (the stale read of a racing transition)
/// THEN the outcome is `Ok(Conflict)` and the store universe is unchanged: no
///      op of the batch landed, including the ones listed before the Require.
#[tokio::test]
#[should_panic(expected = "a batch with one failed Require must return Ok(Conflict); got")]
async fn a_failed_require_conflicts_and_writes_nothing() {
    let (store, _tmp) = open();
    store.put(HEAD, b"H1").await.expect("seed head");
    let before = universe(&store).await;

    let outcome = store
        .txn(vec![
            put(b"workloads/payments/before-the-guard", b"x"),
            require(HEAD, Some(b"H0")),
            put(HEAD, b"H2"),
            put(REVISION, b"R2"),
        ])
        .await;

    assert!(
        is_conflict(&outcome),
        "a batch with one failed Require must return Ok(Conflict); got {}",
        describe(&outcome),
    );
    assert_eq!(
        universe(&store).await,
        before,
        "a failed Require must leave every key of the store unchanged",
    );
}

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN a head at `H1` and a watcher over the whole store
/// WHEN a batch with a failed Require is rejected and then a sentinel key is
///      written
/// THEN the first event the watcher sees is the sentinel: the rejected batch
///      emitted no event (ordering, not timing, is the oracle).
#[tokio::test]
#[should_panic(expected = "before any event is judged")]
async fn a_failed_require_emits_no_watch_event() {
    let (store, _tmp) = open();
    store.put(HEAD, b"H1").await.expect("seed head");
    let mut watch = store.watch(b"").await.expect("watch subscribe");

    let outcome = store.txn(vec![require(HEAD, Some(b"H0")), put(HEAD, b"H2")]).await;
    assert!(
        is_conflict(&outcome),
        "a batch with one failed Require must return Ok(Conflict) before any event is judged; got {}",
        describe(&outcome),
    );

    store.put(b"sentinel", b"s").await.expect("write the sentinel");
    let first = timeout(Duration::from_secs(5), watch.next())
        .await
        .expect("the sentinel write must reach the watcher")
        .expect("the watch stream is open");
    assert_eq!(
        first,
        IntentSubscriptionEvent::Changed { key: b(b"sentinel"), value: Some(b(b"s")) },
        "a rejected Require batch must emit no watch event before the sentinel",
    );
}

// -----------------------------------------------------------------------------
// expected = None requires absence.
// -----------------------------------------------------------------------------

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN a head key that is absent
/// WHEN a create batch leads with `Require(head == None)`
/// THEN it commits, and a second identical create then conflicts with no write:
///      `None` requires the key to be absent.
#[tokio::test]
#[should_panic(expected = "Require(expected: None) on an absent key must commit")]
async fn require_none_holds_only_while_the_key_is_absent() {
    let (store, _tmp) = open();

    let first = store.txn(vec![require(HEAD, None), put(HEAD, b"H1"), put(REVISION, b"R1")]).await;
    assert!(
        is_committed(&first),
        "Require(expected: None) on an absent key must commit; got {}",
        describe(&first),
    );
    let after_first = universe(&store).await;
    assert_eq!(
        after_first.get(HEAD),
        Some(&b"H1".to_vec()),
        "the create must have written the head"
    );

    let second = store.txn(vec![require(HEAD, None), put(HEAD, b"H-second"), put(STOP, b"")]).await;
    assert!(
        is_conflict(&second),
        "Require(expected: None) on a present key must return Ok(Conflict); got {}",
        describe(&second),
    );
    assert_eq!(
        universe(&store).await,
        after_first,
        "a Require(None) that fails must leave every key unchanged",
    );
}

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN an absent key
/// WHEN a batch requires it to hold a value
/// THEN it conflicts with no write: `Some(v)` never matches an absent key.
#[tokio::test]
#[should_panic(expected = "Require(expected: Some) on an absent key must return Ok(Conflict)")]
async fn require_some_conflicts_on_an_absent_key() {
    let (store, _tmp) = open();
    let outcome = store.txn(vec![require(HEAD, Some(b"H1")), put(REVISION, b"R1")]).await;
    assert!(
        is_conflict(&outcome),
        "Require(expected: Some) on an absent key must return Ok(Conflict); got {}",
        describe(&outcome),
    );
    assert!(
        universe(&store).await.is_empty(),
        "a failed Require on an empty store must leave the store empty",
    );
}

// -----------------------------------------------------------------------------
// Require is judged against the state before any write of the same batch.
// -----------------------------------------------------------------------------

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN an absent key `K`
/// WHEN a batch writes `K` and then requires `K == None`
/// THEN it commits, because the Require sees the pre-batch state (absent)
///      whatever the batch writes before it.
#[tokio::test]
#[should_panic(expected = "Put(K) then Require(K == None)")]
async fn a_require_sees_the_state_before_the_batch_writes_its_key() {
    let (store, _tmp) = open();

    let outcome = store.txn(vec![put(HEAD, b"H1"), require(HEAD, None)]).await;
    assert!(
        is_committed(&outcome),
        "a Require is judged against the pre-batch state: Put(K) then Require(K == None) \
         on an absent K must commit; got {}",
        describe(&outcome),
    );
    assert_eq!(
        universe(&store).await.get(HEAD),
        Some(&b"H1".to_vec()),
        "the committed batch must have written the key it also required absent",
    );
}

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN an absent key `K`
/// WHEN a batch writes `V` to `K` and then requires `K == V`
/// THEN it conflicts with no write: the batch's own earlier write does not
///      satisfy a later Require.
#[tokio::test]
#[should_panic(expected = "a Require must not see the batch's own earlier write")]
async fn a_require_is_not_satisfied_by_an_earlier_write_of_the_same_batch() {
    let (store, _tmp) = open();

    let outcome = store.txn(vec![put(HEAD, b"H1"), require(HEAD, Some(b"H1"))]).await;
    assert!(
        is_conflict(&outcome),
        "a Require must not see the batch's own earlier write: Put(K, V) then \
         Require(K == V) on an absent K must return Ok(Conflict); got {}",
        describe(&outcome),
    );
    assert!(universe(&store).await.is_empty(), "the conflicting batch must leave the store empty",);
}

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN a head at `H1`
/// WHEN a batch overwrites it and then requires the value it held before the
///      batch, and a second batch deletes it and then requires the same value
/// THEN both commit: the Require reads the pre-batch value even after an
///      overwrite or a delete of its key.
#[tokio::test]
#[should_panic(expected = "Put(K, new) then Require(K == old) must commit")]
async fn a_require_reads_the_pre_batch_value_after_an_overwrite_or_delete() {
    let (store, _tmp) = open();
    store.put(HEAD, b"H1").await.expect("seed head");

    let overwrite = store.txn(vec![put(HEAD, b"H2"), require(HEAD, Some(b"H1"))]).await;
    assert!(
        is_committed(&overwrite),
        "Put(K, new) then Require(K == old) must commit against the pre-batch state; got {}",
        describe(&overwrite),
    );
    assert_eq!(universe(&store).await.get(HEAD), Some(&b"H2".to_vec()), "the overwrite must land");

    let delete = store.txn(vec![TxnOp::Delete { key: b(HEAD) }, require(HEAD, Some(b"H2"))]).await;
    assert!(
        is_committed(&delete),
        "Delete(K) then Require(K == old) must commit against the pre-batch state; got {}",
        describe(&delete),
    );
    assert!(
        !universe(&store).await.contains_key(HEAD),
        "the delete in the same batch as its Require must land",
    );
}

// -----------------------------------------------------------------------------
// Racing transitions: exactly one commits.
// -----------------------------------------------------------------------------

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN a head every contender has read at the same value (or none, for a
///       create race), over several contender counts and key shapes
/// WHEN N transitions race, each `Require(head == the bytes it read)` plus a
///      write of its own head value and its own marker
/// THEN exactly one commits and N-1 get `Ok(Conflict)`; the head holds the
///      winner's value and only the winner's marker exists (counts are the
///      oracle; no timing is asserted).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "exactly one of")]
async fn of_n_racing_transitions_exactly_one_commits() {
    struct Shape {
        head: &'static [u8],
        seeded: Option<&'static [u8]>,
    }
    let shapes = [
        Shape { head: b"workloads/payments/current", seeded: Some(b"H1") },
        Shape { head: b"workloads/other-workload/current", seeded: None },
    ];

    for shape in &shapes {
        for n in [2usize, 5, 16] {
            let tmp = TempDir::new().expect("temp dir");
            let store =
                Arc::new(LocalIntentStore::open(tmp.path().join("intent.redb")).expect("open"));
            if let Some(seed) = shape.seeded {
                store.put(shape.head, seed).await.expect("seed head");
            }
            // Every contender read the head before any of them wrote.
            let read = store.get(shape.head).await.expect("read head");

            let mut set = tokio::task::JoinSet::new();
            for i in 0..n {
                let store = Arc::clone(&store);
                let read = read.clone();
                let head = shape.head;
                set.spawn(async move {
                    let marker = format!("marker-{i}");
                    let outcome = store
                        .txn(vec![
                            TxnOp::Require { key: b(head), expected: read },
                            put(head, format!("winner-{i}").as_bytes()),
                            put(marker.as_bytes(), b"m"),
                        ])
                        .await;
                    (i, outcome)
                });
            }

            let mut committed = Vec::new();
            let mut conflicted = 0usize;
            while let Some(joined) = set.join_next().await {
                let (i, outcome) = joined.expect("contender task");
                if is_committed(&outcome) {
                    committed.push(i);
                } else if is_conflict(&outcome) {
                    conflicted += 1;
                }
            }

            assert_eq!(
                committed.len(),
                1,
                "exactly one of {n} racing transitions over {} must commit; committed: {committed:?}",
                String::from_utf8_lossy(shape.head),
            );
            assert_eq!(
                conflicted,
                n - 1,
                "the other {n} - 1 racing transitions over {} must get Ok(Conflict)",
                String::from_utf8_lossy(shape.head),
            );

            let winner = committed.first().copied().unwrap_or(usize::MAX);
            let after = universe(store.as_ref()).await;
            let expected: Universe = [
                (shape.head.to_vec(), format!("winner-{winner}").into_bytes()),
                (format!("marker-{winner}").into_bytes(), b"m".to_vec()),
            ]
            .into_iter()
            .collect();
            assert_eq!(
                after, expected,
                "the head must hold the winner's value and only the winner's marker may exist",
            );
        }
    }
}

// -----------------------------------------------------------------------------
// A batch without a Require is unchanged.
// -----------------------------------------------------------------------------

/// CONTRACT_SHAPE: bounded-change.
///
/// GIVEN a store with a stop sentinel
/// WHEN a batch with no `Require` puts, deletes and increments
/// THEN it commits and lands every op: the pre-existing behaviour holds.
#[tokio::test]
async fn a_batch_without_a_require_commits_as_before() {
    let (store, _tmp) = open();
    store.put(STOP, b"").await.expect("seed stop");

    let outcome = store
        .txn(vec![
            put(HEAD, b"H1"),
            TxnOp::Delete { key: b(STOP) },
            TxnOp::IncrementU64 { key: b(b"workloads/payments/generation") },
        ])
        .await
        .expect("txn without a Require");
    assert!(
        matches!(outcome, TxnOutcome::Committed),
        "a batch with no Require must commit unconditionally; got {outcome:?}",
    );

    let expected: Universe = [
        (HEAD.to_vec(), b"H1".to_vec()),
        (b"workloads/payments/generation".to_vec(), 1u64.to_be_bytes().to_vec()),
    ]
    .into_iter()
    .collect();
    assert_eq!(universe(&store).await, expected, "a Require-free batch must land every op");
}
