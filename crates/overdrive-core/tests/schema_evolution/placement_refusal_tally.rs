//! Schema-evolution golden-bytes tests for `PlacementRefusalTallyEnvelope` (feature
//! `restart-history-across-replacement`; ADR-0436, ADR-0048 section 6, `.claude/rules/testing.md`
//! "Archive schema-evolution roundtrip"). The envelope is born at V1, so each `FIXTURE_V1_*` pins the
//! archived V1 bytes of one payload shape built from hand-pinned inputs; a later commit that appends
//! a field to the V1 payload instead of minting `V2` breaks these tests. One fixture per cause
//! variant, because the cause is the payload's only enum.
//!
//! **The `FIXTURE_V1_*` constants are never touched.** A V2 adds a new constant and a new assertion
//! in the same commit.
//!
//! The termination record's fixture is not here: its layout gains the stop-intent slice's two fields
//! before it is final, so its bytes cannot be pinned until that slice lands (DELIVER-owned).

use std::time::Duration;

use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::{IncarnationId, NodeId, WorkloadId};
use overdrive_core::termination_history::{
    PlacementRefusalCause, PlacementRefusalTallyEnvelope, PlacementRefusalTallyV1,
};
use overdrive_core::wall_clock::UnixInstant;

use super::harness::assert_envelope_v_roundtrip;

fn tally(cause: PlacementRefusalCause) -> PlacementRefusalTallyV1 {
    PlacementRefusalTallyV1 {
        workload_id: "payments".parse::<WorkloadId>().expect("workload id"),
        incarnation: "3".parse::<IncarnationId>().expect("incarnation"),
        node_id: "node-a".parse::<NodeId>().expect("node id"),
        count: 7,
        last_cause: cause,
        last_refused_at: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000)),
    }
}

fn cap() -> PlacementRefusalTallyV1 {
    tally(PlacementRefusalCause::AdmissionCapReached { held: 16_383, retiring: 1, cap: 16_384 })
}

fn retiring() -> PlacementRefusalTallyV1 {
    tally(PlacementRefusalCause::LeaseRetiring)
}

fn exhausted() -> PlacementRefusalTallyV1 {
    tally(PlacementRefusalCause::PoolExhausted)
}

/// Hex-encoded rkyv bytes of `PlacementRefusalTallyEnvelope::V1(cap())`.
const FIXTURE_V1: &str = "00000000000000007061796d656e747303000000000000006e6f64652d61ffff070000000000000000000000ff3f0000010000000040000000f15365000000000000000000000000";

/// Hex-encoded rkyv bytes of `PlacementRefusalTallyEnvelope::V1(retiring())`.
const FIXTURE_V1_LEASE_RETIRING: &str = "00000000000000007061796d656e747303000000000000006e6f64652d61ffff07000000000000000100000000000000000000000000000000f15365000000000000000000000000";

/// Hex-encoded rkyv bytes of `PlacementRefusalTallyEnvelope::V1(exhausted())`.
const FIXTURE_V1_POOL_EXHAUSTED: &str = "00000000000000007061796d656e747303000000000000006e6f64652d61ffff07000000000000000200000000000000000000000000000000f15365000000000000000000000000";

#[test]
fn placement_refusal_tally_cap_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<PlacementRefusalTallyEnvelope>(FIXTURE_V1, &cap());
}

#[test]
fn placement_refusal_tally_lease_retiring_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<PlacementRefusalTallyEnvelope>(
        FIXTURE_V1_LEASE_RETIRING,
        &retiring(),
    );
}

#[test]
fn placement_refusal_tally_pool_exhausted_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<PlacementRefusalTallyEnvelope>(
        FIXTURE_V1_POOL_EXHAUSTED,
        &exhausted(),
    );
}

// Fixture regeneration aid: run the ignored test with --no-capture and paste the output above.
#[test]
#[ignore = "fixture regeneration tool: run on demand when pinning a payload variant; the pinned FIXTURE_V1_* constants are the load-bearing artifact"]
#[allow(
    clippy::print_stdout,
    reason = "fixture regeneration tool emits hex to stdout for the human to paste into FIXTURE_V1_*"
)]
fn print_placement_refusal_tally_fixture_v1_bytes() {
    fn archive(payload: PlacementRefusalTallyV1) -> String {
        hex::encode(
            rkyv::to_bytes::<rkyv::rancor::Error>(&PlacementRefusalTallyEnvelope::latest(payload))
                .expect("rkyv archive"),
        )
    }
    println!("FIXTURE_V1 = \"{}\"", archive(cap()));
    println!("FIXTURE_V1_LEASE_RETIRING = \"{}\"", archive(retiring()));
    println!("FIXTURE_V1_POOL_EXHAUSTED = \"{}\"", archive(exhausted()));
}
