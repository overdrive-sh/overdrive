//! Sensitivity of the seven converted timeline scenarios (ADR-0396; feature-delta § "Seed-dependent
//! workload rows").
//!
//! Owner path: `Harness::new().only(scenario).run(seed)` over the real production owners with
//! `Sim*` adapters at their ports. Evidence tier: Tier 1, in-process, default lane. Oracle: the
//! semantic digest each report carries and the scenario's own verdict. Fault stimulus: whatever the
//! swarm plans for the seed.
//!
//! A scenario whose events do not depend on its seed is insensitive: the sweep's `insensitive`
//! check fails it, and its twin check compares one constant trace with itself. The property pinned
//! here is the one the sweep applies, evaluated directly: over the fewest fresh seeds the sweep
//! evaluates, the semantic digest takes at least two distinct values, and the trace is not empty.
//! The count is spelled locally (the pinned `SENSITIVITY_MIN_SEEDS` is not exported at the crate
//! root yet); the distinct-digest count is the whole content of `sensitivity`.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;

use overdrive_sim::{Harness, Invariant, InvariantStatus, RootSeed, TraceDigest};
use overdrive_testing::placement;

placement!(host_pure);

/// The fewest fresh seeds over which the sweep evaluates sensitivity (feature-delta § "Public set
/// of the trace module": 32).
const SENSITIVITY_SEEDS: u64 = 32;

/// SHA-256 of zero bytes: the semantic digest of a scenario that emitted no scenario event.
const EMPTY_TRACE_DIGEST: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Well-spread fresh seeds.
fn fresh_seeds() -> impl Iterator<Item = u64> {
    (0..SENSITIVITY_SEEDS)
        .map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

/// Contract: over `SENSITIVITY_SEEDS` fresh seeds every run passes, no semantic digest is that of
/// an empty trace, and the semantic digests are not all equal. `CONTRACT_SHAPE`: pure-function
/// (the digest is a function of the seed).
fn assert_scenario_is_sensitive(invariant: Invariant) {
    let name = invariant.as_canonical();
    let empty: TraceDigest =
        EMPTY_TRACE_DIGEST.parse().expect("the empty-trace digest is 64 lowercase hex");
    let mut digests = BTreeSet::new();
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
        digests.insert(result.semantic_digest);
    }
    assert!(
        digests.len() >= 2,
        "{name}: the semantic digest never varies over {SENSITIVITY_SEEDS} seeds ({} distinct)",
        digests.len()
    );
}

#[test]
#[should_panic(
    expected = "hydrator-eventually-converges: the semantic digest never varies over 32 seeds"
)]
fn hydrator_eventually_converges_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::HydratorEventuallyConverges);
}

#[test]
#[should_panic(
    expected = "exit-event-observable-outcome: the semantic digest never varies over 32 seeds"
)]
fn exit_event_observable_outcome_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::ExitEventObservableOutcome);
}

#[test]
#[should_panic(
    expected = "terminal-contention-converges: the semantic digest never varies over 32 seeds"
)]
fn terminal_contention_converges_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::TerminalContentionConverges);
}

#[test]
#[should_panic(
    expected = "workload-gc-orphan-converges: the semantic digest never varies over 32 seeds"
)]
fn workload_gc_orphan_converges_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::WorkloadGcOrphanConverges);
}

#[test]
#[should_panic(
    expected = "workload-gc-resubmit-creates-fresh: the semantic digest never varies over 32 seeds"
)]
fn workload_gc_resubmit_creates_fresh_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::WorkloadGcResubmitCreatesFresh);
}

#[test]
#[should_panic(
    expected = "svid-running-set-holds-valid-svid: the semantic digest never varies over 32 seeds"
)]
fn svid_running_set_holds_valid_svid_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::SvidRunningSetHoldsValidSvid);
}

#[test]
#[should_panic(
    expected = "vm-reclamation-converges: the semantic digest never varies over 32 seeds"
)]
fn vm_reclamation_converges_is_seed_sensitive() {
    assert_scenario_is_sensitive(Invariant::VmReclamationConverges);
}
