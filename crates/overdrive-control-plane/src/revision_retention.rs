//! Which retained workload revision rows a lineage transaction evicts.
//!
//! One scan-decode-sort-take-excess routine shared by the two writers that keep a
//! workload's revision rows within [`WORKLOAD_REVISION_RETENTION`]: the delete
//! handler (which appends a row) and the completion executor (which appends none).

use bytes::Bytes;
use overdrive_core::aggregate::IntentKey;
use overdrive_core::aggregate::lineage::{
    WORKLOAD_REVISION_RETENTION, WorkloadRevision, WorkloadRevisionEnvelope,
};
use overdrive_core::codec::{EnvelopeError, VersionedEnvelope};
use overdrive_core::id::WorkloadId;
use overdrive_core::traits::intent_store::{IntentStore, IntentStoreError};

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
