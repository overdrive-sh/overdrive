//! Sensitivity of the converted timeline scenarios (ADR-0396; feature-delta § "Seed-dependent
//! workload rows" and § "Seed-dependent workload rows (the remaining scenarios)").
//!
//! Owner path: `Harness::new().only(scenario).run(seed)` over the real production owners with
//! `Sim*` adapters at their ports. Evidence tier: Tier 1, in-process, default lane. Oracle: the
//! semantic digest each report carries and the scenario's own verdict. Fault stimulus: whatever the
//! swarm plans for the seed.
//!
//! A scenario whose events do not depend on its seed is insensitive: the sweep's `insensitive`
//! check fails it, and its twin check compares one constant trace with itself. The property pinned
//! here is the one the sweep applies, evaluated through the sweep's own `sensitivity` gate: over
//! `SENSITIVITY_MIN_SEEDS` fresh seeds the semantic digest takes at least two distinct values, and
//! the trace is not empty.
//!
//! Limitation: a report exposes digests, not events, so the public surface cannot tell a digest
//! that varies because the owner's outcome varies from one that varies because the scenario only
//! echoes its drawn ids. The digest check is the strongest sensitivity oracle reachable without
//! new API; owner-outcome variation is covered by each scenario's own tests.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;

use overdrive_sim::{
    Harness, Invariant, InvariantStatus, RootSeed, SENSITIVITY_MIN_SEEDS, Sensitivity, TraceDigest,
    sensitivity,
};
use overdrive_testing::placement;

placement!(host_pure);

/// SHA-256 of zero bytes: the semantic digest of a scenario that emitted no scenario event.
const EMPTY_TRACE_DIGEST: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Well-spread fresh seeds.
fn fresh_seeds() -> impl Iterator<Item = u64> {
    (0..SENSITIVITY_MIN_SEEDS as u64)
        .map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

/// Contract: over `SENSITIVITY_MIN_SEEDS` fresh seeds every run passes, no semantic digest is that of
/// an empty trace, and the semantic digests are not all equal. `CONTRACT_SHAPE`: pure-function
/// (the digest is a function of the seed).
fn assert_scenario_is_sensitive(invariant: Invariant) {
    let name = invariant.as_canonical();
    let empty: TraceDigest =
        EMPTY_TRACE_DIGEST.parse().expect("the empty-trace digest is 64 lowercase hex");
    let mut digests = Vec::new();
    for seed in fresh_seeds() {
        let report = Harness::new()
            .only(invariant)
            .run(RootSeed::new(seed))
            .expect("the harness composes a runtime");
        assert_eq!(report.invariants.len(), 1, "{name}/{seed}: one scenario selected");
        let result = &report.invariants[0];
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "{name}/{seed} failed at tick {} on {}: {:?}",
            result.tick,
            result.host,
            result.cause
        );
        assert_ne!(
            result.semantic_digest, empty,
            "{name}/{seed}: the scenario emitted no scenario event"
        );
        digests.push(result.semantic_digest);
    }
    assert_eq!(
        sensitivity(&digests),
        Sensitivity::Sensitive,
        "{name}: the semantic digest never varies over {SENSITIVITY_MIN_SEEDS} seeds ({} distinct)",
        digests.iter().collect::<BTreeSet<_>>().len()
    );
}

#[test]
fn hydrator_eventually_converges_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::HydratorEventuallyConverges);
}

#[test]
fn exit_event_observable_outcome_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::ExitEventObservableOutcome);
}

#[test]
fn terminal_contention_converges_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::TerminalContentionConverges);
}

#[test]
fn workload_gc_orphan_converges_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::WorkloadGcOrphanConverges);
}

#[test]
fn workload_gc_resubmit_creates_fresh_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::WorkloadGcResubmitCreatesFresh);
}

#[test]
fn svid_running_set_holds_valid_svid_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::SvidRunningSetHoldsValidSvid);
}

#[test]
fn vm_reclamation_converges_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::VmReclamationConverges);
}

#[test]
fn replay_equivalence_provision_record_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::ReplayEquivalenceProvisionRecord);
}

#[test]
fn write_through_ordering_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::WriteThroughOrdering);
}

#[test]
fn workflow_journal_write_ordering_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::WorkflowJournalWriteOrdering);
}

#[test]
fn workflow_exactly_once_effect_on_resume_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::WorkflowExactlyOnceEffectOnResume);
}

#[test]
fn workflow_budget_exhaustion_mints_terminal_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::WorkflowBudgetExhaustionMintsTerminal);
}

#[test]
fn workflow_per_step_retry_policy_governs_redrive_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::WorkflowPerStepRetryPolicyGovernsRedrive);
}

#[test]
#[should_panic(
    expected = "gateway-application-generation-lifecycle-is-safe: the semantic digest never varies over 32 seeds"
)]
fn gateway_application_generation_lifecycle_is_safe_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::GatewayApplicationGenerationLifecycleIsSafe);
}

#[test]
#[should_panic(
    expected = "gateway-application-shutdown-converges: the semantic digest never varies over 32 seeds"
)]
fn gateway_application_shutdown_converges_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::GatewayApplicationShutdownConverges);
}

#[test]
#[should_panic(expected = "volume-single-writer: the semantic digest never varies over 32 seeds")]
fn volume_single_writer_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::VolumeSingleWriter);
}

#[test]
#[should_panic(
    expected = "volume-data-survives-restart: the semantic digest never varies over 32 seeds"
)]
fn volume_data_survives_restart_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::VolumeDataSurvivesRestart);
}

#[test]
#[should_panic(
    expected = "volume-no-drain-failure-charges-budget: the semantic digest never varies over 32 seeds"
)]
fn volume_no_drain_failure_charges_budget_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::VolumeNoDrainFailureChargesBudget);
}
