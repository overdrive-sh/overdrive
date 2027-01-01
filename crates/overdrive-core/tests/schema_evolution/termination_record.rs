//! Schema-evolution golden-bytes test for `TerminationRecordEnvelope` (feature
//! `restart-history-across-replacement`; ADR-0427, ADR-0048 section 6, `.claude/rules/testing.md`
//! "Archive schema-evolution roundtrip"). The envelope is born at V1.
//!
//! SCAFFOLD LAYOUT. The V1 payload pinned by feature-delta section 3.1 carries two fields
//! (`stop_intent`, `observed_exit`) whose types belong to the stop-intent slice of the same feature
//! and do not exist yet, so the scaffold payload is two fields short of the final layout. `FIXTURE_V1` pins the scaffold layout. The delivery step that completes the
//! payload regenerates `FIXTURE_V1` in the same commit, before V1 has ever shipped (an in-place
//! layout change of an unreleased type, the greenfield ruling of ADR-0432); from that commit the
//! constant is never touched, and a later layout change mints `V2` with its own constant.

use std::time::Duration;

use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::{AllocationId, IncarnationId, WorkloadId};
use overdrive_core::termination_history::{TerminationRecordEnvelope, TerminationRecordV1};
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::TransitionReason;
use overdrive_core::wall_clock::UnixInstant;

use super::harness::assert_envelope_v_roundtrip;

const fn instant(secs: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(secs))
}

fn record() -> TerminationRecordV1 {
    TerminationRecordV1 {
        workload_id: "payments".parse::<WorkloadId>().expect("workload id"),
        incarnation: "3".parse::<IncarnationId>().expect("incarnation"),
        ordinal: "5".parse().expect("ordinal"),
        alloc_id: AllocationId::new("alloc-5").expect("alloc id"),
        state: AllocState::Failed,
        reason: Some(TransitionReason::WorkloadCrashedImmediately {
            exit_code: Some(137),
            signal: None,
            stderr_tail: Some("out of memory".to_owned()),
        }),
        detail: Some("killed".to_owned()),
        terminal: None,
        stderr_tail: Some("last words".to_owned()),
        text_truncated: false,
        started_at: Some(instant(1_700_000_000)),
        ended_at: instant(1_700_000_100),
    }
}

/// Hex-encoded rkyv bytes of `TerminationRecordEnvelope::V1(record())`.
const FIXTURE_V1: &str = "6f7574206f66206d656d6f72796c61737420776f7264730000000000000000007061796d656e7473030000000000000005000000616c6c6f632d35ff05000000010000000000000009000000010000008900000000000000010000008d000000a4ffffff000000000000000000000000010000006b696c6c6564ffff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000010000008a00000059ffffff00000000010000000000000000f1536500000000000000000000000064f15365000000000000000000000000";

#[test]
fn termination_record_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<TerminationRecordEnvelope>(FIXTURE_V1, &record());
}

// Fixture regeneration aid: run the ignored test with --no-capture and paste the output above.
#[test]
#[ignore = "fixture regeneration tool: run on demand when pinning a payload variant; the pinned FIXTURE_V1 constant is the load-bearing artifact"]
#[allow(
    clippy::print_stdout,
    reason = "fixture regeneration tool emits hex to stdout for the human to paste into FIXTURE_V1"
)]
fn print_termination_record_fixture_v1_bytes() {
    println!(
        "FIXTURE_V1 = \"{}\"",
        hex::encode(
            rkyv::to_bytes::<rkyv::rancor::Error>(&TerminationRecordEnvelope::latest(record()))
                .expect("rkyv archive")
        )
    );
}
