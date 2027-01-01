//! The durable stop intent and its five one-operation ports (feature
//! `restart-history-across-replacement`, ADR-0440, ADR-0443, ADR-0445, ADR-0446; feature-delta
//! sections 3.4d, 3.4e and 3.4g).
//!
//! SCAFFOLD (restart-history-across-replacement): the types, the envelope, the port signatures and
//! the constant below are the shapes the feature-delta pins. Two pure functions are inert and
//! semantically wrong on purpose (`IntendedEnd::probe_kill`, `StopIntentV1::is_withdrawable`), so an
//! acceptance test fails for the semantic reason until DELIVER replaces them. The constructors
//! `IntendedEnd::stopped` and `IntendedEnd::failed`, the concrete adapter over `Arc<dyn IntentStore>`
//! and the `HydrationContext` field are not scaffolded: the delta names them without pinning their
//! signature or home.

use std::time::Duration;

use async_trait::async_trait;

use crate::codec::{EnvelopeError, VersionedEnvelope};
use crate::id::{AllocationId, WorkloadId};
use crate::traits::intent_store::IntentStoreError;
use crate::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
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

/// The end a stop intends to give its allocation.
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum IntendedEnd {
    /// A stop: the row ends `Terminated`.
    Stopped {
        /// The row's typed cause.
        reason: TransitionReason,
        /// The claim the row carries.
        terminal: Option<TerminalCondition>,
    },
    /// A failure: the row ends `Failed`.
    Failed {
        /// The row's typed cause.
        reason: TransitionReason,
        /// Facts only: the failing stage and the typed error class.
        detail: Option<String>,
    },
}

impl IntendedEnd {
    /// `Some` iff the end is `Stopped` with terminal `Stopped { by: LivenessProbe | StartupProbe }`.
    // SCAFFOLD (restart-history-across-replacement): DELIVER implements the one definition of the
    // probe causes; this body answers `None` for every end.
    #[allow(clippy::unused_self, reason = "SCAFFOLD: the real body reads the end")]
    #[must_use]
    pub const fn probe_kill(&self) -> Option<ProbeKill> {
        None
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
