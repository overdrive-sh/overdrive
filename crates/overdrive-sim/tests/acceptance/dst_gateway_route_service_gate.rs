//! The Route's Service gate on the seeded gateway lifecycle scenario
//! (`gateway-application-generation-lifecycle-is-safe`).
//!
//! Contract: whichever order the Route generations, the owner restarts, the address changes and
//! the requests come in, no upstream leg is ever armed toward a workload other than the Route's
//! Service (the other workload's inbound side receives no octet), and once the Route's own Service
//! holds its address again a request is served.
//!
//! Owner path: `Harness::replay` over the production `GatewayApplicationOwner` composed with the
//! Sim relay, the Sim connect dataplane and the Sim dataplane the rows re-program. Fault stimulus:
//! the `hand-address-to-other-workload` row (another workload now holds the endpoint the
//! Route's frozen frontend names) in four seed-drawn orderings. Oracle: the scenario verdict (the
//! world fails when an upstream leg is armed while the other workload holds the address), with the
//! seed printed. Evidence tier: Tier 1, in-process, default lane.
//!
//! The planner does not draw the two address rows yet: the schedule files below add them to planned
//! plans, the way every test in this directory edits a written schedule. DELIVER makes the planner
//! draw them in the same step that makes the gate GREEN.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::print_stderr)]

use overdrive_sim::InvariantStatus;
use overdrive_testing::placement;
use toml::Value;

use super::dst_support::{
    at_ms_of, only_result, op_of, planned_table, replay_table, rows, rows_mut, scenario, scratch,
    spread,
};

placement!(host_pure);

const LIFECYCLE: &str = "gateway-application-generation-lifecycle-is-safe";
const SEEDS: u64 = 12;
/// Quiet time after the last planned row: longer than a restart's grace, so a plan that ends in
/// a restart has composed its successor.
const QUIET_MS: i64 = 7_000;
/// Gap between the rows this test adds.
const STEP_MS: i64 = 400;
/// Time a restart row needs before the next row that needs the owner.
const RESTART_MS: i64 = 6_500;

fn row(op: &str, at_ms: i64, fields: &[(&str, Value)]) -> Value {
    let mut table = toml::Table::new();
    table.insert("op".into(), op.into());
    table.insert("at_ms".into(), at_ms.into());
    for (name, value) in fields {
        table.insert((*name).into(), value.clone());
    }
    Value::Table(table)
}

/// The plan's one `apply-route` row's fields, to apply the same Route again.
fn apply_fields(table: &toml::Table) -> Vec<(&'static str, Value)> {
    let first = rows(table)
        .iter()
        .find(|row| op_of(row) == "apply-route")
        .expect("every lifecycle plan applies a Route");
    ["route_id", "hostname", "path"]
        .into_iter()
        .map(|name| (name, first.get(name).cloned().expect("an apply-route row carries it")))
        .collect()
}

/// The four orderings, picked by seed. Every one ends with the Route's own Service back at its
/// address and a request that must be served.
fn orderings(seed: u64) -> Vec<(&'static str, Vec<(&'static str, Value)>)> {
    let retain = || vec![("retain_span_ms", Value::from(500_i64))];
    let apply = |fields: &[(&'static str, Value)]| fields.to_vec();
    let hand = "hand-address-to-other-workload";
    let back = "return-address-to-route-service";
    match seed % 4 {
        // The address is recycled while the Route is promoted; the request is refused; the
        // Service redeploys onto it and is served.
        0 => vec![
            (hand, vec![]),
            ("retain-connection", retain()),
            (back, vec![]),
            ("retain-connection", retain()),
        ],
        // The address is recycled first, then a new Route generation is promoted over the stale
        // frontend: the gateway re-evaluates and still must not reach the stranger.
        1 => vec![
            (hand, vec![]),
            ("apply-route", apply(&[])),
            ("retain-connection", retain()),
            (back, vec![]),
            ("retain-connection", retain()),
        ],
        // The owner restarts while the stranger holds the address.
        2 => vec![
            (hand, vec![]),
            ("retain-connection", retain()),
            ("restart-owner", vec![]),
            ("retain-connection", retain()),
            (back, vec![]),
            ("retain-connection", retain()),
        ],
        // A request is served, the address is recycled, a new generation is applied over it.
        _ => vec![
            ("retain-connection", retain()),
            (hand, vec![]),
            ("apply-route", apply(&[])),
            ("retain-connection", retain()),
            (back, vec![]),
            ("retain-connection", retain()),
        ],
    }
}

/// Add `seed`'s ordering after the plan's last workload row (before its closing shutdown) and
/// move the shutdown and heal rows after it.
fn with_ordering(table: &mut toml::Table, seed: u64) {
    let apply = apply_fields(table);
    let all = rows_mut(table);
    let heal = all.pop().expect("a plan ends with heal");
    let shutdown = all.pop().expect("a plan ends with begin-shutdown before heal");
    assert_eq!(op_of(&heal), "heal");
    assert_eq!(op_of(&shutdown), "begin-shutdown");
    let mut at = all.iter().map(at_ms_of).max().unwrap_or(0) + QUIET_MS;
    // Promote a Current generation first, whatever the plan ended with (it may have withdrawn).
    all.push(row("apply-route", at, &apply));
    at += QUIET_MS / 7;
    for (op, fields) in orderings(seed) {
        let fields = if op == "apply-route" { apply.clone() } else { fields };
        all.push(row(op, at, &fields));
        at += if op == "restart-owner" { RESTART_MS } else { STEP_MS };
    }
    let mut shutdown = shutdown;
    let mut heal = heal;
    shutdown.as_table_mut().expect("row").insert("at_ms".into(), (at + QUIET_MS).into());
    heal.as_table_mut().expect("row").insert("at_ms".into(), (at + QUIET_MS + 50).into());
    all.push(shutdown);
    all.push(heal);
}

/// Contract: across seeded orderings of {address recycled, Route generation applied, owner
/// restart, request}, the other workload receives nothing, and the Route's own Service is served
/// once it holds its address again. Fault stimulus: the hand-over row. Oracle: the scenario
/// verdict, seed in the failure message. `CONTRACT_SHAPE`: bounded-change (the only effect on the
/// other workload is the legs the relay mints, which stay at the count they had when it took the
/// address).
#[test]
#[should_panic(expected = "armed toward a workload other than the Route's Service")]
fn no_seeded_ordering_reaches_a_workload_other_than_the_routes_service() {
    let dir = scratch();
    let invariant = scenario(LIFECYCLE);
    for seed in spread(SEEDS) {
        let (path, mut table) = planned_table(dir.path(), seed, invariant);
        with_ordering(&mut table, seed);
        let report = replay_table(&path, &table);
        let result = only_result(&report);
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "seed {seed}: the Route's Service gate must hold under the ordering: {:?}",
            result.cause
        );
    }
}
