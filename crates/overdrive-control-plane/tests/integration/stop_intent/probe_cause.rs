//! A probe kill composed through a node: its intent is recorded, it is withdrawn while it is only
//! recorded and the verdict recovers, and it is final once it is committed (Gate G-8; D20;
//! feature-delta sections 3.4b and 3.4g; ADR-0446).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's intent key, its row, the
//! workload's allocation set, its restart budget and its `terminations` count; the oracle is the
//! intent store's key and value, the rows read through the store and the alloc-status handler's
//! JSON.
//!
//! The causes are driven, never seeded. The probe runner is the production `ProbeRunner` over the
//! node's `VmDriver` and `SimVmm`; its probes dial the guest through the guest-stream dial port, and
//! the test scripts that port (`probes_fail`, `probes_pass`), so every probe row, verdict and kill is
//! authored by production. The fault that makes a probe kill recorded and not committed enters at
//! the intent-store port (`fail_probe_commits`): a write that would leave a probe kill's intent
//! `Committed` fails, and nothing else does. No row, key, record or head is seeded.
//!
//! Every scenario is PENDING: nothing writes a stop intent at HEAD, so each fails at the assertion
//! that names the missing behaviour and carries `#[should_panic(expected = ...)]` with that text.
//! The body names no API that does not exist yet (the withdrawal is observed as the key leaving the
//! store and the row staying put, never as an action), so it compiles at HEAD.

use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState, StopDecider};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::super::restart_history::termination_count;
use super::{
    VERDICT_TICKS, boot_probed_service, holds_within, intent_within, row_state, stop_intents,
};

const ID: &str = "probed";

/// Given a running, stable Service whose liveness probe starts failing and whose probe commit
/// fails at the intent store
/// When the verdict has held past its threshold and then the probe recovers before any commit
/// lands
/// Then the recorded intent was withdrawn, the allocation is the one that ran, running, and nothing
/// was charged: no restart, no termination record, no new allocation.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a liveness verdict past its threshold recorded no stop intent")]
async fn a_probe_kill_that_is_only_recorded_is_withdrawn_when_the_probe_recovers() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = boot_probed_service(&dir, ID).await;
    let budget_before = node.restart_budget(ID).await;

    node.faults.fail_probe_commits(true);
    node.probes_fail();
    let recorded = intent_within(&node, ID, &alloc, VERDICT_TICKS)
        .await
        .expect("a liveness verdict past its threshold recorded no stop intent");
    assert_eq!(recorded.state, IntentState::Recorded, "a probe kill is recorded before it commits");
    assert!(
        matches!(
            recorded.end,
            IntendedEnd::Stopped {
                terminal: Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
                decider: StopDecider::LivenessProbe,
                ..
            }
        ),
        "the recorded intent carries the liveness probe's claim and decider, got {:?}",
        recorded.end
    );
    assert!(
        node.faults.failed_probe_commits() >= 1,
        "the kill must have tried to commit for the intent to stay only recorded"
    );
    assert_eq!(
        row_state(&node, ID, &alloc).await,
        AllocState::Running,
        "the allocation is not destroyed while its kill is only recorded"
    );

    node.probes_pass();
    assert!(
        holds_within(&node, VERDICT_TICKS, || async {
            !stop_intents(&node, ID).await.contains_key(&alloc)
        })
        .await,
        "a recovered probe left its recorded kill standing"
    );
    let failed_commits = node.faults.failed_probe_commits();
    node.settle(60).await;

    assert_eq!(
        row_state(&node, ID, &alloc).await,
        AllocState::Running,
        "the withdrawal ended the allocation it meant to spare"
    );
    assert_eq!(node.alloc_rows(ID).await.len(), 1, "a withdrawn kill started a replacement");
    assert!(
        stop_intents(&node, ID).await.is_empty(),
        "a withdrawn kill was recorded again while the probe passes"
    );
    assert_eq!(
        node.faults.failed_probe_commits(),
        failed_commits,
        "a kill was committed again while the probe passes"
    );
    assert_eq!(
        node.restart_budget(ID).await,
        budget_before,
        "a withdrawal charged the restart budget"
    );
    assert_eq!(termination_count(&node, ID).await, 0, "a withdrawal left a termination record");
    node.shutdown().await;
}

/// Given a running, stable Service whose liveness probe fails and whose stops all fail at the VMM
/// When the verdict holds past its threshold, the kill commits, and then the probe recovers
/// Then the committed intent stands, irreversible: the recovery does not withdraw it, and once the
/// stops work the allocation ends exactly once with the liveness probe's claim, one termination
/// record and the intent cleared.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[should_panic(expected = "a liveness verdict past its threshold committed no stop intent")]
async fn a_probe_kill_that_committed_before_the_probe_recovered_is_final() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = boot_probed_service(&dir, ID).await;

    node.hold_allocation_stops();
    node.probes_fail();
    let committed = intent_within(&node, ID, &alloc, VERDICT_TICKS)
        .await
        .expect("a liveness verdict past its threshold committed no stop intent");
    assert_eq!(committed.state, IntentState::Committed, "an unfaulted probe kill commits");
    assert!(
        matches!(
            committed.end,
            IntendedEnd::Stopped {
                terminal: Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
                decider: StopDecider::LivenessProbe,
                ..
            }
        ),
        "the committed intent carries the liveness probe's claim and decider, got {:?}",
        committed.end
    );
    assert_eq!(
        row_state(&node, ID, &alloc).await,
        AllocState::Running,
        "the row stays Running while the destruction is owed"
    );

    node.probes_pass();
    node.settle(60).await;
    let after_recovery = stop_intents(&node, ID).await;
    assert_eq!(
        after_recovery.get(&alloc).map(|bytes| super::decode(bytes)),
        Some(committed),
        "a recovered probe withdrew or rewrote a committed kill"
    );

    node.release_allocation_stops();
    node.tick_until("the killed allocation ends", || async {
        row_state(&node, ID, &alloc).await.is_terminal()
    })
    .await;
    let row = node
        .alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| row.alloc_id == alloc)
        .expect("the ended row");
    assert_eq!(
        row.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
        "the end carries the committed probe kill's claim"
    );
    assert!(
        stop_intents(&node, ID).await.is_empty(),
        "the stop intent outlived its allocation's durable terminal row"
    );
    assert_eq!(termination_count(&node, ID).await, 1, "the end is recorded exactly once");
    node.shutdown().await;
}

/// Given a running, stable Service whose liveness probe starts failing at the guest
/// When the verdict holds past its threshold
/// Then the allocation ends with the liveness probe's claim, exactly once, and the workload's
/// restart authority starts its successor: the probe owner's rows drive a real kill through the
/// production arm, so the scenarios above observe the intent of a kill that happens.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_liveness_verdict_past_its_threshold_ends_the_allocation_with_the_probes_claim() {
    let dir = TempDir::new().expect("tempdir");
    let (node, alloc) = boot_probed_service(&dir, ID).await;

    node.probes_fail();
    assert!(
        holds_within(&node, VERDICT_TICKS, || async {
            row_state(&node, ID, &alloc).await.is_terminal()
        })
        .await,
        "a liveness verdict past its threshold did not end the allocation"
    );
    let row = node
        .alloc_rows(ID)
        .await
        .into_iter()
        .find(|row| row.alloc_id == alloc)
        .expect("the ended row");
    assert_eq!(
        row.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::LivenessProbe }),
        "the end carries the liveness probe's claim"
    );
    node.shutdown().await;
}
