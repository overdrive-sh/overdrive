//! Contract tests for the workload revision-lineage types (feature
//! `workload-deletion`; ADR-0381, ADR-0384; feature-delta § "Lineage types").
//!
//! Driving ports: the public constructors and methods the feature-delta pins —
//! `IntentKey::{for_workload_head, for_workload_revision,
//! workload_revision_prefix, is_lineage_key}`, `AllocationId::attempt_index`,
//! `AllocFloor::{ZERO, owns, raised_above}`, `LifecyclePhase::as_str`, and the
//! head / revision envelopes through `VersionedEnvelope` and rkyv.
//!
//! The behaviour-bearing pinned functions are RED scaffolds today. A test that
//! needs one catches the scaffold's unwind and re-panics with its own contract
//! message, so its `#[should_panic(expected = ...)]` names the property that
//! fails, never the scaffold's text. Tests over the real data types are plain
//! guards.
//!
//! Strategies live in this file: the repository has no shared `Arbitrary`
//! convention for core types, and these types are only generated here.

#![allow(
    clippy::doc_markdown,
    clippy::redundant_clone,
    reason = "DISTILL test support: fixtures assert their preconditions and docs quote key shapes"
)]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::str::FromStr;
use std::time::Duration;

use bytes::Bytes;
use overdrive_core::aggregate::lineage::{
    DeletionActor, DeletionRequest, LifecyclePhase, WorkloadHeadEnvelope, WorkloadHeadV1,
    WorkloadRevisionBody, WorkloadRevisionEnvelope, WorkloadRevisionV1, in_scope_alloc_rows,
};
use overdrive_core::aggregate::{AllocFloor, IntentKey, WorkloadKind};
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::id::{AllocationId, ContentHash, NodeId, WorkloadId};
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, LogicalTimestamp};
use overdrive_core::wall_clock::UnixInstant;
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;

/// Default case count; failure persistence is off so a pending (RED) test never
/// writes a regression file.
fn config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        ..ProptestConfig::default()
    }
}

/// Run `f`; if a not-yet-implemented pinned function unwinds, fail with the
/// contract `property` instead of the scaffold's own text.
fn red<T>(property: &str, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| panic!("{property}"))
}

// ---------------------------------------------------------------------------
// Strategies
// ---------------------------------------------------------------------------

fn arb_label() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9]{0,12}(-[a-z0-9]{1,8}){0,2}"
}

fn arb_workload() -> impl Strategy<Value = WorkloadId> {
    arb_label().prop_map(|s| WorkloadId::new(&s).expect("generated workload id is valid"))
}

fn arb_hash() -> impl Strategy<Value = ContentHash> {
    any::<[u8; 32]>().prop_map(ContentHash::from_bytes)
}

fn arb_instant() -> impl Strategy<Value = UnixInstant> {
    (0u64..4_000_000_000, 0u32..1_000_000_000)
        .prop_map(|(secs, nanos)| UnixInstant::from_unix_duration(Duration::new(secs, nanos)))
}

fn floor_of(n: u32) -> AllocFloor {
    AllocFloor::from_str(&n.to_string()).expect("a base-10 u32 is a valid floor")
}

fn arb_floor() -> impl Strategy<Value = AllocFloor> {
    any::<u32>().prop_map(floor_of)
}

fn arb_phase() -> impl Strategy<Value = LifecyclePhase> {
    prop_oneof![
        Just(LifecyclePhase::Declared),
        Just(LifecyclePhase::Deleting),
        arb_instant().prop_map(|deleted_at| LifecyclePhase::Deleted { deleted_at }),
    ]
}

fn arb_head() -> impl Strategy<Value = WorkloadHeadV1> {
    (any::<u64>(), arb_hash(), arb_phase(), arb_floor()).prop_map(
        |(generation, revision, phase, alloc_floor)| WorkloadHeadV1 {
            generation,
            revision,
            phase,
            alloc_floor,
        },
    )
}

fn arb_body() -> impl Strategy<Value = WorkloadRevisionBody> {
    prop_oneof![
        prop::collection::vec(any::<u8>(), 0..96)
            .prop_map(|intent| WorkloadRevisionBody::Declared { intent: Bytes::from(intent) }),
        (arb_hash(), arb_instant(), any::<bool>()).prop_map(|(declared, requested_at, volumes)| {
            WorkloadRevisionBody::DeletionRequested {
                declared,
                request: DeletionRequest {
                    actor: DeletionActor::Unattributed,
                    requested_at,
                    volumes,
                },
            }
        }),
    ]
}

fn arb_revision() -> impl Strategy<Value = WorkloadRevisionV1> {
    (any::<u64>(), arb_body())
        .prop_map(|(generation, body)| WorkloadRevisionV1 { generation, body })
}

fn alloc(workload: &WorkloadId, attempt: u32) -> AllocationId {
    AllocationId::new(&format!("alloc-{}-{attempt}", workload.as_str()))
        .expect("a minted allocation id is valid")
}

// ---------------------------------------------------------------------------
// Envelope roundtrip (GUARD: the types are real)
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN any head payload
    /// WHEN it is wrapped in `WorkloadHeadEnvelope`, archived and read back
    /// THEN `into_latest` returns the same payload.
    #[test]
    fn head_envelope_roundtrips_through_rkyv(head in arb_head()) {
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&WorkloadHeadEnvelope::latest(head.clone()))
            .expect("archive head");
        let decoded = rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
            .expect("decode head");
        prop_assert_eq!(decoded.into_latest().expect("project head"), head);
    }

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN any revision payload (Declared or DeletionRequested)
    /// WHEN it is wrapped in `WorkloadRevisionEnvelope`, archived and read back
    /// THEN `into_latest` returns the same payload.
    #[test]
    fn revision_envelope_roundtrips_through_rkyv(revision in arb_revision()) {
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(
            &WorkloadRevisionEnvelope::latest(revision.clone()),
        )
        .expect("archive revision");
        let decoded = rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(&bytes)
            .expect("decode revision");
        prop_assert_eq!(decoded.into_latest().expect("project revision"), revision);
    }
}

// ---------------------------------------------------------------------------
// AllocFloor — RED until `owns` / `raised_above` land
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN a floor and a minted allocation id `alloc-<workload>-<N>`
    /// WHEN ownership is asked
    /// THEN the floor owns the id exactly when `N` is at or above the floor.
    #[test]
    #[should_panic(expected = "AllocFloor::owns must hold exactly for attempt indexes at or above the floor")]
    fn a_floor_owns_exactly_the_allocations_at_or_above_it(
        workload in arb_workload(),
        floor in 0u32..1_000,
        attempt in 0u32..2_000,
    ) {
        let owned = red(
            "AllocFloor::owns must hold exactly for attempt indexes at or above the floor",
            || floor_of(floor).owns(&alloc(&workload, attempt)),
        );
        prop_assert_eq!(
            owned,
            attempt >= floor,
            "AllocFloor::owns must hold exactly for attempt indexes at or above the floor"
        );
    }

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN the zero floor of a workload that never completed a deletion
    /// WHEN ownership of any minted allocation id is asked
    /// THEN every id is owned.
    #[test]
    #[should_panic(expected = "the zero floor must own every minted allocation")]
    fn the_zero_floor_owns_every_minted_allocation(
        workload in arb_workload(),
        attempt in any::<u32>(),
    ) {
        let owned = red(
            "the zero floor must own every minted allocation",
            || AllocFloor::ZERO.owns(&alloc(&workload, attempt)),
        );
        prop_assert!(owned, "the zero floor must own every minted allocation");
    }

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN a floor and the allocation rows of a deleted incarnation
    /// WHEN the floor is raised above those rows
    /// THEN the raised floor owns none of them, never lowers the floor, and
    ///      still owns the first allocation the minting rule issues above the
    ///      rows (`greatest + 1`), so the next incarnation's first allocation
    ///      is its own.
    #[test]
    #[should_panic(expected = "raised_above must put the floor above every given row")]
    fn raising_a_floor_puts_it_above_every_row_without_lowering_it(
        workload in arb_workload(),
        floor in 0u32..50,
        attempts in prop::collection::vec(0u32..100, 1..8),
    ) {
        let rows: Vec<AllocationId> = attempts.iter().map(|a| alloc(&workload, *a)).collect();
        let raised = red(
            "raised_above must put the floor above every given row",
            || floor_of(floor).raised_above(rows.iter()),
        );
        for row in &rows {
            let owned = red("raised_above must put the floor above every given row", || raised.owns(row));
            prop_assert!(!owned, "raised_above must put the floor above every given row");
        }
        prop_assert!(raised >= floor_of(floor), "raised_above must never lower a floor");

        let greatest = attempts.iter().copied().max().unwrap_or(0);
        if floor <= greatest + 1 {
            let owned = red(
                "raised_above must not skip past the first index above the rows",
                || raised.owns(&alloc(&workload, greatest + 1)),
            );
            prop_assert!(owned, "raised_above must not skip past the first index above the rows");
        }
    }

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN a floor and rows
    /// WHEN the floor is raised above the same rows twice
    /// THEN the second raise changes nothing (idempotent), and raising above
    ///      no rows leaves the floor as it was.
    #[test]
    #[should_panic(expected = "raised_above must be idempotent for the same rows")]
    fn raising_a_floor_twice_over_the_same_rows_changes_nothing(
        workload in arb_workload(),
        floor in 0u32..50,
        attempts in prop::collection::vec(0u32..100, 0..8),
    ) {
        let rows: Vec<AllocationId> = attempts.iter().map(|a| alloc(&workload, *a)).collect();
        let once = red(
            "raised_above must be idempotent for the same rows",
            || floor_of(floor).raised_above(rows.iter()),
        );
        let twice = red(
            "raised_above must be idempotent for the same rows",
            || once.raised_above(rows.iter()),
        );
        prop_assert_eq!(once, twice, "raised_above must be idempotent for the same rows");
        if rows.is_empty() {
            prop_assert_eq!(once, floor_of(floor), "raised_above no rows must leave the floor unchanged");
        }
    }
}

// ---------------------------------------------------------------------------
// AllocationId::attempt_index — RED until it lands
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN a minted allocation id `alloc-<workload>-<N>` for any workload id
    ///       (hyphens and digits included) and any `N`
    /// WHEN the attempt index is read
    /// THEN it is `Some(N)`.
    #[test]
    #[should_panic(expected = "attempt_index must read the numeric suffix of a minted allocation id")]
    fn attempt_index_reads_the_numeric_suffix_of_a_minted_id(
        workload in arb_workload(),
        attempt in any::<u32>(),
    ) {
        let id = alloc(&workload, attempt);
        let index = red(
            "attempt_index must read the numeric suffix of a minted allocation id",
            || id.attempt_index(),
        );
        prop_assert_eq!(
            index,
            Some(attempt),
            "attempt_index must read the numeric suffix of a minted allocation id"
        );
    }
}

/// CONTRACT_SHAPE: pure-function.
///
/// GIVEN allocation ids whose last segment is not a base-10 `u32`
/// WHEN the attempt index is read
/// THEN it is `None`, not a guess.
#[test]
#[should_panic(expected = "an id without a numeric attempt suffix must have no attempt index")]
fn attempt_index_is_none_without_a_numeric_suffix() {
    for raw in ["alloc-payments-abc", "alloc-payments-4294967296", "alloc-payments-"] {
        let Ok(id) = AllocationId::new(raw) else { continue };
        let index =
            red("an id without a numeric attempt suffix must have no attempt index", || {
                id.attempt_index()
            });
        assert_eq!(
            index, None,
            "an id without a numeric attempt suffix must have no attempt index ({raw})"
        );
    }
}

// ---------------------------------------------------------------------------
// IntentKey lineage keys
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN any workload id
    /// WHEN its head key is derived
    /// THEN it is `workloads/<id>/current`.
    #[test]
    #[should_panic(expected = "the head key must be workloads/<id>/current")]
    fn the_head_key_is_the_workload_key_plus_current(id in arb_workload()) {
        let key = red("the head key must be workloads/<id>/current", || IntentKey::for_workload_head(&id));
        prop_assert_eq!(
            key.as_str(),
            format!("workloads/{}/current", id.as_str()),
            "the head key must be workloads/<id>/current"
        );
    }

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN any workload id and revision hash
    /// WHEN the revision key and the revision scan prefix are derived
    /// THEN the key is `workloads/<id>/revisions/<lowercase hex>`, the prefix
    ///      is `workloads/<id>/revisions/` and is a prefix of the key, and one
    ///      workload's prefix is never a prefix of another workload's key.
    #[test]
    #[should_panic(expected = "the revision key must be workloads/<id>/revisions/<lowercase hex>")]
    fn revision_keys_live_under_their_workloads_revision_prefix(
        id in arb_workload(),
        other in arb_workload(),
        hash in arb_hash(),
    ) {
        let key = red(
            "the revision key must be workloads/<id>/revisions/<lowercase hex>",
            || IntentKey::for_workload_revision(&id, &hash),
        );
        let hex = hash.to_string();
        prop_assert_eq!(
            key.as_str(),
            format!("workloads/{}/revisions/{hex}", id.as_str()),
            "the revision key must be workloads/<id>/revisions/<lowercase hex>"
        );
        prop_assert!(
            hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "the revision key must be workloads/<id>/revisions/<lowercase hex>"
        );

        let prefix = red(
            "the revision prefix must be workloads/<id>/revisions/",
            || IntentKey::workload_revision_prefix(&id),
        );
        prop_assert_eq!(
            prefix.as_str(),
            format!("workloads/{}/revisions/", id.as_str()),
            "the revision prefix must be workloads/<id>/revisions/"
        );
        prop_assert!(
            key.as_bytes().starts_with(prefix.as_bytes()),
            "the revision prefix must be a prefix of every revision key of the workload"
        );

        if other != id {
            let other_key = red(
                "the revision key must be workloads/<id>/revisions/<lowercase hex>",
                || IntentKey::for_workload_revision(&other, &hash),
            );
            prop_assert!(
                !other_key.as_bytes().starts_with(prefix.as_bytes()),
                "one workload's revision prefix must never cover another workload's revision key"
            );
        }
    }

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN any workload id and revision hash
    /// WHEN the head and revision keys are classified
    /// THEN both are lineage keys and neither is a canonical workload record
    ///      (so every existing scan skips them); the body, `/stop`, `/kind`
    ///      and `/generation` keys are not lineage keys, and the body alone is
    ///      canonical.
    #[test]
    #[should_panic(expected = "head and revision keys must be lineage keys and invisible to the canonical-record scan")]
    fn lineage_keys_are_classified_structurally(id in arb_workload(), hash in arb_hash()) {
        let property =
            "head and revision keys must be lineage keys and invisible to the canonical-record scan";
        let head = red(property, || IntentKey::for_workload_head(&id));
        let revision = red(property, || IntentKey::for_workload_revision(&id, &hash));

        prop_assert!(red(property, || IntentKey::is_lineage_key(head.as_bytes())), "{}", property);
        prop_assert!(
            red(property, || IntentKey::is_lineage_key(revision.as_bytes())),
            "{}",
            property
        );
        prop_assert!(!IntentKey::is_canonical_workload_record(head.as_bytes()), "{}", property);
        prop_assert!(!IntentKey::is_canonical_workload_record(revision.as_bytes()), "{}", property);

        // Arbitrary siblings and foreign keys, as the completion scan holds them: raw bytes.
        let body = format!("workloads/{}", id.as_str());
        let empty_revision = format!("workloads/{}/revisions/", id.as_str());
        let future_sibling = format!("workloads/{}/some-future-sibling", id.as_str());
        let head_lookalike = format!("workloads/{}/current-not", id.as_str());
        for sibling in [
            IntentKey::for_workload(&id).as_bytes(),
            IntentKey::for_workload_stop(&id).as_bytes(),
            IntentKey::for_workload_kind(&id).as_bytes(),
            IntentKey::for_workload_generation(&id).as_bytes(),
            body.as_bytes(),
            empty_revision.as_bytes(),
            future_sibling.as_bytes(),
            head_lookalike.as_bytes(),
            b"nodes/n1/current".as_slice(),
            b"public-ingress/route-set".as_slice(),
        ] {
            prop_assert!(
                !red(property, || IntentKey::is_lineage_key(sibling)),
                "the body, every other sibling and any foreign key must not be a lineage key: {:?}",
                String::from_utf8_lossy(sibling)
            );
        }
        prop_assert!(IntentKey::is_canonical_workload_record(IntentKey::for_workload(&id).as_bytes()));
    }

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN the head and revision key shapes written as raw bytes
    /// WHEN the existing canonical-record classifier is asked
    /// THEN it rejects both, structurally (the suffix carries a `/`), with no
    ///      edit to the classifier; this is why the lineage rows are invisible
    ///      to every body scan.
    #[test]
    fn the_canonical_record_classifier_already_rejects_lineage_key_shapes(
        id in arb_workload(),
        hash in arb_hash(),
    ) {
        let head = format!("workloads/{}/current", id.as_str());
        let revision = format!("workloads/{}/revisions/{hash}", id.as_str());
        let body = format!("workloads/{}", id.as_str());
        prop_assert!(!IntentKey::is_canonical_workload_record(head.as_bytes()));
        prop_assert!(!IntentKey::is_canonical_workload_record(revision.as_bytes()));
        prop_assert!(IntentKey::is_canonical_workload_record(body.as_bytes()));
    }
}

// ---------------------------------------------------------------------------
// in_scope_alloc_rows — RED until the accessor lands (feature-delta
// § "Allocation-id scope for every reader"; approved 2026-12-07)
// ---------------------------------------------------------------------------

/// The three workloads the generated rows are drawn from, so a generated set
/// holds several rows of the asked workload and several of the others.
const SCOPE_WORKLOADS: [&str; 3] = ["alpha", "beta", "gamma"];

fn scope_workload(index: usize) -> WorkloadId {
    WorkloadId::new(SCOPE_WORKLOADS[index]).expect("a fixed workload id is valid")
}

/// A row of `workload` carrying `alloc_id`; every other field is inert.
fn scope_row(workload: &WorkloadId, alloc_id: AllocationId) -> AllocStatusRow {
    let node = NodeId::new("local").expect("a fixed node id is valid");
    AllocStatusRow {
        alloc_id,
        workload_id: workload.clone(),
        node_id: node.clone(),
        state: AllocState::Pending,
        updated_at: LogicalTimestamp { counter: 1, writer: node },
        reason: None,
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Job,
        listeners: Vec::new(),
        started_at: None,
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
    }
}

/// An allocation id with a parseable attempt index `0..12`, or one without any
/// (a non-numeric suffix, or a number beyond `u32`).
fn arb_scope_alloc_id(workload: &WorkloadId) -> impl Strategy<Value = AllocationId> + use<> {
    prop_oneof![
        8 => (0u32..12).prop_map({
            let workload = workload.clone();
            move |attempt| alloc(&workload, attempt)
        }),
        1 => Just(
            AllocationId::new(&format!("alloc-{}-abc", workload.as_str()))
                .expect("a non-numeric suffix is a valid allocation id"),
        ),
        1 => Just(
            AllocationId::new(&format!("alloc-{}-99999999999", workload.as_str()))
                .expect("an out-of-range suffix is a valid allocation id"),
        ),
    ]
}

fn arb_scope_rows() -> impl Strategy<Value = Vec<AllocStatusRow>> {
    prop::collection::vec(
        (0usize..SCOPE_WORKLOADS.len()).prop_flat_map(|w| {
            let workload = scope_workload(w);
            arb_scope_alloc_id(&workload).prop_map(move |id| scope_row(&workload, id))
        }),
        0..16,
    )
}

proptest! {
    #![proptest_config(config())]

    /// CONTRACT_SHAPE: pure-function.
    ///
    /// GIVEN any set of allocation rows (several workloads, attempt indexes
    ///       below and above the floor, ids with no parseable attempt index)
    ///       and any head whose floor is arbitrary
    /// WHEN the in-scope rows of one workload are asked
    /// THEN the result is exactly the input rows of that workload whose
    ///      allocation id the floor owns, in input order, each the very row
    ///      that was passed in (none added, cloned or reordered); a row with
    ///      no parseable attempt index is not in it; and filtering the
    ///      result again returns it unchanged.
    #[test]
    #[should_panic(
        expected = "in_scope_alloc_rows must return exactly the workload's rows the floor owns, in input order"
    )]
    fn in_scope_alloc_rows_returns_exactly_the_workloads_rows_the_floor_owns(
        rows in arb_scope_rows(),
        workload_index in 0usize..SCOPE_WORKLOADS.len(),
        floor in 0u32..14,
        head in arb_head(),
    ) {
        const CONTRACT: &str =
            "in_scope_alloc_rows must return exactly the workload's rows the floor owns, in input order";
        let workload = scope_workload(workload_index);
        let head = WorkloadHeadV1 { alloc_floor: floor_of(floor), ..head };

        let result = red(CONTRACT, || in_scope_alloc_rows(&head, &workload, rows.iter()));
        let expected: Vec<&AllocStatusRow> = red(CONTRACT, || {
            rows.iter()
                .filter(|r| r.workload_id == workload && head.alloc_floor.owns(&r.alloc_id))
                .collect()
        });

        prop_assert_eq!(result.len(), expected.len(), "{}", CONTRACT);
        for (got, want) in result.iter().zip(&expected) {
            prop_assert!(std::ptr::eq(*got, *want), "{}", CONTRACT);
        }

        for row in &result {
            prop_assert!(
                row.alloc_id.attempt_index().is_some(),
                "an allocation id without a parseable attempt index must be out of scope"
            );
        }

        let again = in_scope_alloc_rows(&head, &workload, result.iter().copied());
        prop_assert_eq!(again.len(), result.len(), "in_scope_alloc_rows must be idempotent");
        for (a, b) in again.iter().zip(&result) {
            prop_assert!(std::ptr::eq(*a, *b), "in_scope_alloc_rows must be idempotent");
        }
    }
}

// ---------------------------------------------------------------------------
// LifecyclePhase labels (GUARD)
// ---------------------------------------------------------------------------

/// CONTRACT_SHAPE: pure-function.
///
/// GIVEN the three lifecycle phases
/// WHEN their labels are read
/// THEN they are the stable, pairwise-distinct snake_case names an operator
///      sees, and `Deleted` carries no instant in its label.
#[test]
fn lifecycle_phase_labels_are_distinct_and_stable() {
    let at = UnixInstant::from_unix_duration(Duration::from_secs(1));
    let labels = [
        LifecyclePhase::Declared.as_str(),
        LifecyclePhase::Deleting.as_str(),
        LifecyclePhase::Deleted { deleted_at: at }.as_str(),
    ];
    assert_eq!(labels, ["declared", "deleting", "deleted"]);
    assert_eq!(
        LifecyclePhase::Deleted { deleted_at: at }.as_str(),
        LifecyclePhase::Deleted { deleted_at: UnixInstant::from_unix_duration(Duration::ZERO) }
            .as_str(),
        "the label of Deleted must not depend on when it completed"
    );
}
