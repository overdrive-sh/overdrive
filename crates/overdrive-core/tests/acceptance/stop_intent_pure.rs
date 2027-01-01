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
    IntendedEnd, IntentState, ProbeKill, STOP_OVERDUE_AFTER, StopIntentEnvelope, StopIntentV1,
};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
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

fn stopped_by() -> impl Strategy<Value = StoppedBy> {
    prop_oneof![
        Just(StoppedBy::Operator),
        Just(StoppedBy::Reconciler),
        Just(StoppedBy::SystemGc),
        Just(StoppedBy::PlatformReclaimed),
        Just(StoppedBy::LivenessProbe),
        Just(StoppedBy::StartupProbe),
    ]
}

fn end() -> impl Strategy<Value = IntendedEnd> {
    prop_oneof![
        (stopped_by(), any::<bool>()).prop_map(|(by, claims)| IntendedEnd::Stopped {
            reason: TransitionReason::Stopped { by },
            terminal: claims.then_some(TerminalCondition::Stopped { by }),
        }),
        Just(IntendedEnd::Stopped { reason: TransitionReason::LaunchSuperseded, terminal: None }),
        proptest::option::of("[a-z ]{0,24}").prop_map(|detail| IntendedEnd::Failed {
            reason: TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(1),
                signal: None,
                stderr_tail: None,
            },
            detail,
        }),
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

/// The one definition of the probe causes, restated: a `Stopped` end whose terminal claim is a probe
/// stopper.
fn probe_of(end: &IntendedEnd) -> Option<ProbeKill> {
    match end {
        IntendedEnd::Stopped {
            terminal: Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
            ..
        } => Some(ProbeKill::Liveness),
        IntendedEnd::Stopped {
            terminal: Some(TerminalCondition::Stopped { by: StoppedBy::StartupProbe }),
            ..
        } => Some(ProbeKill::Startup),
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
            Some((w.clone(), a.clone())),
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

    /// Given any end, `probe_kill` is `Some` iff the end is a `Stopped` end whose terminal claim
    /// is a probe stopper, and names that cause.
    #[test]
    #[should_panic(expected = "probe_kill does not name the probe cause of the end")]
    fn the_probe_cause_of_an_end_is_its_probe_stopper_claim(end in end()) {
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
// The stuck-stop threshold (ADR-0443, R21).
// -----------------------------------------------------------------------------

/// The threshold is the sum of the teardown backoff schedule: the instant of the emission at which
/// the schedule reaches its held 60 s step, 108 s.
#[test]
fn the_stop_overdue_threshold_is_one_hundred_and_eight_seconds() {
    assert_eq!(STOP_OVERDUE_AFTER, Duration::from_secs(108));
}
