//! Which retained workload revision rows a lineage transaction evicts.
//!
//! The create and delete handlers each append one revision row through
//! [`revision_append_ops`], which evicts the lowest generations beyond
//! [`WORKLOAD_REVISION_RETENTION`] in the same transaction. The appended row has
//! the highest generation and eviction takes the lowest, so neither the row the
//! head will name nor the `Declared` row a delete withdraws (the newest existing
//! row) is ever an eviction candidate; no protect set is needed.

use bytes::Bytes;
use overdrive_core::aggregate::IntentKey;
use overdrive_core::aggregate::lineage::{
    WORKLOAD_REVISION_RETENTION, WorkloadRevision, WorkloadRevisionEnvelope,
};
use overdrive_core::codec::{EnvelopeError, VersionedEnvelope};
use overdrive_core::id::WorkloadId;
use overdrive_core::traits::intent_store::{IntentStore, IntentStoreError, TxnOp};

/// Failure to read or decode the revision rows of a workload.
#[derive(Debug, thiserror::Error)]
pub enum RevisionScanError {
    /// The intent store refused the scan.
    #[error("intent store failure while scanning revision rows")]
    Intent(#[from] IntentStoreError),
    /// A persisted revision row is not a valid archive.
    #[error("a persisted revision row does not decode")]
    Archive(#[source] rkyv::rancor::Error),
    /// A persisted revision row carries an unknown envelope version.
    #[error("a persisted revision row carries an unreadable envelope")]
    Envelope(#[from] EnvelopeError),
}

/// Decode the archived bytes of one revision row.
fn decode_revision(bytes: &[u8]) -> Result<WorkloadRevision, RevisionScanError> {
    Ok(rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(bytes)
        .map_err(RevisionScanError::Archive)?
        .into_latest()?)
}

/// The lowest-generation revision rows of `id` that one more appended row pushes
/// beyond the retention bound. No row is decoded when nothing is evicted.
async fn evicted_revisions(
    store: &dyn IntentStore,
    id: &WorkloadId,
) -> Result<Vec<Bytes>, RevisionScanError> {
    let rows = store.scan_prefix(IntentKey::workload_revision_prefix(id).as_bytes()).await?;
    let excess = (rows.len() + 1).saturating_sub(WORKLOAD_REVISION_RETENTION);
    if excess == 0 {
        return Ok(Vec::new());
    }
    let mut candidates: Vec<(u64, Bytes)> = Vec::with_capacity(rows.len());
    for (key, value) in rows {
        candidates.push((decode_revision(&value)?.generation, key));
    }
    candidates.sort_by_key(|(generation, _key)| *generation);
    Ok(candidates.into_iter().take(excess).map(|(_generation, key)| key).collect())
}

/// The transaction ops that append one revision row of `id`: the `Put` of the
/// row at `revision_key`, followed by the `Delete` of every row the append evicts
/// (the lowest generations beyond the retention bound).
///
/// This is the one builder the handlers use for a revision append. The caller
/// commits the ops in the same transaction as the head write, guarded by
/// `Require(head)`.
pub async fn revision_append_ops(
    store: &dyn IntentStore,
    id: &WorkloadId,
    revision_key: &IntentKey,
    revision_bytes: Bytes,
) -> Result<Vec<TxnOp>, RevisionScanError> {
    let evicted = evicted_revisions(store, id).await?;
    let mut ops = Vec::with_capacity(1 + evicted.len());
    ops.push(TxnOp::Put {
        key: Bytes::copy_from_slice(revision_key.as_bytes()),
        value: revision_bytes,
    });
    ops.extend(evicted.into_iter().map(|key| TxnOp::Delete { key }));
    Ok(ops)
}
