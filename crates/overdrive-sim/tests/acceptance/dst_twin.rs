//! The twin check (ADR-0396; feature-delta § "Twin comparison surface").
//!
//! Owner path: `Harness::run_twinned` over the real production owners with `Sim*` adapters at their
//! ports. Evidence tier: Tier 1, in-process, default lane. Oracle: `TwinnedReport::mismatches`,
//! `TwinnedReport::report` against a plain `run` of the same seed, and the `Display` text of
//! `TwinMismatch`. Fault stimulus: whatever the swarm plans for the seed.
//!
//! The contract pins no seam that forces two executions of one plan to diverge, so a real mismatch
//! is not produced here; the `Display` shape is pinned on a constructed value (all four fields are
//! public).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use overdrive_sim::{Harness, Invariant, RootSeed, TwinMismatch};
use overdrive_testing::placement;

placement!(host_pure);

/// The seven converted timeline scenarios (#24, #26, #27, #28, #29, #36, #39).
const CONVERTED: [Invariant; 7] = [
    Invariant::HydratorEventuallyConverges,
    Invariant::ExitEventObservableOutcome,
    Invariant::TerminalContentionConverges,
    Invariant::WorkloadGcOrphanConverges,
    Invariant::WorkloadGcResubmitCreatesFresh,
    Invariant::SvidRunningSetHoldsValidSvid,
    Invariant::VmReclamationConverges,
];

/// Contract: a twinned run of a converted scenario yields no mismatch, and its `report` carries
/// the verdicts and both digests a plain `run` of the same seed carries (the first execution is the
/// run). `CONTRACT_SHAPE`: pure-function.
#[test]
fn twinned_run_of_a_converted_scenario_has_no_mismatch_and_reports_what_run_reports() {
    for invariant in CONVERTED {
        for seed in [1_u64, 0x9e37_79b9_7f4a_7c15, u64::MAX] {
            let name = invariant.as_canonical();
            let twinned = Harness::new()
                .only(invariant)
                .run_twinned(RootSeed::new(seed))
                .expect("the harness composes a runtime");
            let plain = Harness::new()
                .only(invariant)
                .run(RootSeed::new(seed))
                .expect("the harness composes a runtime");
            assert!(
                twinned.mismatches.is_empty(),
                "{name}/{seed}: twin executions of one plan diverged: {}",
                twinned.mismatches.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
            );
            assert_eq!(twinned.report.invariants, plain.invariants, "{name}/{seed}");
        }
    }
}

/// Contract: `TwinMismatch` renders as `<invariant>: event <index>: first=<text|none>
/// second=<text|none>`; a side is `none` when that trace ended first. `CONTRACT_SHAPE`:
/// pure-function.
#[test]
fn twin_mismatch_display_names_the_invariant_the_event_index_and_both_sides() {
    let both = TwinMismatch {
        invariant: "hydrator-eventually-converges".to_owned(),
        index: 7,
        first: Some("t=3000000ns scenario converged: service=s1 tick=2".to_owned()),
        second: Some("t=3000000ns scenario converged: service=s1 tick=3".to_owned()),
    };
    assert_eq!(
        both.to_string(),
        "hydrator-eventually-converges: event 7: first=t=3000000ns scenario converged: \
         service=s1 tick=2 second=t=3000000ns scenario converged: service=s1 tick=3"
    );

    let first_ended = TwinMismatch {
        invariant: "vm-reclamation-converges".to_owned(),
        index: 0,
        first: None,
        second: Some("t=0ns driver row: at=0".to_owned()),
    };
    assert_eq!(
        first_ended.to_string(),
        "vm-reclamation-converges: event 0: first=none second=t=0ns driver row: at=0"
    );

    let second_ended = TwinMismatch {
        invariant: "vm-reclamation-converges".to_owned(),
        index: 12,
        first: Some("t=1ns driver heal".to_owned()),
        second: None,
    };
    assert_eq!(
        second_ended.to_string(),
        "vm-reclamation-converges: event 12: first=t=1ns driver heal second=none"
    );
}
