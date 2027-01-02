//! Termination history types (feature `restart-history-across-replacement`, ADR-0427, ADR-0428,
//! ADR-0430, ADR-0436, ADR-0437): the per-termination record, the placement-refusal tally, the count
//! and the text bound.
//!
//! SCAFFOLD (restart-history-across-replacement): the types below carry the shapes feature-delta
//! section 3.1 and 3.2 pin. Every body is inert and semantically wrong on purpose, so an acceptance
//! test fails for the semantic reason until DELIVER replaces it. Two fields of the pinned
//! `TerminationRecordV1` (`stop_intent`, `observed_exit`) are absent because their types belong to the
//! stop-intent slice of the same feature and do not exist yet; that slice adds them in place.

use crate::codec::{EnvelopeError, VersionedEnvelope};
use crate::id::{AllocationId, AllocationOrdinal, IncarnationId, NodeId, WorkloadId};
use crate::traits::observation_store::{AllocState, AllocStatusRow};
use crate::transition_reason::{TerminalCondition, TransitionReason};
use crate::wall_clock::UnixInstant;

/// Newest termination records a workload's visible history keeps (ADR-0430; the bound has no
/// configuration surface).
pub const TERMINATION_RECORDS_PER_WORKLOAD: usize = 10;

/// Longest text, in bytes, one record keeps of any one guest- or host-authored string (ADR-0430).
pub const TERMINATION_TEXT_MAX_BYTES: usize = 4096;

/// The V1 payload of one termination record: one immutable fact per ended allocation, keyed
/// `(workload, incarnation, ordinal)` (ADR-0427).
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct TerminationRecordV1 {
    /// Owner; part of the key.
    pub workload_id: WorkloadId,
    /// The incarnation that issued the allocation; part of the key.
    pub incarnation: IncarnationId,
    /// The ended allocation's ordinal; part of the key.
    pub ordinal: AllocationOrdinal,
    /// The ended allocation.
    pub alloc_id: AllocationId,
    /// `Failed` or `Terminated` only.
    pub state: AllocState,
    /// The row's typed cause with every string payload capped.
    pub reason: Option<TransitionReason>,
    /// The row's `detail`, end-kept.
    pub detail: Option<String>,
    /// The row's terminal claim at the first terminal write.
    pub terminal: Option<TerminalCondition>,
    /// The row's `stderr_tail`, end-kept.
    pub stderr_tail: Option<String>,
    /// True iff any text was shortened.
    pub text_truncated: bool,
    /// The row's `started_at`; `None` when the allocation never ran.
    pub started_at: Option<UnixInstant>,
    /// The row's `ended_at`.
    pub ended_at: UnixInstant,
}

/// The termination record (alias of the latest payload).
pub type TerminationRecord = TerminationRecordV1;

/// Why a row is not the source of a termination record (feature-delta section 3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TerminationRecordError {
    /// The row's state is not terminal.
    #[error("the row is not terminal")]
    NotTerminal,
    /// The terminal row carries no end time.
    #[error("the terminal row carries no end time")]
    MissingEndTime,
}

impl TerminationRecordV1 {
    /// The one constructor of a record: pure and return-only (feature-delta section 3.1).
    ///
    /// # Errors
    ///
    /// [`TerminationRecordError::NotTerminal`] for a non-terminal row and
    /// [`TerminationRecordError::MissingEndTime`] for a terminal row with no end time.
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements the constructor; this body
    // refuses every row, so an acceptance test fails for the semantic reason. The row's `ended_at`
    // and `incarnation` fields are an in-place layout change that DELIVER owns.
    pub const fn from_ended_row(row: &AllocStatusRow) -> Result<Self, TerminationRecordError> {
        let _ = row;
        Err(TerminationRecordError::MissingEndTime)
    }
}

/// Codec-internal versioned envelope of [`TerminationRecord`], born at V1 (ADR-0048).
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum TerminationRecordEnvelope {
    /// V1 payload.
    V1(TerminationRecordV1),
}

impl VersionedEnvelope for TerminationRecordEnvelope {
    type Latest = TerminationRecordV1;

    fn latest(payload: Self::Latest) -> Self {
        Self::V1(payload)
    }

    fn into_latest(self) -> Result<Self::Latest, EnvelopeError> {
        match self {
            Self::V1(v1) => Ok(v1),
        }
    }

    fn known_discriminants() -> &'static [u8] {
        &[0]
    }

    fn type_name() -> &'static str {
        "TerminationRecordEnvelope"
    }
}

/// Why a placement was refused at guest-network admission (ADR-0436). The wire spelling is the
/// convention of `TransitionReason` and `TerminalCondition` (feature-delta section 3.7.4):
/// `{"kind":"admission_cap_reached","data":{"held":H,"retiring":R,"cap":C}}`, the only value: a
/// cause a production node cannot produce is not a variant (ADR-0436).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    utoipa::ToSchema,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum PlacementRefusalCause {
    /// The admission cap was reached.
    AdmissionCapReached {
        /// Leases held.
        held: u32,
        /// Leases retiring.
        retiring: u32,
        /// The cap.
        cap: u32,
    },
}

/// The V1 payload of one node's placement-refusal tally cell of one incarnation (ADR-0436).
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct PlacementRefusalTallyV1 {
    /// Owner.
    pub workload_id: WorkloadId,
    /// The incarnation of the issuing action.
    pub incarnation: IncarnationId,
    /// The writing node; the cell's only writer.
    pub node_id: NodeId,
    /// Refusals this node recorded in this incarnation; monotone.
    pub count: u64,
    /// The newest refusal's cause.
    pub last_cause: PlacementRefusalCause,
    /// The newest refusal's time.
    pub last_refused_at: UnixInstant,
}

/// The placement-refusal tally cell (alias of the latest payload).
pub type PlacementRefusalTally = PlacementRefusalTallyV1;

/// Codec-internal versioned envelope of [`PlacementRefusalTally`], born at V1 (ADR-0048).
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum PlacementRefusalTallyEnvelope {
    /// V1 payload.
    V1(PlacementRefusalTallyV1),
}

impl VersionedEnvelope for PlacementRefusalTallyEnvelope {
    type Latest = PlacementRefusalTallyV1;

    fn latest(payload: Self::Latest) -> Self {
        Self::V1(payload)
    }

    fn into_latest(self) -> Result<Self::Latest, EnvelopeError> {
        match self {
            Self::V1(v1) => Ok(v1),
        }
    }

    fn known_discriminants() -> &'static [u8] {
        &[0]
    }

    fn type_name() -> &'static str {
        "PlacementRefusalTallyEnvelope"
    }
}

/// The newest refusal of an incarnation across nodes (ADR-0436).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementRefusalLast {
    /// The node that recorded it.
    pub node_id: NodeId,
    /// Its cause.
    pub cause: PlacementRefusalCause,
    /// Its time.
    pub refused_at: UnixInstant,
}

/// What `ObservationStore::workload_placement_refusals` returns: the exact count across nodes and the
/// newest refusal, `None` when the count is 0 (feature-delta section 3.1).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlacementRefusalHistory {
    /// The sum of the workload's tally cells of the incarnation.
    pub count: u64,
    /// The cell with the newest `last_refused_at` (ties by `node_id`).
    pub last: Option<PlacementRefusalLast>,
}

/// The count of an incarnation's terminations and restarts, computed from ordinals; nothing is
/// stored (ADR-0428, feature-delta section 3.2).
#[derive(Debug, Clone, Copy)]
pub struct IncarnationTerminations;

impl IncarnationTerminations {
    /// Terminations: `0` for `None` or when `newest_record < first_ordinal`, else
    /// `(newest_record - first_ordinal) + 1`.
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements the count.
    #[must_use]
    pub const fn terminations(
        _first_ordinal: AllocationOrdinal,
        _newest_record: Option<AllocationOrdinal>,
    ) -> u32 {
        0
    }

    /// Restarts: `0` for `None`, else `latest_allocation - first_ordinal`, never below zero.
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements the count.
    #[must_use]
    pub const fn restarts(
        _first_ordinal: AllocationOrdinal,
        _latest_allocation: Option<AllocationOrdinal>,
    ) -> u32 {
        0
    }
}

/// Cut `text` to at most `max` bytes keeping its end; the cut moves forward to the next `char`
/// boundary. The flag is true iff the output is shorter than the input. Pure and total.
// SCAFFOLD (restart-history-across-replacement): DELIVER implements the cut.
#[must_use]
pub fn trunc_end(text: &str, _max: usize) -> (String, bool) {
    (text.to_owned(), false)
}
