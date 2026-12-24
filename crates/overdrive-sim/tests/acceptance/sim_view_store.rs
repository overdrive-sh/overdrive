//! Acceptance — `SimViewStore` is a lossless CBOR-byte cache for arbitrary
//! `View` values per ADR-0035 §2 / wave-decisions §D6
//! `ViewStoreRoundtripIsLossless`.
//!
//! Step 01-03 contract: `SimViewStore::write_through(name, t, &v)` followed
//! by `bulk_load::<V>(name).get(&t)` returns `Some(v)` byte-equal to the
//! original `v` after a CBOR encode → decode roundtrip. `delete(name, t)`
//! removes the row from subsequent `bulk_load`. `probe()` succeeds on a
//! fresh store and leaves no residual rows.
//!
//! The `SimViewStore` here is a port-to-port driving boundary: the
//! `Arc<dyn ViewStore>` surface is what the `ReconcilerRuntime` (step
//! 01-06) holds; tests exercise it through that surface, not through
//! private internals.

use std::collections::BTreeMap;
use std::sync::Arc;

use proptest::prelude::*;
use serde::{Deserialize, Serialize};

use overdrive_control_plane::view_store::{ViewStore, ViewStoreExt};
use overdrive_core::reconcilers::TargetResource;
use overdrive_sim::adapters::view_store::SimViewStore;

use overdrive_testing::placement;

placement!(host_pure);

/// Fixed `&'static str` reconciler name for the proptest. The
/// `refactor-reconciler-static-name` RCA makes reconciler names a
/// compile-time anchor; the round-trip property is over arbitrary
/// `View` values under a fixed name (which mirrors how the production
/// runtime calls `ViewStore` — every call site is anchored to a
/// `Reconciler::NAME` const). A previous version of this proptest
/// generated arbitrary `ReconcilerName` values, but the new
/// `&'static str` signature on `ViewStore::write_through_bytes` makes
/// that shape uncompilable by construction — exactly the type-system
/// guarantee the refactor was meant to encode.
const FIXED_RECONCILER_NAME: &str = "proptest-reconciler";

/// Test-local View shape — small enough to keep proptest cases fast,
/// rich enough to exercise CBOR encode/decode of nested data
/// (`Vec<u8>`, `BTreeMap`, optional fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
struct TestView {
    counter: u64,
    label: String,
    tags: BTreeMap<String, u32>,
    blob: Vec<u8>,
}

prop_compose! {
    fn arb_test_view()(
        counter in any::<u64>(),
        label in "[a-z]{0,16}",
        tag_keys in prop::collection::vec("[a-z]{1,8}", 0..4),
        tag_vals in prop::collection::vec(any::<u32>(), 0..4),
        blob in prop::collection::vec(any::<u8>(), 0..32),
    ) -> TestView {
        let n = tag_keys.len().min(tag_vals.len());
        let tags = tag_keys.into_iter().take(n).zip(tag_vals.into_iter().take(n)).collect();
        TestView { counter, label, tags, blob }
    }
}

prop_compose! {
    fn arb_target()(s in "[a-zA-Z0-9_-]{1,16}") -> TargetResource {
        TargetResource::new(&format!("workload/{s}")).expect("valid by construction")
    }
}

proptest! {
    /// `SimViewStoreRoundtripIsLossless` (ADR-0035 §6 / wave-decisions §D6).
    /// Write-through then bulk-load returns a `View` byte-equal to the
    /// original under CBOR roundtrip.
    #[test]
    fn sim_view_store_roundtrip_is_lossless_under_proptest(
        target in arb_target(),
        view in arb_test_view(),
    ) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime");
        let store: Arc<dyn ViewStore> = Arc::new(SimViewStore::new());

        rt.block_on(async {
            // Earned-Trust probe on a fresh store always succeeds and
            // leaves no residual state.
            store.probe().await.expect("probe must succeed on fresh store");

            // Write-through, then bulk-load, then assert byte-equal under
            // CBOR roundtrip.
            ViewStoreExt::write_through(&*store, FIXED_RECONCILER_NAME, &target, &view)
                .await
                .expect("write_through must succeed on healthy store");

            let loaded: BTreeMap<TargetResource, TestView> =
                ViewStoreExt::bulk_load(&*store, FIXED_RECONCILER_NAME)
                    .await
                    .expect("bulk_load must succeed on healthy store");

            prop_assert_eq!(loaded.get(&target), Some(&view),
                "bulk_load must return the value just written");

            // Delete removes the row from a subsequent bulk_load.
            store.delete(FIXED_RECONCILER_NAME, &target).await
                .expect("delete must succeed");
            let loaded_after_delete: BTreeMap<TargetResource, TestView> =
                ViewStoreExt::bulk_load(&*store, FIXED_RECONCILER_NAME)
                    .await
                    .expect("bulk_load must succeed after delete");
            prop_assert!(!loaded_after_delete.contains_key(&target),
                "deleted row must not appear in subsequent bulk_load");

            // Probe still succeeds after the round-trip / delete cycle
            // and leaves no residual rows under the same name.
            store.probe().await.expect("probe must still succeed");
            let after_probe: BTreeMap<TargetResource, TestView> =
                ViewStoreExt::bulk_load(&*store, FIXED_RECONCILER_NAME)
                    .await
                    .expect("bulk_load must succeed after probe");
            prop_assert!(after_probe.is_empty(),
                "probe must leave no residual rows under user-visible names");

            Ok(())
        })?;
    }
}

// ---------------------------------------------------------------------------
// Fsync failure: a failed write persists nothing, and the next write after the clear succeeds
// ---------------------------------------------------------------------------

use overdrive_control_plane::view_store::ViewStoreError;

fn workload(id: &str) -> TargetResource {
    TargetResource::new(&format!("workload/{id}")).expect("valid by construction")
}

fn test_view(counter: u64) -> TestView {
    TestView { counter, ..TestView::default() }
}

async fn loaded(store: &SimViewStore) -> BTreeMap<TargetResource, TestView> {
    ViewStoreExt::bulk_load(store, FIXED_RECONCILER_NAME).await.expect("bulk_load succeeds")
}

/// Contract (#18, the `ViewStore` port): with the fsync failure injected, `write_through` returns
/// `FsyncFailed` and persists nothing, whether the target already held a view or not; `bulk_load`
/// returns the last successful view of each target, and the probe fails with the same cause; once
/// the failure is cleared the next `write_through` succeeds and is what `bulk_load` returns.
/// Oracle: the results of the port's own operations. `CONTRACT_SHAPE`: bounded-change.
#[tokio::test(flavor = "current_thread")]
async fn a_failed_write_persists_nothing_and_the_next_write_after_the_clear_succeeds() {
    let store = SimViewStore::new();
    let held = workload("held");
    let fresh = workload("fresh");
    ViewStoreExt::write_through(&store, FIXED_RECONCILER_NAME, &held, &test_view(1))
        .await
        .expect("a healthy store accepts the write");

    store.inject_fsync_failure();
    let over_held =
        ViewStoreExt::write_through(&store, FIXED_RECONCILER_NAME, &held, &test_view(2)).await;
    let over_fresh =
        ViewStoreExt::write_through(&store, FIXED_RECONCILER_NAME, &fresh, &test_view(3)).await;
    assert!(
        matches!(over_held, Err(ViewStoreError::FsyncFailed { .. })),
        "a write over a held view fails with the fsync failure: {over_held:?}"
    );
    assert!(
        matches!(over_fresh, Err(ViewStoreError::FsyncFailed { .. })),
        "a write to a new target fails with the fsync failure: {over_fresh:?}"
    );
    assert!(store.probe().await.is_err(), "the probe fails while the fsync failure is armed");
    assert_eq!(
        loaded(&store).await,
        BTreeMap::from([(held.clone(), test_view(1))]),
        "bulk_load returns the last successful view; the failed writes persisted nothing"
    );

    store.clear_fsync_failure();
    ViewStoreExt::write_through(&store, FIXED_RECONCILER_NAME, &held, &test_view(2))
        .await
        .expect("the next write after the clear succeeds");
    ViewStoreExt::write_through(&store, FIXED_RECONCILER_NAME, &fresh, &test_view(3))
        .await
        .expect("a write to the new target succeeds after the clear");
    assert_eq!(
        loaded(&store).await,
        BTreeMap::from([(held, test_view(2)), (fresh, test_view(3))]),
        "bulk_load returns what the writes after the clear stored"
    );
}

#[derive(Debug, Clone)]
enum StoreOp {
    Write { target: usize, counter: u64 },
    Arm,
    Clear,
}

fn arb_store_op() -> impl Strategy<Value = StoreOp> {
    prop_oneof![
        4 => (0..3_usize, any::<u64>()).prop_map(|(target, counter)| StoreOp::Write { target, counter }),
        1 => Just(StoreOp::Arm),
        1 => Just(StoreOp::Clear),
    ]
}

proptest! {
    /// Contract (#18): over any sequence of writes with the fsync failure armed and cleared, a
    /// write succeeds exactly when the failure is not armed, and `bulk_load` always returns the
    /// last successful write of each target (a model of the port's contract).
    #[test]
    fn bulk_load_returns_the_last_successful_write_under_any_fsync_failure_sequence(
        ops in prop::collection::vec(arb_store_op(), 1..24),
    ) {
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("tokio runtime");
        rt.block_on(async {
            let store = SimViewStore::new();
            let targets = [workload("a"), workload("b"), workload("c")];
            let mut armed = false;
            let mut model: BTreeMap<TargetResource, TestView> = BTreeMap::new();
            for op in ops {
                match op {
                    StoreOp::Arm => {
                        store.inject_fsync_failure();
                        armed = true;
                    }
                    StoreOp::Clear => {
                        store.clear_fsync_failure();
                        armed = false;
                    }
                    StoreOp::Write { target, counter } => {
                        let target = &targets[target];
                        let view = test_view(counter);
                        let outcome = ViewStoreExt::write_through(
                            &store, FIXED_RECONCILER_NAME, target, &view,
                        ).await;
                        prop_assert_eq!(outcome.is_ok(), !armed);
                        if outcome.is_ok() {
                            model.insert(target.clone(), view);
                        }
                    }
                }
                prop_assert_eq!(loaded(&store).await, model.clone());
            }
            Ok(())
        })?;
    }
}
