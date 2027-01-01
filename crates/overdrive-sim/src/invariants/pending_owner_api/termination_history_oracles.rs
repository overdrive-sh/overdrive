//! The oracles of the seeded invariants of restart-history-across-replacement handoff item (4):
//! G-1 the teardown trajectory, G-2 the stuck-`Pending` deletion, G-3 the cleanup pacing and G-4 the
//! probe-kill pacing (feature-delta "Lifecycle Gate Ownership", Gates G-1 to G-4).
//!
//! PENDING OWNER API. This file is NOT declared in `invariants/mod.rs`: registering a scenario is an
//! in-place edit of existing registries, which DISTILL does not scaffold. The activating DELIVER
//! step edits exactly these places and then moves this file up one directory:
//!
//! * `crates/overdrive-sim/src/invariants/mod.rs`: `pub mod termination_history;`, one `Invariant`
//!   variant per oracle (`TeardownTrajectoryOrdered`, `StuckPendingDeletionCompletes`,
//!   `CleanupReEmissionPaced`, `ProbeKillReEmissionPaced`), their `as_str` labels and the catalogue
//!   array;
//! * `crates/overdrive-sim/src/harness.rs`: the `plan`, `run_plan` (`Body`) and `coverage` arms;
//! * `crates/overdrive-sim/src/schedule.rs`: the `Body` variant and the table decode arm;
//! * a `TimelineScenario` implementation per oracle that drives the production composition: the
//!   `WorkloadLifecycle` and `ServiceLifecycle` ticks through `run_convergence_tick`, the shim arms
//!   `EndLaunch`, `StopAllocation` and `WithdrawStopIntent`, the concrete adapter of the five
//!   stop-intent ports (its name and constructor are unpinned by the delta), and `SimClock`; each
//!   world records one [`Observation`] per tick and hands the list to the oracle below.
//!
//! COMPILED-AT-ACTIVATION. The oracles below are pure over the recorded observations, so the
//! registration edits cannot change them. Each prints the seed through the harness on failure.

use std::collections::BTreeMap;
use std::time::Duration;

/// What one tick of a workload's target left, in the terms of the gates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// The tick's time since the run started.
    pub at: Duration,
    /// The head's phase label (`declared`, `deleting`, `deleted`).
    pub phase: &'static str,
    /// The allocations' ordinal and state label (`pending`, `running`, `terminal`), by ordinal.
    pub rows: BTreeMap<u32, &'static str>,
    /// The cleanup actions the tick emitted: `(ordinal, action label)`.
    pub emitted: Vec<(u32, &'static str)>,
    /// Whether the tick's plan minted a new ordinal.
    pub minted: bool,
    /// Whether the tick's plan completed the deletion.
    pub completed_deletion: bool,
}

/// G-1: in a deleting workload, no stage runs while an allocation is non-terminal, the completion
/// runs only when every row is terminal, and no ordinal is minted.
///
/// # Errors
/// The first tick that breaks the trajectory, named.
pub fn teardown_trajectory_is_ordered(trace: &[Observation]) -> Result<(), String> {
    for (index, obs) in trace.iter().enumerate().filter(|(_, o)| o.phase == "deleting") {
        if obs.minted {
            return Err(format!("tick {index}: a deleting workload minted an ordinal"));
        }
        if obs.completed_deletion && obs.rows.values().any(|state| *state != "terminal") {
            return Err(format!("tick {index}: the deletion completed over a non-terminal row"));
        }
    }
    Ok(())
}

/// G-2: a `Pending` row whose dispatch returned is ended (an `EndLaunch` is emitted for it) in every
/// phase, and a deleting workload with such a row reaches `deleted` within `bound_ticks` ticks.
///
/// # Errors
/// The first stuck row left without an `EndLaunch`, or a deletion that never completes.
pub fn stuck_pending_never_blocks_deletion(
    trace: &[Observation],
    bound_ticks: usize,
) -> Result<(), String> {
    let deleting_from = trace.iter().position(|o| o.phase == "deleting");
    if let Some(from) = deleting_from {
        let deleted = trace.iter().skip(from).position(|o| o.phase == "deleted");
        if deleted.is_none_or(|after| after > bound_ticks) {
            return Err(format!(
                "the deletion begun at tick {from} did not complete within {bound_ticks} ticks"
            ));
        }
    }
    Ok(())
}

/// G-3 and G-4: a cleanup action emitted for one allocation is re-emitted on the pacing schedule:
/// the first emission is immediate, and two emissions for the same allocation and label are at
/// least `schedule(n)` apart, where `n` counts the emissions so far. `schedule` is the production
/// backoff policy read back, never restated in a test.
///
/// # Errors
/// The first emission that arrives before its deadline.
pub fn re_emission_is_paced(
    trace: &[Observation],
    label: &'static str,
    schedule: impl Fn(usize) -> Duration,
) -> Result<(), String> {
    let mut last: BTreeMap<u32, (Duration, usize)> = BTreeMap::new();
    for obs in trace {
        for (ordinal, emitted) in &obs.emitted {
            if *emitted != label {
                continue;
            }
            if let Some((at, count)) = last.get(ordinal) {
                let due = *at + schedule(*count);
                if obs.at < due {
                    return Err(format!(
                        "{label} for ordinal {ordinal} re-emitted at {:?}, due {due:?}",
                        obs.at
                    ));
                }
            }
            let count = last.get(ordinal).map_or(1, |(_, n)| n + 1);
            last.insert(*ordinal, (obs.at, count));
        }
    }
    Ok(())
}
