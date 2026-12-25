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
//! Route's frozen frontend names) and its `return-address-to-route-service` row, which the planner
//! draws for about half of the seeds at seed-drawn places among the Route generations, owner
//! restarts and requests, so every ordering of those rows is a planned plan. Oracle: the scenario
//! verdict (the world fails when an upstream leg is armed while the other workload holds the
//! address), with the seed printed. Evidence tier: Tier 1, in-process, default lane.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::print_stderr)]

use overdrive_sim::InvariantStatus;
use overdrive_testing::placement;

use super::dst_support::{
    only_result, op_of, planned_table, replay_table, rows, scenario, scratch, spread,
};

placement!(host_pure);

const LIFECYCLE: &str = "gateway-application-generation-lifecycle-is-safe";
const SEEDS: u64 = 12;

/// Contract: across seeded plans in which the address is recycled, the other workload receives
/// nothing, and the Route's own Service is served once it holds its address again. The planner
/// draws every ordering of {address recycled, Route generation applied, owner restart, request}
/// itself, so the plans are replayed as planned; the test only requires that some of them hold the
/// hand-over, so it cannot pass with the stimulus absent. Fault stimulus: the hand-over row.
/// Oracle: the scenario verdict, seed in the failure message. `CONTRACT_SHAPE`: bounded-change
/// (the only effect on the other workload is the legs the relay mints, which stay at the count they
/// had when it took the address).
#[test]
fn no_seeded_ordering_reaches_a_workload_other_than_the_routes_service() {
    let dir = scratch();
    let invariant = scenario(LIFECYCLE);
    let mut with_hand_over = 0_u32;
    for seed in spread(SEEDS) {
        let (path, table) = planned_table(dir.path(), seed, invariant);
        if rows(&table).iter().any(|row| op_of(row) == "hand-address-to-other-workload") {
            with_hand_over += 1;
        }
        let report = replay_table(&path, &table);
        let result = only_result(&report);
        assert_eq!(
            result.status,
            InvariantStatus::Pass,
            "seed {seed}: the Route's Service gate must hold under the ordering: {:?}",
            result.cause
        );
    }
    assert!(with_hand_over > 0, "no planned plan hands the address to the other workload");
}
