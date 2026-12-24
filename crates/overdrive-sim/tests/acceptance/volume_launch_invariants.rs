//! The seeded node-local volume launch invariants through the DST harness (GH #348, ADR-0317,
//! ADR-0318; S-VOL-48 `single_writer`, S-VOL-49 `data_survives_restart`, S-VOL-50
//! `no_drain_failure_charges_budget`).
//!
//! The driving port is the harness (`Harness::new().only(..).run(seed)`), the same surface the
//! catalogue's other pending invariants use: none of the three is in `Invariant::ALL` until the
//! volume launch path and `SimVolumeBacking` land, so the default catalogue and `cargo dst` are
//! unchanged and `--only` cannot name them yet. The evaluators drive `VmDriver::start` over
//! `SimVmm`, `SimClock` and a stepped `SimBeaconIo`, with the pool reaching the driver through
//! `SimVolumePoolProbe::probe` and `VmDriver::new(.., volumes, ..)`; the faults are `SimVolumeBacking`
//! scripting (a claim held until a drain, a crash between the create and the attach, a failing
//! command, a node reboot) and `SimClock`. The seed names the run: it is printed on every run and
//! the failure carries it with the schedule, so `Harness::new().only(<invariant>).run(<seed>)`
//! reproduces it.
//!
//! The three invariant tests at the top are guards over the seeds the planner draws. The fault
//! tests below them (roadmap step 03-04: the `vmm-fault` and `volume-backing-fault` classes, the
//! recording double's claim release, the safety bounds under the one-shot create failure) replay
//! planned schedule files and are marked pending with the semantic text of the assertion they fail
//! on today.

#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::print_stderr,
    reason = "CONTRACT_SHAPE metadata, fixture preconditions and the printed seed"
)]

use overdrive_sim::RootSeed;
use overdrive_sim::harness::{Harness, InvariantStatus};
use overdrive_sim::invariants::Invariant;
use overdrive_testing::placement;

use super::dst_support::{
    only_result, op_of, planned_table, replay_table, rows, rows_mut, scenario, scratch,
};

placement!(host_pure);

/// Seeds covering the schedule space; each is one printed, reproducible run.
const SEEDS: std::ops::RangeInclusive<u64> = 1..=8;

fn assert_holds_at_every_seed(invariant: Invariant) {
    for seed in SEEDS {
        eprintln!("volume launch invariant {invariant} seed={seed}");
        let report =
            Harness::new().only(invariant).run(RootSeed::new(seed)).expect("harness composes");
        let result = report
            .invariants
            .iter()
            .find(|result| result.name == invariant.as_canonical())
            .expect("the selected invariant ran");
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "{invariant} must hold at seed {seed}: {}",
            result.cause.as_deref().unwrap_or("no cause reported")
        );
    }
}

/// S-VOL-48: no launch reaches the VMM while the claim is held, and at most one VMM is alive, for
/// any seeded schedule of launches, kills, delayed claim releases, reboots, control-plane restarts,
/// a crash between the create and the attach, and a failing command.
///
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn single_writer_holds_for_every_seeded_schedule() {
    assert_holds_at_every_seed(Invariant::VolumeSingleWriter);
}

/// S-VOL-49: one volume is ever created for the workload and every launch attaches its one
/// device, for any seeded schedule.
///
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn data_survives_restart_holds_for_every_seeded_schedule() {
    assert_holds_at_every_seed(Invariant::VolumeDataSurvivesRestart);
}

/// S-VOL-50: a successor that finds the claim still held waits for it (for a drain delay inside the
/// 30 s bound chosen by the seed): it neither fails nor creates a second VMM, and it eventually
/// attaches once the claim drains.
///
/// CONTRACT_SHAPE: bounded-change.
#[test]
fn no_drain_failure_charges_the_budget_and_the_replacement_eventually_attaches() {
    assert_holds_at_every_seed(Invariant::VolumeNoDrainFailureChargesBudget);
}

// ---------------------------------------------------------------------------
// Fault classes of the volume scenarios (roadmap step 03-04; feature-delta § "Scenarios, declared
// classes and spec coverage" rows #44 to #46 and "Handoff" DELIVER note "Volume recording double")
// ---------------------------------------------------------------------------

const CREATE_FAILURE_OP: &str = "fault-vmm-create-failure";

/// Well-spread seeds, `count` of them, the first being 0.
fn spread(count: u64) -> impl Iterator<Item = u64> {
    (0..count).map(|index| index.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(index))
}

/// Replay every plan of `name` over `seeds` seeds that holds a create-failure row and (when
/// `also` names an op) that op, and return how many there were. Each must pass, with the create
/// failure armed and without it: the same plan reports the same verdict whether or not the arm is
/// there, so a verdict that differs is a violation the double invented.
fn replay_create_failure_plans(name: &str, seeds: u64, also: Option<fn(&str) -> bool>) -> u32 {
    let dir = scratch();
    let mut replayed = 0_u32;
    for seed in spread(seeds) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
        if !rows(&table).iter().any(|row| op_of(row) == CREATE_FAILURE_OP) {
            continue;
        }
        if let Some(also) = also
            && !rows(&table).iter().any(|row| also(op_of(row)))
        {
            continue;
        }
        replayed += 1;
        let armed = replay_table(&path, &table);
        let armed = only_result(&armed);
        assert_eq!(
            armed.status,
            InvariantStatus::Pass,
            "{name}/{seed}: no violation may be reported with the create failure armed: {:?}",
            armed.cause
        );
        rows_mut(&mut table).retain(|row| op_of(row) != CREATE_FAILURE_OP);
        let calm = replay_table(&path, &table);
        assert_eq!(
            only_result(&calm).status,
            InvariantStatus::Pass,
            "{name}/{seed}: the same plan without the create failure passes"
        );
    }
    replayed
}

/// Roadmap criterion 1: `RecordingVmm::create` releases its claim on `Err` before
/// `fault-vmm-create-failure` is armed, so a create the double refuses leaves no claim held with no
/// process behind it, and no scenario reports a violation the double invented. The leaked claim is
/// observable as a held claim the owner then meets with no VMM alive: #46's successor waits on a
/// claim nothing drains inside the bound, #44's launch is refused while the claim is held. Fault
/// stimulus: the plan's own create-failure rows. Oracle: the verdict with and without the arm, over
/// the plans of 128 seeds per scenario that hold one; at least 4 per scenario.
/// CONTRACT_SHAPE: bounded-change (only the create-failure rows differ between the two replays).
#[test]
#[should_panic(expected = "some 4 of 128 seeds must plan fault-vmm-create-failure")]
fn the_recording_vmm_releases_its_claim_when_create_fails_so_no_false_violation_is_reported() {
    for name in [
        Invariant::VolumeNoDrainFailureChargesBudget,
        Invariant::VolumeSingleWriter,
        Invariant::VolumeDataSurvivesRestart,
    ] {
        let replayed = replay_create_failure_plans(name.as_canonical(), 128, None);
        assert!(
            replayed >= 4,
            "{name}: some 4 of 128 seeds must plan {CREATE_FAILURE_OP}; {replayed} did"
        );
    }
}

/// Roadmap criterion 3, #44: with the one-shot create failure armed beside a `volume-backing-fault`
/// row, at most one VMM is alive at any row and no launch reaches the VMM while the claim is held
/// (a lost claim race or create failure is an ordinary start failure, `ensure` idempotent). Oracle:
/// the single-writer verdict over the plans of 128 seeds that hold a create failure and a
/// `fault-volume-backing-` row; at least 2 exist. CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(
    expected = "some 2 of 128 seeds must plan fault-vmm-create-failure beside a backing fault"
)]
fn single_writer_holds_with_the_create_failure_armed_beside_a_volume_backing_fault() {
    let replayed = replay_create_failure_plans(
        Invariant::VolumeSingleWriter.as_canonical(),
        128,
        Some(|op| op.starts_with("fault-volume-backing-")),
    );
    assert!(
        replayed >= 2,
        "some 2 of 128 seeds must plan fault-vmm-create-failure beside a backing fault; {replayed} did"
    );
}

/// Roadmap criterion 3, #45: with the one-shot create failure armed beside a `volume-backing-fault`
/// row, one volume is created for the workload and every launch attaches the same device (`ensure`
/// is idempotent across the failed start). Oracle: the data-survives verdict over the plans of 128
/// seeds that hold a create failure and a `fault-volume-backing-` row; at least 2 exist.
/// CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(
    expected = "some 2 of 128 seeds must plan fault-vmm-create-failure beside a backing fault"
)]
fn data_survives_restart_holds_with_the_create_failure_armed_beside_a_volume_backing_fault() {
    let replayed = replay_create_failure_plans(
        Invariant::VolumeDataSurvivesRestart.as_canonical(),
        128,
        Some(|op| op.starts_with("fault-volume-backing-")),
    );
    assert!(
        replayed >= 2,
        "some 2 of 128 seeds must plan fault-vmm-create-failure beside a backing fault; {replayed} did"
    );
}

/// Roadmap criterion 3, #46: with the one-shot create failure armed in the kill-successor-drain
/// sequence, no start failure is charged to a held claim inside the 30 s bound: the create failure
/// is an ordinary start failure of its own cause, the successor still does not return before the
/// drain, and after the drain it attaches. Oracle: the no-drain verdict over the plans of 128
/// seeds that hold a create failure; at least 4 exist. CONTRACT_SHAPE: bounded-change.
#[test]
#[should_panic(expected = "some 4 of 128 seeds must plan fault-vmm-create-failure")]
fn no_claim_held_start_failure_is_charged_inside_the_bound_with_the_create_failure_armed() {
    let replayed = replay_create_failure_plans(
        Invariant::VolumeNoDrainFailureChargesBudget.as_canonical(),
        128,
        None,
    );
    assert!(
        replayed >= 4,
        "some 4 of 128 seeds must plan fault-vmm-create-failure; {replayed} did"
    );
}
