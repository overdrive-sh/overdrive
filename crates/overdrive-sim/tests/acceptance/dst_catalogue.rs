//! Catalogue membership after the static checks leave DST (ADR-0393).
//!
//! Contract: the DST catalogue holds exactly the 20 timeline scenarios, so the 27 checks that move
//! to their owning crates are no longer catalogue members. Owner path: `Invariant::ALL`.
//! Evidence tier: Tier 1, in-process, default lane.

#![allow(clippy::expect_used)]

use std::collections::BTreeSet;

use overdrive_sim::Invariant;
use overdrive_testing::placement;

placement!(host_pure);

/// The 20 timeline scenarios the catalogue keeps (feature-delta § "Scenarios, declared classes
/// and spec coverage", and `teardown-trajectory-ordered` of restart-history-across-replacement):
/// the oracle of the membership test.
const TIMELINE_SCENARIOS: [&str; 20] = [
    "sim-observation-lww-converges",
    "replay-equivalence-provision-record",
    "write-through-ordering",
    "hydrator-eventually-converges",
    "exit-event-observable-outcome",
    "terminal-contention-converges",
    "workload-gc-orphan-converges",
    "workload-gc-resubmit-creates-fresh",
    "workflow-journal-write-ordering",
    "workflow-exactly-once-effect-on-resume",
    "workflow-budget-exhaustion-mints-terminal",
    "workflow-per-step-retry-policy-governs-redrive",
    "svid-running-set-holds-valid-svid",
    "vm-reclamation-converges",
    "gateway-application-generation-lifecycle-is-safe",
    "gateway-application-shutdown-converges",
    "volume-single-writer",
    "volume-data-survives-restart",
    "volume-no-drain-failure-charges-budget",
    "teardown-trajectory-ordered",
];

/// Oracle: the set of canonical names in `Invariant::ALL` equals the 20 timeline scenarios, with
/// no duplicates. `CONTRACT_SHAPE`: bounded-change.
#[test]
fn the_catalogue_holds_exactly_the_twenty_timeline_scenarios() {
    let held: Vec<&str> = Invariant::ALL.iter().map(|i| i.as_canonical()).collect();
    let held_set: BTreeSet<&str> = held.iter().copied().collect();
    let expected: BTreeSet<&str> = TIMELINE_SCENARIOS.iter().copied().collect();

    assert_eq!(held.len(), held_set.len(), "no scenario is listed twice");
    assert_eq!(
        held_set,
        expected,
        "the catalogue must hold exactly the 20 timeline scenarios; it holds {} entries",
        held.len()
    );
}
