//! Executor for `Action::CompleteWorkloadDeletion` (feature `workload-deletion`,
//! ADR-0389, ADR-0384, ADR-0381).
//!
//! Reads the head of the workload; a head whose phase is not `Deleting` (absent,
//! `Declared`, `Deleted`) is a repeated, late or stale action and is a no-op that
//! answers `Ok`. Otherwise one `IntentStore::txn` led by `Require(head == bytes
//! read)` moves the head to `Deleted`, raises the allocation floor above every
//! row of the workload, removes the body and every non-lineage sibling, and keeps
//! the revision rows within the retention bound. A `Conflict` means the head moved
//! after the read, so the action is stale and is a no-op too.

use bytes::Bytes;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::IntentKey;
use overdrive_core::aggregate::lineage::{
    LifecyclePhase, WORKLOAD_REVISION_RETENTION, WorkloadHead, WorkloadHeadEnvelope,
    WorkloadRevisionBody, WorkloadRevisionEnvelope,
};
use overdrive_core::codec::{EnvelopeError, VersionedEnvelope};
use overdrive_core::id::WorkloadId;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::intent_store::{IntentStore, IntentStoreError, TxnOp, TxnOutcome};
use overdrive_core::traits::observation_store::{ObservationStore, ObservationStoreError};

/// Failure of the completion executor. Every variant leaves the store untouched:
/// the transaction is the only write.
#[derive(Debug, thiserror::Error)]
pub enum CompleteWorkloadDeletionError {
    /// The intent store refused a read, scan or the transaction.
    #[error("intent store failure while completing a workload deletion")]
    Intent(#[from] IntentStoreError),
    /// The observation store refused the allocation-row read.
    #[error("observation store failure while completing a workload deletion")]
    Observation(#[from] ObservationStoreError),
    /// A persisted head or revision row is not a valid archive.
    #[error("a persisted lineage row does not decode")]
    Archive(#[source] rkyv::rancor::Error),
    /// A persisted head or revision row carries an unknown envelope version.
    #[error("a persisted lineage row carries an unreadable envelope")]
    Envelope(#[from] EnvelopeError),
}

/// Dispatch one `Action::CompleteWorkloadDeletion`.
///
/// # Errors
///
/// Returns [`CompleteWorkloadDeletionError`] when a store read or scan fails or a
/// persisted lineage row does not decode; nothing is written in that case.
pub async fn dispatch(
    workload_id: &WorkloadId,
    store: &dyn IntentStore,
    obs: &dyn ObservationStore,
    clock: &dyn Clock,
) -> Result<(), CompleteWorkloadDeletionError> {
    let head_key = IntentKey::for_workload_head(workload_id);
    let Some(head_bytes) = store.get(head_key.as_bytes()).await? else {
        return Ok(());
    };
    let head = decode_head(&head_bytes)?;
    if !matches!(head.phase, LifecyclePhase::Deleting) {
        return Ok(());
    }

    let rows = obs.alloc_status_rows().await?;
    let alloc_floor = head.alloc_floor.raised_above(
        rows.iter().filter(|row| row.workload_id == *workload_id).map(|row| &row.alloc_id),
    );
    let completed = WorkloadHead {
        generation: head.generation + 1,
        revision: head.revision,
        phase: LifecyclePhase::Deleted {
            deleted_at: UnixInstant::from_unix_duration(clock.unix_now()),
        },
        alloc_floor,
    };
    let completed_bytes =
        rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadHeadEnvelope::latest(completed))
            .map_err(CompleteWorkloadDeletionError::Archive)?;

    let mut ops = vec![
        TxnOp::Require {
            key: Bytes::copy_from_slice(head_key.as_bytes()),
            expected: Some(head_bytes),
        },
        TxnOp::Put {
            key: Bytes::copy_from_slice(head_key.as_bytes()),
            value: Bytes::copy_from_slice(completed_bytes.as_ref()),
        },
        TxnOp::Delete {
            key: Bytes::copy_from_slice(IntentKey::for_workload(workload_id).as_bytes()),
        },
    ];
    ops.extend(
        non_lineage_siblings(store, workload_id)
            .await?
            .into_iter()
            .map(|key| TxnOp::Delete { key }),
    );
    ops.extend(
        evicted_revisions(store, workload_id, &head)
            .await?
            .into_iter()
            .map(|key| TxnOp::Delete { key }),
    );

    // A `Conflict` means the head moved after it was read: the action is stale.
    let _stale_or_committed: TxnOutcome = store.txn(ops).await?;
    Ok(())
}

fn decode_head(bytes: &[u8]) -> Result<WorkloadHead, CompleteWorkloadDeletionError> {
    Ok(rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(bytes)
        .map_err(CompleteWorkloadDeletionError::Archive)?
        .into_latest()?)
}

/// Every key under `workloads/<id>/` that the lineage classifier does not claim.
async fn non_lineage_siblings(
    store: &dyn IntentStore,
    workload_id: &WorkloadId,
) -> Result<Vec<Bytes>, CompleteWorkloadDeletionError> {
    let mut prefix = IntentKey::for_workload(workload_id).as_bytes().to_vec();
    prefix.push(b'/');
    Ok(store
        .scan_prefix(&prefix)
        .await?
        .into_iter()
        .map(|(key, _value)| key)
        .filter(|key| !IntentKey::is_lineage_key(key))
        .collect())
}

/// The lowest-generation revision rows beyond the retention bound, never the row
/// the head names nor the `Declared` revision that row withdraws.
async fn evicted_revisions(
    store: &dyn IntentStore,
    workload_id: &WorkloadId,
    head: &WorkloadHead,
) -> Result<Vec<Bytes>, CompleteWorkloadDeletionError> {
    let rows =
        store.scan_prefix(IntentKey::workload_revision_prefix(workload_id).as_bytes()).await?;
    let excess = rows.len().saturating_sub(WORKLOAD_REVISION_RETENTION);
    if excess == 0 {
        return Ok(Vec::new());
    }
    let named = IntentKey::for_workload_revision(workload_id, &head.revision);
    let mut protected = vec![IntentKey::for_workload_revision(workload_id, &head.revision)];
    if let Some((_key, value)) = rows.iter().find(|(key, _)| key.as_ref() == named.as_bytes())
        && let WorkloadRevisionBody::DeletionRequested { declared, .. } = decode_revision(value)?.1
    {
        protected.push(IntentKey::for_workload_revision(workload_id, &declared));
    }
    let mut candidates: Vec<(u64, Bytes)> = Vec::with_capacity(rows.len());
    for (key, value) in rows {
        if protected.iter().any(|kept| kept.as_bytes() == key.as_ref()) {
            continue;
        }
        candidates.push((decode_revision(&value)?.0, key));
    }
    candidates.sort_by_key(|(generation, _key)| *generation);
    Ok(candidates.into_iter().take(excess).map(|(_generation, key)| key).collect())
}

fn decode_revision(
    bytes: &[u8],
) -> Result<(u64, WorkloadRevisionBody), CompleteWorkloadDeletionError> {
    let revision = rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(bytes)
        .map_err(CompleteWorkloadDeletionError::Archive)?
        .into_latest()?;
    Ok((revision.generation, revision.body))
}
