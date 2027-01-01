//! The reclamation executor's surface of `restart-history-across-replacement` (D16, ADR-0442;
//! feature-delta sections 3.4f and 3.7.5): `execute_reclaim_allocation` gains the lifecycle bus and
//! the three stop-intent ports after `runtime`, in the order `bus`, `stop_intent_view`,
//! `stop_intent_commit`, `stop_intent_clear`, and ends an allocation by what its scope holds.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the allocation's row, its scope on the simulated host,
//! its stop-intent key and the lifecycle bus. Owner path: the public executor over the real redb
//! intent store (through `PersistentStopIntents`), `SimObservationStore` and `SimVmHostState`;
//! faults enter at the host port (`script_scope_liveness_failure`). Tier 2 (real redb), layer 3,
//! example-only.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. Not declared in `exit_join/mod.rs`: it calls the
//! executor with the four new trailing parameters (an in-place change of a pub fn), reads
//! `TransitionReason::ExecutionLost` and needs the required `VmHostState::scope_liveness` method.
//! The row constructors below follow the layout of HEAD; the activating step adjusts only them. The
//! step moves this file up one directory, adds its `mod` line and runs it RED first.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::action_shim::LifecycleEvent;
use overdrive_control_plane::action_shim::reclamation::execute_reclaim_allocation;
use overdrive_control_plane::reconciler_runtime::ReconcilerRuntime;
use overdrive_control_plane::stop_intents::PersistentStopIntents;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::traits::driver::DriverRegistry;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationStore, TransitionSource,
};
use overdrive_core::traits::stop_intent::StopIntentView as _;
use overdrive_core::transition_reason::{StoppedBy, TransitionReason};
use overdrive_core::wall_clock::UnixInstant;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::vm_host_state::SimVmHostState;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::placement;
use tempfile::TempDir;

placement!(host_pure);

fn alloc() -> AllocationId {
    AllocationId::new("vm-reclaim-0").expect("alloc id")
}

fn workload() -> WorkloadId {
    WorkloadId::new("vm-reclaim-workload").expect("workload id")
}

fn node() -> NodeId {
    NodeId::new("vm-reclaim-node").expect("node id")
}

fn row(state: AllocState) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc(),
        workload_id: workload(),
        node_id: node(),
        state,
        updated_at: LogicalTimestamp { counter: 7, writer: node() },
        reason: if state == AllocState::Running {
            Some(TransitionReason::Started)
        } else {
            Some(TransitionReason::Stopped { by: StoppedBy::Operator })
        },
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Job,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1000))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: overdrive_core::id::AllocationOrdinal::first(),
    }
}

struct Rig {
    _dir: TempDir,
    obs: SimObservationStore,
    host: SimVmHostState,
    clock: SimClock,
    runtime: ReconcilerRuntime,
    bus: tokio::sync::broadcast::Sender<LifecycleEvent>,
    ports: Arc<PersistentStopIntents>,
}

impl Rig {
    async fn with_row(state: AllocState, scope: Option<BTreeSet<u32>>) -> Self {
        let dir = TempDir::new().expect("tempdir");
        let runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
            dir.path(),
            Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
        )
        .expect("runtime");
        let store: Arc<dyn IntentStore> =
            Arc::new(LocalIntentStore::open(dir.path().join("intent.redb")).expect("open"));
        let obs = SimObservationStore::single_peer(node());
        obs.write_alloc_lifecycle(row(state), TransitionSource::Reconciler)
            .await
            .expect("seed the prior row");
        let host = SimVmHostState::new();
        if let Some(pids) = scope {
            host.set_scope(alloc(), pids);
        }
        let (bus, _) = tokio::sync::broadcast::channel(16);
        Self {
            _dir: dir,
            obs,
            host,
            clock: SimClock::new(),
            runtime,
            bus,
            ports: Arc::new(PersistentStopIntents::new(store)),
        }
    }

    async fn reclaim(
        &self,
    ) -> Result<(), overdrive_control_plane::action_shim::reclamation::ReclamationError> {
        execute_reclaim_allocation(
            &alloc(),
            &DriverRegistry::new(),
            &self.host,
            &self.obs,
            &self.clock,
            &node(),
            &self.runtime,
            &self.bus,
            self.ports.as_ref(),
            self.ports.as_ref(),
            self.ports.as_ref(),
        )
        .await
    }

    async fn stored(&self) -> AllocStatusRow {
        self.obs.alloc_status_row(&alloc()).await.expect("read").expect("the row")
    }
}

/// Given a stale `Running` desired over a row that is already terminal
/// When the executor runs
/// Then it is a total no-op: no row write, no occurrence on the bus, no intent, no kill.
#[tokio::test]
async fn a_stale_running_desired_over_a_terminal_row_writes_nothing_and_announces_nothing() {
    let rig = Rig::with_row(AllocState::Terminated, Some(BTreeSet::from([4242]))).await;
    let mut listener = rig.bus.subscribe();
    let before = rig.stored().await;

    rig.reclaim().await.expect("a refusal is Ok(())");

    assert_eq!(rig.stored().await, before, "the executor rewrote a terminal row");
    assert!(listener.try_recv().is_err(), "the executor announced an end it did not write");
    assert!(
        rig.ports.standing(&workload(), &alloc()).await.expect("readable").is_none(),
        "the executor committed an intent over a terminal row"
    );
    assert!(rig.host.has_scope(&alloc()), "the executor killed the scope of an ended allocation");
}

/// Given a `Running` row whose scope holds a live task
/// When the executor runs
/// Then the allocation ends `Terminated` by the platform's reclaim, the end is broadcast after its
/// row is durable, the scope is gone, and the intent the executor committed is cleared.
#[tokio::test]
async fn an_occupied_scope_is_reclaimed_by_the_platform_and_the_end_is_announced() {
    let rig = Rig::with_row(AllocState::Running, Some(BTreeSet::from([4242]))).await;
    let mut listener = rig.bus.subscribe();

    rig.reclaim().await.expect("the reclaim succeeds");

    let ended = rig.stored().await;
    assert_eq!(ended.state, AllocState::Terminated, "a live scope is a platform reclaim");
    assert_eq!(ended.reason, Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed }));
    assert!(!rig.host.has_scope(&alloc()), "the scope was not destroyed");
    let event = listener.try_recv().expect("the end the executor wrote was not broadcast");
    assert_eq!(event.alloc_id, alloc(), "the event names the allocation");
    assert!(
        rig.ports.standing(&workload(), &alloc()).await.expect("readable").is_none(),
        "the executor left its intent standing after the row was durable"
    );
}

/// Given a `Running` row whose scope is absent
/// When the executor runs
/// Then the allocation ends `Failed` as a lost execution, nothing is destroyed and no intent is
/// committed: an execution that no longer exists needs no stop decided.
#[tokio::test]
async fn an_absent_scope_ends_the_allocation_as_a_lost_execution_and_commits_nothing() {
    let rig = Rig::with_row(AllocState::Running, None).await;
    let mut listener = rig.bus.subscribe();

    rig.reclaim().await.expect("the reclaim succeeds");

    let ended = rig.stored().await;
    assert_eq!(ended.state, AllocState::Failed, "a vanished execution is a failure");
    assert!(
        format!("{:?}", ended.reason).contains("ExecutionLost"),
        "the end is a lost execution, got {:?}",
        ended.reason
    );
    assert!(listener.try_recv().is_ok(), "the lost end was not broadcast");
    assert!(
        rig.ports.standing(&workload(), &alloc()).await.expect("readable").is_none(),
        "a lost execution left an intent standing"
    );
}

/// Given a `Running` row and a scope read that fails
/// When the executor runs
/// Then it answers a typed host error and writes nothing: the row stays `Running`, no occurrence
/// is announced and no intent is committed.
#[tokio::test]
async fn a_failing_scope_read_is_a_host_error_and_writes_nothing() {
    let rig = Rig::with_row(AllocState::Running, Some(BTreeSet::from([4242]))).await;
    rig.host.script_scope_liveness_failure(std::io::ErrorKind::PermissionDenied);
    let mut listener = rig.bus.subscribe();
    let before = rig.stored().await;

    let outcome = rig.reclaim().await;

    assert!(
        matches!(
            outcome,
            Err(overdrive_control_plane::action_shim::reclamation::ReclamationError::Host(_))
        ),
        "a failing scope read was not a host error: {outcome:?}"
    );
    assert_eq!(rig.stored().await, before, "a failing read wrote a row");
    assert!(listener.try_recv().is_err(), "a failing read announced an end");
    assert!(rig.ports.standing(&workload(), &alloc()).await.expect("readable").is_none());
}
