//! Schema-evolution golden-bytes tests for `StopIntentEnvelope` (feature
//! `restart-history-across-replacement`; ADR-0440, ADR-0048 section 6, `.claude/rules/testing.md`
//! "Archive schema-evolution roundtrip"). The envelope is born at V1, so each `FIXTURE_V1_*` pins the
//! archived V1 bytes of one payload shape built from hand-pinned inputs: a `Recorded` probe intent
//! (the only state a probe kill writes) and a `Committed` fail-closed end (the `Failed` arm). A later
//! commit that appends a field to the V1 payload instead of minting `V2` breaks these tests.
//!
//! **The `FIXTURE_V1_*` constants are never touched.** A V2 adds a new constant and a new assertion
//! in the same commit.

use std::time::Duration;

use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::AllocationId;
use overdrive_core::traits::stop_intent::{
    IntendedEnd, IntentState, StopIntentEnvelope, StopIntentV1,
};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
use overdrive_core::wall_clock::UnixInstant;

use super::harness::assert_envelope_v_roundtrip;

fn recorded_probe_kill() -> StopIntentV1 {
    StopIntentV1 {
        allocation: AllocationId::new("alloc-5").expect("alloc id"),
        recorded_at: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000)),
        end: IntendedEnd::Stopped {
            reason: TransitionReason::Stopped { by: StoppedBy::LivenessProbe },
            terminal: Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
        },
        state: IntentState::Recorded,
    }
}

fn committed_fail_closed() -> StopIntentV1 {
    StopIntentV1 {
        allocation: AllocationId::new("alloc-6").expect("alloc id"),
        recorded_at: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_100)),
        end: IntendedEnd::Failed {
            reason: TransitionReason::WorkloadCrashedImmediately {
                exit_code: None,
                signal: None,
                stderr_tail: None,
            },
            detail: Some("stage=install class=identity".to_owned()),
        },
        state: IntentState::Committed,
    }
}

/// Hex-encoded rkyv bytes of `StopIntentEnvelope::V1(recorded_probe_kill())`.
const FIXTURE_V1: &str = "0000000000000000616c6c6f632d35ff00f153650000000000000000000000000000000000000000040500000000000000000000000000000000000000000000000000000000000000000000000000000100000000000000010500000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

/// Hex-encoded rkyv bytes of `StopIntentEnvelope::V1(committed_fail_closed())`.
const FIXTURE_V1_FAILED_COMMITTED: &str = "73746167653d696e7374616c6c20636c6173733d6964656e74697479000000000000000000000000616c6c6f632d36ff64f15365000000000000000000000000010000000000000009000000000000000000000000000000000000000000000000000000000000000000000000000000010000009c0000008cffffff0000000000000000000000000000000000000000000000000000000000000000000000000100000000000000";

#[test]
fn stop_intent_recorded_probe_kill_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<StopIntentEnvelope>(FIXTURE_V1, &recorded_probe_kill());
}

#[test]
fn stop_intent_committed_failed_v1_decodes_through_current_envelope() {
    assert_envelope_v_roundtrip::<StopIntentEnvelope>(
        FIXTURE_V1_FAILED_COMMITTED,
        &committed_fail_closed(),
    );
}

// Fixture regeneration aid: run the ignored test with --no-capture and paste the output above.
#[test]
#[ignore = "fixture regeneration tool: run on demand when pinning a payload variant; the pinned FIXTURE_V1 constants are the load-bearing artifact"]
#[allow(
    clippy::print_stdout,
    reason = "fixture regeneration tool emits hex to stdout for the human to paste into FIXTURE_V1"
)]
fn print_stop_intent_fixture_v1_bytes() {
    for (name, payload) in [
        ("FIXTURE_V1", recorded_probe_kill()),
        ("FIXTURE_V1_FAILED_COMMITTED", committed_fail_closed()),
    ] {
        println!(
            "{name} = \"{}\"",
            hex::encode(
                rkyv::to_bytes::<rkyv::rancor::Error>(&StopIntentEnvelope::latest(payload))
                    .expect("rkyv archive")
            )
        );
    }
}
