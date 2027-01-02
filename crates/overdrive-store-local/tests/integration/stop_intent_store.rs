//! The intent key of a durable stop intent (ADR-0440, ADR-0446; feature-delta sections 3.4d and
//! 3.4g), exercised on the real redb `LocalIntentStore` with the intent's own key and envelope
//! bytes.
//!
//! `CONTRACT_SHAPE`: bounded-change. Universe: the keys a workload-prefix scan returns. The store
//! primitives a stop intent stands on (`put_if_absent`, `Require`-led transactions, `delete`) are
//! covered in `tests/acceptance/put_if_absent.rs` and `txn_require.rs`; the port's operations over
//! them in the control plane's `stop_intent/port.rs`. The scenario holds at HEAD and must keep
//! holding: it is a guard.

use std::time::Duration;

use bytes::Bytes;
use overdrive_core::aggregate::IntentKey;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::traits::intent_store::IntentStore;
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
            decider: StopDecider::Operator,
        },
        state,
    };
    fact.archive_for_store().expect("archives").to_vec()
}

fn key() -> Bytes {
    Bytes::copy_from_slice(IntentKey::for_workload_stopping(&workload(), &alloc()).as_bytes())
}

fn open(dir: &TempDir) -> LocalIntentStore {
    LocalIntentStore::open(dir.path().join("intent.redb")).expect("open")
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
