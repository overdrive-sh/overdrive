//! `SimClock` reads no real time (ADR-0390 decision 3).
//!
//! Contract: a `SimClock` starts its wall clock at a fixed constant epoch, so two clocks built at
//! different real times agree on `unix_now`, and a run that builds clocks reads nothing from the
//! host. Owner path: `SimClock::new` and the `Clock` port's `unix_now`. Fault stimulus: real time
//! passes between the two constructions. Oracle: the two readings. Evidence tier: Tier 1,
//! default lane. CONTRACT_SHAPE: pure-function.

#![allow(clippy::expect_used)]

use std::time::Duration;

use overdrive_core::traits::clock::Clock;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_testing::placement;

placement!(host_pure);

#[test]
#[should_panic(expected = "a SimClock must start at a fixed epoch, not at the host's wall clock")]
fn two_sim_clocks_built_at_different_real_times_read_the_same_wall_clock() {
    let first = SimClock::new();
    std::thread::sleep(Duration::from_millis(5));
    let second = SimClock::new();

    assert_eq!(
        first.unix_now(),
        second.unix_now(),
        "a SimClock must start at a fixed epoch, not at the host's wall clock"
    );
}
