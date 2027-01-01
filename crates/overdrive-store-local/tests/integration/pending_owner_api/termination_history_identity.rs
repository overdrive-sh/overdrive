//! The identity stamp of the termination record family (ADR-0437; feature-delta sections 3.1 and
//! 3.5): a record carries the incarnation the row carries, a late writer stamps its allocation's
//! incarnation never the current one, a re-stamp adds no record, and another incarnation's records are
//! invisible for any ordinals, with and without allocations in that incarnation.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. Not declared in `tests/integration.rs`: it needs
//! `AllocStatusRow.incarnation` and `AllocStatusRow.ended_at` (the row's in-place layout change,
//! ADR-0432 and ADR-0437). The activating step moves this file up one directory, adds its `mod` line,
//! and updates `row` in `termination_history_store.rs` to set both fields; the cases then run RED first.
//! Both adapters run each case.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the workload's record set.

#![allow(clippy::expect_used)]

use overdrive_core::id::IncarnationId;
use overdrive_core::traits::observation_store::{AllocState, ObservationStore, TransitionSource};

use super::termination_history_store::{row, run_on_both, workload, write};

fn stamped(workload_name: &str, ord: u32, state: AllocState, counter: u64, inc: u64) -> overdrive_core::traits::observation_store::AllocStatusRow {
    let mut r = row(workload_name, ord, state, counter, None);
    r.incarnation = inc.to_string().parse::<IncarnationId>().expect("incarnation");
    r
}

/// Given allocations issued by incarnation 1 and incarnation 2 of one workload, ended in any order
/// When each incarnation's history is read
/// Then each shows exactly its own records, even when an incarnation issued no allocation at all.
async fn a_record_is_visible_only_in_its_own_incarnation(store: &impl ObservationStore) {
    for (ord, inc) in [(1, 1), (2, 1), (1, 2), (3, 2)] {
        let base = u64::from(ord) * 10 + inc;
        write(store, stamped("stamp", ord + 10 * (inc as u32), AllocState::Running, base, inc)).await;
        write(store, stamped("stamp", ord + 10 * (inc as u32), AllocState::Failed, base + 1, inc)).await;
    }
    let w = workload("stamp");
    let one = store.workload_terminations(&w, IncarnationId::first()).await.expect("read");
    let two = store.workload_terminations(&w, "2".parse().expect("inc")).await.expect("read");
    let three = store.workload_terminations(&w, "3".parse().expect("inc")).await.expect("read");
    assert_eq!((one.len(), two.len(), three.len()), (2, 2, 0), "a record showed in an incarnation that did not issue it");
    assert!(one.iter().all(|r| r.incarnation == IncarnationId::first()), "a record carries the incarnation its row carried");
}

/// Given an allocation of incarnation 1 ended after the workload moved to incarnation 2
/// When the late writer's row (stamped with its own allocation's incarnation) is written
/// Then the record carries incarnation 1, never the current one.
async fn a_late_writer_stamps_its_allocations_incarnation(store: &impl ObservationStore) {
    write(store, stamped("late", 1, AllocState::Running, 1, 1)).await;
    write(store, stamped("late", 1, AllocState::Failed, 5, 1)).await;
    let w = workload("late");
    let records = store.workload_terminations(&w, IncarnationId::first()).await.expect("read");
    assert_eq!(records.len(), 1, "the late end of an incarnation-1 allocation carries incarnation 1");
    let current = store.workload_terminations(&w, "2".parse().expect("inc")).await.expect("read");
    assert!(current.is_empty(), "a late writer stamped the current incarnation");
}

/// Given an allocation whose terminal row is re-stamped by a later writer
/// When the record set is read
/// Then it holds one record, still carrying the first end's end time.
async fn a_re_stamp_adds_no_record_and_keeps_the_first_end_time(store: &impl ObservationStore) {
    write(store, stamped("again", 1, AllocState::Running, 1, 1)).await;
    write(store, stamped("again", 1, AllocState::Failed, 2, 1)).await;
    let first = store.workload_terminations(&workload("again"), IncarnationId::first()).await.expect("read");
    write(store, stamped("again", 1, AllocState::Terminated, 9, 1)).await;
    let second = store.workload_terminations(&workload("again"), IncarnationId::first()).await.expect("read");
    assert_eq!(first, second, "a terminal-to-terminal re-stamp changed the record set");
    let _ = TransitionSource::Reconciler;
}

run_on_both!(
    a_record_is_visible_only_in_its_own_incarnation,
    a_late_writer_stamps_its_allocations_incarnation,
    a_re_stamp_adds_no_record_and_keeps_the_first_end_time,
);
