//! fix-exit-observer-running-gate step 01-05 (Solution 4) — DST
//! integration test for the `ExitEventObservableOutcome` invariant.
//!
//! Drives the scenario through `Harness::new().only(..).run(..)` (which itself drives the live
//! `action_shim + exit_observer + SimDriver + SimObservationStore`
//! wiring over the seed's planned workload-exit timeline) and asserts the invariant holds. The
//! degraded escalation path is reached by the scenario's observation-write-failure fault rows,
//! not by a fixed second phase. See
//! `crates/overdrive-sim/src/invariants/exit_event_observable_outcome.rs`
//! for the scenario bodies.
//!
//! With Solution 1' (oneshot-gated watcher emission) landed in steps
//! 01-02 / 01-03, this test passes naturally — every `ExitEvent`
//! consumed by the observer produces at least one of the three
//! visible outcomes named by AC1. The test's load-bearing role is
//! preventing future regressions through any emission path that
//! bypasses the gate.
//!
//! Closes the gap predecessor RCA
//! `fix-exit-observer-write-retry/deliver/rca.md:107-109` named and
//! `docs/evolution/2026-05-02-fix-exit-observer-write-retry.md:64`
//! left open.
//!
//! See:
//! - `docs/feature/fix-exit-observer-running-gate/deliver/rca.md`
//! - `docs/feature/fix-exit-observer-write-retry/deliver/rca.md`
//!   (predecessor; symmetric write-failure leg)

use overdrive_sim::{Harness, Invariant, InvariantStatus, RootSeed};

/// AC1 + AC3 + AC4 + AC6 — the invariant holds over a seeded workload-exit timeline with
/// Solution 1' landed.
#[test]
fn invariant_holds_over_a_seeded_workload_exit_timeline() {
    let report = Harness::new()
        .only(Invariant::ExitEventObservableOutcome)
        .run(RootSeed::new(0x00ff_a11e))
        .expect("the harness composes a runtime");
    assert_eq!(report.invariants.len(), 1, "exactly the selected scenario runs");
    let result = &report.invariants[0];

    assert_eq!(
        result.name,
        Invariant::ExitEventObservableOutcome.as_canonical(),
        "invariant name MUST round-trip with the catalogue's canonical \
         kebab-case spelling so `cargo dst --only \
         exit-event-observable-outcome` resolves correctly",
    );

    assert!(
        matches!(result.status, InvariantStatus::Pass),
        "ExitEventObservableOutcome invariant FAILED: cause = {:?}. With \
         Solution 1' landed in steps 01-02 / 01-03, every ExitEvent \
         consumed by the worker exit_observer MUST produce at least one \
         of (a) AllocStatusRow with state ∈ {{Failed, Terminated}}, (b) \
         degraded LifecycleEvent carrying \
         TransitionReason::DriverInternalError, or (c) structured \
         tracing::error! naming the alloc_id. A failure here means a \
         future emission path bypassed the gate or violated the May-2 \
         loud-failure-semantics contract.",
        result.cause,
    );
}

/// AC2 + the canonical-name round-trip property — the new variant is
/// reachable from `Invariant::ALL` and resolves through `FromStr`. If
/// a future refactor drops the variant from the catalogue or breaks
/// the round-trip, this test catches it.
#[test]
fn variant_is_in_catalogue_and_round_trips() {
    let canonical = Invariant::ExitEventObservableOutcome.as_canonical();
    assert_eq!(canonical, "exit-event-observable-outcome");

    let parsed: Invariant = canonical.parse().expect("canonical name MUST parse via FromStr");
    assert_eq!(parsed, Invariant::ExitEventObservableOutcome);

    assert!(
        Invariant::ALL.contains(&Invariant::ExitEventObservableOutcome),
        "ExitEventObservableOutcome MUST appear in `Invariant::ALL` so \
         the harness's default catalogue iterates it under `cargo dst` \
         without requiring `--only`",
    );
}
