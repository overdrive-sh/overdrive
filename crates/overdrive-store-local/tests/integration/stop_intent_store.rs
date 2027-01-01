//! The intent-store primitives the durable stop intent stands on (ADR-0440, ADR-0446; feature-delta
//! sections 3.4d and 3.4g), exercised on the real redb `LocalIntentStore` with the intent's own key
//! and envelope bytes.
//!
//! `CONTRACT_SHAPE`: bounded-change. Universe: the one allocation's intent key; every delta is one of
//! {none to value, value to replacement, value to none, none}. The five ports' one concrete adapter
//! is not pinned by the delta (name, crate and constructor), so the port-level conformance of
//! `commit`, `withdraw` and `record` is COMPILED-AT-ACTIVATION; what this file proves is the
//! guarantee those operations are defined over: insert-if-absent is first-writer-wins, and a
//! `Require`-led transaction commits for exactly one of two racers that read the same bytes. All
//! scenarios hold at HEAD and must keep holding: they are guards.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use overdrive_core::aggregate::IntentKey;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::traits::intent_store::{IntentStore, PutOutcome, TxnOp, TxnOutcome};
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState, StopDecider, StopIntentV1};
use overdrive_core::transition_reason::{StopReason, StoppedBy, TerminalCondition};
use overdrive_core::wall_clock::UnixInstant;
use overdrive_store_local::LocalIntentStore;
use tempfile::TempDir;

fn workload() -> WorkloadId {
    "payments".parse().expect("workload id")
}

fn alloc() -> AllocationId {
    AllocationId::new("alloc-00000001").expect("alloc id")
}

fn intent(by: StoppedBy, state: IntentState, at: u64) -> Vec<u8> {
    let fact = StopIntentV1 {
        allocation: alloc(),
        recorded_at: UnixInstant::from_unix_duration(Duration::from_secs(at)),
        end: IntendedEnd::Stopped {
            reason: StopReason::Stopped { by },
            terminal: Some(TerminalCondition::Stopped { by }),
            decider: match by {
                StoppedBy::LivenessProbe => StopDecider::LivenessProbe,
                StoppedBy::StartupProbe => StopDecider::StartupProbe,
                _ => StopDecider::Operator,
            },
        },
        state,
    };
    fact.archive_for_store().expect("archives").to_vec()
}

fn key() -> Bytes {
    Bytes::copy_from_slice(IntentKey::for_workload_stopping(&workload(), &alloc()).as_bytes())
}

fn open(dir: &TempDir) -> Arc<LocalIntentStore> {
    Arc::new(LocalIntentStore::open(dir.path().join("intent.redb")).expect("open"))
}

/// Given two deciders racing to record the intent of one allocation
/// When both `put_if_absent` their own cause
/// Then exactly one inserts, the other is told the winner's bytes, and the key holds the winner's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_deciders_racing_one_allocation_leave_the_first_intent_standing() {
    for round in 0..16 {
        let dir = TempDir::new().expect("tempdir");
        let store = open(&dir);
        let operator = intent(StoppedBy::Operator, IntentState::Committed, 10);
        let probe = intent(StoppedBy::LivenessProbe, IntentState::Recorded, 10);
        let (a, b) = {
            let (s1, s2) = (Arc::clone(&store), Arc::clone(&store));
            let (o, p) = (operator.clone(), probe.clone());
            let k1 = key();
            let k2 = key();
            tokio::join!(
                tokio::spawn(async move { s1.put_if_absent(&k1, &o).await }),
                tokio::spawn(async move { s2.put_if_absent(&k2, &p).await }),
            )
        };
        let (a, b) = (a.expect("joins").expect("put"), b.expect("joins").expect("put"));
        let standing = store.get(&key()).await.expect("get").expect("a key stands").to_vec();
        match (a, b) {
            (PutOutcome::Inserted, PutOutcome::KeyExists { existing }) => {
                assert_eq!(standing, operator, "round {round}: the operator won");
                assert_eq!(
                    existing.to_vec(),
                    operator,
                    "round {round}: the loser is told the winner"
                );
            }
            (PutOutcome::KeyExists { existing }, PutOutcome::Inserted) => {
                assert_eq!(standing, probe, "round {round}: the probe won");
                assert_eq!(existing.to_vec(), probe, "round {round}: the loser is told the winner");
            }
            other => panic!("round {round}: not exactly one inserter: {other:?}"),
        }
    }
}

/// Given a `Recorded` probe intent
/// When a non-probe decider supersedes it with a transaction led by `Require` of the bytes it read
/// Then the key holds the superseding intent, and the same transaction run again conflicts.
#[tokio::test]
async fn a_supersession_transaction_replaces_the_recorded_intent_once() {
    let dir = TempDir::new().expect("tempdir");
    let store = open(&dir);
    let recorded = intent(StoppedBy::LivenessProbe, IntentState::Recorded, 10);
    let superseding = intent(StoppedBy::Operator, IntentState::Committed, 20);
    store.put(&key(), &recorded).await.expect("record");
    let txn = || {
        vec![
            TxnOp::Require { key: key(), expected: Some(Bytes::from(recorded.clone())) },
            TxnOp::Put { key: key(), value: Bytes::from(superseding.clone()) },
        ]
    };
    assert!(matches!(store.txn(txn()).await.expect("txn"), TxnOutcome::Committed));
    assert_eq!(store.get(&key()).await.expect("get").expect("stands").to_vec(), superseding);
    assert!(
        matches!(store.txn(txn()).await.expect("txn"), TxnOutcome::Conflict),
        "the bytes read are stale after the supersession"
    );
    assert_eq!(store.get(&key()).await.expect("get").expect("stands").to_vec(), superseding);
}

/// Given a `Recorded` probe intent
/// When a withdrawal is a transaction led by `Require` of the bytes it read and ending in `Delete`
/// Then it deletes exactly that value: a changed value, or no key, deletes nothing.
#[tokio::test]
async fn a_withdrawal_transaction_deletes_only_the_value_it_read() {
    let dir = TempDir::new().expect("tempdir");
    let store = open(&dir);
    let recorded = intent(StoppedBy::LivenessProbe, IntentState::Recorded, 10);
    let committed = intent(StoppedBy::LivenessProbe, IntentState::Committed, 10);
    let withdraw = || {
        vec![
            TxnOp::Require { key: key(), expected: Some(Bytes::from(recorded.clone())) },
            TxnOp::Delete { key: key() },
        ]
    };
    assert!(
        matches!(store.txn(withdraw()).await.expect("txn"), TxnOutcome::Conflict),
        "no key stands: nothing to delete"
    );
    store.put(&key(), &committed).await.expect("commit");
    assert!(matches!(store.txn(withdraw()).await.expect("txn"), TxnOutcome::Conflict));
    assert_eq!(
        store
            .get(&key())
            .await
            .expect("get")
            .expect("a committed intent is not withdrawn")
            .to_vec(),
        committed
    );
    store.put(&key(), &recorded).await.expect("record");
    assert!(matches!(store.txn(withdraw()).await.expect("txn"), TxnOutcome::Committed));
    assert_eq!(store.get(&key()).await.expect("get"), None, "the withdrawn intent is gone");
}

/// Given a commit and a withdrawal that both read the same `Recorded` bytes
/// When both run their `Require`-led transactions together
/// Then exactly one commits, and the key is the commit's value or absent accordingly.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_commit_and_a_withdrawal_over_the_same_read_have_one_winner() {
    for round in 0..16 {
        let dir = TempDir::new().expect("tempdir");
        let store = open(&dir);
        let recorded = intent(StoppedBy::LivenessProbe, IntentState::Recorded, 10);
        let committed = intent(StoppedBy::LivenessProbe, IntentState::Committed, 10);
        store.put(&key(), &recorded).await.expect("record");
        let commit = vec![
            TxnOp::Require { key: key(), expected: Some(Bytes::from(recorded.clone())) },
            TxnOp::Put { key: key(), value: Bytes::from(committed.clone()) },
        ];
        let withdraw = vec![
            TxnOp::Require { key: key(), expected: Some(Bytes::from(recorded.clone())) },
            TxnOp::Delete { key: key() },
        ];
        let (s1, s2) = (Arc::clone(&store), Arc::clone(&store));
        let (c, w) = tokio::join!(
            tokio::spawn(async move { s1.txn(commit).await }),
            tokio::spawn(async move { s2.txn(withdraw).await }),
        );
        let (c, w) = (c.expect("joins").expect("txn"), w.expect("joins").expect("txn"));
        let standing = store.get(&key()).await.expect("get").map(|b| b.to_vec());
        match (c, w) {
            (TxnOutcome::Committed, TxnOutcome::Conflict) => {
                assert_eq!(standing, Some(committed), "round {round}: the commit won");
            }
            (TxnOutcome::Conflict, TxnOutcome::Committed) => {
                assert_eq!(standing, None, "round {round}: the withdrawal won");
            }
            _ => panic!("round {round}: not exactly one winner"),
        }
    }
}

/// Given the end's writer clearing the key in any state, or twice
/// When it deletes
/// Then the key is gone and an absent key is `Ok`.
#[tokio::test]
async fn a_clear_is_an_idempotent_delete_in_every_state() {
    let dir = TempDir::new().expect("tempdir");
    let store = open(&dir);
    store.delete(&key()).await.expect("clearing an absent key is Ok");
    for state in [IntentState::Recorded, IntentState::Committed] {
        store.put(&key(), &intent(StoppedBy::Operator, state, 10)).await.expect("write");
        store.delete(&key()).await.expect("clear");
        assert_eq!(store.get(&key()).await.expect("get"), None, "{state:?} cleared");
        store.delete(&key()).await.expect("a second clear is Ok");
    }
}

/// Given a stop intent standing beside a workload's other keys
/// When the workload prefix is scanned the way the boot walks and the workload scan do
/// Then the intent's key is returned by the raw prefix scan and no classifier takes it for a
/// workload record.
#[tokio::test]
async fn a_stop_intent_is_visible_to_a_prefix_scan_and_to_no_record_classifier() {
    let dir = TempDir::new().expect("tempdir");
    let store = open(&dir);
    store.put(&key(), &intent(StoppedBy::Operator, IntentState::Committed, 10)).await.expect("put");
    let scanned = store.scan_prefix(IntentKey::workload_prefix()).await.expect("scan");
    let keys: Vec<_> = scanned.iter().map(|(k, _)| k.to_vec()).collect();
    assert!(keys.contains(&key().to_vec()), "the raw scan returns the intent key");
    for k in &keys {
        assert!(!IntentKey::is_canonical_workload_record(k));
        assert!(!IntentKey::is_lineage_key(k));
    }
}
