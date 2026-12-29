//! Acceptance tests for `LocalObservationStore` — step 03-06.
//!
//! `LocalObservationStore` is the redb-backed `ObservationStore` impl that
//! replaces `SimObservationStore` in the Phase 1 production server wiring
//! per ADR-0012 (revised 2026-04-24). These tests prove:
//!
//! 1. Write-then-read works within a single process lifetime for both
//!    row classes (`AllocStatusRow`, `NodeHealthRow`).
//! 2. **Restart round-trip** — objection-(1) regression gate. Writes
//!    persist across store `drop` + `LocalObservationStore::open` reopen
//!    against the same redb file.
//! 3. Subscription delivery: `subscribe_all_events()` then `write` delivers
//!    the row on the broadcast stream within bounded tokio poll time.
//!    Future-only contract — subscribers opened AFTER a write do not see
//!    the historical row.
//! 4. Overwrite on same key: writing twice for the same `AllocationId`
//!    leaves exactly one row.
//! 5. The `overdrive-sim` crate is absent from `overdrive-control-plane`'s
//!    runtime dependency graph (read from Cargo.toml directly).
//!
//! Real redb file I/O via `tempfile::TempDir` — matches the existing
//! `local_store_basic_ops` convention in this crate.

use std::time::Duration;

use futures::StreamExt;
use overdrive_core::UnixInstant;
use overdrive_core::id::{AllocationId, NodeId, Region, WorkloadId};
use overdrive_core::traits::driver::DriverType;
use overdrive_core::traits::observation_store::{
    AllocLifecyclePredecessor, AllocState, AllocStatusRow, LogicalTimestamp, NodeHealthRow,
    ObservationRow, ObservationStore, SubscriptionEvent, TransitionSource,
};
use overdrive_store_local::LocalObservationStore;
use tempfile::TempDir;
use tokio::time::timeout;

// ---------------------------------------------------------------------------
// Row helpers
// ---------------------------------------------------------------------------

fn alloc_row(alloc_id: &str, state: AllocState, counter: u64) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: AllocationId::new(alloc_id).expect("valid alloc id"),
        workload_id: WorkloadId::new("payments").expect("valid job id"),
        node_id: NodeId::new("control-plane-0").expect("valid node id"),
        state,
        updated_at: LogicalTimestamp {
            counter,
            writer: NodeId::new("control-plane-0").expect("valid writer node id"),
        },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: overdrive_core::aggregate::WorkloadKind::Service,
        listeners: Vec::new(),
        // GAP-1 subsidiary: None on Pending; fixed wall-clock otherwise.
        started_at: match state {
            AllocState::Pending => None,
            _ => Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        },
        // Host-netns observation fixture — no canonical workload
        // address (AllocStatusRowV2 additive field, GH #241).
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    }
}

fn node_row(node_id: &str, counter: u64) -> NodeHealthRow {
    NodeHealthRow {
        node_id: NodeId::new(node_id).expect("valid node id"),
        region: Region::new("local").expect("valid region"),
        last_heartbeat: LogicalTimestamp {
            counter,
            writer: NodeId::new(node_id).expect("valid writer node id"),
        },
    }
}

// ---------------------------------------------------------------------------
// AC 1 — write-then-read within a single process lifetime
// ---------------------------------------------------------------------------

#[tokio::test]
async fn write_then_read_alloc_status_within_lifetime() {
    let tmp = TempDir::new().expect("tempdir");
    let store = LocalObservationStore::open(tmp.path().join("observation"))
        .expect("open observation store");

    let row = alloc_row("alloc-1", AllocState::Running, 1);
    store
        .write_alloc_lifecycle(
            row.clone(),
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("write row");

    let rows = store.alloc_status_rows().await.expect("read alloc rows");
    assert_eq!(rows, vec![row], "single write must appear on read");
}

#[tokio::test]
async fn write_then_read_node_health_within_lifetime() {
    let tmp = TempDir::new().expect("tempdir");
    let store = LocalObservationStore::open(tmp.path().join("observation"))
        .expect("open observation store");

    let row = node_row("control-plane-0", 7);
    store
        .write(overdrive_core::traits::observation_store::ObservationWrite::NodeHealth(row.clone()))
        .await
        .expect("write row");

    let rows = store.node_health_rows().await.expect("read node rows");
    assert_eq!(rows, vec![row], "single write must appear on read");
}

// ---------------------------------------------------------------------------
// AC 2 — restart round-trip (objection-(1) regression gate)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn restart_round_trip_alloc_status() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("observation");

    let row_a = alloc_row("alloc-a", AllocState::Running, 1);
    let row_b = alloc_row("alloc-b", AllocState::Pending, 2);

    {
        let store = LocalObservationStore::open(&path).expect("open (lifetime 1)");
        store
            .write_alloc_lifecycle(row_a.clone(), TransitionSource::Reconciler)
            .await
            .expect("write row_a");
        store
            .write_alloc_lifecycle(row_b.clone(), TransitionSource::Driver(DriverType::Vm))
            .await
            .expect("write row_b");
        drop(store);
    }

    // New process lifetime — reopen the same redb file.
    let store2 = LocalObservationStore::open(&path).expect("open (lifetime 2)");
    let mut rows = store2.alloc_status_rows().await.expect("read after reopen");
    rows.sort_by(|a, b| a.alloc_id.as_str().cmp(b.alloc_id.as_str()));
    let occurrences_a = store2
        .alloc_lifecycle_occurrences(&row_a.alloc_id)
        .await
        .expect("read row_a occurrence after reopen");
    let occurrences_b = store2
        .alloc_lifecycle_occurrences(&row_b.alloc_id)
        .await
        .expect("read row_b occurrence after reopen");
    assert_eq!(occurrences_a.len(), 1);
    assert_eq!(occurrences_a[0].from, AllocLifecyclePredecessor::Absent);
    assert_eq!(occurrences_a[0].to, row_a.state);
    assert_eq!(occurrences_a[0].source, TransitionSource::Reconciler);
    assert_eq!(occurrences_b.len(), 1);
    assert_eq!(occurrences_b[0].from, AllocLifecyclePredecessor::Absent);
    assert_eq!(occurrences_b[0].to, row_b.state);
    assert_eq!(occurrences_b[0].source, TransitionSource::Driver(DriverType::Vm));
    assert_eq!(
        rows,
        vec![row_a, row_b],
        "rows written before drop must survive reopen (objection-(1) gate)"
    );
}

#[tokio::test]
async fn restart_round_trip_node_health() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("observation");

    let row = node_row("control-plane-0", 42);

    {
        let store = LocalObservationStore::open(&path).expect("open (lifetime 1)");
        store
            .write(overdrive_core::traits::observation_store::ObservationWrite::NodeHealth(
                row.clone(),
            ))
            .await
            .expect("write");
        drop(store);
    }

    let store2 = LocalObservationStore::open(&path).expect("open (lifetime 2)");
    let rows = store2.node_health_rows().await.expect("read after reopen");
    assert_eq!(rows, vec![row], "node health row must survive reopen");
}

// ---------------------------------------------------------------------------
// AC 3 — subscription delivery (future-only)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn subscribe_all_events_delivers_subsequent_writes() {
    let tmp = TempDir::new().expect("tempdir");
    let store = LocalObservationStore::open(tmp.path().join("observation"))
        .expect("open observation store");

    let mut sub = store.subscribe_all_events().await.expect("subscribe");

    let row = alloc_row("alloc-1", AllocState::Running, 1);
    let written = ObservationRow::AllocStatus(Box::new(row.clone()));
    store
        .write_alloc_lifecycle(
            row,
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("write after subscribe");

    let event = timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("subscription delivers within timeout")
        .expect("stream yields the row");
    // Single write, immediate drain — lag is structurally impossible; a
    // `Lagged` here is a real bug, surfaced loudly rather than skipped.
    let SubscriptionEvent::Row(delivered) = event else {
        panic!("subscription lagged draining a single written row: {event:?}");
    };
    assert_eq!(delivered, written, "subscription must deliver the written row");
}

#[tokio::test]
async fn subscriber_opened_after_write_does_not_see_historical_row() {
    let tmp = TempDir::new().expect("tempdir");
    let store = LocalObservationStore::open(tmp.path().join("observation"))
        .expect("open observation store");

    // Write happens BEFORE the subscription — future-only contract.
    let historical = alloc_row("alloc-historical", AllocState::Terminated, 1);
    store
        .write_alloc_lifecycle(
            historical.clone(),
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("historical write");

    let mut sub = store.subscribe_all_events().await.expect("subscribe AFTER write");

    // Give the broadcast channel a tokio tick — if history were being
    // replayed, the timeout would fire with Some(Row).
    match timeout(Duration::from_millis(200), sub.next()).await {
        // Timeout — no replay. This is the future-only contract passing.
        Err(_) => {}
        Ok(Some(SubscriptionEvent::Row(row))) => {
            panic!("subscription opened after write must not replay historical rows; got {row:?}")
        }
        Ok(Some(SubscriptionEvent::Lagged { missed })) => {
            panic!(
                "subscription lagged ({missed}) with no rows written after subscribe — cannot lag"
            )
        }
        Ok(None) => panic!("subscription stream ended unexpectedly"),
    }
}

// ---------------------------------------------------------------------------
// AC 4 — overwrite on same key replaces first row
// ---------------------------------------------------------------------------

#[tokio::test]
async fn overwrite_same_key_replaces_first_row() {
    let tmp = TempDir::new().expect("tempdir");
    let store = LocalObservationStore::open(tmp.path().join("observation"))
        .expect("open observation store");

    let initial = alloc_row("alloc-1", AllocState::Pending, 1);
    let updated = alloc_row("alloc-1", AllocState::Running, 2);

    store
        .write_alloc_lifecycle(
            initial,
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("write initial");
    store
        .write_alloc_lifecycle(
            updated.clone(),
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("write updated");

    let rows = store.alloc_status_rows().await.expect("read alloc rows");
    assert_eq!(rows.len(), 1, "same-key writes collapse to one row");
    assert_eq!(rows[0], updated, "second write must be the surviving row");
}

// ---------------------------------------------------------------------------
// AC 5 — LWW domination on out-of-order delivery
// (RED scaffold per `.claude/rules/testing.md` §"RED scaffolds and
// intentionally-failing commits". GREEN counterpart lands in step 01-02
// per `docs/feature/fix-observation-lww-merge/deliver/rca.md`.)
//
// The current production write path performs a plain `table.insert`
// keyed by `AllocationId` / `NodeId` with no LWW domination check on
// `updated_at: LogicalTimestamp`. An older row arriving after a newer
// one regresses the value silently. These tests exercise that gap
// directly through the `ObservationStore::write` driving port and pin
// the contract that:
//
//   1. The newer (counter=5) row survives on read.
//   2. Subscribers MUST NOT see the older (counter=2) row — losers do
//      not emit. Matches `SimObservationStore::apply_alloc_status`
//      semantics; subscribers must never see a row the store will then
//      refuse to return on read.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn out_of_order_alloc_status_does_not_regress() {
    let tmp = TempDir::new().expect("tempdir");
    let store = LocalObservationStore::open(tmp.path().join("observation"))
        .expect("open observation store");

    // Newer (counter=5, Running) is written first.
    let newer = alloc_row("alloc-1", AllocState::Running, 5);
    store
        .write_alloc_lifecycle(
            newer.clone(),
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("write newer row");

    // Subscribe BEFORE the older write — if the older row is emitted,
    // the subscription will deliver it within the bounded poll window.
    let mut sub = store.subscribe_all_events().await.expect("subscribe");

    // Older (counter=2, Pending) arrives after — typical out-of-order
    // delivery. The state field differs so a regression to the older
    // row is observable.
    let older = alloc_row("alloc-1", AllocState::Pending, 2);
    store
        .write_alloc_lifecycle(
            older,
            overdrive_core::traits::observation_store::TransitionSource::Reconciler,
        )
        .await
        .expect("write older row");

    // Contract: losers do not emit. The subscription must time out
    // because the older write was rejected by LWW.
    match timeout(Duration::from_millis(50), sub.next()).await {
        // Timeout — the LWW loser was correctly never broadcast.
        Err(_) => {}
        Ok(Some(SubscriptionEvent::Row(row))) => {
            panic!("LWW loser must not emit on subscriptions; got {row:?}")
        }
        Ok(Some(SubscriptionEvent::Lagged { missed })) => panic!(
            "subscription lagged ({missed}) on a two-write LWW case — cannot lag; a lag must not \
             be mistaken for loser-suppression"
        ),
        Ok(None) => panic!("subscription stream ended unexpectedly"),
    }

    // Read returns the newer row, not the older one.
    let rows = store.alloc_status_rows().await.expect("read alloc rows");
    assert_eq!(rows.len(), 1, "exactly one row per key after LWW merge");
    assert_eq!(rows[0], newer, "older counter=2 row must not regress the counter=5 row");
}

#[tokio::test]
async fn out_of_order_node_health_does_not_regress() {
    let tmp = TempDir::new().expect("tempdir");
    let store = LocalObservationStore::open(tmp.path().join("observation"))
        .expect("open observation store");

    // Newer (counter=5) is written first.
    let newer = node_row("control-plane-0", 5);
    store
        .write(overdrive_core::traits::observation_store::ObservationWrite::NodeHealth(
            newer.clone(),
        ))
        .await
        .expect("write newer row");

    // Subscribe BEFORE the older write.
    let mut sub = store.subscribe_all_events().await.expect("subscribe");

    // Older (counter=2) arrives second. Distinct counter on the
    // `last_heartbeat` field makes a regression observable on read.
    let older = node_row("control-plane-0", 2);
    store
        .write(overdrive_core::traits::observation_store::ObservationWrite::NodeHealth(older))
        .await
        .expect("write older row");

    // Contract: losers do not emit.
    match timeout(Duration::from_millis(50), sub.next()).await {
        // Timeout — the LWW loser was correctly never broadcast.
        Err(_) => {}
        Ok(Some(SubscriptionEvent::Row(row))) => {
            panic!("LWW loser must not emit on subscriptions; got {row:?}")
        }
        Ok(Some(SubscriptionEvent::Lagged { missed })) => panic!(
            "subscription lagged ({missed}) on a two-write LWW case — cannot lag; a lag must not \
             be mistaken for loser-suppression"
        ),
        Ok(None) => panic!("subscription stream ended unexpectedly"),
    }

    // Read returns the newer row, not the older one.
    let rows = store.node_health_rows().await.expect("read node rows");
    assert_eq!(rows.len(), 1, "exactly one row per key after LWW merge");
    assert_eq!(rows[0], newer, "older counter=2 row must not regress the counter=5 row");
}

// ---------------------------------------------------------------------------
// F-D — REAL broadcast-overflow → SubscriptionEvent::Lagged (the F4 trigger)
//
// The relist-on-`Lagged` recovery in `ServiceBackendsResolve` exists because
// the watch can drop rows under load. The synthetic resolve-adapter doubles
// inject `Lagged` directly; this test exercises the REAL
// `BroadcastStreamRecvError::Lagged(n) → SubscriptionEvent::Lagged` mapping in
// `LocalObservationStore::subscribe_all_events` (`observation_backend.rs`) — the
// production trigger those doubles bypass.
//
// Mechanism: open the subscription, then write CAPACITY+k distinct rows WITHOUT
// draining. The broadcast channel (capacity 1024) overflows; the undrained
// receiver falls > capacity behind, and the first drained event is a real
// `Lagged`. Distinct `alloc_id`s ensure every write is an LWW winner that is
// actually broadcast (a duplicate key would be suppressed and not consume a
// slot). Default lane (in-memory broadcast over a real redb store).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn real_broadcast_overflow_yields_lagged() {
    // The broadcast capacity in `LocalObservationStore` is 1024; write past it.
    const CAPACITY: usize = 1024;
    const OVERFLOW: usize = CAPACITY + 16;

    let tmp = TempDir::new().expect("tempdir");
    let store = LocalObservationStore::open(tmp.path().join("observation"))
        .expect("open observation store");

    // Subscribe BEFORE the writes — but NEVER drain until after the overflow.
    let mut sub = store.subscribe_all_events().await.expect("subscribe");

    // Flood the channel with distinct LWW-winner rows; the held-but-undrained
    // receiver falls past capacity and the broadcast drops the oldest values.
    for i in 0..OVERFLOW {
        let row = alloc_row(&format!("alloc-flood-{i}"), AllocState::Running, 1);
        store
            .write_alloc_lifecycle(
                row,
                overdrive_core::traits::observation_store::TransitionSource::Reconciler,
            )
            .await
            .expect("write flood row");
    }

    // Now drain. The REAL `BroadcastStreamRecvError::Lagged` mapping must
    // surface the loss as `SubscriptionEvent::Lagged { missed }` — the loss is
    // never silent (the C4 / D-TME-11 completeness contract this surface exists
    // to honour). `missed > 0` and at most the overflow count.
    let event = timeout(Duration::from_secs(2), sub.next())
        .await
        .expect("subscription yields within deadline")
        .expect("stream is not closed");
    let SubscriptionEvent::Lagged { missed } = event else {
        panic!(
            "an undrained subscription past broadcast capacity must yield a real Lagged, \
             got {event:?}"
        );
    };
    assert!(missed > 0, "a real overflow must report a positive missed count, got {missed}");
    assert!(
        missed <= OVERFLOW as u64,
        "missed ({missed}) cannot exceed the number of rows written ({OVERFLOW})"
    );
}

// ---------------------------------------------------------------------------
// AC 6 — overdrive-sim NOT in overdrive-control-plane runtime deps
// ---------------------------------------------------------------------------

#[tokio::test]
async fn overdrive_sim_not_in_control_plane_runtime_deps() {
    // Locate the overdrive-control-plane Cargo.toml by walking from this
    // test's compile-time manifest dir upward to the workspace root.
    // `CARGO_MANIFEST_DIR` is `.../crates/overdrive-store-local`.
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ws_root =
        manifest_dir.parent().and_then(std::path::Path::parent).expect("walk to workspace root");
    let cp_manifest = ws_root.join("crates").join("overdrive-control-plane").join("Cargo.toml");
    assert!(cp_manifest.exists(), "expected manifest at {}", cp_manifest.display());

    let raw = std::fs::read_to_string(&cp_manifest).expect("read control-plane Cargo.toml");

    // Split into top-level tables. We want the [dependencies] section
    // (runtime), NOT [dev-dependencies] or [build-dependencies].
    //
    // A trivial scan is sufficient: the crate's Cargo.toml is
    // hand-authored and flat — no target-conditional deps. We find the
    // [dependencies] header, take lines until the next [section] header
    // or EOF, and assert overdrive-sim is not referenced.
    let mut in_runtime_deps = false;
    let mut runtime_dep_lines = Vec::<String>::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_runtime_deps = trimmed == "[dependencies]";
            continue;
        }
        if in_runtime_deps {
            // Strip line comments before the dep-name match so doc
            // references to `overdrive-sim` (the dep we just removed)
            // do not give a false positive.
            let code = trimmed.find('#').map_or(trimmed, |i| &trimmed[..i]);
            let code = code.trim();
            if !code.is_empty() {
                runtime_dep_lines.push(code.to_string());
            }
        }
    }

    let runtime_block = runtime_dep_lines.join("\n");
    assert!(
        !runtime_block.contains("overdrive-sim") && !runtime_block.contains("overdrive_sim"),
        "overdrive-sim must not appear in [dependencies] of overdrive-control-plane \
         (runtime dep graph hygiene per ADR-0012 revision). Found:\n{runtime_block}"
    );
}
