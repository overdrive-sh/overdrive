//! `LocalIntentStore::open_in_memory` contract (feature-delta § "In-memory stores for scenarios").
//!
//! Port-to-port: every assertion drives the `IntentStore` trait the in-memory store implements,
//! exactly as the on-disk store is driven. The contract pinned: same `IntentStore` behaviour as
//! `open`; nothing is created on disk; the contents end with the value; two instances share no
//! state.

use std::collections::BTreeSet;
use std::path::Path;

use bytes::Bytes;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_store_local::LocalIntentStore;

/// Names of the `.redb` files directly under `dir`.
fn redb_files(dir: &Path) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| {
                    Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("redb"))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A value written can be read back on the same instance; an absent key reads as absent; a
/// deleted key reads as absent.
#[tokio::test]
async fn a_value_written_can_be_read_back_and_a_deleted_one_is_absent() {
    let store = LocalIntentStore::open_in_memory().expect("open in memory");

    store.put(b"workloads/payments", b"spec-bytes-v1").await.expect("put");
    assert_eq!(
        store.get(b"workloads/payments").await.expect("get"),
        Some(Bytes::from_static(b"spec-bytes-v1"))
    );
    assert_eq!(store.get(b"workloads/absent").await.expect("get"), None);

    store.delete(b"workloads/payments").await.expect("delete");
    assert_eq!(store.get(b"workloads/payments").await.expect("get"), None);
}

/// Opening creates no `.redb` file in the working directory or the temp directory.
#[tokio::test]
async fn opening_creates_no_file_on_disk() {
    let cwd = std::env::current_dir().expect("cwd");
    let temp = std::env::temp_dir();
    let (cwd_before, temp_before) = (redb_files(&cwd), redb_files(&temp));

    let store = LocalIntentStore::open_in_memory().expect("open in memory");
    store.put(b"workloads/payments", b"spec-bytes-v1").await.expect("put");

    assert_eq!(redb_files(&cwd), cwd_before, "no redb file appeared in the working directory");
    assert_eq!(redb_files(&temp), temp_before, "no redb file appeared in the temp directory");
}

/// Two instances share no state, and a new instance starts empty: the contents end with the value.
#[tokio::test]
async fn independent_instances_share_no_state_and_contents_end_with_the_value() {
    let first = LocalIntentStore::open_in_memory().expect("open in memory");
    let second = LocalIntentStore::open_in_memory().expect("open in memory");

    first.put(b"workloads/payments", b"from-first").await.expect("put");
    assert_eq!(second.get(b"workloads/payments").await.expect("get"), None);

    second.put(b"workloads/payments", b"from-second").await.expect("put");
    assert_eq!(
        first.get(b"workloads/payments").await.expect("get"),
        Some(Bytes::from_static(b"from-first"))
    );

    drop(first);
    let third = LocalIntentStore::open_in_memory().expect("open in memory");
    assert_eq!(third.get(b"workloads/payments").await.expect("get"), None);
}
