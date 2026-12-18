//! Gateway Application lifecycle invariants through the DST harness
//! (S-PIG-31 and S-PIG-32; ADR-0222).
//!
//! The driving port is the harness (`Harness::new().only(..).run(seed)`), the
//! same surface `cargo dst --only <name>` drives. The scenarios compose the real
//! `GatewayApplicationOwner` through `UnboundGatewayBuilder` -> `GatewayBuilder`
//! -> `GatewayRouteCommands` / `GatewayStatusReads` / `GatewayHandle` over an
//! in-memory intent store and the Sim relay, connect dataplane, client mTLS and
//! identity ports; the only fault is the Sim connect-probe hold/release.
//!
//! # Bind addresses (R-6)
//!
//! The scenarios bind `127.120.x.y` (generation lifecycle) and `127.121.x.y`
//! (shutdown) derived from the seed, so each seed of these tests is a distinct
//! composition address.
//!
//! # Oracle
//!
//! The scenario's own verdict. A failing run reports the offending observation;
//! the determinism of the ordered observation trace is the twin check's
//! (`dst_twin.rs`).

#![allow(
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::print_stderr,
    reason = "CONTRACT_SHAPE metadata, fixture preconditions and the printed seed"
)]

use overdrive_sim::RootSeed;
use overdrive_sim::harness::{Harness, InvariantResult, InvariantStatus, RunReport};
use overdrive_sim::invariants::Invariant;
use overdrive_testing::overdrive_test;

/// Seeds covering every seed-selected legal tail of the lifecycle case and every
/// permutation of the shutdown case.
const SEEDS: std::ops::RangeInclusive<u64> = 1..=8;

fn run_only(invariant: Invariant, seed: u64) -> RunReport {
    eprintln!("gateway application invariant {invariant} seed={seed}");
    Harness::new().only(invariant).run(RootSeed::new(seed)).expect("harness composes")
}

fn result_of(report: &RunReport, invariant: Invariant) -> InvariantResult {
    report
        .invariants
        .iter()
        .find(|result| result.name == invariant.as_canonical())
        .cloned()
        .expect("the selected invariant ran")
}

fn assert_holds(invariant: Invariant, seed: u64) -> InvariantResult {
    let result = result_of(&run_only(invariant, seed), invariant);
    assert_eq!(
        result.status,
        InvariantStatus::Pass,
        "{invariant} must hold at seed {seed}: {:?}",
        result.cause
    );
    result
}

/// S-PIG-31: stale probe completion, replacement, withdrawal, a retained
/// connection and restart preserve generation safety at every seed.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[test]
fn stale_completion_withdrawal_restart_and_retained_generation_are_safe() {
    for seed in SEEDS {
        assert_holds(Invariant::GatewayApplicationGenerationLifecycleIsSafe, seed);
    }
}

/// S-PIG-32: shutdown joins the admitted users before the gateway identity slot
/// clears, and converges to an empty ledger and zero live intents and receipts,
/// at every permutation of the probe release, the connection release and the
/// shutdown begin.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[test]
fn shutdown_joins_users_before_gateway_identity_retire() {
    for seed in SEEDS {
        assert_holds(Invariant::GatewayApplicationShutdownConverges, seed);
    }
}
