//! Schema-evolution golden-bytes tests — `WorkloadRevisionEnvelope` (feature
//! `workload-deletion`; ADR-0381, ADR-0048 § 6, `.claude/rules/testing.md`
//! § "Archive schema-evolution roundtrip").
//!
//! Each `FIXTURE_V1_*` pins the archived V1 bytes of one payload shape built
//! from hand-pinned inputs. A later commit that appends a field to a V1
//! payload instead of minting `V2` breaks these tests. The revision is pinned
//! in both body variants (`Declared`, `DeletionRequested`).
//!
//! **The `FIXTURE_V1_*` constants are never touched.** Bumping the envelope to
//! `V2` adds a new constant and a new assertion in the same commit.

#![allow(
    clippy::missing_const_for_fn,
    reason = "DISTILL fixtures: pinned-input builders read as plain functions"
)]

use std::time::Duration;

use bytes::Bytes;
use overdrive_core::aggregate::lineage::{
    DeletionActor, DeletionRequest, WorkloadRevisionBody, WorkloadRevisionEnvelope,
    WorkloadRevisionLatest, WorkloadRevisionV1,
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

fn revision_declared() -> WorkloadRevisionLatest {
    WorkloadRevisionV1 {
        generation: 7,
        body: WorkloadRevisionBody::Declared {
            intent: Bytes::from_static(b"intent-envelope-bytes"),
        },
    }
}

fn revision_deletion_requested() -> WorkloadRevisionLatest {
    WorkloadRevisionV1 {
        generation: 8,
        body: WorkloadRevisionBody::DeletionRequested {
            declared: hash(0x33),
            request: DeletionRequest {
                actor: DeletionActor::Unattributed,
                requested_at: instant(1_699_999_000),
                volumes: true,
            },
        },
    }
}

/// Hex-encoded rkyv bytes of
/// `WorkloadRevisionEnvelope::V1(revision_declared())`.
const FIXTURE_V1: &str = "696e74656e742d656e76656c6f70652d62797465730000000000000000000000070000000000000000000000d4ffffff15000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

/// Hex-encoded rkyv bytes of
/// `WorkloadRevisionEnvelope::V1(revision_deletion_requested())`.
const FIXTURE_V1_REVISION_DELETION_REQUESTED: &str = "0000000000000000080000000000000001333333333333333333333333333333333333333333333333333333333333333300000000000000000000000000000018ed53650000000000000000000000000100000000000000";

#[test]
fn workload_revision_declared_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<WorkloadRevisionEnvelope>(FIXTURE_V1, &revision_declared());
}

#[test]
fn workload_revision_deletion_requested_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<WorkloadRevisionEnvelope>(
        FIXTURE_V1_REVISION_DELETION_REQUESTED,
        &revision_deletion_requested(),
    );
}

// ---------------------------------------------------------------------
// Fixture regeneration aid — prints the canonical V1 bytes on demand.
// Run the ignored test `print_workload_revision_fixture_v1_bytes` with
// --no-capture and paste the output into the constants above.
// ---------------------------------------------------------------------

#[test]
#[ignore = "fixture regeneration tool — run on demand when pinning a payload variant; the pinned FIXTURE_V1_* constants are the load-bearing artifact"]
#[allow(
    clippy::print_stdout,
    reason = "fixture regeneration tool emits hex to stdout for the human to paste into FIXTURE_V1_*"
)]
fn print_workload_revision_fixture_v1_bytes() {
    fn archive(envelope: &WorkloadRevisionEnvelope) -> String {
        hex::encode(rkyv::to_bytes::<rkyv::rancor::Error>(envelope).expect("rkyv archive"))
    }
    println!(
        "FIXTURE_V1 = \"{}\"",
        archive(&WorkloadRevisionEnvelope::latest(revision_declared()))
    );
    println!(
        "FIXTURE_V1_REVISION_DELETION_REQUESTED = \"{}\"",
        archive(&WorkloadRevisionEnvelope::latest(revision_deletion_requested()))
    );
}
