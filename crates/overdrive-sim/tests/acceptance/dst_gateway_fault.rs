//! Fault class of the gateway scenarios (ADR-0394; feature-delta § "Scenarios, declared classes
//! and spec coverage", rows #42 `gateway-application-generation-lifecycle-is-safe` and #43
//! `gateway-application-shutdown-converges`): `gateway-fault`.
//!
//! Owner path: `Harness::plan` and `Harness::replay` over the production `GatewayApplicationOwner`
//! composed with the Sim relay, the Sim connect dataplane and its `SimConnectHold`. Evidence tier:
//! Tier 1, in-process, paused runtime, default lane (the world binds real loopback sockets under
//! the five conditions of feature-delta § "Timeline semantics" rule 5). A fault is kept or removed
//! by editing the written schedule file; the oracles are the scenario verdict and the semantic
//! digest of the replay (a report carries digests, not events).
//!
//! What the tests prove:
//!
//! * the swarm draws exactly the declared class (`gateway-fault`), every plan holds at least one of
//!   its rows, and the class's one-shot forms (`fault-gateway-connect-failure`,
//!   `fault-gateway-public-arm-failure`, `fault-gateway-upstream-arm-failure`) are planned;
//! * `fail_next(Probe)` fires once per boot, so only #42 draws a probe failure; #42's closing
//!   report must be clean, so it draws no cleanup failure; #43 draws the cleanup failures;
//! * every planned run passes: a failed candidate is never promoted, a stale completion never
//!   promotes, and a shutdown under a cleanup fault returns a report that is not clean;
//! * the one-shot forms act on the owner: with them the semantic digest differs from the same
//!   plan without them for most plans that hold one;
//! * the trace records owner outcomes, never the schedule's fault rows: an arm failure with no
//!   connection to arm changes nothing the scenario observes.
//!
//! The `operation` and `error` fields of a `fault-gateway-connect-failure` row come from closed
//! sets the feature-delta does not spell out; the tests below name an operation only by the
//! lower-cased substring of its `ConnectOperation` variant (`probe`, `cleanup`, `live`) and never
//! read an `error`'s value.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::print_stderr)]

use std::collections::BTreeSet;

use overdrive_sim::{FaultClass, InvariantStatus};
use overdrive_testing::placement;
use toml::Value;

use super::dst_support::{
    bite_of, class_of, only_result, op_of, planned_table, replay_table, rows, rows_mut, scenario,
    scratch, spread,
};

placement!(host_pure);

const LIFECYCLE: &str = "gateway-application-generation-lifecycle-is-safe";
const SHUTDOWN: &str = "gateway-application-shutdown-converges";

const CONNECT_HOLD_OP: &str = "fault-gateway-connect-hold";
const CONNECT_RELEASE_OP: &str = "fault-gateway-connect-release";
const CONNECT_FAILURE_OP: &str = "fault-gateway-connect-failure";
const PUBLIC_ARM_OP: &str = "fault-gateway-public-arm-failure";
const UPSTREAM_ARM_OP: &str = "fault-gateway-upstream-arm-failure";
const RETAIN_OP: &str = "retain-connection";

/// The workload ops of each scenario's own row enum (feature-delta § "Gateway scenarios").
const LIFECYCLE_WORKLOAD: [&str; 9] = [
    "apply-route",
    "withdraw-route",
    "retain-connection",
    "restart-owner",
    "hand-address-to-other-workload",
    "return-address-to-route-service",
    "withdraw-then-program-endpoint",
    "begin-shutdown",
    "heal",
];
const SHUTDOWN_WORKLOAD: [&str; 4] = ["apply-route", "retain-connection", "begin-shutdown", "heal"];

/// The one-shot forms of the class: each acts at most once and has no clearing row.
const ONE_SHOT_FORMS: [&str; 3] = [CONNECT_FAILURE_OP, PUBLIC_ARM_OP, UPSTREAM_ARM_OP];

fn is_one_shot(row: &Value) -> bool {
    ONE_SHOT_FORMS.contains(&op_of(row))
}

fn is_arm_failure(row: &Value) -> bool {
    matches!(op_of(row), PUBLIC_ARM_OP | UPSTREAM_ARM_OP)
}

/// The lower-cased `operation` of a `fault-gateway-connect-failure` row, or `None` for another op.
fn failed_operation(row: &Value) -> Option<String> {
    (op_of(row) == CONNECT_FAILURE_OP).then(|| {
        row.get("operation")
            .and_then(Value::as_str)
            .expect("a connect-failure row carries its `operation` as a string")
            .to_ascii_lowercase()
    })
}

/// A connect failure on an operation the shutdown reads: the owner's final sweep (`cleanup`,
/// `cleanup_all_gateway_intents`) and its residual counts (`live_intent_count`, `live_receipts`).
fn is_cleanup_failure(row: &Value) -> bool {
    failed_operation(row)
        .is_some_and(|operation| operation.contains("cleanup") || operation.contains("live"))
}

fn is_probe_failure(row: &Value) -> bool {
    failed_operation(row).is_some_and(|operation| operation.contains("probe"))
}

/// Contract: the scenarios' swarm is the one class their DESIGN row declares: every `fault-` row
/// of every plan is a `gateway-fault` op, every other op is the scenario's own workload op, and
/// every plan holds at least one fault row (a swarm picks at least one class, and a class plans at
/// least one row). A `fault-gateway-connect-failure` row names the `operation` and the `error` it
/// arms. Fault stimulus: the swarm. Oracle: the ops of the written files over 64 seeds, mapped to
/// classes through the pinned op table. `CONTRACT_SHAPE`: pure-function (the plan is a function of
/// the seed).
#[test]
fn the_gateway_scenarios_plan_exactly_their_declared_class() {
    let dir = scratch();
    for (name, workload) in
        [(LIFECYCLE, LIFECYCLE_WORKLOAD.as_slice()), (SHUTDOWN, SHUTDOWN_WORKLOAD.as_slice())]
    {
        for seed in spread(64) {
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            let mut faults = 0_usize;
            for row in rows(&table) {
                let op = op_of(row);
                if let Some(class) = class_of(op) {
                    assert_eq!(
                        class,
                        FaultClass::GatewayFault,
                        "{name}/{seed}: {op} is class {}, which {name} does not declare",
                        class.as_str()
                    );
                    faults += 1;
                } else {
                    assert!(
                        workload.contains(&op),
                        "{name}/{seed}: {op} is neither a {name} workload op nor a declared fault"
                    );
                }
                if op == CONNECT_FAILURE_OP {
                    for field in ["operation", "error"] {
                        assert!(
                            row.get(field).and_then(Value::as_str).is_some(),
                            "{name}/{seed}: a {CONNECT_FAILURE_OP} row names its `{field}`"
                        );
                    }
                }
            }
            assert!(faults >= 1, "{name}/{seed}: every plan must hold a gateway-fault row");
        }
    }
}

/// Contract: the class's forms are all planned: across 128 seeds of the two scenarios some plan
/// holds each of the hold, its release, a connect failure, a public arm failure and an upstream
/// arm failure, and a release row is planned only while a hold is open. Oracle: the ops of the
/// written files. `CONTRACT_SHAPE`: pure-function.
#[test]
fn every_form_of_the_gateway_fault_class_is_planned_by_the_gateway_scenarios() {
    let dir = scratch();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for name in [LIFECYCLE, SHUTDOWN] {
        for seed in spread(64) {
            let (_, table) = planned_table(dir.path(), seed, scenario(name));
            let mut open_holds = 0_usize;
            for row in rows(&table) {
                seen.insert(op_of(row).to_owned());
                match op_of(row) {
                    CONNECT_HOLD_OP => open_holds += 1,
                    CONNECT_RELEASE_OP => {
                        assert!(open_holds > 0, "{name}/{seed}: a release closes an open hold");
                        open_holds -= 1;
                    }
                    _ => {}
                }
            }
        }
    }
    for op in
        [CONNECT_HOLD_OP, CONNECT_RELEASE_OP, CONNECT_FAILURE_OP, PUBLIC_ARM_OP, UPSTREAM_ARM_OP]
    {
        assert!(seen.contains(op), "some of 128 seeds must plan {op}; saw {seen:?}");
    }
}

/// Contract: `fail_next(Probe)` fires once per boot, so only #42 draws a probe failure; #42's
/// closing report must be clean (a defect when it is not), so #42 draws no failure on an operation
/// the shutdown reads (the final sweep and the residual counts); #43 draws those cleanup failures.
/// Fault stimulus: the swarm. Oracle: the `operation` of every connect-failure row over 128 seeds
/// per scenario. `CONTRACT_SHAPE`: pure-function.
#[test]
fn only_the_lifecycle_scenario_draws_a_probe_failure_and_only_the_shutdown_scenario_a_cleanup_failure()
 {
    let dir = scratch();
    let mut lifecycle_probe = false;
    for seed in spread(128) {
        let (_, table) = planned_table(dir.path(), seed, scenario(LIFECYCLE));
        for row in rows(&table) {
            assert!(
                !is_cleanup_failure(row),
                "{LIFECYCLE}/{seed}: the lifecycle scenario's closing report must be clean, so it \
                 draws no failure on an operation the shutdown reads"
            );
            lifecycle_probe |= is_probe_failure(row);
        }
    }
    assert!(
        lifecycle_probe,
        "some of 128 seeds must plan a probe failure for the lifecycle scenario"
    );

    let mut shutdown_cleanup = false;
    for seed in spread(128) {
        let (_, table) = planned_table(dir.path(), seed, scenario(SHUTDOWN));
        for row in rows(&table) {
            assert!(
                !is_probe_failure(row),
                "{SHUTDOWN}/{seed}: a probe failure fires once per boot, so only the lifecycle \
                 scenario draws it"
            );
            shutdown_cleanup |= is_cleanup_failure(row);
        }
    }
    assert!(
        shutdown_cleanup,
        "some of 128 seeds must plan a cleanup failure for the shutdown scenario"
    );
}

/// Contract: for every planned run the verdict is a pass (the owner's oracle holds on every row and
/// tick and after the heal row), and the oracle is exercised under the class's one-shot forms:
/// some of 32 plans per scenario hold one. Fault stimulus: the swarm. Oracle: the scenario
/// verdict, tick and cause. `CONTRACT_SHAPE`: bounded-change (the same owner and world as the
/// fault-free scenario; only fault rows are added).
#[test]
fn every_gateway_plan_holds_its_oracle_under_the_declared_faults() {
    let dir = scratch();
    for name in [LIFECYCLE, SHUTDOWN] {
        let mut one_shot_plans = 0_u32;
        for seed in spread(32) {
            let (path, table) = planned_table(dir.path(), seed, scenario(name));
            one_shot_plans += u32::from(rows(&table).iter().any(is_one_shot));
            let report = replay_table(&path, &table);
            let result = only_result(&report);
            assert_eq!(
                result.status,
                InvariantStatus::Pass,
                "{name}/{seed} failed at tick {} on {}: {:?}",
                result.tick,
                result.host,
                result.cause
            );
        }
        assert!(
            one_shot_plans >= 1,
            "{name}: some of 32 seeds must plan a one-shot gateway failure"
        );
    }
}

/// Contract (criterion: a failed candidate is never promoted and a stale completion never
/// promotes): a plan that fails a connect operation while a hold window parks the probe passes the
/// lifecycle oracle (Current is never replaced by a failed candidate; a generation superseded or
/// failed while its probe was held never becomes Current or reappears), and the failure acts on the
/// owner (the semantic digest differs from the plan without its connect-failure rows). Oracle: the
/// verdict and the digest with and without the connect-failure rows, over the plans of 256 seeds
/// that hold both a hold and a connect failure; at least 3 such plans exist. `CONTRACT_SHAPE`:
/// bounded-change (only the connect-failure rows differ between the two replays).
#[test]
fn a_failed_candidate_is_never_promoted_and_a_stale_completion_never_promotes() {
    let dir = scratch();
    let (mut compared, mut changed) = (0_u32, 0_u32);
    for seed in spread(256) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(LIFECYCLE));
        let held = rows(&table).iter().any(|row| op_of(row) == CONNECT_HOLD_OP);
        if !(held && rows(&table).iter().any(|row| op_of(row) == CONNECT_FAILURE_OP)) {
            continue;
        }
        let faulted = replay_table(&path, &table);
        let faulted = only_result(&faulted);
        assert_eq!(
            faulted.status,
            InvariantStatus::Pass,
            "{LIFECYCLE}/{seed}: a failed or stale candidate must never be promoted: {:?}",
            faulted.cause
        );
        let with_failure = faulted.semantic_digest;
        rows_mut(&mut table).retain(|row| op_of(row) != CONNECT_FAILURE_OP);
        let calm = replay_table(&path, &table);
        let calm = only_result(&calm);
        assert_eq!(calm.status, InvariantStatus::Pass, "{LIFECYCLE}/{seed}: {:?}", calm.cause);
        compared += 1;
        changed += u32::from(calm.semantic_digest != with_failure);
    }
    assert!(compared >= 3, "some 3 of 256 seeds must plan a connect failure beside a hold window");
    assert!(
        changed >= 1,
        "{LIFECYCLE}: a connect failure must change the observed trace on some seed"
    );
}

/// Contract (criterion: shutdown returns a typed report, `is_clean()` false under a cleanup
/// fault): a #43 plan that fails an operation the shutdown reads still ends in a shutdown that
/// finishes and passes the closing oracle, which accepts a report that is not clean only under such
/// a fault; and the fault acts on the report (the semantic digest differs from the plan without its
/// cleanup-failure rows, the report line being the only event that can move). Oracle: the verdict
/// and the digest with and without the cleanup-failure rows over the plans of 256 seeds that hold
/// one; at least 3 such plans exist and at least one report moves. `CONTRACT_SHAPE`: bounded-change
/// (only the cleanup-failure rows differ between the two replays).
#[test]
fn a_shutdown_under_a_cleanup_failure_returns_a_report_that_is_not_clean_and_still_converges() {
    let dir = scratch();
    let (mut compared, mut moved) = (0_u32, 0_u32);
    for seed in spread(256) {
        let (path, mut table) = planned_table(dir.path(), seed, scenario(SHUTDOWN));
        if !rows(&table).iter().any(is_cleanup_failure) {
            continue;
        }
        let faulted = replay_table(&path, &table);
        let faulted = only_result(&faulted);
        assert_eq!(
            faulted.status,
            InvariantStatus::Pass,
            "{SHUTDOWN}/{seed}: the shutdown must return a typed report and converge under a \
             cleanup failure: {:?}",
            faulted.cause
        );
        let with_failure = faulted.semantic_digest;
        rows_mut(&mut table).retain(|row| !is_cleanup_failure(row));
        let calm = replay_table(&path, &table);
        let calm = only_result(&calm);
        assert_eq!(calm.status, InvariantStatus::Pass, "{SHUTDOWN}/{seed}: {:?}", calm.cause);
        compared += 1;
        moved += u32::from(calm.semantic_digest != with_failure);
    }
    assert!(
        compared >= 3,
        "some 3 of 256 seeds must plan a cleanup failure for the shutdown scenario"
    );
    assert!(moved >= 1, "a cleanup failure must change the shutdown report on some seed");
}

/// The floor of each one-shot form in each scenario, in percent of the plans that hold the form: the
/// share of those plans whose semantic digest differs from the replay of the same plan without the
/// form's rows. Each floor is about 60% of the share measured over 64 seeds (plans that differ of
/// plans that hold the form), so a legitimate change to where rows fall does not trip it while a
/// form acting on a few plans cannot pass; each form is judged apart so a strong form cannot hide
/// a dead one. Measured shares (plans that differ of plans that hold the form, over 128 seeds), then
/// the floor:
///
/// * #42 connect failure 58/72: 48; public arm 35/37: 56; upstream arm 20/40: 30;
/// * #43 connect failure 66/75: 52; public arm 32/34: 56; upstream arm 14/27: 30.
const ONE_SHOT_BITE_FLOORS: [(&str, &str, u32); 6] = [
    (LIFECYCLE, CONNECT_FAILURE_OP, 48),
    (LIFECYCLE, PUBLIC_ARM_OP, 56),
    (LIFECYCLE, UPSTREAM_ARM_OP, 30),
    (SHUTDOWN, CONNECT_FAILURE_OP, 52),
    (SHUTDOWN, PUBLIC_ARM_OP, 56),
    (SHUTDOWN, UPSTREAM_ARM_OP, 30),
];

/// The fewest plans of 128 seeds that must hold a form for its share to mean anything (the
/// fewest measured is 27).
const MIN_PLANS_PER_FORM: u32 = 20;

/// Contract: each one-shot form, when planned, changes what its scenario observes: the plan passes
/// with the form's rows, and its semantic digest differs from the replay of the same plan without
/// them, for at least the floor of [`ONE_SHOT_BITE_FLOORS`] of the plans that hold the form. Every
/// plan is replayed (no early exit). Oracle: verdict and semantic digest with and without the
/// form's rows, over 128 seeds per scenario and form, at least [`MIN_PLANS_PER_FORM`] plans each. `CONTRACT_SHAPE`:
/// bounded-change (only the form's rows differ between the two replays).
#[test]
fn each_one_shot_gateway_failure_changes_what_its_scenario_observes() {
    for (name, form, floor) in ONE_SHOT_BITE_FLOORS {
        bite_of(name, 128, &|row| op_of(row) == form, false).assert_at_least(
            &format!("{name}: {form}"),
            MIN_PLANS_PER_FORM,
            floor,
        );
    }
}

/// Contract: the trace records the owner's outcomes, never the schedule's fault rows. A public or
/// upstream arm failure acts only when a connection is armed; in a world with no retained
/// connection (every `retain-connection` row removed) it has nothing to act on, so the plan with
/// its arm-failure rows replays to the same semantic digest as the plan without them, and both
/// pass. A digest that moves means a scenario event echoes the schedule's arm instead of an owner
/// outcome (feature-delta § "Trace" rule: Scenario-origin events carry observed outcomes, never
/// plan echoes): the digest comparison of the bite test above is vacuous if this fails. The hold
/// and release rows are not part of the control: their pinned event reports the hold the Sim
/// adapter holds. Oracle: the semantic digest of the two plans over the arm-failure plans of 64
/// seeds per scenario; at least one exists. `CONTRACT_SHAPE`: bounded-change (only the arm-failure
/// rows differ, and no connection exists for them to fail).
#[test]
fn an_arm_failure_with_no_connection_to_arm_changes_nothing_the_gateway_scenarios_observe() {
    let dir = scratch();
    let mut compared = 0_u32;
    for name in [LIFECYCLE, SHUTDOWN] {
        for seed in spread(64) {
            let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
            if !rows(&table).iter().any(is_arm_failure) {
                continue;
            }
            rows_mut(&mut table).retain(|row| op_of(row) != RETAIN_OP);
            let armed = replay_table(&path, &table);
            let armed = only_result(&armed);
            assert_eq!(armed.status, InvariantStatus::Pass, "{name}/{seed}: {:?}", armed.cause);
            let armed_digest = armed.semantic_digest;
            rows_mut(&mut table).retain(|row| !is_arm_failure(row));
            let quiet = replay_table(&path, &table);
            let quiet = only_result(&quiet);
            assert_eq!(quiet.status, InvariantStatus::Pass, "{name}/{seed}: {:?}", quiet.cause);
            compared += 1;
            assert_eq!(
                armed_digest, quiet.semantic_digest,
                "{name}/{seed}: an arm failure with no connection to arm changed what the \
                 scenario observes: the trace must record an owner outcome, never the schedule's \
                 fault row"
            );
        }
    }
    assert!(compared >= 1, "some of 128 seeds must plan an arm failure");
}

/// The floor of [`the_heal_row_releases_the_hold_a_plan_leaves_open`], in percent of the plans
/// that leave a hold open: the share whose replay without the heal row fails or observes something
/// different. Measured 10 of 10 (every plan that leaves a hold open); the floor is 60%.
const HEAL_RELEASE_FLOOR: u32 = 60;

/// Contract: the hold is persistent (the Sim hold parks the probe until released), so a plan that
/// leaves its last hold open depends on the release the heal row performs: replayed as written it
/// passes, and replayed without its heal row the run either fails or observes something different
/// (the parked probe never completes), for at least [`HEAL_RELEASE_FLOOR`] percent of such plans.
/// Oracle: the verdict and the semantic digest of every plan that holds more holds than releases,
/// with and without the heal row, over 64 seeds per scenario. `CONTRACT_SHAPE`: bounded-change
/// (only the heal row differs between the two replays).
#[test]
fn the_heal_row_releases_the_hold_a_plan_leaves_open() {
    let dir = scratch();
    let (mut open_plans, mut moved) = (0_u32, 0_u32);
    for name in [LIFECYCLE, SHUTDOWN] {
        for seed in spread(64) {
            let (path, mut table) = planned_table(dir.path(), seed, scenario(name));
            let count = |table: &toml::Table, op: &str| {
                rows(table).iter().filter(|row| op_of(row) == op).count()
            };
            if count(&table, CONNECT_HOLD_OP) <= count(&table, CONNECT_RELEASE_OP) {
                continue;
            }
            open_plans += 1;
            let healed = replay_table(&path, &table);
            let healed = only_result(&healed);
            assert_eq!(
                healed.status,
                InvariantStatus::Pass,
                "{name}/{seed}: the heal row releases the hold left open: {:?}",
                healed.cause
            );
            let with_heal = healed.semantic_digest;
            rows_mut(&mut table).retain(|row| op_of(row) != "heal");
            let unhealed = replay_table(&path, &table);
            let unhealed = only_result(&unhealed);
            moved += u32::from(
                unhealed.status == InvariantStatus::Fail || unhealed.semantic_digest != with_heal,
            );
        }
    }
    eprintln!("teeth gateway hold: {moved} of {open_plans} plans differ without the heal row");
    assert!(open_plans >= 4, "some 4 of 128 seeds must leave a hold open; {open_plans} did");
    assert!(
        moved * 100 >= open_plans * HEAL_RELEASE_FLOOR,
        "the heal row's release must matter for at least {HEAL_RELEASE_FLOOR}% of the plans that \
         leave a hold open; {moved} of {open_plans} differed without it"
    );
}
