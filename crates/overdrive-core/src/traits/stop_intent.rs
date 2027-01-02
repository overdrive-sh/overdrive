//! The durable stop intent and its five one-operation ports (feature
//! `restart-history-across-replacement`, ADR-0440, ADR-0443, ADR-0445, ADR-0446; feature-delta
//! sections 3.4d, 3.4e and 3.4g).
//!
//! SCAFFOLD (restart-history-across-replacement): the types, the envelope, the port signatures and
//! the constant below are the shapes the feature-delta pins (section 3.7.3 for the intended end and
//! its reason and decider types). Five pure functions are inert and semantically wrong on purpose
//! (`StopDecider::reason`, `StopDecider::terminal`, `IntendedEnd::probe_kill`,
//! `IntendedEnd::capped`, `StopIntentV1::is_withdrawable`), so an
//! acceptance test fails for the semantic reason until DELIVER replaces them. The intended end has no
//! constructor and no error type: the class of an end is carried by the types of its fields (R38),
//! and a stop persists its decider only: its reason and claim are functions of the decider (R42).
//! The codec (`archive_for_store`, `from_store_bytes`) is real, as the key is.

use std::time::Duration;

use async_trait::async_trait;

use crate::codec::{EnvelopeError, VersionedEnvelope, decode_envelope_bytes};
use crate::id::{AllocationId, WorkloadId};
use crate::traits::intent_store::IntentStoreError;
use crate::transition_reason::{FailureReason, StoppedBy, TerminalCondition, TransitionReason};
use crate::wall_clock::UnixInstant;

/// How long a committed stop may stay undestroyed before `describe` marks it overdue and the arm
/// logs `stop.completion_overdue` (ADR-0443): the sum of the teardown backoff schedule, 108 s.
// SCAFFOLD (restart-history-across-replacement): DELIVER computes it from the schedule it moves
// into this crate; the value is the pinned one.
pub const STOP_OVERDUE_AFTER: Duration = Duration::from_secs(108);

/// The probe causes, the only revocable ones (ADR-0446).
#[derive(Debug, Clone, Copy, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum ProbeKill {
    /// A liveness probe's verdict.
    Liveness,
    /// A startup probe's verdict.
    Startup,
}

impl ProbeKill {
    /// The terminal claim's stopper this probe cause maps to.
    #[must_use]
    pub const fn stopped_by(self) -> StoppedBy {
        match self {
            Self::Liveness => StoppedBy::LivenessProbe,
            Self::Startup => StoppedBy::StartupProbe,
        }
    }
}

/// Whether an intent may still be withdrawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum IntentState {
    /// Written by a probe kill's record; withdrawable.
    Recorded,
    /// Every destroyer's commit; irreversible.
    Committed,
}

/// The class of the destroyer that committed a stop (feature-delta section 3.7.3, R37): the only
/// source of the operator-visible cause word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum StopDecider {
    /// The operator's stop (the stop sentinel).
    Operator,
    /// The `Deleting` teardown's stop.
    System,
    /// The replacement stop of a newer generation.
    Replacement,
    /// A liveness probe's kill.
    LivenessProbe,
    /// A startup probe's kill.
    StartupProbe,
    /// The reclamation executor's platform reclaim of an occupied scope.
    PlatformReclaimed,
    /// A failing launch site or `EndLaunch` ending a launch by a stop.
    LaunchEnded,
}

impl StopDecider {
    /// The row's typed cause of a stop by this decider (feature-delta section 3.7.3,
    /// "Derivation").
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements the table; this body answers
    // `Stopped { by: Reconciler }` for every decider.
    #[allow(
        clippy::unused_self,
        clippy::missing_const_for_fn,
        reason = "SCAFFOLD: the real body matches on the decider"
    )]
    #[must_use]
    pub fn reason(self) -> TransitionReason {
        TransitionReason::Stopped { by: StoppedBy::Reconciler }
    }

    /// The terminal claim the row of a stop by this decider carries (feature-delta section 3.7.3,
    /// "Derivation").
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements the table; this body answers
    // `None` for every decider.
    #[allow(clippy::unused_self, reason = "SCAFFOLD: the real body matches on the decider")]
    #[must_use]
    pub const fn terminal(self) -> Option<TerminalCondition> {
        None
    }
}

/// The class of the destroyer that committed a failure (feature-delta section 3.7.3, R37).
#[derive(Debug, Clone, Copy, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum FailureDecider {
    /// A failing launch site or `EndLaunch` ending a launch by a failure.
    LaunchEnded,
    /// A fail-closed install helper.
    FailClosed,
}

/// The deciders that emit `Action::StopAllocation` (feature-delta section 3.7.3): `PlatformReclaimed`
/// and `LaunchEnded` are not planned stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannedStopDecider {
    /// The operator's stop.
    Operator,
    /// The `Deleting` teardown's stop.
    System,
    /// The replacement stop.
    Replacement,
    /// A liveness probe's kill.
    LivenessProbe,
    /// A startup probe's kill.
    StartupProbe,
}

impl From<PlannedStopDecider> for StopDecider {
    fn from(decider: PlannedStopDecider) -> Self {
        match decider {
            PlannedStopDecider::Operator => Self::Operator,
            PlannedStopDecider::System => Self::System,
            PlannedStopDecider::Replacement => Self::Replacement,
            PlannedStopDecider::LivenessProbe => Self::LivenessProbe,
            PlannedStopDecider::StartupProbe => Self::StartupProbe,
        }
    }
}

impl From<ProbeKill> for PlannedStopDecider {
    fn from(kill: ProbeKill) -> Self {
        match kill {
            ProbeKill::Liveness => Self::LivenessProbe,
            ProbeKill::Startup => Self::StartupProbe,
        }
    }
}

impl From<ProbeKill> for StopDecider {
    fn from(kill: ProbeKill) -> Self {
        match kill {
            ProbeKill::Liveness => Self::LivenessProbe,
            ProbeKill::Startup => Self::StartupProbe,
        }
    }
}

/// The end a stop intends to give its allocation. Each variant's field types admit only the values of
/// its own class, so no constructor validates it (feature-delta section 3.7.3, R38, R42).
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum IntendedEnd {
    /// A stop: the row ends `Terminated`.
    Stopped {
        /// The class of the destroyer that committed the end; the row's reason and claim follow
        /// from it ([`StopDecider::reason`], [`StopDecider::terminal`]).
        decider: StopDecider,
    },
    /// A failure: the row ends `Failed`.
    Failed {
        /// The row's typed cause.
        reason: FailureReason,
        /// Facts only: the failing stage and the typed error class.
        detail: Option<String>,
        /// The class of the destroyer that committed the end.
        decider: FailureDecider,
    },
}

impl IntendedEnd {
    /// `Some` iff the end is `Stopped` with decider `LivenessProbe` or `StartupProbe`.
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements the one definition of the
    // probe causes; this body answers `None` for every end.
    #[allow(clippy::unused_self, reason = "SCAFFOLD: the real body reads the end")]
    #[must_use]
    pub const fn probe_kill(&self) -> Option<ProbeKill> {
        None
    }

    /// The counterpart of `TransitionReason::capped`: every string of the end is end-cut to
    /// `max_bytes`; the flag is `true` iff a string was shortened.
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements it; this body caps nothing.
    #[allow(
        clippy::unused_self,
        clippy::missing_const_for_fn,
        reason = "SCAFFOLD: the inert body caps nothing; the pinned signature is `&self`"
    )]
    #[must_use]
    pub fn capped(&self, _max_bytes: usize) -> (Self, bool) {
        (self.clone(), false)
    }
}

/// The V1 payload of one allocation's stop intent, at `workloads/<id>/stopping/<alloc>`.
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct StopIntentV1 {
    /// The allocation the intent names.
    pub allocation: AllocationId,
    /// The time of the first write of the standing value; rewritten only by a supersession.
    pub recorded_at: UnixInstant,
    /// The end the stop intends.
    pub end: IntendedEnd,
    /// Whether the intent may still be withdrawn.
    pub state: IntentState,
}

/// The one plain-data projection every reader and reconciler state carries.
pub type StopIntentFact = StopIntentV1;

impl StopIntentV1 {
    /// Archive the value as `StopIntentEnvelope::latest(self.clone())` (the typed persistence-boundary
    /// codec, ADR-0048; the key is the caller's).
    ///
    /// # Errors
    ///
    /// [`EnvelopeError::Malformed`] if the serialiser fails (unreachable for a valid payload).
    pub fn archive_for_store(&self) -> Result<rkyv::util::AlignedVec, EnvelopeError> {
        let envelope = StopIntentEnvelope::latest(self.clone());
        rkyv::to_bytes::<rkyv::rancor::Error>(&envelope)
            .map_err(|source| EnvelopeError::Malformed { source })
    }

    /// Decode persisted bytes into the latest payload.
    ///
    /// # Errors
    ///
    /// [`EnvelopeError`] for empty, truncated, corrupt or unknown-version bytes.
    pub fn from_store_bytes(bytes: &[u8]) -> Result<Self, EnvelopeError> {
        decode_envelope_bytes::<StopIntentEnvelope>(bytes)
    }

    /// `state == Recorded` and the end is a probe kill.
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements it; this body answers
    // `false` for every intent.
    #[allow(clippy::unused_self, reason = "SCAFFOLD: the real body reads the state and the end")]
    #[must_use]
    pub const fn is_withdrawable(&self) -> bool {
        false
    }
}

/// Codec-internal versioned envelope of [`StopIntentFact`], born at V1 (ADR-0048).
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum StopIntentEnvelope {
    /// V1 payload.
    V1(StopIntentV1),
}

impl VersionedEnvelope for StopIntentEnvelope {
    type Latest = StopIntentV1;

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
        "StopIntentEnvelope"
    }
}

/// Why a withdrawal deleted nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WithdrawRefusal {
    /// The intent is `Committed`.
    Committed,
    /// The standing intent is of another cause.
    OtherCause,
    /// No intent stands.
    Absent,
}

/// What a withdrawal did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WithdrawOutcome {
    /// The `Recorded` probe intent was deleted.
    Withdrawn,
    /// Nothing was deleted.
    NotWithdrawn(WithdrawRefusal),
}

/// A stop-intent port failure.
#[derive(Debug, thiserror::Error)]
pub enum StopIntentError {
    /// The intent store failed.
    #[error("stop intent store failure: {source}")]
    Store {
        /// The store's error.
        #[source]
        source: IntentStoreError,
    },
    /// The standing value does not decode.
    #[error("stop intent does not decode: {source}")]
    Envelope {
        /// The envelope's error.
        #[source]
        source: EnvelopeError,
    },
}

/// Read-only access to one allocation's standing intent.
#[async_trait]
pub trait StopIntentView: Send + Sync {
    /// `Some` iff a key stands and decodes; an undecodable value is `Err(Envelope)`, never `None`.
    async fn standing(
        &self,
        workload: &WorkloadId,
        alloc: &AllocationId,
    ) -> Result<Option<StopIntentFact>, StopIntentError>;
}

/// A probe kill's record (the one revocable cause).
#[async_trait]
pub trait StopIntentRecord: Send + Sync {
    /// Insert-if-absent of the probe's end in state `Recorded`; a standing intent is returned.
    async fn record(
        &self,
        workload: &WorkloadId,
        alloc: &AllocationId,
        by: ProbeKill,
        now: UnixInstant,
    ) -> Result<StopIntentFact, StopIntentError>;
}

/// The one durable write of every destroyer.
#[async_trait]
pub trait StopIntentCommit: Send + Sync {
    /// Commits `own` (insert, supersession of a `Recorded` probe intent, or read of a `Committed`
    /// one) and returns the fact now standing.
    async fn commit(
        &self,
        workload: &WorkloadId,
        alloc: &AllocationId,
        own: IntendedEnd,
        now: UnixInstant,
    ) -> Result<StopIntentFact, StopIntentError>;
}

/// The withdrawal of a `Recorded` probe intent.
#[async_trait]
pub trait StopIntentWithdraw: Send + Sync {
    /// One conditional delete; anything but a `Recorded` intent of `by` deletes nothing.
    async fn withdraw(
        &self,
        workload: &WorkloadId,
        alloc: &AllocationId,
        by: ProbeKill,
    ) -> Result<WithdrawOutcome, StopIntentError>;
}

/// The end's writer's clear.
#[async_trait]
pub trait StopIntentClear: Send + Sync {
    /// Idempotent unconditional delete of the key in any state; absent is `Ok`.
    async fn clear(
        &self,
        workload: &WorkloadId,
        alloc: &AllocationId,
    ) -> Result<(), StopIntentError>;
}
