//! Fixture that declares a workload the way production does.
//!
//! A declared workload is four rows, written in one guarded transaction by the
//! submit handler: the body (`workloads/<id>`), its kind
//! (`workloads/<id>/kind`), the `Declared` revision
//! (`workloads/<id>/revisions/<hash>`) and the head (`workloads/<id>/current`)
//! that names that revision. A body with no head is not a declared workload:
//! every reader that asks "was this id ever declared?" answers from the head.
//!
//! A test that seeds a workload below the submit handler (it holds an
//! `IntentStore`, not an `AppState`) calls [`declare_workload`] instead of
//! hand-writing the body key. A test that holds an `AppState` and has no reason
//! to avoid the handler's side effects calls the submit handler itself.
//!
//! The rows are built through the production codecs
//! ([`WorkloadIntent::archive_for_store`], [`WorkloadHeadEnvelope`],
//! [`WorkloadRevisionEnvelope`]); the head is generation `1`, `Declared`, with a
//! zero allocation floor — the first declaration of an id, exactly as the
//! submit handler writes it.

#![allow(clippy::expect_used, reason = "test fixtures assert their preconditions")]

use bytes::Bytes;

use crate::aggregate::lineage::{
    AllocFloor, LifecyclePhase, WorkloadHead, WorkloadHeadEnvelope, WorkloadRevision,
    WorkloadRevisionBody, WorkloadRevisionEnvelope,
};
use crate::aggregate::{IntentKey, WorkloadIntent, WorkloadKind};
use crate::codec::VersionedEnvelope;
use crate::id::{ContentHash, WorkloadId};
use crate::traits::intent_store::{IntentStore, TxnOp, TxnOutcome};

/// The id a workload intent declares itself under.
fn workload_id_of(intent: &WorkloadIntent) -> WorkloadId {
    match intent {
        WorkloadIntent::Job(job) => job.id.clone(),
        WorkloadIntent::Service(service) => service.id.clone(),
        WorkloadIntent::Schedule(schedule) => schedule.id.clone(),
    }
}

/// Declare `intent` in `store`: write its body, kind, first `Declared`
/// revision and head in one transaction guarded by "the id has no head yet",
/// and return the id.
///
/// Writes nothing else: no evaluation is enqueued, no VIP or frontend address
/// is assigned, no listener fact is recorded. A test that needs those goes
/// through the submit handler.
///
/// Declaring an id again with the identical spec writes nothing and returns the
/// id, as the submit handler answers `Unchanged`.
///
/// # Panics
///
/// When the id already has a head naming a different spec (a second spec for
/// the same id goes through the submit handler's conflict path), when the
/// intent does not archive, or when the store refuses the write.
pub async fn declare_workload<S>(store: &S, intent: &WorkloadIntent) -> WorkloadId
where
    S: IntentStore + ?Sized,
{
    let id = workload_id_of(intent);
    let kind = match intent {
        WorkloadIntent::Job(_) => WorkloadKind::Job,
        WorkloadIntent::Service(_) => WorkloadKind::Service,
        WorkloadIntent::Schedule(_) => WorkloadKind::Schedule,
    };
    let archived = intent.archive_for_store().expect("archive the workload intent");

    let revision = WorkloadRevision {
        generation: 1,
        body: WorkloadRevisionBody::Declared { intent: Bytes::copy_from_slice(archived.as_ref()) },
    };
    let revision_bytes =
        rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadRevisionEnvelope::latest(revision))
            .expect("archive the Declared revision");
    let revision_hash = ContentHash::of(revision_bytes.as_ref());
    let head = WorkloadHead {
        generation: 1,
        revision: revision_hash,
        phase: LifecyclePhase::Declared,
        alloc_floor: AllocFloor::ZERO,
    };
    let head_bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadHeadEnvelope::latest(head))
        .expect("archive the workload head");

    let head_key = IntentKey::for_workload_head(&id);
    let ops = vec![
        TxnOp::Require { key: Bytes::copy_from_slice(head_key.as_bytes()), expected: None },
        TxnOp::Put {
            key: Bytes::copy_from_slice(IntentKey::for_workload(&id).as_bytes()),
            value: Bytes::copy_from_slice(archived.as_ref()),
        },
        TxnOp::Put {
            key: Bytes::copy_from_slice(IntentKey::for_workload_kind(&id).as_bytes()),
            value: Bytes::copy_from_slice(&[kind.discriminator_byte()]),
        },
        TxnOp::Put {
            key: Bytes::copy_from_slice(
                IntentKey::for_workload_revision(&id, &revision_hash).as_bytes(),
            ),
            value: Bytes::copy_from_slice(revision_bytes.as_ref()),
        },
        TxnOp::Put {
            key: Bytes::copy_from_slice(head_key.as_bytes()),
            value: Bytes::copy_from_slice(head_bytes.as_ref()),
        },
    ];
    let committed = store.txn(ops).await.expect("commit the workload declaration");
    if !matches!(committed, TxnOutcome::Committed) {
        // The id already has a head. Declaring the identical spec again is the
        // submit handler's `Unchanged` answer and writes nothing; a different
        // spec is its conflict and a test never means it.
        let stored = store
            .get(IntentKey::for_workload(&id).as_bytes())
            .await
            .expect("read the declared body");
        assert!(
            stored.as_deref() == Some(archived.as_ref()),
            "workload {id} is already declared with a different spec",
        );
        let named = store
            .get(head_key.as_bytes())
            .await
            .expect("read the declared head")
            .expect("an id that refused the guarded declaration has a head");
        let named = rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&named)
            .expect("decode the declared head")
            .into_latest()
            .expect("project the declared head");
        assert!(
            named.revision == revision_hash,
            "workload {id} is already declared and its head does not name the Declared revision of this spec",
        );
    }
    id
}
