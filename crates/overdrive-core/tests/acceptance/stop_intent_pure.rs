//! Acceptance scenarios for the pure half of the durable stop intent of
//! `restart-history-across-replacement` (ADR-0440, ADR-0445, ADR-0446; feature-delta sections 3.4d,
//! 3.4e and 3.4g): the key and its structural classifier, the envelope, the withdrawable predicate,
//! the probe-cause definition and the stuck-stop threshold.
//!
//! CONTRACT_SHAPE: pure-function (proptest, Mandate 9). Each property restates the obligation of the
//! delta independently of the implementation. The scaffold's `stopping_ids_of`,
//! `IntendedEnd::probe_kill` and `StopIntentV1::is_withdrawable` are inert, so the properties over
//! them fail for the semantic reason they name; each carries `#[should_panic(expected = ...)]` and the
//! DELIVER step that implements the function removes the marker. The properties that hold at HEAD are
//! guards: the key's bytes, its exclusion from both existing classifiers, the envelope's round trip,
//! the `ProbeKill` mapping and the threshold's value.
//!
//! Evidence tier: Tier 1, layer 1, default lane.

#![allow(clippy::doc_markdown)]

use std::time::Duration;

use overdrive_core::aggregate::IntentKey;
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::traits::stop_intent::{
    FailureDecider, IntendedEnd, IntentState, PlannedStopDecider, ProbeKill, STOP_OVERDUE_AFTER,
    StopDecider, StopIntentEnvelope, StopIntentV1,
};
use overdrive_core::transition_reason::{
    FailureReason, StoppedBy, TerminalCondition, TransitionReason,
};
use overdrive_core::wall_clock::UnixInstant;
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

/// A failing pending test must not write a regressions file next to the sources.
fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

fn workload() -> impl Strategy<Value = WorkloadId> {
    "[a-z][a-z0-9]{0,12}".prop_map(|s| s.parse::<WorkloadId>().expect("a valid workload id"))
}

fn alloc() -> impl Strategy<Value = AllocationId> {
    "alloc-[a-f0-9]{8}".prop_map(|s| AllocationId::new(&s).expect("a valid allocation id"))
}

fn stop_decider() -> impl Strategy<Value = StopDecider> {
    prop_oneof![
        Just(StopDecider::Operator),
        Just(StopDecider::System),
        Just(StopDecider::Replacement),
        Just(StopDecider::LivenessProbe),
        Just(StopDecider::StartupProbe),
        Just(StopDecider::PlatformReclaimed),
        Just(StopDecider::LaunchEnded),
    ]
}

fn failure_decider() -> impl Strategy<Value = FailureDecider> {
    prop_oneof![Just(FailureDecider::LaunchEnded), Just(FailureDecider::FailClosed)]
}

/// Every reason a `Failed` end can carry, with the payload fields that hold text (so the capping
/// property has strings to shorten).
fn failure_reason() -> impl Strategy<Value = FailureReason> {
    prop_oneof![
        "[a-z ]{0,64}".prop_map(|detail| FailureReason::DriverInternalError { detail }),
        ("[a-z]{0,16}", "[a-z ]{0,64}").prop_map(|(stage, detail)| {
            FailureReason::MtlsInterceptInstallFailed { stage, detail }
        }),
        ("[a-z]{0,16}", "[a-z ]{0,64}").prop_map(|(stage, detail)| {
            FailureReason::WorkloadNetnsProvisionFailed { stage, detail }
        }),
        Just(FailureReason::VmNestedNotOffered),
        Just(FailureReason::LaunchDispositionLost),
        (0u64..1 << 40, 0u64..8).prop_map(|(limit_bytes, oom_kill_count)| {
            FailureReason::VmOutOfMemory { limit_bytes, oom_kill_count }
        }),
    ]
}

fn end() -> impl Strategy<Value = IntendedEnd> {
    prop_oneof![
        stop_decider().prop_map(|decider| IntendedEnd::Stopped { decider }),
        (failure_reason(), proptest::option::of("[a-z ]{0,24}"), failure_decider())
            .prop_map(|(reason, detail, decider)| IntendedEnd::Failed { reason, detail, decider }),
    ]
}

fn state() -> impl Strategy<Value = IntentState> {
    prop_oneof![Just(IntentState::Recorded), Just(IntentState::Committed)]
}

fn fact() -> impl Strategy<Value = StopIntentV1> {
    (alloc(), 0u64..4_000_000_000, end(), state()).prop_map(|(allocation, secs, end, state)| {
        StopIntentV1 {
            allocation,
            recorded_at: UnixInstant::from_unix_duration(Duration::from_secs(secs)),
            end,
            state,
        }
    })
}

/// The one definition of the probe causes, restated: a `Stopped` end whose decider is a probe.
const fn probe_of(end: &IntendedEnd) -> Option<ProbeKill> {
    match end {
        IntendedEnd::Stopped { decider: StopDecider::LivenessProbe, .. } => {
            Some(ProbeKill::Liveness)
        }
        IntendedEnd::Stopped { decider: StopDecider::StartupProbe, .. } => Some(ProbeKill::Startup),
        _ => None,
    }
}

// -----------------------------------------------------------------------------
// The key (ADR-0440): the builder is final in the scaffold; the classifier is pending.
// -----------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// Given any workload and allocation, the key is the pinned persisted format.
    #[test]
    fn the_stopping_key_is_the_pinned_persisted_format(w in workload(), a in alloc()) {
        let key = IntentKey::for_workload_stopping(&w, &a);
        let expected = format!("workloads/{w}/stopping/{a}");
        prop_assert_eq!(key.as_bytes(), expected.as_bytes());
    }

    /// Given any stopping key, neither existing classifier accepts it: the boot walks and the
    /// workload scan skip it, and completion removes it structurally with the other siblings.
    #[test]
    fn the_stopping_key_is_a_non_lineage_sibling_that_neither_classifier_accepts(
        w in workload(), a in alloc()
    ) {
        let key = IntentKey::for_workload_stopping(&w, &a);
        prop_assert!(!IntentKey::is_canonical_workload_record(key.as_bytes()));
        prop_assert!(!IntentKey::is_lineage_key(key.as_bytes()));
    }

    /// Given two distinct (workload, allocation) pairs, their keys differ and neither workload's
    /// sibling prefix is a prefix of the other's key.
    #[test]
    fn two_workloads_stopping_keys_never_collide(
        w1 in workload(), a1 in alloc(), w2 in workload(), a2 in alloc()
    ) {
        prop_assume!(w1 != w2 || a1 != a2);
        let k1 = IntentKey::for_workload_stopping(&w1, &a1);
        let k2 = IntentKey::for_workload_stopping(&w2, &a2);
        prop_assert_ne!(k1.as_bytes(), k2.as_bytes());
        if w1 != w2 {
            let under_w1 = format!("workloads/{w1}/");
            prop_assert!(!k2.as_bytes().starts_with(under_w1.as_bytes()));
        }
    }

    /// Given the key of (w, a), the structural classifier recovers exactly (w, a).
    #[test]
    #[should_panic(expected = "stopping_ids_of does not recover the ids of a stopping key")]
    fn the_stopping_classifier_recovers_the_ids_of_every_stopping_key(w in workload(), a in alloc()) {
        let key = IntentKey::for_workload_stopping(&w, &a);
        prop_assert_eq!(
            IntentKey::stopping_ids_of(key.as_bytes()),
            Some((w, a)),
            "stopping_ids_of does not recover the ids of a stopping key"
        );
    }

    /// Given any other key of the family (body, head, revision, stop, generation, kind), a stopping
    /// key with an empty or nested suffix, or a key of another prefix, the classifier answers `None`.
    #[test]
    fn the_stopping_classifier_refuses_every_other_key_of_the_family(
        w in workload(), a in alloc(), hex in "[a-f0-9]{8}"
    ) {
        let others = [
            format!("workloads/{w}"),
            format!("workloads/{w}/current"),
            format!("workloads/{w}/revisions/{hex}"),
            format!("workloads/{w}/stop"),
            format!("workloads/{w}/generation"),
            format!("workloads/{w}/kind"),
            format!("workloads/{w}/stopping"),
            format!("workloads/{w}/stopping/"),
            format!("workloads/{w}/stopping/{a}/extra"),
            format!("workloads/{w}/Stopping/{a}"),
            format!("nodes/{w}/stopping/{a}"),
            format!("workloads//stopping/{a}"),
            format!("workloads/{w}/stopping/bad id"),
        ];
        for other in &others {
            prop_assert_eq!(
                IntentKey::stopping_ids_of(other.as_bytes()),
                None,
                "stopping_ids_of accepted {}", other
            );
        }
    }
}

// -----------------------------------------------------------------------------
// The value (ADR-0440, ADR-0446).
// -----------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// Given any intent, archiving and decoding through the envelope returns it unchanged.
    #[test]
    fn a_stop_intent_round_trips_through_its_envelope(fact in fact()) {
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&StopIntentEnvelope::latest(fact.clone()))
            .expect("archives");
        let mut aligned = rkyv::util::AlignedVec::<16>::new();
        aligned.extend_from_slice(&bytes);
        let back = rkyv::from_bytes::<StopIntentEnvelope, rkyv::rancor::Error>(&aligned)
            .expect("decodes")
            .into_latest()
            .expect("projects to the latest payload");
        prop_assert_eq!(back, fact);
    }

    /// Given any probe cause, its stopper is the matching probe stopper (`stopped_by`).
    #[test]
    fn a_probe_cause_maps_to_its_probe_stopper(liveness in any::<bool>()) {
        let (kill, by) = if liveness {
            (ProbeKill::Liveness, StoppedBy::LivenessProbe)
        } else {
            (ProbeKill::Startup, StoppedBy::StartupProbe)
        };
        prop_assert_eq!(kill.stopped_by(), by);
    }

    /// Given any end, `probe_kill` is `Some` iff the end is a `Stopped` end whose decider is a
    /// probe, and names that cause. The decider is the only source: a `Failed` end, and a `Stopped`
    /// end of another decider, never is.
    #[test]
    #[should_panic(expected = "probe_kill does not name the probe cause of the end")]
    fn the_probe_cause_of_an_end_is_its_probe_decider(end in end()) {
        prop_assert_eq!(
            end.probe_kill(),
            probe_of(&end),
            "probe_kill does not name the probe cause of the end"
        );
    }

    /// Given any intent, it is withdrawable iff it is `Recorded` and its end is a probe kill.
    #[test]
    #[should_panic(expected = "is_withdrawable refuses a Recorded probe intent")]
    fn an_intent_is_withdrawable_iff_recorded_and_a_probe_kill(fact in fact()) {
        let expected = fact.state == IntentState::Recorded && probe_of(&fact.end).is_some();
        prop_assert_eq!(
            fact.is_withdrawable(),
            expected,
            "is_withdrawable refuses a Recorded probe intent"
        );
    }

    /// Given a `Committed` intent or one of a non-probe cause, it is never withdrawable: a
    /// committed intent is irreversible and no withdrawal exists for an operator, system, deletion,
    /// replacement, platform, launch or fail-closed stop.
    #[test]
    fn a_committed_or_non_probe_intent_is_never_withdrawable(fact in fact()) {
        if fact.state == IntentState::Committed || probe_of(&fact.end).is_none() {
            prop_assert!(!fact.is_withdrawable());
        }
    }
}

// -----------------------------------------------------------------------------
// The typed end (R37, R38, R42): deciders, the derivation of a stop's row and the codec.
// -----------------------------------------------------------------------------

/// The derivation table of feature-delta section 3.7.3, restated independently of the
/// implementation: the row's reason and claim of a stop by each decider.
fn derived(decider: StopDecider) -> (TransitionReason, Option<TerminalCondition>) {
    let stopped = |by| {
        (
            TransitionReason::Stopped { by: StoppedBy::Reconciler },
            Some(TerminalCondition::Stopped { by }),
        )
    };
    match decider {
        StopDecider::Operator | StopDecider::Replacement => stopped(StoppedBy::Operator),
        StopDecider::System => stopped(StoppedBy::SystemGc),
        StopDecider::LivenessProbe => stopped(StoppedBy::LivenessProbe),
        StopDecider::StartupProbe => stopped(StoppedBy::StartupProbe),
        StopDecider::PlatformReclaimed => {
            (TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed }, None)
        }
        StopDecider::LaunchEnded => (TransitionReason::LaunchSuperseded, None),
    }
}

proptest! {
    #![proptest_config(config())]

    /// Given any decider, the row's reason of a stop is the table's.
    #[test]
    #[should_panic(expected = "StopDecider::reason is not the derivation table")]
    fn the_reason_of_a_stop_is_the_derivation_tables(decider in stop_decider()) {
        prop_assert_eq!(
            decider.reason(),
            derived(decider).0,
            "StopDecider::reason is not the derivation table for {:?}", decider
        );
    }

    /// Given any decider, the terminal claim of a stop is the table's: the replacement stop and the
    /// operator's stop carry one claim, the platform reclaim and the launch end carry none.
    #[test]
    #[should_panic(expected = "StopDecider::terminal is not the derivation table")]
    fn the_claim_of_a_stop_is_the_derivation_tables(decider in stop_decider()) {
        prop_assert_eq!(
            decider.terminal(),
            derived(decider).1,
            "StopDecider::terminal is not the derivation table for {:?}", decider
        );
    }

    /// Given any planned decider, the persisted decider it widens to claims a stop: a planned stop
    /// always has a terminal claim.
    #[test]
    #[should_panic(expected = "a planned stop has no terminal claim")]
    fn every_planned_stop_carries_a_terminal_claim(pick in 0u8..5) {
        let planned = match pick {
            0 => PlannedStopDecider::Operator,
            1 => PlannedStopDecider::System,
            2 => PlannedStopDecider::Replacement,
            3 => PlannedStopDecider::LivenessProbe,
            _ => PlannedStopDecider::StartupProbe,
        };
        prop_assert!(
            StopDecider::from(planned).terminal().is_some(),
            "a planned stop has no terminal claim: {:?}", planned
        );
    }

    /// Given a probe cause, its planned decider and its persisted decider are the matching probe
    /// decider, and the planned decider widens to the persisted one.
    #[test]
    fn a_probe_cause_maps_to_its_probe_deciders(liveness in any::<bool>()) {
        let (kill, planned, persisted) = if liveness {
            (ProbeKill::Liveness, PlannedStopDecider::LivenessProbe, StopDecider::LivenessProbe)
        } else {
            (ProbeKill::Startup, PlannedStopDecider::StartupProbe, StopDecider::StartupProbe)
        };
        prop_assert_eq!(PlannedStopDecider::from(kill), planned);
        prop_assert_eq!(StopDecider::from(kill), persisted);
        prop_assert_eq!(StopDecider::from(planned), persisted);
    }

    /// Given any planned decider, widening it to the persisted decider keeps its name: the planned
    /// set is exactly the persisted set without `PlatformReclaimed` and `LaunchEnded`.
    #[test]
    fn a_planned_decider_widens_to_the_persisted_decider_of_the_same_name(pick in 0u8..5) {
        let (planned, persisted) = match pick {
            0 => (PlannedStopDecider::Operator, StopDecider::Operator),
            1 => (PlannedStopDecider::System, StopDecider::System),
            2 => (PlannedStopDecider::Replacement, StopDecider::Replacement),
            3 => (PlannedStopDecider::LivenessProbe, StopDecider::LivenessProbe),
            _ => (PlannedStopDecider::StartupProbe, StopDecider::StartupProbe),
        };
        prop_assert_eq!(StopDecider::from(planned), persisted);
    }

    /// Given any failure reason other than the launch's own, it converts into the same-named row
    /// reason with the same payload, and the conversion is a failure.
    #[test]
    fn a_failure_reason_converts_to_a_row_reason_that_is_a_failure(
        detail in "[a-z ]{0,32}", stage in "[a-z]{0,12}"
    ) {
        prop_assert_eq!(
            TransitionReason::from(FailureReason::DriverInternalError { detail: detail.clone() }),
            TransitionReason::DriverInternalError { detail: detail.clone() }
        );
        prop_assert_eq!(
            TransitionReason::from(FailureReason::MtlsInterceptInstallFailed {
                stage: stage.clone(),
                detail: detail.clone(),
            }),
            TransitionReason::MtlsInterceptInstallFailed { stage, detail }
        );
        let nested = TransitionReason::from(FailureReason::VmNestedNotOffered);
        prop_assert_eq!(&nested, &TransitionReason::VmNestedNotOffered);
        prop_assert!(nested.is_failure());
    }

    /// Given any intent, the store codec round trips it, and the bytes it writes are the bytes of
    /// the envelope at V1.
    #[test]
    fn a_stop_intent_round_trips_through_the_store_codec(fact in fact()) {
        let bytes = fact.archive_for_store().expect("archives");
        let direct = rkyv::to_bytes::<rkyv::rancor::Error>(&StopIntentEnvelope::latest(fact.clone()))
            .expect("archives");
        prop_assert_eq!(bytes.as_slice(), direct.as_slice());
        prop_assert_eq!(StopIntentV1::from_store_bytes(&bytes).expect("decodes"), fact);
    }

    /// Given bytes that are not an archived envelope, decoding answers a typed error and never
    /// panics or invents an intent.
    #[test]
    fn bytes_that_are_not_an_envelope_do_not_decode(garbage in proptest::collection::vec(any::<u8>(), 0..16)) {
        prop_assert!(StopIntentV1::from_store_bytes(&garbage).is_err());
    }
}

proptest! {
    #![proptest_config(config())]

    /// Given an end with a reason text and a detail and a bound, `capped` yields an end whose every
    /// string is within the bound, flagged iff a string was shortened, with the variant and decider
    /// unchanged, and idempotent.
    #[test]
    #[should_panic(expected = "IntendedEnd::capped kept a string longer than the bound")]
    fn a_capped_end_bounds_every_string_and_flags_a_shortening(
        reason_text in "[a-z ]{0,96}", detail in "[a-z ]{0,96}", decider in failure_decider(), max in 0usize..40
    ) {
        let end = IntendedEnd::Failed {
            reason: FailureReason::DriverInternalError { detail: reason_text.clone() },
            detail: Some(detail.clone()),
            decider,
        };
        let (capped, flagged) = end.capped(max);
        let IntendedEnd::Failed {
            reason: FailureReason::DriverInternalError { detail: kept_reason },
            detail: Some(kept_detail),
            decider: kept_decider,
        } = &capped
        else {
            return Err(TestCaseError::fail("capping changed the variant or dropped a string"));
        };
        prop_assert_eq!(*kept_decider, decider);
        prop_assert!(
            kept_reason.len() <= max && kept_detail.len() <= max,
            "IntendedEnd::capped kept a string longer than the bound ({} and {} over {})",
            kept_reason.len(), kept_detail.len(), max
        );
        prop_assert_eq!(flagged, reason_text.len() > max || detail.len() > max);
        let (again, again_flagged) = capped.capped(max);
        prop_assert_eq!(&again, &capped);
        prop_assert!(!again_flagged, "IntendedEnd::capped is not idempotent");
    }

    /// Given an end whose strings are within the bound, `capped` returns it unchanged and unflagged.
    #[test]
    fn an_end_within_the_bound_is_unchanged_and_unflagged(end in end()) {
        let (capped, flagged) = end.capped(4096);
        prop_assert_eq!(&capped, &end);
        prop_assert!(!flagged);
    }
}

/// Given the launch's own failure reason, it converts into the row's `LaunchDispositionLost`, a
/// failure (feature-delta section 3.7.3: `LaunchDispositionLost` is appended to the true side of
/// `TransitionReason::is_failure`). The scaffold converts it to a driver error, so this is RED until
/// DELIVER adds the row reason.
#[test]
#[should_panic(expected = "the launch disposition lost reason converts to another reason")]
fn the_launch_disposition_lost_reason_converts_to_its_own_row_reason() {
    let row = TransitionReason::from(FailureReason::LaunchDispositionLost);
    assert!(
        format!("{row:?}").contains("LaunchDispositionLost"),
        "the launch disposition lost reason converts to another reason: {row:?}"
    );
    assert!(row.is_failure(), "the launch disposition lost reason is not a failure");
}

// -----------------------------------------------------------------------------
// The stuck-stop threshold (ADR-0443, R21).
// -----------------------------------------------------------------------------

/// The threshold is the sum of the teardown backoff schedule: the instant of the emission at which
/// the schedule reaches its held 60 s step, 108 s.
#[test]
fn the_stop_overdue_threshold_is_one_hundred_and_eight_seconds() {
    assert_eq!(STOP_OVERDUE_AFTER, Duration::from_secs(108));
}
