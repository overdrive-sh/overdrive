//! Workload revision lineage types (feature `workload-deletion`).
//!
//! The head (`workloads/<id>/current`) and the revision rows
//! (`workloads/<id>/revisions/<hash>`) that record a workload's lifecycle.
//! The data types are real (rkyv layout is pinned by the feature-delta
//! § "Lineage types"); the behaviour-bearing functions are RED scaffolds.
//!
//! The persistence envelopes follow ADR-0048 (`.claude/rules/development.md`
//! § "rkyv schema evolution"): payloads `WorkloadHeadV1` / `WorkloadRevisionV1`,
//! public aliases `WorkloadHead` / `WorkloadRevision`, documentation aliases
//! `*Latest`, codec-internal enums `WorkloadHeadEnvelope` /
//! `WorkloadRevisionEnvelope`.
//!
//! SCAFFOLD: true — `AllocFloor::owns`, `AllocFloor::raised_above` and
//! `in_scope_alloc_rows` panic.

use std::fmt::{self, Display, Formatter};
use std::str::FromStr;

use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::codec::{EnvelopeError, VersionedEnvelope};
use crate::id::{AllocationId, ContentHash, IdParseError, WorkloadId};
use crate::traits::observation_store::AllocStatusRow;
use crate::wall_clock::UnixInstant;

/// The retained-row bound of a workload's revision lineage (#180 owns the
/// tunable).
pub const WORKLOAD_REVISION_RETENTION: usize = 12;

/// The lowest allocation attempt index a workload incarnation owns; rows below
/// it belong to an earlier incarnation.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    rkyv::Archive,
    rkyv::Serialize,
    rkyv::Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct AllocFloor(u32);

impl AllocFloor {
    /// The floor of a workload that has never completed a deletion.
    pub const ZERO: Self = Self(0);

    /// Whether `id` belongs to the incarnation this floor scopes.
    ///
    /// SCAFFOLD: true
    // SCAFFOLD: true
    #[allow(
        clippy::unused_self,
        clippy::trivially_copy_pass_by_ref,
        reason = "RED scaffold: the pinned signature is kept; the body lands in DELIVER"
    )]
    #[must_use]
    pub fn owns(&self, id: &AllocationId) -> bool {
        let _ = id;
        panic!("RED scaffold: AllocFloor::owns is not implemented")
    }

    /// The floor raised above every allocation row of `rows`.
    ///
    /// SCAFFOLD: true
    // SCAFFOLD: true
    #[allow(
        clippy::unused_self,
        clippy::needless_pass_by_value,
        reason = "RED scaffold: the pinned signature is kept; the body lands in DELIVER"
    )]
    #[must_use]
    pub fn raised_above<'a>(self, rows: impl Iterator<Item = &'a AllocationId>) -> Self {
        let _ = rows;
        panic!("RED scaffold: AllocFloor::raised_above is not implemented")
    }
}

impl Display for AllocFloor {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for AllocFloor {
    type Err = IdParseError;
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        raw.parse::<u32>().map(Self).map_err(|_| IdParseError::InvalidFormat {
            kind: "AllocFloor",
            expected: "base-10 u32",
        })
    }
}

impl TryFrom<String> for AllocFloor {
    type Error = IdParseError;
    fn try_from(raw: String) -> Result<Self, Self::Error> {
        raw.parse()
    }
}

impl From<AllocFloor> for String {
    fn from(v: AllocFloor) -> Self {
        v.to_string()
    }
}

/// The `alloc_status` rows of `workload` that belong to the incarnation `head`
/// scopes: exactly the input rows whose `workload_id` equals `workload` and
/// whose allocation id `head.alloc_floor` owns, in input order. Pure; never
/// adds, clones or reorders a row; idempotent. A row whose allocation id has no
/// parseable attempt index is not owned, so it is out of scope. A workload id
/// with no head has no incarnation and no in-scope rows: the caller decides what
/// an absent head means and never passes a made-up head.
///
/// SCAFFOLD: true
// SCAFFOLD: true
#[allow(
    clippy::needless_pass_by_value,
    reason = "RED scaffold: the pinned signature is kept; the body lands in DELIVER"
)]
#[must_use]
pub fn in_scope_alloc_rows<'a>(
    head: &WorkloadHead,
    workload: &WorkloadId,
    rows: impl IntoIterator<Item = &'a AllocStatusRow>,
) -> Vec<&'a AllocStatusRow> {
    let _ = (head, workload, rows);
    panic!("RED scaffold: in_scope_alloc_rows is not implemented")
}

/// Where a workload id is in its lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum LifecyclePhase {
    /// The workload is declared and may be placed.
    Declared,
    /// A deletion was requested and is being carried out.
    Deleting,
    /// The deletion completed.
    Deleted {
        /// When the deletion completed.
        deleted_at: UnixInstant,
    },
}

impl LifecyclePhase {
    /// The snake_case label naming this phase.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Deleting => "deleting",
            Self::Deleted { .. } => "deleted",
        }
    }
}

/// Who requested a deletion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
#[non_exhaustive]
pub enum DeletionActor {
    /// No attributed actor (#81 adds the attributed variant).
    Unattributed,
}

/// A recorded request to delete a workload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct DeletionRequest {
    /// Who asked.
    pub actor: DeletionActor,
    /// When the request was accepted.
    pub requested_at: UnixInstant,
    /// Whether the workload's volume is erased too.
    pub volumes: bool,
}

/// The body of one revision row.
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum WorkloadRevisionBody {
    /// A declaration of the workload.
    Declared {
        /// `WorkloadIntent::archive_for_store` output.
        intent: Bytes,
    },
    /// A request to delete the workload.
    DeletionRequested {
        /// The key hash of the `Declared` revision being deleted.
        declared: ContentHash,
        /// The request.
        request: DeletionRequest,
    },
}

/// V1 payload of the workload revision row.
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct WorkloadRevisionV1 {
    /// The head generation this revision was written at.
    pub generation: u64,
    /// The revision body.
    pub body: WorkloadRevisionBody,
}

/// The workload revision row (alias of the latest payload).
pub type WorkloadRevision = WorkloadRevisionV1;

/// Documentation alias for "the latest payload of [`WorkloadRevisionEnvelope`]".
pub type WorkloadRevisionLatest = WorkloadRevisionV1;

/// Codec-internal versioned envelope of the revision row (ADR-0048).
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum WorkloadRevisionEnvelope {
    /// V1 payload.
    V1(WorkloadRevisionV1),
}

impl VersionedEnvelope for WorkloadRevisionEnvelope {
    type Latest = WorkloadRevisionV1;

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
        "WorkloadRevisionEnvelope"
    }
}

/// V1 payload of the workload head (`workloads/<id>/current`).
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct WorkloadHeadV1 {
    /// Monotone for the life of the id.
    pub generation: u64,
    /// The key hash of the revision the head names.
    pub revision: ContentHash,
    /// The lifecycle phase.
    pub phase: LifecyclePhase,
    /// The allocation floor that scopes the current incarnation's rows; no
    /// incarnation id exists.
    pub alloc_floor: AllocFloor,
}

/// The workload head (alias of the latest payload).
pub type WorkloadHead = WorkloadHeadV1;

/// Documentation alias for "the latest payload of [`WorkloadHeadEnvelope`]".
pub type WorkloadHeadLatest = WorkloadHeadV1;

/// Codec-internal versioned envelope of the head (ADR-0048).
#[derive(Debug, Clone, PartialEq, Eq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub enum WorkloadHeadEnvelope {
    /// V1 payload.
    V1(WorkloadHeadV1),
}

impl VersionedEnvelope for WorkloadHeadEnvelope {
    type Latest = WorkloadHeadV1;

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
        "WorkloadHeadEnvelope"
    }
}
