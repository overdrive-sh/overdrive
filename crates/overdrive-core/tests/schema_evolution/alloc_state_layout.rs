//! The archived tags of `AllocState` in every persisted layout that embeds it (feature
//! `restart-history-across-replacement`, deletion of `AllocState::Draining`; feature-delta section
//! 3.1 "Persisted layouts that embed `AllocState`").
//!
//! The variant has no writer and is deleted, so the tags of `Suspended`, `Terminated` and `Failed`
//! each decrement by one: `Pending` 0, `Running` 1, `Suspended` 2, `Terminated` 3, `Failed` 4.
//! `AllocStatusRow`, `AllocLifecycleOccurrenceRow` (`to`, and `from` through
//! `AllocLifecyclePredecessor`) and `TerminationRecord` archive the enum as one byte, so each layout
//! is pinned by the byte a state writes where `Pending` writes 0. The greenfield single cut adds no
//! envelope version; the golden fixtures of the three layouts are regenerated in the deletion commit
//! (DELIVER-owned: `alloc_status_row.rs`, `alloc_lifecycle_occurrence_row.rs` with both constants,
//! and `termination_record.rs`, each with its re-probed `discriminant_offset_from_end`).
//!
//! CONTRACT_SHAPE: pure-function. Each test is RED at HEAD, where `Draining` still holds tag 2; the
//! deletion commit removes the markers.

#![allow(
    clippy::doc_markdown,
    reason = "required Contract Shape declarations use the exact linted spelling"
)]

use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::termination_history::TerminationRecordEnvelope;
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRowEnvelope, AllocLifecyclePredecessor, AllocState,
    AllocStatusRowEnvelope,
};

/// The dense tags after the deletion, in declaration order.
const DENSE_TAGS: [(AllocState, u8); 5] = [
    (AllocState::Pending, 0),
    (AllocState::Running, 1),
    (AllocState::Suspended, 2),
    (AllocState::Terminated, 3),
    (AllocState::Failed, 4),
];

/// The byte `state` writes in a layout, found as the one byte that differs from the same layout
/// built over `Pending`, which writes 0.
fn tag_in_layout(build: impl Fn(AllocState) -> Vec<u8>, state: AllocState) -> u8 {
    let pending = build(AllocState::Pending);
    let with_state = build(state);
    assert_eq!(pending.len(), with_state.len(), "{state:?} changed the archived size");
    let differing: Vec<usize> =
        (0..pending.len()).filter(|at| pending[*at] != with_state[*at]).collect();
    assert_eq!(differing.len(), 1, "{state:?} changed {} bytes, not one", differing.len());
    with_state[differing[0]]
}

fn assert_dense(layout: &str, build: impl Fn(AllocState) -> Vec<u8>) {
    for (state, expected) in DENSE_TAGS {
        if state == AllocState::Pending {
            continue;
        }
        assert_eq!(
            tag_in_layout(&build, state),
            expected,
            "the archived tag of {state:?} in {layout} is not dense after the deletion of Draining"
        );
    }
}

fn archive<E>(envelope: &E) -> Vec<u8>
where
    E: for<'a> rkyv::Serialize<
            rkyv::api::high::HighSerializer<
                rkyv::util::AlignedVec,
                rkyv::ser::allocator::ArenaHandle<'a>,
                rkyv::rancor::Error,
            >,
        >,
{
    rkyv::to_bytes::<rkyv::rancor::Error>(envelope).expect("archives").to_vec()
}

/// Given the enum archived on its own
/// Then every variant writes the dense tag of the deleted-`Draining` order.
#[test]
#[should_panic(expected = "is not dense after the deletion of Draining")]
fn the_archived_alloc_state_tags_are_dense_after_the_deletion_of_draining() {
    for (state, expected) in DENSE_TAGS {
        let bytes = archive(&state);
        assert_eq!(
            bytes.first().copied(),
            Some(expected),
            "the archived tag of {state:?} is not dense after the deletion of Draining"
        );
    }
}

/// Given an allocation status row in each state
/// Then the row's `state` writes the dense tag.
#[test]
#[should_panic(expected = "is not dense after the deletion of Draining")]
fn the_alloc_status_row_archives_its_state_with_the_dense_tag() {
    assert_dense("AllocStatusRow", |state| {
        let mut row = super::alloc_status_row::canonical_v1_payload();
        row.state = state;
        archive(&AllocStatusRowEnvelope::latest(row))
    });
}

/// Given an occurrence row ending in each state
/// Then its `to` writes the dense tag: `to: Failed` moves from tag 5 to 4.
#[test]
#[should_panic(expected = "is not dense after the deletion of Draining")]
fn the_occurrence_rows_to_archives_with_the_dense_tag() {
    assert_dense("AllocLifecycleOccurrenceRow.to", |state| {
        let mut row = super::alloc_lifecycle_occurrence_row::canonical_v1_payload();
        row.to = state;
        archive(&AllocLifecycleOccurrenceRowEnvelope::latest(row))
    });
}

/// Given an occurrence row whose predecessor is each state
/// Then its `from` writes the dense tag.
#[test]
#[should_panic(expected = "is not dense after the deletion of Draining")]
fn the_occurrence_rows_from_archives_with_the_dense_tag() {
    assert_dense("AllocLifecycleOccurrenceRow.from", |state| {
        let mut row = super::alloc_lifecycle_occurrence_row::canonical_v1_payload();
        row.from = AllocLifecyclePredecessor::State(state);
        archive(&AllocLifecycleOccurrenceRowEnvelope::latest(row))
    });
}

/// Given a termination record ending in each terminal state
/// Then its `state` writes the dense tag.
#[test]
#[should_panic(expected = "is not dense after the deletion of Draining")]
fn the_termination_records_state_archives_with_the_dense_tag() {
    assert_dense("TerminationRecord", |state| {
        let mut record = super::termination_record::record();
        record.state = state;
        archive(&TerminationRecordEnvelope::latest(record))
    });
}
