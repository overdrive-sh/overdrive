//! Schema-evolution golden-bytes tests — `WorkloadHeadEnvelope` (feature
//! `workload-deletion`; ADR-0381, ADR-0048 § 6, `.claude/rules/testing.md`
//! § "Archive schema-evolution roundtrip").
//!
//! Each `FIXTURE_V1_*` pins the archived V1 bytes of one payload shape built
//! from hand-pinned inputs. A later commit that appends a field to a V1
//! payload instead of minting `V2` breaks these tests. The head is pinned in
//! each of its three phases (`Declared`, `Deleting`, `Deleted`).
//!
//! **The `FIXTURE_V1_*` constants are never touched.** Bumping the envelope to
//! `V2` adds a new constant and a new assertion in the same commit.

#![allow(
    clippy::missing_const_for_fn,
    reason = "DISTILL fixtures: pinned-input builders read as plain functions"
)]

use std::time::Duration;

use overdrive_core::aggregate::AllocFloor;
use overdrive_core::aggregate::lineage::{
    LifecyclePhase, WorkloadHeadEnvelope, WorkloadHeadLatest, WorkloadHeadV1,
};
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::ContentHash;
use overdrive_core::wall_clock::UnixInstant;

use super::harness::assert_envelope_v_roundtrip;

fn hash(fill: u8) -> ContentHash {
    ContentHash::from_bytes([fill; 32])
}

fn instant(secs: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(secs))
}

fn floor(raw: &str) -> AllocFloor {
    raw.parse().expect("canonical allocation floor parses")
}

fn head_declared() -> WorkloadHeadLatest {
    WorkloadHeadV1 {
        generation: 7,
        revision: hash(0x11),
        phase: LifecyclePhase::Declared,
        alloc_floor: floor("5"),
    }
}

fn head_deleting() -> WorkloadHeadLatest {
    WorkloadHeadV1 {
        generation: 8,
        revision: hash(0x44),
        phase: LifecyclePhase::Deleting,
        alloc_floor: floor("5"),
    }
}

fn head_deleted() -> WorkloadHeadLatest {
    WorkloadHeadV1 {
        generation: 9,
        revision: hash(0x22),
        phase: LifecyclePhase::Deleted { deleted_at: instant(1_700_000_000) },
        alloc_floor: floor("12"),
    }
}

/// Hex-encoded rkyv bytes of `WorkloadHeadEnvelope::V1(head_declared())`.
const FIXTURE_V1: &str = "0000000000000000070000000000000011111111111111111111111111111111111111111111111111111111111111110000000000000000000000000000000000000000000000000500000000000000";

/// Hex-encoded rkyv bytes of `WorkloadHeadEnvelope::V1(head_deleting())`.
const FIXTURE_V1_HEAD_DELETING: &str = "0000000000000000080000000000000044444444444444444444444444444444444444444444444444444444444444440100000000000000000000000000000000000000000000000500000000000000";

/// Hex-encoded rkyv bytes of `WorkloadHeadEnvelope::V1(head_deleted())`.
const FIXTURE_V1_HEAD_DELETED: &str = "000000000000000009000000000000002222222222222222222222222222222222222222222222222222222222222222020000000000000000f153650000000000000000000000000c00000000000000";

#[test]
fn workload_head_declared_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<WorkloadHeadEnvelope>(FIXTURE_V1, &head_declared());
}

#[test]
fn workload_head_deleting_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<WorkloadHeadEnvelope>(FIXTURE_V1_HEAD_DELETING, &head_deleting());
}

#[test]
fn workload_head_deleted_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<WorkloadHeadEnvelope>(FIXTURE_V1_HEAD_DELETED, &head_deleted());
}

// ---------------------------------------------------------------------
// Fixture regeneration aid — prints the canonical V1 bytes on demand.
// Run the ignored test `print_workload_head_fixture_v1_bytes` with
// --no-capture and paste the output into the constants above.
// ---------------------------------------------------------------------

#[test]
#[ignore = "fixture regeneration tool — run on demand when pinning a payload variant; the pinned FIXTURE_V1_* constants are the load-bearing artifact"]
#[allow(
    clippy::print_stdout,
    reason = "fixture regeneration tool emits hex to stdout for the human to paste into FIXTURE_V1_*"
)]
fn print_workload_head_fixture_v1_bytes() {
    fn archive(envelope: &WorkloadHeadEnvelope) -> String {
        hex::encode(rkyv::to_bytes::<rkyv::rancor::Error>(envelope).expect("rkyv archive"))
    }
    println!("FIXTURE_V1 = \"{}\"", archive(&WorkloadHeadEnvelope::latest(head_declared())));
    println!(
        "FIXTURE_V1_HEAD_DELETING = \"{}\"",
        archive(&WorkloadHeadEnvelope::latest(head_deleting()))
    );
    println!(
        "FIXTURE_V1_HEAD_DELETED = \"{}\"",
        archive(&WorkloadHeadEnvelope::latest(head_deleted()))
    );
}
