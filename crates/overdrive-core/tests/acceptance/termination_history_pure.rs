//! Acceptance scenarios for the pure half of `restart-history-across-replacement` (ADR-0427, ADR-0428,
//! ADR-0430, ADR-0437; feature-delta sections 3.1 and 3.2): the incarnation identity, the count, the
//! incarnation's first ordinal, the end-keeping cut and the typed reason's text bound.
//!
//! CONTRACT_SHAPE: pure-function (proptest, Mandate 9). Each property restates the obligation of
//! section 3.1 or 3.2 independently of any implementation: the oracle is a closed-form restatement,
//! never a call to the function under test. The scaffold bodies are inert, so the properties over
//! them fail for the semantic reason they name; each RED test carries `#[should_panic(expected =
//! ...)]` with that text, and the DELIVER step that implements the function removes the marker.
//!
//! Evidence tier: Tier 1, layer 1, default lane.

#![allow(clippy::doc_markdown)]

use std::str::FromStr;

use overdrive_core::aggregate::AllocFloor;
use overdrive_core::id::{AllocationOrdinal, IncarnationId};
use overdrive_core::termination_history::{IncarnationTerminations, trunc_end};
use overdrive_core::transition_reason::TransitionReason;
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

/// A failing pending test must not write a regressions file next to the sources.
fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

fn ordinal(n: u32) -> AllocationOrdinal {
    n.to_string().parse().expect("a decimal ordinal in 1..=u32::MAX parses")
}

// -----------------------------------------------------------------------------
// IncarnationId (ADR-0437): the newtype is final in the scaffold, so these are guards.
// -----------------------------------------------------------------------------

#[test]
fn the_first_incarnation_of_an_id_prints_as_one() {
    assert_eq!(IncarnationId::first().to_string(), "1", "the first incarnation of an id is 1");
}

proptest! {
    #![proptest_config(config())]

    /// Given any incarnation number, Display, FromStr and serde agree and next() is the successor.
    #[test]
    fn an_incarnation_id_round_trips_through_display_and_serde(n in 1u64..u64::MAX) {
        let id = IncarnationId::from_str(&n.to_string()).expect("canonical base-10 parses");
        prop_assert_eq!(id.to_string(), n.to_string());
        let json = serde_json::to_string(&id).expect("serialises");
        let back: IncarnationId = serde_json::from_str(&json).expect("deserialises");
        prop_assert_eq!(back, id);
        prop_assert_eq!(id.next().expect("below u64::MAX").to_string(), (n + 1).to_string());
        prop_assert!(id < id.next().expect("below u64::MAX"), "ordering is numeric");
    }

    /// Given text that is not a canonical base-10 integer in range, parsing refuses it.
    #[test]
    fn an_incarnation_id_refuses_non_canonical_text(s in "(0[0-9]*|[+-][0-9]+|[0-9]* [0-9]*|[a-z]+|)") {
        prop_assert!(IncarnationId::from_str(&s).is_err(), "non-canonical text {s:?} parsed");
    }
}

// -----------------------------------------------------------------------------
// IncarnationTerminations (ADR-0428, feature-delta 3.2)
// -----------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// Given an incarnation whose first ordinal is f and whose newest record is n, terminations is
    /// 0 for no record or n below f, else n - f + 1 (the count is dense from f).
    #[test]
    #[should_panic(expected = "termination count is not the dense count from the first ordinal")]
    fn terminations_count_the_ended_allocations_from_the_first_ordinal(
        first in 1u32..1_000,
        newest in proptest::option::of(1u32..2_000),
    ) {
        let expected = match newest {
            None => 0,
            Some(n) if n < first => 0,
            Some(n) => n - first + 1,
        };
        let got = IncarnationTerminations::terminations(ordinal(first), newest.map(ordinal));
        prop_assert_eq!(
            got,
            expected,
            "termination count is not the dense count from the first ordinal (first {}, newest {:?})",
            first,
            newest
        );
    }

    /// Given a latest allocation l, restarts is l - f and never below zero; 0 for none.
    #[test]
    #[should_panic(expected = "restart count is not the latest ordinal minus the first")]
    fn restarts_are_the_latest_ordinal_minus_the_first(
        first in 1u32..1_000,
        latest in proptest::option::of(1u32..2_000),
    ) {
        let expected = latest.map_or(0, |l| l.saturating_sub(first));
        let got = IncarnationTerminations::restarts(ordinal(first), latest.map(ordinal));
        prop_assert_eq!(
            got,
            expected,
            "restart count is not the latest ordinal minus the first (first {}, latest {:?})",
            first,
            latest
        );
    }
}

// -----------------------------------------------------------------------------
// AllocFloor::first_ordinal (feature-delta 3.1): max(floor, 1)
// -----------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// Given any floor, the incarnation's first ordinal is the floor, never below 1.
    #[test]
    #[should_panic(expected = "first ordinal is not max(floor, 1)")]
    fn the_first_ordinal_of_an_incarnation_is_the_floor_never_below_one(floor in 0u32..100_000) {
        let allocation_floor = AllocFloor::from_str(&floor.to_string()).expect("a floor parses");
        let expected = ordinal(floor.max(1));
        prop_assert_eq!(
            allocation_floor.first_ordinal(),
            expected,
            "first ordinal is not max(floor, 1) for floor {}",
            floor
        );
    }
}

// -----------------------------------------------------------------------------
// trunc_end (ADR-0430, feature-delta 3.1)
// -----------------------------------------------------------------------------

/// Strings with multibyte characters and runs of U+FFFD, the inputs the cut must not split.
fn texts() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        "[a-z\u{FFFD}\u{e9}\u{4e2d}\u{1F600}]{0,40}",
        Just("\u{FFFD}".repeat(30)),
        Just("\u{1F600}".repeat(12)),
    ]
}

proptest! {
    #![proptest_config(config())]

    /// Given any text and any bound, the output is at most max bytes, a suffix of the input, flagged
    /// iff shorter than the input, and the cut is idempotent.
    #[test]
    #[should_panic(expected = "trunc_end kept more than max bytes")]
    fn the_end_keeping_cut_yields_a_bounded_flagged_suffix(text in texts(), max in 0usize..120) {
        let (out, flagged) = trunc_end(&text, max);
        prop_assert!(out.len() <= max, "trunc_end kept more than max bytes: {} > {}", out.len(), max);
        prop_assert!(text.ends_with(&out), "trunc_end output is not a suffix of the input");
        prop_assert_eq!(flagged, out.len() < text.len(), "the flag is not 'shorter than the input'");
        let (again, again_flag) = trunc_end(&out, max);
        prop_assert_eq!(&again, &out, "the cut is not idempotent");
        prop_assert!(!again_flag, "a second cut flagged an output already within max");
    }

    /// Given a text at or under the bound, it is returned unchanged and unflagged.
    #[test]
    fn a_text_within_the_bound_is_returned_unchanged(text in texts()) {
        let (out, flagged) = trunc_end(&text, text.len());
        prop_assert_eq!(out, text);
        prop_assert!(!flagged, "a text within the bound was flagged");
    }

    /// Given a bound smaller than one character, the cut is total: it never panics and returns a
    /// valid, empty, flagged string for a non-empty input.
    #[test]
    #[should_panic(expected = "trunc_end kept more than max bytes")]
    fn a_bound_smaller_than_one_character_yields_an_empty_flagged_cut(max in 0usize..4) {
        let (out, flagged) = trunc_end("\u{1F600}", max);
        prop_assert!(out.len() <= max, "trunc_end kept more than max bytes: {} > {}", out.len(), max);
        prop_assert!(out.is_empty(), "a bound below one character must keep nothing");
        prop_assert!(flagged, "the empty cut of a non-empty input must be flagged");
    }
}

// -----------------------------------------------------------------------------
// TransitionReason::capped (ADR-0430, feature-delta 3.1)
// -----------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// Given a `Vec<String>` payload and a bound, the output keeps a prefix of whole elements (each
    /// unchanged, none shortened) totalling at most max bytes, flagged iff an element was dropped.
    #[test]
    #[should_panic(expected = "kept more than max bytes in total")]
    fn a_vec_payload_keeps_whole_leading_elements_within_the_bound(
        searched in proptest::collection::vec(".{0,30}", 0..8),
        max in 0usize..120,
    ) {
        let reason = TransitionReason::VmHypervisorAbsent { searched: searched.clone() };
        let (capped, flagged) = reason.capped(max);
        let TransitionReason::VmHypervisorAbsent { searched: kept } = capped.clone() else {
            return Err(TestCaseError::fail("capping changed the variant"));
        };
        prop_assert!(kept.len() <= searched.len());
        prop_assert_eq!(&kept[..], &searched[..kept.len()], "the output is not a prefix of whole elements");
        let total: usize = kept.iter().map(String::len).sum();
        prop_assert!(total <= max, "the capped vector kept more than max bytes in total: {total} > {max}");
        prop_assert_eq!(flagged, kept.len() < searched.len(), "the flag is not 'an element was dropped'");
        let (again, again_flag) = capped.capped(max);
        prop_assert_eq!(again, capped, "capping is not idempotent");
        prop_assert!(!again_flag, "a second capping flagged an already capped reason");
    }

    /// Given an input whose total is at or under the bound, the output equals the input, unflagged.
    #[test]
    fn a_vec_payload_within_the_bound_is_unchanged(
        searched in proptest::collection::vec(".{0,30}", 0..8),
    ) {
        let total: usize = searched.iter().map(String::len).sum();
        let reason = TransitionReason::VmHypervisorAbsent { searched };
        let (capped, flagged) = reason.capped(total);
        prop_assert_eq!(capped, reason);
        prop_assert!(!flagged, "a reason within the bound was flagged");
    }

    /// Given a `String` payload longer than the bound, the payload is cut to at most max bytes by
    /// the end-keeping cut and the flag is set; the variant stays.
    #[test]
    #[should_panic(expected = "a string payload was not bounded")]
    fn a_string_payload_is_bounded_and_flagged(
        path in ".{0,60}",
        arch in ".{0,60}",
        detail in ".{0,60}",
        max in 0usize..40,
    ) {
        let reason = TransitionReason::VmKernelFormatUnsupported {
            path: path.clone(),
            arch: arch.clone(),
            detail: detail.clone(),
        };
        let (capped, flagged) = reason.capped(max);
        let TransitionReason::VmKernelFormatUnsupported { path: p, arch: a, detail: d } = capped else {
            return Err(TestCaseError::fail("capping changed the variant"));
        };
        for (out, input) in [(&p, &path), (&a, &arch), (&d, &detail)] {
            prop_assert!(out.len() <= max, "a string payload was not bounded: {} > {max}", out.len());
            prop_assert!(input.ends_with(out.as_str()), "a string payload is not the end of its input");
        }
        let any_cut = path.len() > max || arch.len() > max || detail.len() > max;
        prop_assert_eq!(flagged, any_cut, "the flag is not 'some string was shortened'");
    }
}

#[test]
fn a_reason_without_strings_is_unchanged_and_unflagged() {
    let (capped, flagged) = TransitionReason::Scheduling.capped(0);
    assert_eq!(capped, TransitionReason::Scheduling);
    assert!(!flagged, "a reason with no string payload was flagged");
    let (empty, empty_flag) =
        TransitionReason::VmHypervisorAbsent { searched: Vec::new() }.capped(0);
    assert_eq!(empty, TransitionReason::VmHypervisorAbsent { searched: Vec::new() });
    assert!(!empty_flag, "an empty vector was flagged");
}

// -----------------------------------------------------------------------------
// IntentKey::workload_id_of_head_key (feature-delta section 3.4, the boot step's head classifier)
// -----------------------------------------------------------------------------

mod head_classifier {
    use overdrive_core::aggregate::IntentKey;
    use overdrive_core::id::{ContentHash, WorkloadId};
    use proptest::prelude::*;
    use proptest::test_runner::Config as ProptestConfig;

    fn arb_workload() -> impl Strategy<Value = WorkloadId> {
        "[a-z][a-z0-9]{0,12}(-[a-z0-9]{1,8}){0,2}"
            .prop_map(|s| WorkloadId::new(&s).expect("generated workload id is valid"))
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        /// Given the head key of any workload, the classifier names that workload.
        #[test]
        #[should_panic(expected = "the classifier did not name the workload of its head key")]
        fn the_classifier_names_the_workload_of_a_head_key(id in arb_workload()) {
            let key = IntentKey::for_workload_head(&id);
            prop_assert_eq!(
                IntentKey::workload_id_of_head_key(key.as_bytes()),
                Some(id),
                "the classifier did not name the workload of its head key"
            );
        }

        /// Given a revision key, the body key or any sub-key sibling, the classifier names nothing.
        #[test]
        fn the_classifier_refuses_every_other_key_of_the_family(id in arb_workload(), hash in any::<[u8; 32]>()) {
            let hash = ContentHash::from_bytes(hash);
            let others = [
                IntentKey::for_workload_revision(&id, &hash),
                IntentKey::for_workload(&id),
                IntentKey::for_workload_stop(&id),
                IntentKey::for_workload_generation(&id),
                IntentKey::for_workload_kind(&id),
            ];
            for key in others {
                prop_assert_eq!(IntentKey::workload_id_of_head_key(key.as_bytes()), None);
            }
            prop_assert_eq!(IntentKey::workload_id_of_head_key(b"jobs/x/current"), None);
            prop_assert_eq!(IntentKey::workload_id_of_head_key(b"workloads//current"), None);
        }
    }
}
