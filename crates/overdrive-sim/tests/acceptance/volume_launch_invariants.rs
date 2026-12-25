//! The seeded node-local volume launch invariants through the DST harness (GH #348, ADR-0317,
//! ADR-0318; S-VOL-48 `single_writer`, S-VOL-49 `data_survives_restart`, S-VOL-50
//! `no_drain_failure_charges_budget`).
//!
//! The driving port is the harness (`Harness::new().only(..).run(seed)`). The evaluators drive
//! `VmDriver::start` over `SimVmm`, `SimClock` and a stepped `SimBeaconIo`, with the pool reaching
//! the driver through `SimVolumePoolProbe::probe` and `VmDriver::new(.., volumes, ..)`; the faults
//! are `SimVolumeBacking` scripting (a claim held until a drain, a crash between the create and the attach, a failing
//! command, a node reboot) and `SimClock`. The seed names the run: it is printed on every run and
//! the failure carries it with the schedule, so `Harness::new().only(<invariant>).run(<seed>)`
//! reproduces it.
//!
//! The three invariant tests at the top are guards over the seeds the planner draws. The tests
//! below them replay hand-edited and planned schedule files under the one-shot create failure of
//! the `vmm-fault` class (the recording double's claim release, the safety bounds beside a
//! `volume-backing-fault` row, the owner's retry of a launch that consumes the failure). The with
//! and without comparisons of the class's rows are in `dst_volume_fault.rs`.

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
    at_ms_of, bare_row, only_result, op_of, planned_table, replay_table, rows, rows_mut, scenario,
    scratch, spread,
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
// The one-shot create failure of the `vmm-fault` class
// ---------------------------------------------------------------------------

const CREATE_FAILURE_OP: &str = "fault-vmm-create-failure";
const LAUNCH_OP: &str = "launch";

/// Contract: a create the VMM refuses leaves no claim held with no process behind it, and the
/// owner restarts the failed launch. A failed `Vmm::create` ends the start with a failure and
/// closes the claim's descriptor; the workload lifecycle writes the failed row and restarts the
/// workload about a second later under a fresh allocation id (the failed row ran, so the backoff
/// applies and the restart is not refused). The plan is the failure followed by one launch, with no
/// kill, drain or heal row: the launch consumes the one-shot failure, the owner's retry finds the
/// claim free, creates its VMM and completes. A claim leaked by the failed create would leave the
/// retry waiting on a claim nothing drains (the plan has no drain row, and the no-drain world's
/// heal row would drain it, so none is planned), and the plan would fail the liveness check.
/// Fault stimulus: one `fault-vmm-create-failure` row ahead of the plan's one launch. Oracle: the
/// verdict of the hand-edited plan. CONTRACT_SHAPE: bounded-change (a failed create and the
/// owner's retry are the only difference from a plain launch).
#[test]
#[should_panic(expected = "the owner's retry after a failed create must find the claim free")]
fn a_launch_after_a_failed_create_finds_the_claim_free_and_attaches() {
    let dir = scratch();
    let (path, mut table) = planned_table(
        dir.path(),
        0,
        scenario(Invariant::VolumeNoDrainFailureChargesBudget.as_canonical()),
    );
    *rows_mut(&mut table) = vec![bare_row(CREATE_FAILURE_OP, 0), bare_row(LAUNCH_OP, 0)];
    let report = replay_table(&path, &table);
    let result = only_result(&report);
    assert_eq!(
        result.status,
        InvariantStatus::Pass,
        "the owner's retry after a failed create must find the claim free and attach: {:?}",
        result.cause
    );
}

/// The plans of `name` over `seeds` seeds that hold a create failure and a row accepted by
/// `beside`, each replayed as planned; every one must pass. Returns how many there were.
fn replay_plans_with_a_create_failure_beside(
    name: &str,
    seeds: u64,
    beside: fn(&str) -> bool,
) -> u32 {
    let dir = scratch();
    let mut replayed = 0_u32;
    for seed in spread(seeds) {
        let (path, table) = planned_table(dir.path(), seed, scenario(name));
        let holds =
            |accepted: &dyn Fn(&str) -> bool| rows(&table).iter().any(|r| accepted(op_of(r)));
        if !(holds(&|op| op == CREATE_FAILURE_OP) && holds(&beside)) {
            continue;
        }
        replayed += 1;
        let report = replay_table(&path, &table);
        let result = only_result(&report);
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "{name}/{seed}: no violation may be reported with the create failure armed beside a \
             volume-backing fault: {:?}",
            result.cause
        );
    }
    replayed
}

fn is_backing_fault(op: &str) -> bool {
    op.starts_with("fault-volume-backing-")
}

/// Roadmap criterion 3, #44: with the one-shot create failure armed beside a `volume-backing-fault`
/// row, at most one VMM is alive at any row and no launch reaches the VMM while the claim is held
/// (a lost claim race or create failure is an ordinary start failure, `ensure` idempotent). Oracle:
/// the single-writer verdict over the plans of 128 seeds that hold a create failure and a
/// `fault-volume-backing-` row; at least 2 exist. CONTRACT_SHAPE: bounded-change.
#[test]
fn single_writer_holds_with_the_create_failure_armed_beside_a_volume_backing_fault() {
    let replayed = replay_plans_with_a_create_failure_beside(
        Invariant::VolumeSingleWriter.as_canonical(),
        128,
        is_backing_fault,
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
fn data_survives_restart_holds_with_the_create_failure_armed_beside_a_volume_backing_fault() {
    let replayed = replay_plans_with_a_create_failure_beside(
        Invariant::VolumeDataSurvivesRestart.as_canonical(),
        128,
        is_backing_fault,
    );
    assert!(
        replayed >= 2,
        "some 2 of 128 seeds must plan fault-vmm-create-failure beside a backing fault; {replayed} did"
    );
}

/// Roadmap criterion 3, #46: after the drain the successor attaches within the bound, also when
/// its first create is the one the VMM refuses. The successor's start returns a failure, the owner
/// restarts it about a second later under a fresh allocation id, and the retry (the claim was
/// closed by the failed create) attaches. The plan passes only because the retry attached: the
/// check counts the attachment, not the creates asked for (the refused create is one of them).
/// Three replays of the planned kill, successor, drain sequence with one
/// `fault-vmm-create-failure` row ahead of the successor: without the failure the plan passes;
/// with it the plan still passes and its semantic digest differs from the failure-free replay (the
/// failure and the retry are observed); with it and without the drain and heal rows the claim
/// stays held, the retry cannot attach, and the plan fails. Oracle: verdict and semantic digest of
/// the replays of the hand-edited plan. CONTRACT_SHAPE: bounded-change (the create failure is the
/// only row added to the planned sequence).
#[test]
#[should_panic(expected = "the successor's retry after its failed create must attach")]
fn a_successor_whose_create_failed_passes_liveness_only_through_the_retry_that_attached() {
    let dir = scratch();
    let (path, mut table) = planned_table(
        dir.path(),
        0,
        scenario(Invariant::VolumeNoDrainFailureChargesBudget.as_canonical()),
    );
    rows_mut(&mut table).retain(|row| op_of(row) != CREATE_FAILURE_OP);
    let plain = replay_table(&path, &table);
    let plain = only_result(&plain);
    assert_eq!(
        plain.status,
        InvariantStatus::Pass,
        "the failure-free plan passes: {:?}",
        plain.cause
    );
    let plain_digest = plain.semantic_digest;

    let successor = rows(&table)
        .iter()
        .rposition(|row| op_of(row) == LAUNCH_OP)
        .expect("a no-drain plan holds its successor launch");
    let at_ms = at_ms_of(&rows(&table)[successor]);
    rows_mut(&mut table).insert(successor, bare_row(CREATE_FAILURE_OP, at_ms));
    let failed = replay_table(&path, &table);
    let failed = only_result(&failed);
    assert_eq!(
        failed.status,
        InvariantStatus::Pass,
        "the successor's retry after its failed create must attach: {:?}",
        failed.cause
    );
    assert_ne!(
        failed.semantic_digest, plain_digest,
        "the failed create and the retry must be observed: the replay equals the failure-free one"
    );

    rows_mut(&mut table).retain(|row| !matches!(op_of(row), "fault-volume-backing-drain" | "heal"));
    let held = replay_table(&path, &table);
    let held = only_result(&held);
    assert_eq!(
        held.status,
        InvariantStatus::Fail,
        "with the claim held the retry cannot attach, so liveness must fail: {:?}",
        held.cause
    );
}
