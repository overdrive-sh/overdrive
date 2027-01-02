//! `TerminationRecord::from_ended_row` (ADR-0427, ADR-0430; feature-delta section 3.1): the one
//! constructor of a record, pure and return-only.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. The body is complete against the pinned shapes and is
//! not declared in `tests/acceptance.rs`: it needs `AllocStatusRow.ended_at`,
//! `AllocStatusRow.incarnation`, `AllocStatusRow.stop_intent`, `AllocStatusRow.observed_exit` (the row's
//! in-place layout change, D5 and D11), `TerminationRecord::from_ended_row`, `TerminationRecordError`
//! and the record's `stop_intent` / `observed_exit` fields. The activating step moves this file up one
//! directory, adds its `mod` line and runs it RED first.
//!
//! CONTRACT_SHAPE: pure-function (proptest).

use std::time::Duration;

use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::id::{AllocationId, AllocationOrdinal, IncarnationId, NodeId, WorkloadId};
use overdrive_core::termination_history::{
    TERMINATION_TEXT_MAX_BYTES, TerminationRecord, TerminationRecordError,
};
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use overdrive_core::transition_reason::{TerminalCondition, TransitionReason};
use proptest::prelude::*;

fn row(state: AllocState, ended_at: Option<UnixInstant>, detail: Option<String>, stderr: Option<String>) -> AllocStatusRow {
    let node: NodeId = "node-a".parse().expect("node");
    AllocStatusRow {
        alloc_id: AllocationId::new("alloc-a").expect("alloc"),
        workload_id: "payments".parse::<WorkloadId>().expect("workload"),
        node_id: node.clone(),
        state,
        updated_at: LogicalTimestamp { counter: 2, writer: node },
        reason: Some(TransitionReason::Scheduling),
        detail,
        terminal: None,
        stderr_tail: stderr,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: None,
        workload_addr: None,
        ordinal: AllocationOrdinal::first(),
        ended_at,
        incarnation: IncarnationId::first(),
        stop_intent: None,
        observed_exit: None,
    }
}

fn at(secs: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000 + secs))
}

/// Given a non-terminal row, the constructor refuses it with `NotTerminal`; given a terminal row
/// with no end time, with `MissingEndTime`.
#[test]
fn a_record_is_built_only_from_an_ended_row_with_an_end_time() {
    assert!(matches!(
        TerminationRecord::from_ended_row(&row(AllocState::Running, Some(at(1)), None, None)),
        Err(TerminationRecordError::NotTerminal)
    ));
    assert!(matches!(
        TerminationRecord::from_ended_row(&row(AllocState::Failed, None, None, None)),
        Err(TerminationRecordError::MissingEndTime)
    ));
}

proptest! {
    /// Given any detail and stderr tail, the record keeps the end of each within the cap, flags
    /// the cut, and stamps the row's incarnation, ordinal and end time.
    #[test]
    fn a_record_bounds_the_texts_and_copies_the_keys(
        detail in proptest::option::of(".{0,9000}"),
        stderr in proptest::option::of(".{0,9000}"),
    ) {
        let ended = row(AllocState::Failed, Some(at(5)), detail.clone(), stderr.clone());
        let record = TerminationRecord::from_ended_row(&ended).expect("an ended row");
        prop_assert_eq!(record.incarnation, ended.incarnation);
        prop_assert_eq!(record.ordinal, ended.ordinal);
        prop_assert_eq!(record.ended_at, at(5));
        for (kept, input) in [(&record.detail, &detail), (&record.stderr_tail, &stderr)] {
            match (kept, input) {
                (Some(k), Some(i)) => {
                    prop_assert!(k.len() <= TERMINATION_TEXT_MAX_BYTES);
                    prop_assert!(i.ends_with(k.as_str()));
                }
                (None, None) => {}
                other => prop_assert!(false, "a text appeared or vanished: {other:?}"),
            }
        }
        let cut = detail.as_deref().is_some_and(|d| d.len() > TERMINATION_TEXT_MAX_BYTES)
            || stderr.as_deref().is_some_and(|s| s.len() > TERMINATION_TEXT_MAX_BYTES);
        prop_assert_eq!(record.text_truncated, cut);
    }

    /// Given a `Custom` terminal claim with long fields, the claim is kept and its two texts capped and
    /// flagged; it is never dropped.
    #[test]
    fn a_custom_terminal_claim_is_capped_never_dropped(
        type_name in ".{0,9000}",
        detail in proptest::collection::vec(any::<u8>(), 0..9000),
    ) {
        let mut ended = row(AllocState::Terminated, Some(at(1)), None, None);
        ended.terminal = Some(TerminalCondition::Custom { type_name: type_name.clone(), detail: Some(detail.clone()) });
        let record = TerminationRecord::from_ended_row(&ended).expect("an ended row");
        let Some(TerminalCondition::Custom { type_name: t, detail: Some(d) }) = record.terminal else {
            return Err(TestCaseError::fail("the Custom claim was dropped or reshaped"));
        };
        prop_assert!(t.len() <= TERMINATION_TEXT_MAX_BYTES && d.len() <= TERMINATION_TEXT_MAX_BYTES);
        prop_assert_eq!(
            record.text_truncated,
            type_name.len() > TERMINATION_TEXT_MAX_BYTES || detail.len() > TERMINATION_TEXT_MAX_BYTES
        );
    }
}
