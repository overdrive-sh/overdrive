//! Schema-evolution golden-bytes test for `TerminationRecordEnvelope` (feature
//! `restart-history-across-replacement`; ADR-0427, ADR-0048 section 6, `.claude/rules/testing.md`
//! "Archive schema-evolution roundtrip"). The envelope is born at V1.
//!
//! DELIVER-OWNED: no golden bytes are committed here. The V1 payload pinned by feature-delta
//! section 3.1 carries two fields (`stop_intent`, `observed_exit`) whose types belong to the
//! stop-intent slice of the same feature, so the scaffold payload is two fields short of the final
//! layout and any bytes pinned now would be known to be wrong. The file exists because the `dst-lint`
//! envelope-coverage gate requires `tests/schema_evolution/<envelope>.rs` holding a `FIXTURE_V1`
//! constant for every envelope, and `FIXTURE_V1` below is that placeholder: empty, read by no test.
//! The step that completes the payload fills it and adds its round-trip test in the same commit,
//! before V1 has ever shipped (an in-place layout change of an unreleased type, the greenfield ruling
//! of ADR-0432); from that commit the constant is never touched, and a later layout change mints `V2`
//! with its own constant. `record()` is the canonical payload `alloc_state_layout.rs` reads.

use std::time::Duration;

use overdrive_core::id::{AllocationId, IncarnationId, WorkloadId};
use overdrive_core::termination_history::TerminationRecordV1;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::transition_reason::TransitionReason;
use overdrive_core::wall_clock::UnixInstant;

const fn instant(secs: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(secs))
}

pub(super) fn record() -> TerminationRecordV1 {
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

/// Placeholder for the born-V1 golden bytes; DELIVER fills it when the payload is complete.
#[allow(dead_code, reason = "DELIVER-owned placeholder the dst-lint envelope-coverage gate reads")]
const FIXTURE_V1: &str = "";
