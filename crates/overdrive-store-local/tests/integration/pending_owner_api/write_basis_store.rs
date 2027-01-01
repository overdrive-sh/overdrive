//! The write basis of `write_alloc_lifecycle` (terminal-alloc-retirement D5, ADR-0434; feature-delta
//! section 3.2; gate G-4): a `Supersede` write never creates a row.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the alloc row, its occurrences and the observation
//! event stream of one allocation; the oracle is the existing read accessors plus
//! `subscribe_all_events`. Both adapters run the same case (`LocalObservationStore` over redb,
//! `SimObservationStore`); layer 3 for the redb adapter, so example-based (Mandates 9 and 11).
//!
//! PENDING OWNER API. NOT declared in `tests/integration.rs`: it names `WriteBasis` and the
//! three-argument `write_alloc_lifecycle` of feature-delta section 3.2, which HEAD lacks. It depends
//! on nothing else: the row is HEAD's row shape (`store_support::row`), not restart-history's, so
//! the D5 step (roadmap Slice A, before any retirement) activates it without `IncarnationId`. The
//! activating step moves the files of this directory up one directory, adds the `mod` lines, adds
//! `WriteBasis::Create` to the two `write_alloc_lifecycle` calls of `probe_write_follows_row.rs`, and
//! runs the case RED against the unchanged adapters.

#![allow(clippy::doc_markdown, clippy::expect_used)]

use overdrive_core::traits::driver::DriverType;
use overdrive_core::traits::observation_store::{
    AllocState, LogicalTimestamp, ObservationStore, TransitionSource, WriteBasis,
};

use super::store_support::{self, node, row};

/// G-4 (D5): a `Supersede` write over an absent row changes nothing, returns `Ok(None)` and emits
/// nothing; a `Create` write over an absent row creates it; a `Supersede` write over a held row applies.
pub async fn a_supersede_write_never_creates_a_row(store: &impl ObservationStore) {
    let gone = row("alloc-g1", "gate", 1, AllocState::Terminated);
    let mut events = store.subscribe_all_events().await.expect("subscribe");
    let out = store
        .write_alloc_lifecycle(
            gone.clone(),
            WriteBasis::Supersede,
            TransitionSource::Driver(DriverType::Vm),
        )
        .await
        .expect("supersede");
    assert_eq!(out, None, "a Supersede write over an absent row returns Ok(None)");
    assert!(
        store.alloc_status_row(&gone.alloc_id).await.expect("row").is_none(),
        "no row was created"
    );
    assert!(
        store.alloc_lifecycle_occurrences(&gone.alloc_id).await.expect("occurrences").is_empty()
    );
    let event = tokio::time::timeout(
        std::time::Duration::from_millis(100),
        futures::StreamExt::next(&mut events),
    )
    .await;
    assert!(event.is_err(), "no event for a no-op write: {event:?}");

    store
        .write_alloc_lifecycle(gone.clone(), WriteBasis::Create, TransitionSource::Reconciler)
        .await
        .expect("create");
    assert!(
        store.alloc_status_row(&gone.alloc_id).await.expect("row").is_some(),
        "Create writes an absent row"
    );
    let mut later = gone.clone();
    later.updated_at = LogicalTimestamp { counter: 9, writer: node() };
    let applied = store
        .write_alloc_lifecycle(
            later,
            WriteBasis::Supersede,
            TransitionSource::Driver(DriverType::Vm),
        )
        .await
        .expect("supersede held");
    assert!(applied.is_some(), "a Supersede write over a held row applies");
    assert_eq!(store_support::families(store, "alloc-g1").await.len(), 2, "row and occurrence");
}

crate::run_on_both!(a_supersede_write_never_creates_a_row);
