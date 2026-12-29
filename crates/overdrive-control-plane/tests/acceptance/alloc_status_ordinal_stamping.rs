//! An allocation's ordinal never changes across its rows: the writer of its first row stamps the
//! ordinal of the action that created it, and every other writer takes it from the row it
//! supersedes.
//!
//! Each test drives one row writer through its production seam (the action shim's dispatch, the
//! exit observer, the reclamation executor, boot reclamation; the writer that ends a launch whose
//! interception could not be installed is exercised in the action shim's own unit tests) against the simulation adapters
//! and reads every row the observation store accepted. The first row of an allocation carries a
//! distinctive action ordinal (7); a seeded prior row carries a different one (3), so a writer
//! that fabricates the ordinal, defaults it, or takes it from the wrong source is caught.
//!
//! CONTRACT_SHAPE: bounded-change (one allocation's rows).

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{FutureExt as _, StreamExt as _};
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::WorkloadKind;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::{AllocationId, AllocationOrdinal, NodeId, SpiffeId, WorkloadId};
use overdrive_core::reconcilers::{Action, TickContext};
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverPayload,
    DriverType, EndObservation, ExitKind, LaunchSupersession, Resources, VmPayload,
};
use overdrive_core::traits::observation_store::{
    AllocState, AllocStatusRow, LogicalTimestamp, ObservationRow, ObservationStore,
    SubscriptionEvent, TransitionSource,
};
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition, TransitionReason};
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_testing::placement;

use crate::acceptance::vm_dispatch::{VmDispatchFixture, VmDispatchPorts};

placement!(host_pure);

const ALLOC: &str = "alloc-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SUCCESSOR: &str = "alloc-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn ordinal(n: &str) -> AllocationOrdinal {
    n.parse().expect("an ordinal")
}

fn action_ordinal() -> AllocationOrdinal {
    ordinal("7")
}

fn prior_ordinal() -> AllocationOrdinal {
    ordinal("3")
}

fn alloc(id: &str) -> AllocationId {
    AllocationId::new(id).expect("allocation id")
}

fn workload() -> WorkloadId {
    WorkloadId::new("stamping").expect("workload id")
}

fn node() -> NodeId {
    NodeId::new("local").expect("node id")
}

fn spec(id: &str) -> AllocationSpec {
    AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: alloc(id),
        identity: SpiffeId::new("spiffe://overdrive.local/workload/stamping").expect("spiffe id"),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/bin/true".to_owned(),
            args: Vec::new(),
            kernel: PathBuf::from("/nonexistent/kernel"),
            rootfs: PathBuf::from("/nonexistent/rootfs"),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        transport: None,
    }
}

fn tick() -> TickContext {
    let now = Instant::now();
    TickContext {
        now,
        now_unix: UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_100)),
        tick: 0,
        deadline: now + Duration::from_secs(2),
        nonce: overdrive_core::reconcilers::TickNonce::from_bytes([0; 16]),
    }
}

fn start_action(id: &str) -> Action {
    Action::StartAllocation {
        alloc_id: alloc(id),
        workload_id: workload(),
        node_id: node(),
        spec: spec(id),
        kind: WorkloadKind::Service,
        ordinal: action_ordinal(),
    }
}

/// A row of `ALLOC` in `state`, numbered `prior_ordinal()`, as an earlier writer left it.
fn seeded_row(id: &str, state: AllocState) -> AllocStatusRow {
    AllocStatusRow {
        alloc_id: alloc(id),
        workload_id: workload(),
        node_id: node(),
        state,
        updated_at: LogicalTimestamp { counter: 1, writer: node() },
        reason: Some(TransitionReason::Started),
        detail: None,
        terminal: None,
        stderr_tail: None,
        kind: WorkloadKind::Service,
        listeners: Vec::new(),
        started_at: Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        workload_addr: None,
        last_terminated: None,
        restart_count: 0,
        ordinal: prior_ordinal(),
    }
}

async fn seed(obs: &dyn ObservationStore, row: AllocStatusRow) {
    obs.write_alloc_lifecycle(row, TransitionSource::Reconciler).await.expect("seed row");
}

/// Every allocation row the store accepts after construction, in order.
struct Rows {
    stream: overdrive_core::traits::observation_store::LagAwareSubscription,
}

impl Rows {
    async fn watch(obs: &dyn ObservationStore) -> Self {
        Self { stream: obs.subscribe_all_events().await.expect("subscribe") }
    }

    /// The rows accepted since the last drain, for `id`.
    fn drain(&mut self, id: &str) -> Vec<AllocStatusRow> {
        let mut rows = Vec::new();
        while let Some(Some(event)) = self.stream.next().now_or_never() {
            if let SubscriptionEvent::Row(ObservationRow::AllocStatus(row)) = event
                && row.alloc_id == alloc(id)
            {
                rows.push(*row);
            }
        }
        rows
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StartOutcome {
    Accept,
    EndsAtOnce,
}

/// A VM driver that accepts every start; `EndsAtOnce` also reports the VMM ended before the
/// guest could be activated.
struct Vm(StartOutcome);

#[async_trait::async_trait]
impl Driver for Vm {
    async fn await_end_observed(&self, _handle: &AllocationHandle) -> EndObservation {
        match self.0 {
            StartOutcome::Accept => std::future::pending::<EndObservation>().await,
            StartOutcome::EndsAtOnce => EndObservation::NotObserved,
        }
    }

    fn r#type(&self) -> DriverType {
        DriverType::Vm
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        _supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        Ok(AllocationHandle { alloc: spec.alloc.clone(), pid: Some(4242) })
    }

    async fn stop(&self, _handle: &AllocationHandle) -> Result<(), DriverError> {
        Ok(())
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        Err(DriverError::NotFound { alloc: handle.alloc.clone() })
    }

    async fn resize(
        &self,
        _handle: &AllocationHandle,
        _resources: Resources,
    ) -> Result<(), DriverError> {
        Ok(())
    }
}

struct Rig {
    obs: Arc<SimObservationStore>,
    owner: Arc<SimSharedGuestNetworkOwner>,
    fixture: VmDispatchFixture,
}

impl Rig {
    async fn new(driver: StartOutcome) -> Self {
        let obs = Arc::new(SimObservationStore::single_peer(node()));
        let owner = Arc::new(SimSharedGuestNetworkOwner::default());
        let mut ports = VmDispatchPorts::sim(Arc::new(Vm(driver)));
        ports.obs = Arc::clone(&obs) as Arc<dyn ObservationStore>;
        ports.owner = Arc::clone(&owner)
            as Arc<dyn overdrive_control_plane::guest_network::SharedGuestNetworkOwner>;
        let fixture = VmDispatchFixture::boot(ports).await;
        Self { obs, owner, fixture }
    }

    async fn dispatch(&self, action: Action) {
        self.fixture.dispatch(vec![action], &tick()).await.expect("dispatch");
    }
}

fn assert_all_numbered(rows: &[AllocStatusRow], expected: AllocationOrdinal, what: &str) {
    assert!(!rows.is_empty(), "{what}: the writer wrote a row");
    for row in rows {
        assert_eq!(
            row.ordinal, expected,
            "{what}: the {:?} row carries ordinal {expected}, not {}",
            row.state, row.ordinal
        );
    }
}

/// `StartAllocation`: the `Pending` row (first row) and the Running row both carry the action's
/// ordinal.
#[tokio::test]
async fn start_stamps_the_actions_ordinal_on_its_first_row_and_its_running_row() {
    let rig = Rig::new(StartOutcome::Accept).await;
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    rig.dispatch(start_action(ALLOC)).await;

    let written = rows.drain(ALLOC);
    assert_eq!(written.last().map(|r| r.state), Some(AllocState::Running));
    assert_all_numbered(&written, action_ordinal(), "start");
}

/// `StartAllocation` for an allocation whose key already holds a launch record (a `Pending` row
/// numbered otherwise than the action): the Running row takes the record's ordinal, not the
/// action's.
#[tokio::test]
async fn start_over_an_existing_launch_record_takes_the_records_ordinal() {
    let rig = Rig::new(StartOutcome::Accept).await;
    seed(rig.obs.as_ref(), seeded_row(ALLOC, AllocState::Pending)).await;
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    rig.dispatch(start_action(ALLOC)).await;

    let written = rows.drain(ALLOC);
    assert_eq!(written.last().map(|r| r.state), Some(AllocState::Running));
    assert_all_numbered(&written, prior_ordinal(), "start over an existing launch record");
}

/// `StartAllocation` refused at network provisioning while the key holds a launch record: the
/// fail-closed row takes the record's ordinal, not the action's.
#[tokio::test]
async fn a_start_refused_at_network_provisioning_over_a_launch_record_takes_the_records_ordinal() {
    let rig = Rig::new(StartOutcome::Accept).await;
    seed(rig.obs.as_ref(), seeded_row(ALLOC, AllocState::Pending)).await;
    rig.owner.script_provision_failure(true);
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    rig.dispatch(start_action(ALLOC)).await;

    let written = rows.drain(ALLOC);
    assert_eq!(written.last().map(|r| r.state), Some(AllocState::Failed));
    assert_all_numbered(&written, prior_ordinal(), "provisioning refusal over a launch record");
}

/// `StartAllocation` refused at network provisioning: the fail-closed row of an allocation with
/// no prior row carries the action's ordinal.
#[tokio::test]
async fn a_start_refused_at_network_provisioning_stamps_the_actions_ordinal() {
    let rig = Rig::new(StartOutcome::Accept).await;
    rig.owner.script_provision_failure(true);
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    rig.dispatch(start_action(ALLOC)).await;

    let written = rows.drain(ALLOC);
    assert_eq!(written.last().map(|r| r.state), Some(AllocState::Failed));
    assert_all_numbered(&written, action_ordinal(), "provisioning refusal without a prior row");
}

/// `RestartAllocation`: the successor's rows (the `Pending` row and the Running row) carry the
/// action's ordinal; the predecessor row keeps its own.
#[tokio::test]
async fn restart_stamps_the_actions_ordinal_on_the_successors_rows() {
    let rig = Rig::new(StartOutcome::Accept).await;
    seed(rig.obs.as_ref(), seeded_row(ALLOC, AllocState::Terminated)).await;
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    rig.dispatch(Action::RestartAllocation {
        alloc_id: alloc(ALLOC),
        spec: spec(SUCCESSOR),
        kind: WorkloadKind::Service,
        ordinal: action_ordinal(),
    })
    .await;

    let successor = rows.drain(SUCCESSOR);
    assert_eq!(successor.last().map(|r| r.state), Some(AllocState::Running));
    assert_all_numbered(&successor, action_ordinal(), "restart successor");
    let predecessor = rows.drain(ALLOC);
    for row in &predecessor {
        assert_eq!(row.ordinal, prior_ordinal(), "the predecessor keeps its own ordinal");
    }
}

/// `RestartAllocation` refused at network provisioning: the successor's fail-closed row carries
/// the action's ordinal.
#[tokio::test]
async fn a_restart_refused_at_network_provisioning_stamps_the_actions_ordinal() {
    let rig = Rig::new(StartOutcome::Accept).await;
    seed(rig.obs.as_ref(), seeded_row(ALLOC, AllocState::Terminated)).await;
    rig.owner.script_provision_failure(true);
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    rig.dispatch(Action::RestartAllocation {
        alloc_id: alloc(ALLOC),
        spec: spec(SUCCESSOR),
        kind: WorkloadKind::Service,
        ordinal: action_ordinal(),
    })
    .await;

    let successor = rows.drain(SUCCESSOR);
    assert_eq!(successor.last().map(|r| r.state), Some(AllocState::Failed));
    assert_all_numbered(&successor, action_ordinal(), "restart provisioning refusal");
}

/// The guest could not be activated because the VMM ended first: the fail-closed row supersedes
/// the Running row and carries its ordinal.
#[tokio::test]
async fn a_guest_activation_failure_forwards_the_running_rows_ordinal() {
    let rig = Rig::new(StartOutcome::EndsAtOnce).await;
    rig.owner.script_standing_activation(Some(
        overdrive_control_plane::guest_network::ForwardingActivation::ControlSessionPending,
    ));
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    rig.dispatch(start_action(ALLOC)).await;

    let written = rows.drain(ALLOC);
    assert_eq!(written.last().map(|r| r.state), Some(AllocState::Failed));
    assert_all_numbered(&written, action_ordinal(), "guest activation failure");
}

/// `FinalizeFailed` supersedes the row it holds and forwards its ordinal.
#[tokio::test]
async fn finalize_failed_forwards_the_prior_rows_ordinal() {
    let rig = Rig::new(StartOutcome::Accept).await;
    seed(rig.obs.as_ref(), seeded_row(ALLOC, AllocState::Running)).await;
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    rig.dispatch(Action::FinalizeFailed {
        alloc_id: alloc(ALLOC),
        terminal: Some(TerminalCondition::BackoffExhausted { attempts: 3 }),
    })
    .await;

    let written = rows.drain(ALLOC);
    assert_eq!(written.last().map(|r| r.state), Some(AllocState::Failed));
    assert_all_numbered(&written, prior_ordinal(), "FinalizeFailed");
}

/// `StopAllocation` supersedes the row it holds and forwards its ordinal.
#[tokio::test]
async fn stop_forwards_the_prior_rows_ordinal() {
    let rig = Rig::new(StartOutcome::Accept).await;
    seed(rig.obs.as_ref(), seeded_row(ALLOC, AllocState::Running)).await;
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    rig.dispatch(Action::StopAllocation {
        alloc_id: alloc(ALLOC),
        terminal: Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
    })
    .await;

    let written = rows.drain(ALLOC);
    assert_eq!(written.last().map(|r| r.state), Some(AllocState::Terminated));
    assert_all_numbered(&written, prior_ordinal(), "StopAllocation");
}

/// Boot reclamation ends a lost `Pending` launch and carries the `Pending` row's ordinal.
#[tokio::test]
async fn an_abandoned_launch_forwards_the_pending_rows_ordinal() {
    let rig = Rig::new(StartOutcome::Accept).await;
    seed(rig.obs.as_ref(), seeded_row(ALLOC, AllocState::Pending)).await;
    let mut rows = Rows::watch(rig.obs.as_ref()).await;

    overdrive_control_plane::vm_reclamation_boot::converge(rig.fixture.state.as_ref())
        .await
        .expect("boot reclamation converges");

    let written = rows.drain(ALLOC);
    assert_eq!(written.last().map(|r| r.state), Some(AllocState::Terminated));
    assert_all_numbered(&written, prior_ordinal(), "abandoned launch");
}

/// The reclamation executor ends a live allocation's row and forwards its ordinal.
#[tokio::test]
async fn reclamation_forwards_the_prior_rows_ordinal() {
    let rig = Rig::new(StartOutcome::Accept).await;
    seed(rig.obs.as_ref(), seeded_row(ALLOC, AllocState::Running)).await;
    let mut rows = Rows::watch(rig.obs.as_ref()).await;
    let state = rig.fixture.state.as_ref();

    overdrive_control_plane::action_shim::reclamation::execute_reclaim_allocation(
        &alloc(ALLOC),
        &overdrive_core::traits::driver::DriverRegistry::new(),
        state.vm_host_state.as_ref(),
        state.obs.as_ref(),
        state.clock.as_ref(),
        &state.node_id,
        state.runtime.as_ref(),
    )
    .await
    .expect("reclaim");

    let written = rows.drain(ALLOC);
    assert_eq!(written.last().map(|r| r.state), Some(AllocState::Terminated));
    assert_all_numbered(&written, prior_ordinal(), "reclamation");
}

/// The exit observer ends a running allocation's row and forwards its ordinal.
#[tokio::test]
async fn the_exit_observer_forwards_the_prior_rows_ordinal() {
    let obs = Arc::new(SimObservationStore::single_peer(node()));
    let clock = Arc::new(overdrive_sim::adapters::clock::SimClock::new());
    let driver = Arc::new(SimDriver::with_clock(DriverType::Vm, clock.clone()));
    let (bus, _rx) = tokio::sync::broadcast::channel(16);
    let bus = Arc::new(bus);
    overdrive_control_plane::worker::exit_observer::spawn(
        Arc::clone(&obs) as Arc<dyn ObservationStore>,
        Arc::clone(&driver) as Arc<dyn Driver>,
        bus,
        clock.clone(),
    );
    seed(obs.as_ref(), seeded_row(ALLOC, AllocState::Running)).await;
    let handle = driver
        .start(&spec(ALLOC), &overdrive_sim::adapters::SimLaunchSupersession::new())
        .await
        .expect("driver starts the allocation");
    let mut rows = Rows::watch(obs.as_ref()).await;

    driver.inject_exit_after(
        &handle.alloc,
        Duration::ZERO,
        ExitKind::Crashed { exit_code: Some(1), signal: None },
    );
    driver.release_for_exit_emission(&handle).await;
    tokio::task::yield_now().await;
    clock.tick(Duration::ZERO);
    let written = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let written = rows.drain(ALLOC);
            if !written.is_empty() {
                return written;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the observer writes the exit row");

    assert_all_numbered(&written, prior_ordinal(), "exit observer");
}
