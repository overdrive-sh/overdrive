//! Which retained workload revision rows a lineage transaction evicts.
//!
//! One scan-decode-sort-take-excess routine shared by every writer that keeps a
//! workload's revision rows within [`WORKLOAD_REVISION_RETENTION`]: the create and
//! delete handlers (which append a row, through [`revision_append_ops`]) and the
//! completion executor (which appends none).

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
pub fn decode_revision(bytes: &[u8]) -> Result<WorkloadRevision, RevisionScanError> {
    Ok(rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(bytes)
        .map_err(RevisionScanError::Archive)?
        .into_latest()?)
}

/// The lowest-generation revision rows of `id` beyond the retention bound once
/// `appended` more rows are written, never a row `protect` names.
///
/// `protect` runs only when something is evicted and sees the scanned rows. No
/// row is decoded when nothing is evicted.
pub async fn evicted_revisions(
    store: &dyn IntentStore,
    id: &WorkloadId,
    appended: usize,
    protect: impl FnOnce(&[(Bytes, Bytes)]) -> Result<Vec<Bytes>, RevisionScanError>,
) -> Result<Vec<Bytes>, RevisionScanError> {
    let rows = store.scan_prefix(IntentKey::workload_revision_prefix(id).as_bytes()).await?;
    let excess = (rows.len() + appended).saturating_sub(WORKLOAD_REVISION_RETENTION);
    if excess == 0 {
        return Ok(Vec::new());
    }
    let protected = protect(&rows)?;
    let mut candidates: Vec<(u64, Bytes)> = Vec::with_capacity(rows.len());
    for (key, value) in rows {
        if protected.contains(&key) {
            continue;
        }
        candidates.push((decode_revision(&value)?.generation, key));
    }
    candidates.sort_by_key(|(generation, _key)| *generation);
    Ok(candidates.into_iter().take(excess).map(|(_generation, key)| key).collect())
}

/// The transaction ops that append one revision row of `id`: the `Put` of the
/// row at `revision_key`, followed by the `Delete` of every row the append evicts
/// (see [`evicted_revisions`]), never a row `protect` names.
///
/// This is the only way a handler builds a revision `Put`, so an append cannot
/// be written without its eviction. The caller commits the ops in the same
/// transaction as the head write, guarded by `Require(head)`.
pub async fn revision_append_ops(
    store: &dyn IntentStore,
    id: &WorkloadId,
    revision_key: &IntentKey,
    revision_bytes: Bytes,
    protect: impl FnOnce(&[(Bytes, Bytes)]) -> Result<Vec<Bytes>, RevisionScanError>,
) -> Result<Vec<TxnOp>, RevisionScanError> {
    let evicted = evicted_revisions(store, id, 1, protect).await?;
    let mut ops = Vec::with_capacity(1 + evicted.len());
    ops.push(TxnOp::Put {
        key: Bytes::copy_from_slice(revision_key.as_bytes()),
        value: revision_bytes,
    });
    ops.extend(evicted.into_iter().map(|key| TxnOp::Delete { key }));
    Ok(ops)
}
