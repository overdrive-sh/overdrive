//! The five stop-intent ports over the real intent store (ADR-0440, ADR-0446; feature-delta
//! sections 3.4d, 3.4g and 3.7.1): `record`, `commit`, `withdraw`, `standing` and `clear` of the one
//! concrete adapter, `PersistentStopIntents`, each against the contract of the port table.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's intent key (absent, `Recorded`,
//! `Committed`) and the fact each operation returns. Owner path: the adapter's own trait methods over
//! a real redb `LocalIntentStore` (the intent store has no `Sim*` adapter); faults enter at the
//! driven port (`AllocatorFaultStore`: a failing stop-intent write, competing writes between a
//! transaction's read and its commit). The oracle is the returned fact and the bytes at the key,
//! decoded through the envelope codec. Tier 2 (real redb), example-only (Mandate 9, layer 3).
//!
//! Every scenario is PENDING: the scaffold's operations read and write nothing, so each fails at the
//! assertion that names the missing behaviour and carries `#[should_panic(expected = ...)]` with that
//! text. The DELIVER step that implements the adapter removes the markers.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use overdrive_control_plane::stop_intents::PersistentStopIntents;
use overdrive_core::aggregate::IntentKey;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::stop_intent::{
    FailureDecider, IntendedEnd, IntentState, ProbeKill, StopDecider, StopIntentClear,
    StopIntentCommit, StopIntentError, StopIntentRecord, StopIntentV1, StopIntentView,
    StopIntentWithdraw, WithdrawOutcome, WithdrawRefusal,
};
use overdrive_core::transition_reason::{FailureReason, StopReason, StoppedBy, TerminalCondition};
use overdrive_core::wall_clock::UnixInstant;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::placement;
use tempfile::TempDir;

use super::super::workload_deletion::support::AllocatorFaultStore;

placement!(host_pure);

fn workload() -> WorkloadId {
    "payments".parse().expect("workload id")
}

fn alloc() -> AllocationId {
    AllocationId::new("alloc-00000001").expect("alloc id")
}

const fn at(secs: u64) -> UnixInstant {
    UnixInstant::from_unix_duration(Duration::from_secs(secs))
}

fn key() -> Bytes {
    Bytes::copy_from_slice(IntentKey::for_workload_stopping(&workload(), &alloc()).as_bytes())
}

fn probe_end(kill: ProbeKill) -> IntendedEnd {
    let by = kill.stopped_by();
    IntendedEnd::Stopped {
        reason: StopReason::Stopped { by },
        terminal: Some(TerminalCondition::Stopped { by }),
        decider: kill.into(),
    }
}

const fn operator_end() -> IntendedEnd {
    IntendedEnd::Stopped {
        reason: StopReason::Stopped { by: StoppedBy::Reconciler },
        terminal: Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        decider: StopDecider::Operator,
    }
}

const fn system_end() -> IntendedEnd {
    IntendedEnd::Stopped {
        reason: StopReason::Stopped { by: StoppedBy::Reconciler },
        terminal: Some(TerminalCondition::Stopped { by: StoppedBy::SystemGc }),
        decider: StopDecider::System,
    }
}

fn fail_closed_end() -> IntendedEnd {
    IntendedEnd::Failed {
        reason: FailureReason::MtlsInterceptInstallFailed {
            stage: "install".to_owned(),
            detail: "identity".to_owned(),
        },
        detail: Some("stage=install class=identity".to_owned()),
        decider: FailureDecider::FailClosed,
    }
}

/// One adapter over a real store, and the store the test reads the key from.
struct Rig {
    _dir: TempDir,
    store: Arc<AllocatorFaultStore>,
    ports: PersistentStopIntents,
}

impl Rig {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let inner: Arc<dyn IntentStore> =
            Arc::new(LocalIntentStore::open(dir.path().join("intent.redb")).expect("open"));
        let store = Arc::new(AllocatorFaultStore::over(inner));
        let ports = PersistentStopIntents::new(Arc::clone(&store) as Arc<dyn IntentStore>);
        Self { _dir: dir, store, ports }
    }

    /// The value standing at the intent key, decoded through the envelope codec.
    async fn stored(&self) -> Option<StopIntentV1> {
        let bytes = self.store.get(&key()).await.expect("read");
        bytes.map(|bytes| StopIntentV1::from_store_bytes(&bytes).expect("a decodable intent"))
    }

    async fn raw(&self) -> Option<Bytes> {
        self.store.get(&key()).await.expect("read")
    }
}

/// Given no intent stands
/// When a liveness probe records its kill
/// Then a `Recorded` intent of the probe's end stands, stamped with the instant, and is returned.
#[tokio::test]
#[should_panic(expected = "record wrote no key")]
async fn a_probe_kill_records_a_recorded_intent_stamped_with_the_instant() {
    let rig = Rig::new();

    let fact =
        rig.ports.record(&workload(), &alloc(), ProbeKill::Liveness, at(10)).await.expect("record");

    assert_eq!(fact.state, IntentState::Recorded, "a probe's record is revocable");
    assert_eq!(fact.recorded_at, at(10));
    assert_eq!(fact.end, probe_end(ProbeKill::Liveness));
    assert_eq!(rig.stored().await, Some(fact), "record wrote no key");
}

/// Given a `Recorded` liveness intent stands
/// When a startup probe records its kill
/// Then the earlier intent is returned and the key is unchanged: the second decider's cause is dropped.
#[tokio::test]
#[should_panic(expected = "the standing intent was not returned")]
async fn a_second_record_returns_the_standing_intent_and_writes_nothing() {
    let rig = Rig::new();
    let first =
        rig.ports.record(&workload(), &alloc(), ProbeKill::Liveness, at(10)).await.expect("first");
    let before = rig.raw().await;

    let second =
        rig.ports.record(&workload(), &alloc(), ProbeKill::Startup, at(20)).await.expect("second");

    assert_eq!(second, first, "the standing intent was not returned");
    assert_eq!(rig.raw().await, before, "a second record rewrote the key");
    assert!(before.is_some(), "the first record wrote no key");
}

/// Given no intent stands
/// When a destroyer commits its end
/// Then a `Committed` intent stands with `recorded_at` the instant, and is returned.
#[tokio::test]
#[should_panic(expected = "commit wrote no key")]
async fn a_commit_over_no_intent_inserts_a_committed_intent() {
    let rig = Rig::new();

    let fact =
        rig.ports.commit(&workload(), &alloc(), operator_end(), at(10)).await.expect("commit");

    assert_eq!(fact.state, IntentState::Committed);
    assert_eq!(fact.recorded_at, at(10));
    assert_eq!(fact.end, operator_end());
    assert_eq!(rig.stored().await, Some(fact), "commit wrote no key");
}

/// Given a `Recorded` probe intent stands
/// When a destroyer of another cause commits
/// Then its own end supersedes the probe's: `Committed`, `recorded_at` the commit's instant.
#[tokio::test]
#[should_panic(expected = "the probe intent was not superseded")]
async fn a_commit_of_another_cause_supersedes_a_recorded_probe_intent() {
    let rig = Rig::new();
    rig.ports.record(&workload(), &alloc(), ProbeKill::Liveness, at(10)).await.expect("record");

    let fact = rig.ports.commit(&workload(), &alloc(), system_end(), at(20)).await.expect("commit");

    assert_eq!(fact.end, system_end(), "the probe intent was not superseded");
    assert_eq!(fact.state, IntentState::Committed);
    assert_eq!(fact.recorded_at, at(20), "a supersession restamps the intent");
    assert_eq!(rig.stored().await, Some(fact), "the probe intent was not superseded");
}

/// Given a `Recorded` liveness intent stands
/// When the probe commits its own kill
/// Then the value read is written `Committed`, keeping its first instant.
#[tokio::test]
#[should_panic(expected = "a probe's own commit keeps its first instant")]
async fn a_probes_own_commit_commits_the_recorded_value() {
    let rig = Rig::new();
    let recorded =
        rig.ports.record(&workload(), &alloc(), ProbeKill::Liveness, at(10)).await.expect("record");

    let fact = rig
        .ports
        .commit(&workload(), &alloc(), probe_end(ProbeKill::Liveness), at(20))
        .await
        .expect("commit");

    assert_eq!(
        fact.state,
        IntentState::Committed,
        "the probe's own commit did not commit the recorded value"
    );
    assert_eq!(fact.recorded_at, at(10), "a probe's own commit keeps its first instant");
    assert_eq!(fact.end, recorded.end);
    assert_eq!(rig.stored().await, Some(fact));
}

/// Given a `Committed` intent stands
/// When another destroyer commits a different end
/// Then the standing intent is returned and the key is not rewritten: the first committed wins.
#[tokio::test]
#[should_panic(expected = "the first committed intent was not returned")]
async fn the_first_committed_intent_wins() {
    let rig = Rig::new();
    let first =
        rig.ports.commit(&workload(), &alloc(), operator_end(), at(10)).await.expect("first");
    let before = rig.raw().await;

    let second =
        rig.ports.commit(&workload(), &alloc(), system_end(), at(20)).await.expect("second");

    assert_eq!(second, first, "the first committed intent was not returned");
    assert_eq!(rig.raw().await, before, "a second commit rewrote a committed intent");
    assert!(before.is_some(), "the first commit wrote no key");
}

/// Given a `Committed` intent of any class of end (a stop, a launch ended by a stop, a fail-closed
/// failure)
/// When the intent is read through `standing`
/// Then the fact round trips through the store with its decider.
#[tokio::test]
#[should_panic(expected = "standing did not read the committed intent")]
async fn standing_reads_back_every_class_of_end_with_its_decider() {
    for end in [operator_end(), system_end(), fail_closed_end()] {
        let rig = Rig::new();
        let committed = rig.ports.commit(&workload(), &alloc(), end, at(10)).await.expect("commit");

        let read = rig.ports.standing(&workload(), &alloc()).await.expect("standing");

        assert_eq!(read, Some(committed), "standing did not read the committed intent");
    }
}

/// Given no intent stands
/// When `standing` reads it
/// Then the answer is `None`, and no write happened. GUARD: holds for the inert adapter too.
#[tokio::test]
async fn standing_over_no_intent_is_none_and_writes_nothing() {
    let rig = Rig::new();

    let read = rig.ports.standing(&workload(), &alloc()).await.expect("standing");

    assert_eq!(read, None);
    assert_eq!(rig.raw().await, None, "a read wrote a key");
}

/// Given an undecodable value at the key (storage corruption, its only producer)
/// When `standing` and `record` read it
/// Then each answers `Err(Envelope)` and the value is never replaced or deleted.
#[tokio::test]
#[should_panic(expected = "an undecodable intent was not reported as an envelope error")]
async fn an_undecodable_standing_value_is_an_envelope_error_and_is_never_replaced() {
    let rig = Rig::new();
    rig.store.put(&key(), b"not an envelope").await.expect("seed the corruption");

    let read = rig.ports.standing(&workload(), &alloc()).await;
    let recorded = rig.ports.record(&workload(), &alloc(), ProbeKill::Liveness, at(10)).await;

    assert!(
        matches!(read, Err(StopIntentError::Envelope { .. })),
        "an undecodable intent was not reported as an envelope error by standing: {read:?}"
    );
    assert!(
        matches!(recorded, Err(StopIntentError::Envelope { .. })),
        "an undecodable intent was not reported as an envelope error by record: {recorded:?}"
    );
    assert_eq!(rig.raw().await.as_deref(), Some(&b"not an envelope"[..]), "the value was replaced");
}

/// Given a `Recorded` liveness intent
/// When the liveness probe withdraws it
/// Then the key is deleted and the outcome is `Withdrawn`.
#[tokio::test]
#[should_panic(expected = "the recorded probe intent was not withdrawn")]
async fn a_probe_withdraws_its_own_recorded_intent() {
    let rig = Rig::new();
    rig.ports.record(&workload(), &alloc(), ProbeKill::Liveness, at(10)).await.expect("record");

    let outcome =
        rig.ports.withdraw(&workload(), &alloc(), ProbeKill::Liveness).await.expect("withdraw");

    assert_eq!(outcome, WithdrawOutcome::Withdrawn, "the recorded probe intent was not withdrawn");
    assert_eq!(rig.raw().await, None, "the withdrawn intent's key still stands");
}

/// Given an intent that is not the probe's own `Recorded` one
/// When the probe withdraws
/// Then nothing is deleted and the refusal names why: `Committed`, `OtherCause`, `Absent`.
#[tokio::test]
#[should_panic(expected = "a withdrawal that must refuse deleted or misnamed")]
async fn a_withdrawal_over_anything_but_its_own_recorded_intent_deletes_nothing_and_names_why() {
    // Absent.
    let rig = Rig::new();
    let absent =
        rig.ports.withdraw(&workload(), &alloc(), ProbeKill::Liveness).await.expect("withdraw");
    assert_eq!(
        absent,
        WithdrawOutcome::NotWithdrawn(WithdrawRefusal::Absent),
        "a withdrawal that must refuse deleted or misnamed (absent)"
    );

    // Committed.
    let rig = Rig::new();
    rig.ports
        .commit(&workload(), &alloc(), probe_end(ProbeKill::Liveness), at(10))
        .await
        .expect("commit");
    let committed =
        rig.ports.withdraw(&workload(), &alloc(), ProbeKill::Liveness).await.expect("withdraw");
    assert_eq!(
        committed,
        WithdrawOutcome::NotWithdrawn(WithdrawRefusal::Committed),
        "a withdrawal that must refuse deleted or misnamed (committed)"
    );
    assert!(rig.raw().await.is_some(), "a committed intent was withdrawn");

    // Another probe's cause.
    let rig = Rig::new();
    rig.ports.record(&workload(), &alloc(), ProbeKill::Startup, at(10)).await.expect("record");
    let other =
        rig.ports.withdraw(&workload(), &alloc(), ProbeKill::Liveness).await.expect("withdraw");
    assert_eq!(
        other,
        WithdrawOutcome::NotWithdrawn(WithdrawRefusal::OtherCause),
        "a withdrawal that must refuse deleted or misnamed (other cause)"
    );
    assert!(rig.raw().await.is_some(), "another cause's intent was withdrawn");
}

/// Given an intent in any state, or none
/// When it is cleared, twice
/// Then the key is gone after the first and the second is `Ok`.
#[tokio::test]
#[should_panic(expected = "a clear left the key standing")]
async fn a_clear_deletes_the_key_in_any_state_and_is_idempotent() {
    for state in [IntentState::Recorded, IntentState::Committed] {
        let rig = Rig::new();
        // The key is seeded as an earlier process left it (the producer is the destroyer's write).
        let fact =
            StopIntentV1 { allocation: alloc(), recorded_at: at(10), end: operator_end(), state };
        rig.store.put(&key(), &fact.archive_for_store().expect("archives")).await.expect("seed");

        rig.ports.clear(&workload(), &alloc()).await.expect("first clear");
        rig.ports.clear(&workload(), &alloc()).await.expect("a clear of an absent key is Ok");

        assert_eq!(rig.raw().await, None, "a clear left the key standing (state {state:?})");
    }
}

/// Given the intent store refuses stop-intent writes
/// When a destroyer commits and a probe records
/// Then each answers `Err(Store)` and no key is written.
#[tokio::test]
#[should_panic(expected = "a failing store write was not reported as a store error")]
async fn a_failing_store_write_is_a_store_error_and_writes_nothing() {
    let rig = Rig::new();
    rig.store.fail_stop_intent_writes(true);

    let committed = rig.ports.commit(&workload(), &alloc(), operator_end(), at(10)).await;
    let recorded = rig.ports.record(&workload(), &alloc(), ProbeKill::Liveness, at(10)).await;

    assert!(
        matches!(committed, Err(StopIntentError::Store { .. })),
        "a failing store write was not reported as a store error by commit: {committed:?}"
    );
    assert!(
        matches!(recorded, Err(StopIntentError::Store { .. })),
        "a failing store write was not reported as a store error by record: {recorded:?}"
    );
    assert_eq!(rig.raw().await, None);
}

/// Given a `Recorded` probe intent and a second writer that rewrites it before each of the
/// supersession's two transactions
/// When another destroyer commits
/// Then the second lost race is `Err(Store)` and the second writer's value stands.
#[tokio::test]
#[should_panic(expected = "the second lost race was not a store error")]
async fn a_second_lost_race_is_a_store_error() {
    let rig = Rig::new();
    let recorded =
        rig.ports.record(&workload(), &alloc(), ProbeKill::Liveness, at(10)).await.expect("record");
    let rewrite = |secs: u64| {
        let bytes = StopIntentV1 { recorded_at: at(secs), ..recorded.clone() }
            .archive_for_store()
            .expect("archives")
            .to_vec();
        (key().to_vec(), bytes)
    };
    rig.store.arm_competing_writes(vec![rewrite(11), rewrite(12)]);

    let outcome = rig.ports.commit(&workload(), &alloc(), system_end(), at(20)).await;

    assert!(
        matches!(outcome, Err(StopIntentError::Store { .. })),
        "the second lost race was not a store error: {outcome:?}"
    );
    assert_eq!(
        rig.store.competing_writes_landed(),
        2,
        "the second writer did not race both transactions"
    );
}
