//! The revision rows of a workload through its lineage (create, delete,
//! completion): the head generation only moves forward, a row's key is the
//! content hash of its stored bytes, and the create and delete appends evict the
//! oldest generations and never a protected row. Completion appends no revision
//! row and removes none.
//!
//! Every test boots `run_server_with_obs_and_driver` over the host bundle with the
//! Sim adapters at the port boundary and drives the public API; revision rows and
//! heads are authored by production and read back through the node's stores.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use overdrive_core::aggregate::lineage::{
    LifecyclePhase, WORKLOAD_REVISION_RETENTION, WorkloadRevision, WorkloadRevisionBody,
    WorkloadRevisionEnvelope,
};
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::ContentHash;
use overdrive_testing::overdrive_test;
use proptest::prelude::*;
use proptest::test_runner::{FileFailurePersistence, RngAlgorithm, TestRng, TestRunner};
use tempfile::TempDir;

use super::support::{Node, assert_delete_accepted, job_spec, other_job_spec};

/// One operator or convergence step on a workload id.
#[derive(Debug, Clone, Copy)]
enum Step {
    DeclareFirstSpec,
    DeclareSecondSpec,
    Delete,
    Complete,
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(
        prop_oneof![
            Just(Step::DeclareFirstSpec),
            Just(Step::DeclareSecondSpec),
            Just(Step::Delete),
            Just(Step::Complete),
        ],
        1..10,
    )
}

async fn generation_of(node: &Node, id: &str) -> Option<u64> {
    node.head(id).await.map(|head| head.generation)
}

/// Apply one step and assert the generation relation it must satisfy.
async fn apply(node: &Node, id: &str, step: Step) -> Result<(), TestCaseError> {
    let before = generation_of(node, id).await;
    let phase = node.head(id).await.map(|head| head.phase);
    let mut changed = false;
    let mut unchanged = false;
    match step {
        Step::DeclareFirstSpec | Step::DeclareSecondSpec => {
            let spec = if matches!(step, Step::DeclareFirstSpec) {
                job_spec(id)
            } else {
                other_job_spec(id)
            };
            let reply = node.submit(spec).await;
            prop_assert!(reply.status < 500, "a declare never fails the server: {}", reply.raw);
            changed = reply.ok() && reply.text("outcome") == Some("inserted");
            unchanged = reply.ok() && reply.text("outcome") == Some("unchanged");
        }
        Step::Delete => {
            let reply = node.delete(id, false).await;
            prop_assert!(reply.status < 500, "a delete never fails the server: {}", reply.raw);
            changed = reply.ok() && reply.text("outcome") == Some("accepted");
        }
        Step::Complete => {
            if matches!(phase, Some(LifecyclePhase::Deleting)) {
                node.tick_until_deleted(id).await;
                changed = true;
            }
        }
    }
    let after = generation_of(node, id).await;
    prop_assert!(
        after >= before,
        "the head generation must never move backwards: {before:?} then {after:?} after {step:?}"
    );
    if changed {
        prop_assert!(
            after > before,
            "a state change must raise the head generation: {before:?} then {after:?} after {step:?}"
        );
    }
    if unchanged {
        prop_assert_eq!(after, before, "an identical redeploy changes nothing after {:?}", step);
    }
    Ok(())
}

async fn run_sequence(node: &Node, id: &str, sequence: Vec<Step>) -> Result<(), TestCaseError> {
    for step in sequence {
        apply(node, id, step).await?;
    }
    Ok(())
}

/// Outcome anchor: OUT-WD-REVISION-GENERATION
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a workload id and any sequence of declares (either spec, including an
///   identical redeploy and a redeclare after a delete), deletes and completions
/// When the sequence runs through the public API and the convergence ticks
/// Then the head generation never moves backwards, rises on every declare that
///      inserts, every delete that is accepted and every completion, and stays
///      put on an identical redeploy.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_head_generation_is_strictly_monotone_over_any_declare_delete_complete_sequence() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let case = AtomicUsize::new(0);
    let handle = tokio::runtime::Handle::current();
    let config = ProptestConfig {
        cases: 6,
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        ..ProptestConfig::default()
    };
    // A reproducible seed: `PROPTEST_RNG_SEED` replays a failure, else a fresh
    // one is drawn. Either way the seed is printed with a failure.
    let seed: u64 = std::env::var("PROPTEST_RNG_SEED")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs() ^ u64::from(elapsed.subsec_nanos()))
        });
    let mut seed_bytes = [0_u8; 32];
    seed_bytes[..8].copy_from_slice(&seed.to_le_bytes());
    let mut runner =
        TestRunner::new_with_rng(config, TestRng::from_seed(RngAlgorithm::ChaCha, &seed_bytes));
    let result = runner.run(&steps(), |sequence| {
        let id = format!("monotone-{}", case.fetch_add(1, Ordering::Relaxed));
        tokio::task::block_in_place(|| handle.block_on(run_sequence(&node, &id, sequence)))
    });
    node.shutdown().await;
    if let Err(failure) = result {
        panic!("{failure}\nreproduce with PROPTEST_RNG_SEED={seed}");
    }
}

/// Assert every revision row of `id` is keyed by the content hash of its stored bytes.
async fn assert_keys_are_content_hashes(node: &Node, id: &str, when: &str) {
    let rows: Vec<_> = node
        .workload_keys(id)
        .await
        .into_iter()
        .filter_map(|(suffix, bytes)| Some((suffix.strip_prefix("revisions/")?.to_owned(), bytes)))
        .collect();
    assert!(!rows.is_empty(), "{when}: the workload holds revision rows");
    for (key_hash, bytes) in &rows {
        assert_eq!(
            *key_hash,
            ContentHash::of(bytes).to_string(),
            "{when}: a revision row's key must equal the content hash of its stored bytes"
        );
        let revision = rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(bytes)
            .expect("the revision decodes through its envelope")
            .into_latest()
            .expect("the revision projects");
        let archived =
            rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadRevisionEnvelope::latest(revision))
                .expect("archive the revision");
        assert_eq!(
            archived.as_ref(),
            bytes.as_ref(),
            "{when}: the stored bytes are the archive of the revision, generation included"
        );
    }
    let head = node.head(id).await.expect("the head persists");
    let named = node
        .revisions(id)
        .await
        .into_iter()
        .find(|(hash, _)| *hash == head.revision.to_string())
        .unwrap_or_else(|| panic!("{when}: the head names a retained revision"));
    assert_eq!(
        named.1.generation, head.generation,
        "{when}: the revision the head names carries the head's generation"
    );
}

/// Outcome anchor: OUT-WD-REVISION-KEY
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a workload deployed, deleted, completed and deployed again with
///   identical bytes
/// When its revision rows are read after the create and after the delete
/// Then every row's key is the content hash of its stored archived bytes
///      (generation included), so the two `Declared` rows of identical intent
///      hold distinct keys.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revision_row_key_is_the_content_hash_of_its_stored_bytes_on_create_and_on_delete() {
    let test = "a_revision_row_key_is_the_content_hash_of_its_stored_bytes_on_create_and_on_delete";
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    node.deploy_running_job("keyed").await;
    assert_keys_are_content_hashes(&node, "keyed", "after the create").await;

    node.hold_allocation_stops();
    let accepted = node.delete("keyed", false).await;
    assert_delete_accepted(&accepted, test);
    assert_keys_are_content_hashes(&node, "keyed", "after the delete").await;

    node.release_allocation_stops();
    node.tick_until_deleted("keyed").await;
    node.deploy_running_job("keyed").await;
    assert_keys_are_content_hashes(&node, "keyed", "after the redeploy").await;
    let declared: Vec<String> = node
        .revisions("keyed")
        .await
        .into_iter()
        .filter(|(_, revision)| matches!(revision.body, WorkloadRevisionBody::Declared { .. }))
        .map(|(hash, _)| hash)
        .collect();
    assert_eq!(declared.len(), 2, "both declarations are retained");
    assert_ne!(declared[0], declared[1], "identical intent at two generations hashes apart");
    node.shutdown().await;
}

/// Assert the retained rows of `id` are the newest generations ever written
/// (`seen` accumulates every generation observed after an append) and that the
/// protected rows are among them.
async fn assert_only_the_oldest_are_evicted(
    node: &Node,
    id: &str,
    seen: &mut BTreeSet<u64>,
    when: &str,
) {
    let rows = node.revisions(id).await;
    seen.extend(rows.iter().map(|(_, revision)| revision.generation));
    let expected: Vec<u64> =
        seen.iter().rev().take(WORKLOAD_REVISION_RETENTION).rev().copied().collect();
    let retained: Vec<u64> = rows.iter().map(|(_, revision)| revision.generation).collect();
    assert_eq!(
        retained, expected,
        "{when}: eviction must remove the oldest generations and only them"
    );
    let head = node.head(id).await.expect("the head persists");
    let named = rows
        .iter()
        .find(|(hash, _)| *hash == head.revision.to_string())
        .unwrap_or_else(|| panic!("{when}: the row the head names must be retained"));
    if let WorkloadRevisionBody::DeletionRequested { declared, .. } = &named.1.body {
        assert!(
            rows.iter().any(|(hash, _)| *hash == declared.to_string()),
            "{when}: the Declared revision the delete withdraws must be retained"
        );
    }
}

/// Outcome anchor: OUT-WD-REVISION-RETENTION
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a workload id created and deleted through enough cycles to overflow the
///   retention bound, with each delete held `Deleting` before it completes
/// When a revision is appended by the create and by the delete of each cycle,
///      and the delete then completes
/// Then after every append the retained rows are exactly the newest
///      `WORKLOAD_REVISION_RETENTION` generations ever written, and the row the
///      head names and the `Declared` revision a delete withdraws are retained,
///  And the completion appends no revision row and removes none.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eviction_on_every_append_path_removes_the_oldest_generations_and_never_a_protected_row() {
    let test =
        "eviction_on_every_append_path_removes_the_oldest_generations_and_never_a_protected_row";
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot(&dir).await;
    let mut seen = BTreeSet::new();
    // Each cycle appends two rows: the bound is full after half the retention
    // in cycles, and two more cycles evict across both append paths.
    for _ in 0..WORKLOAD_REVISION_RETENTION / 2 + 2 {
        node.deploy_running_job("evicted").await;
        assert_only_the_oldest_are_evicted(&node, "evicted", &mut seen, "the create append").await;

        node.hold_allocation_stops();
        let accepted = node.delete("evicted", false).await;
        assert_delete_accepted(&accepted, test);
        assert_only_the_oldest_are_evicted(&node, "evicted", &mut seen, "the delete append").await;

        let before_completion = node.revisions("evicted").await;
        node.release_allocation_stops();
        node.tick_until_deleted("evicted").await;
        let after_completion = node.revisions("evicted").await;
        let keys = |rows: &[(String, WorkloadRevision)]| {
            rows.iter().map(|(hash, _)| hash.clone()).collect::<Vec<_>>()
        };
        assert_eq!(
            keys(&after_completion),
            keys(&before_completion),
            "the completion appends no revision row and removes none"
        );
    }
    node.shutdown().await;
}
