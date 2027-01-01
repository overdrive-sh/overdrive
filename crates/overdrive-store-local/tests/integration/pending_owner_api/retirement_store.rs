//! The store contract of retirement (terminal-alloc-retirement D4, ADR-0415; feature-delta section
//! 3.1; gates G-1 and G-4): `retire_allocations` removes every family of the named ids and nothing
//! else, emits no event, is idempotent, and a late `Supersede` write after it leaves the allocation
//! retired.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the alloc row, occurrences, probe rows and SVID-status
//! row of the named ids and of a bystander allocation; the oracle is the existing read accessors plus
//! `subscribe_all_events`. Both adapters run the same cases. Layer 3 for the redb adapter, so
//! example-based, no `proptest` here (Mandates 9 and 11).
//!
//! PENDING OWNER API. NOT declared in `tests/integration.rs`: it names `ObservationStore::
//! retire_allocations` (section 3.1) and `WriteBasis` (section 3.2). It uses HEAD's row shape and
//! nothing of restart-history (`IncarnationId`, `retired_svid_issue_failures`): the failure-total
//! cases are in `retirement_failure_total.rs`. Activation order: the D5 step activates
//! `write_basis_store.rs`; the retirement step (roadmap Slice B) adds `retire_allocations` and
//! activates this file, running each case RED against the unchanged adapters.
//!
//! The shared LWW harness (`overdrive_core::testing::observation_store`) is `crates/overdrive-core/src`
//! test support this wave may not edit; the DELIVER step that adds `retire_allocations` folds these
//! cases (and those of `retirement_failure_total.rs`) into it, in the same commit, so every
//! implementer inherits them. Until then they run against both adapters from this binary.

#![allow(clippy::doc_markdown, clippy::expect_used)]

use std::collections::BTreeSet;

use overdrive_core::traits::driver::DriverType;
use overdrive_core::traits::observation_store::{
    ObservationStore, TransitionSource, WriteBasis,
};

use super::store_support::{alloc, families, seed};

/// Given two allocations of one workload, each with an alloc row, occurrences, a probe row and an SVID-status row
/// When one is retired
/// Then none of its four families remains, the other allocation is byte-identical, and the retirement emits no event.
pub async fn retirement_removes_every_family_of_the_named_ids_and_nothing_else(
    store: &impl ObservationStore,
) {
    seed(store, "alloc-aaaa", "payments", 1, 2).await;
    seed(store, "alloc-bbbb", "payments", 2, 1).await;
    let kept_row = store.alloc_status_row(&alloc("alloc-bbbb")).await.expect("row");
    let kept_status =
        store.workload_svid_issue_status_row(&alloc("alloc-bbbb")).await.expect("status");
    let mut events = store.subscribe_all_events().await.expect("subscribe");

    store.retire_allocations(&BTreeSet::from([alloc("alloc-aaaa")])).await.expect("retire");

    assert_eq!(families(store, "alloc-aaaa").await, BTreeSet::new(), "the named id holds nothing");
    assert_eq!(
        families(store, "alloc-bbbb").await.len(),
        4,
        "the other allocation keeps every family"
    );
    assert_eq!(store.alloc_status_row(&alloc("alloc-bbbb")).await.expect("row"), kept_row);
    assert_eq!(
        store.workload_svid_issue_status_row(&alloc("alloc-bbbb")).await.expect("status"),
        kept_status
    );
    let event = tokio::time::timeout(
        std::time::Duration::from_millis(100),
        futures::StreamExt::next(&mut events),
    )
    .await;
    assert!(event.is_err(), "retirement emits no subscription event: {event:?}");
}

/// The empty set is `Ok`; an id with no row is `Ok` with no mutation; a repeated call changes nothing.
pub async fn retirement_is_idempotent_and_the_empty_set_is_a_no_op(store: &impl ObservationStore) {
    store.retire_allocations(&BTreeSet::new()).await.expect("the empty set is Ok");
    seed(store, "alloc-cccc", "ledger", 1, 3).await;
    seed(store, "alloc-kept", "ledger", 2, 1).await;
    let ids = BTreeSet::from([alloc("alloc-cccc")]);
    store.retire_allocations(&ids).await.expect("first");
    store.retire_allocations(&ids).await.expect("a repeat is Ok");
    store
        .retire_allocations(&BTreeSet::from([alloc("alloc-never-held")]))
        .await
        .expect("an absent id is Ok");
    assert_eq!(families(store, "alloc-cccc").await, BTreeSet::new());
    assert_eq!(families(store, "alloc-kept").await.len(), 4, "an unnamed allocation is untouched");
}

/// Decorated-store case for the exit observer (scenario 4): the observer reads a terminal row, a
/// retirement lands, the observer's `Supersede` write follows: no row returns, no occurrence.
pub async fn an_observer_write_after_retirement_leaves_no_row(store: &impl ObservationStore) {
    seed(store, "alloc-h1", "observer", 1, 0).await;
    let read = store.alloc_status_row(&alloc("alloc-h1")).await.expect("read").expect("held");
    store.retire_allocations(&BTreeSet::from([alloc("alloc-h1")])).await.expect("retire");
    let write = store
        .write_alloc_lifecycle(
            read,
            WriteBasis::Supersede,
            TransitionSource::Driver(DriverType::Vm),
        )
        .await
        .expect("late write");
    assert_eq!(write, None);
    assert_eq!(
        families(store, "alloc-h1").await,
        BTreeSet::new(),
        "the retired allocation stays retired"
    );
}

crate::run_on_both!(
    retirement_removes_every_family_of_the_named_ids_and_nothing_else,
    retirement_is_idempotent_and_the_empty_set_is_a_no_op,
    an_observer_write_after_retirement_leaves_no_row,
);
