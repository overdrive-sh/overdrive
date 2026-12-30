//! Operator TCP tunnel — the `GET /v1/workloads/{id}/tunnel` handler composed
//! with the production guest-flow owner (feature-delta C2, C5, C6).
//!
//! Stories: US-OTT-1 (three refusal causes are three distinct answers, and
//! nothing is dialled for a refusal), US-OTT-3 (nothing is left behind),
//! US-OTT-4 (a tunnel lands on a Running instance of the named Service and
//! only on a declared port). Boundary scenarios 1 to 5 (gate available, dial
//! refused or timed out with a typed status and no `101`, an unrelated sibling
//! untouched, a stale `Running` row for a retired allocation never opens,
//! client or serve gone mid-dial releases the slot). Quint runs
//! `capacity_refused_before_101`, `replaced_between_select_and_dial`,
//! `client_vanishes_mid_dial`, `shutdown_cancels_dial_in_flight`. Tier 1,
//! default lane.
//!
//! Source-local because the production owner's effect seam and its sim are
//! crate-private. The handler is composed from the production `AppState`
//! constructor with the owner (`HostSharedGuestNetworkOwner` over the seam's
//! sim) as the by-allocation dial; the intent rows are written through the
//! store and the observation rows through the observation store's write path,
//! and every lease, session and dial is produced by the owner's own driving
//! ports. The handler is called directly with a synthetic request (the
//! operator wire, byte frames on an upgraded connection, belongs to the CLI
//! and conformance lane).
//!
//! A panic inside a spawned handler task is re-raised where the body first
//! needs the handler's result.

use std::net::Ipv4Addr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{Request, StatusCode, Version, header};
use axum::response::Response;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{
    DriverInput, Job, JobSpecInput, ResourcesInput, Service, VmInput, WorkloadIntent, WorkloadKind,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_transport::dial::GuestAllocationDial;
use overdrive_core::guest_transport::wire::{
    ControlMessage, FlowRefusal, GUEST_DIAL_PAIRING_DEADLINE, KernelErrno,
};
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::testing::workload::declare_workload;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::{
    AllocState, LogicalTimestamp, ObservationStore, TransitionSource,
};
use overdrive_sim::adapters::ca::SimCa;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_store_local::LocalIntentStore;
use tokio::task::JoinHandle;

use super::support::{Composition, Lease, remote};
use crate::AppState;
use crate::action_shim::build_alloc_status_row;
use crate::api::TunnelQuery;
use crate::error::{ControlPlaneError, to_response};
use crate::guest_network::{
    GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION, GuestNetworkProvisioner, SharedGuestNetworkOwner,
};
use crate::handlers::tunnel_workload;
use crate::reconciler_runtime::ReconcilerRuntime;
use crate::tunnel::TunnelRefusal;

use overdrive_testing::placement;

placement!(host_pure);

pub(crate) const PORT: u16 = 22;
pub(crate) const BOX: &str = "herdr-box";

type Opened = Result<Response, ControlPlaneError>;

pub(crate) struct Fixture {
    pub(crate) c: Arc<Composition>,
    pub(crate) state: AppState,
    pub(crate) node: NodeId,
    _tmp: tempfile::TempDir,
}

/// A booted owner and the production `AppState` whose by-allocation dial is
/// that owner.
pub(crate) async fn fixture(seed: u64) -> Fixture {
    let c = Arc::new(Composition::booted(seed).await);
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let runtime = ReconcilerRuntime::new_with_redb_view_store_for_test(
        tmp.path(),
        std::sync::Arc::new(overdrive_sim::adapters::entropy::SimEntropy::new(0)),
    )
    .expect("runtime");
    let node = NodeId::new("tunnel-node").expect("node id");
    let store_path = tmp.path().join("intent.redb");
    let store = Arc::new(LocalIntentStore::open(&store_path).expect("open intent store"));
    let obs: Arc<dyn ObservationStore> = Arc::new(SimObservationStore::single_peer(node.clone()));
    let allocator = crate::test_default_allocator(Arc::clone(&store) as Arc<dyn IntentStore>);
    let mtls_worker = crate::shared_network_test_ports::mtls_worker();
    mtls_worker.start_shared_owner().await.expect("shared mTLS owner starts over sim adapters");
    let guest_owner = crate::shared_network_test_ports::shared_guest_network_owner();
    SharedGuestNetworkOwner::converge_shared(guest_owner.as_ref())
        .await
        .expect("shared owner reports its bound flow ports");
    let clock: Arc<dyn Clock> = Arc::new(c.clock.clone());
    let wiring = overdrive_core::guest_network::GuestNetworkExecWiring::new(Arc::clone(&clock));
    assert!(wiring.supervisor().open_after_boot());
    let mut state = AppState::new(
        store,
        store_path,
        obs,
        Arc::new(runtime),
        Arc::new(SimDriver::with_clock(DriverType::Vm, Arc::clone(&clock))) as Arc<dyn Driver>,
        clock,
        Arc::new(SimDataplane::new()),
        Arc::new(SimCa::new(Arc::new(SimEntropy::new(0)))),
        Arc::new(crate::identity_mgr::IdentityMgr::new(None)),
        node.clone(),
        allocator,
        crate::test_empty_listener_facts(),
        Ipv4Addr::LOCALHOST,
        mtls_worker,
        guest_owner,
        wiring.gate(),
        crate::shared_network_test_ports::guest_pool(),
        false,
    );
    state.guest_alloc_dial = Arc::clone(&c.owner) as Arc<dyn GuestAllocationDial>;
    Fixture { c, state, node, _tmp: tmp }
}

fn vm_input() -> VmInput {
    VmInput {
        volume: None,
        command: "/bin/sshd".to_owned(),
        args: vec![],
        kernel: "/kernel".to_owned(),
        rootfs: "/rootfs".to_owned(),
        nested_virtualization: false,
    }
}

fn resources() -> ResourcesInput {
    ResourcesInput { cpu: CpuQuantity::from_millis(100), memory: ByteSize::new(128 * 1024 * 1024) }
}

pub(crate) async fn seed_service(f: &Fixture, id: &str, ports: &[u16]) {
    let service = Service::from_submit(ServiceSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: resources(),
        driver: DriverInput::Vm(vm_input()),
        listeners: ports
            .iter()
            .map(|port| ListenerInput { port: *port, protocol: "tcp".to_owned() })
            .collect(),
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    })
    .expect("a valid service spec");
    declare_workload(&*f.state.store, &WorkloadIntent::Service(service)).await;
}

pub(crate) async fn seed_job(f: &Fixture, id: &str) {
    let job = Job::from_submit(JobSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: resources(),
        driver: DriverInput::Vm(vm_input()),
    })
    .expect("a valid job spec");
    declare_workload(&*f.state.store, &WorkloadIntent::Job(job)).await;
}

pub(crate) async fn seed_row(
    f: &Fixture,
    alloc: &AllocationId,
    workload: &str,
    state: AllocState,
    counter: u64,
    addr: Option<Ipv4Addr>,
) {
    // No prior row exists at this key, so `dominating` yields exactly
    // `tick_floor + 1`; the floor is `counter - 1` to land the requested counter.
    let row = build_alloc_status_row(
        alloc.clone(),
        WorkloadId::new(workload).expect("workload id"),
        f.node.clone(),
        state,
        LogicalTimestamp::dominating(counter.saturating_sub(1), f.node.clone(), None),
        None,
        None,
        None,
        None,
        WorkloadKind::Service,
        Some(UnixInstant::from_unix_duration(Duration::from_secs(1_700_000_000))),
        addr,
        overdrive_core::id::AllocationOrdinal::first(),
        None,
    );
    f.state
        .obs
        .write_alloc_lifecycle(row, TransitionSource::Reconciler)
        .await
        .expect("seed the allocation row");
}

/// A Running row for `lease` of `workload`.
pub(crate) async fn seed_running(f: &Fixture, lease: &Lease, workload: &str, counter: u64) {
    seed_row(f, &lease.alloc, workload, AllocState::Running, counter, Some(lease.workload_addr))
        .await;
}

fn percent_encode(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// The operator's request: HTTP/1.1 with the tunnel upgrade token.
fn upgrade_request(workload: &str, port: u16, alloc: Option<&str>) -> axum::extract::Request {
    // Malformed workload / pin values reach the handler through the extractors;
    // the request line carries them percent-encoded, as a client would send them.
    let mut uri = format!("/v1/workloads/{}/tunnel?port={port}", percent_encode(workload));
    if let Some(alloc) = alloc {
        uri.push_str("&alloc=");
        uri.push_str(&percent_encode(alloc));
    }
    Request::builder()
        .method("GET")
        .uri(uri)
        .version(Version::HTTP_11)
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "overdrive-tunnel/1")
        .body(axum::body::Body::empty())
        .expect("a request")
}

async fn open_with(
    state: &AppState,
    workload: &str,
    port: u16,
    alloc: Option<&str>,
    request: axum::extract::Request,
) -> Opened {
    tunnel_workload(
        State(state.clone()),
        Path(workload.to_owned()),
        Query(TunnelQuery { port, alloc: alloc.map(str::to_owned) }),
        request,
    )
    .await
}

async fn open(state: &AppState, workload: &str, port: u16, alloc: Option<&str>) -> Opened {
    open_with(state, workload, port, alloc, upgrade_request(workload, port, alloc)).await
}

fn spawn_open(
    state: &AppState,
    workload: &str,
    port: u16,
    alloc: Option<&str>,
) -> JoinHandle<Opened> {
    let state = state.clone();
    let workload = workload.to_owned();
    let alloc = alloc.map(str::to_owned);
    tokio::spawn(async move { open(&state, &workload, port, alloc.as_deref()).await })
}

/// Settles; if the spawned handler already ended, re-raises its own
/// panic or fails naming the early result.
async fn parked(f: &Fixture, task: &mut JoinHandle<Opened>) {
    f.c.settle().await;
    if task.is_finished() {
        match task.await {
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            other => panic!("the handler ended before the guest answered: {other:?}"),
        }
    }
}

async fn finished(task: JoinHandle<Opened>) -> Opened {
    match task.await {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => panic!("the handler task was cancelled: {error}"),
    }
}

fn refusal_of(result: Opened) -> TunnelRefusal {
    match result {
        Err(ControlPlaneError::Tunnel(refusal)) => refusal,
        other => panic!("expected a tunnel refusal, got {other:?}"),
    }
}

/// A fixture allocation id built from a workload name and a distinguishing number. It is
/// an ordinary literal id: production mints opaque ids, and nothing reads this text for
/// order or ownership.
pub(crate) fn minted(workload: &str, attempt: u32) -> String {
    format!("alloc-{workload}-{attempt}")
}

fn alloc(name: &str) -> AllocationId {
    AllocationId::from_str(name).expect("allocation id")
}

fn no_dial_was_made(f: &Fixture) {
    assert!(f.c.io.dials().is_empty(), "a refusal dials nothing");
}

// ---------------------------------------------------------------------------
// Request validation and workload resolution (400, 404, 409 before any dial)
// ---------------------------------------------------------------------------

/// US-OTT-1 / C2: a request that is not HTTP/1.1 carrying
/// `Upgrade: overdrive-tunnel/1` is a `Validation` refusal on field
/// `upgrade` (status 400, `error = validation`) and dials nothing; so is a
/// zero port (field `port`), a malformed pin (field `alloc`) and a malformed
/// workload id (field `id`).
///
/// Boundary scenario: 2. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_request_that_is_not_the_tunnel_upgrade_is_a_validation_refusal_and_dials_nothing() {
    let f = fixture(1000).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, _session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;

    let plain = Request::builder()
        .method("GET")
        .uri("/v1/workloads/herdr-box/tunnel?port=22")
        .version(Version::HTTP_11)
        .body(axum::body::Body::empty())
        .expect("request");
    let http10 = Request::builder()
        .method("GET")
        .uri("/v1/workloads/herdr-box/tunnel?port=22")
        .version(Version::HTTP_10)
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "overdrive-tunnel/1")
        .body(axum::body::Body::empty())
        .expect("request");
    let wrong_token = Request::builder()
        .method("GET")
        .uri("/v1/workloads/herdr-box/tunnel?port=22")
        .version(Version::HTTP_11)
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .body(axum::body::Body::empty())
        .expect("request");
    for request in [plain, http10, wrong_token] {
        let Err(error) = open_with(&f.state, BOX, PORT, None, request).await else {
            panic!("a non-upgrade request must be refused");
        };
        let (status, body) = to_response(error);
        assert_eq!(
            (status, body.error.as_str(), body.field.as_deref()),
            (StatusCode::BAD_REQUEST, "validation", Some("upgrade"))
        );
    }
    for (workload, port, pin, field) in [
        (BOX, 0, None, "port"),
        (BOX, PORT, Some("Not A Valid Id!"), "alloc"),
        ("Not A Valid Id!", PORT, None, "id"),
    ] {
        let Err(error) = open(&f.state, workload, port, pin).await else {
            panic!("an invalid {field} must be refused");
        };
        let (status, body) = to_response(error);
        assert_eq!(
            (status, body.error.as_str(), body.field.as_deref()),
            (StatusCode::BAD_REQUEST, "validation", Some(field))
        );
    }
    no_dial_was_made(&f);
    assert_eq!(f.state.tunnels.live_count(), 0);
}

/// US-OTT-1 / C2: an unknown workload is a 404 naming the declared
/// workloads, so a typo is recognised; nothing is dialled.
///
/// Boundary scenario: 2. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_unknown_workload_is_not_found_and_lists_the_declared_workloads() {
    let f = fixture(1001).await;
    seed_service(&f, BOX, &[PORT]).await;
    let Err(error) = open(&f.state, "herdr-bxo", PORT, None).await else {
        panic!("an unknown workload must be refused");
    };
    let (status, body) = to_response(error);
    assert_eq!((status, body.error.as_str()), (StatusCode::NOT_FOUND, "not_found"));
    assert!(
        body.message.contains(BOX),
        "the message lists the declared workloads: {}",
        body.message
    );
    no_dial_was_made(&f);
}

/// US-OTT-4 / C2: a Job is `NotVmService`, an undeclared port is
/// `PortNotDeclared` naming the declared ports; neither reaches the owner.
///
/// Boundary scenario: 2. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_job_and_an_undeclared_port_are_refused_with_their_own_causes() {
    let f = fixture(1002).await;
    seed_job(&f, "nightly-batch").await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, _session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;

    assert_eq!(
        refusal_of(open(&f.state, "nightly-batch", 8080, None).await),
        TunnelRefusal::NotVmService
    );
    let TunnelRefusal::PortNotDeclared { declared } =
        refusal_of(open(&f.state, BOX, 5900, None).await)
    else {
        panic!("expected PortNotDeclared");
    };
    assert_eq!(declared, vec![overdrive_core::net::ListenPort::new(PORT).expect("port")]);
    no_dial_was_made(&f);
}

/// US-OTT-1 / C2: a Service with no Running row on this node is
/// `NoRunningInstance` naming the states seen; a pin that is not a Running
/// instance of this workload is `AllocNotRunning`; neither dials.
///
/// Boundary scenario: 2. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_service_with_no_running_instance_is_refused_with_the_states_seen() {
    let f = fixture(1003).await;
    seed_service(&f, BOX, &[PORT]).await;
    let stopped = alloc(&minted(BOX, 3));
    seed_row(&f, &stopped, BOX, AllocState::Terminated, 3, None).await;

    let TunnelRefusal::NoRunningInstance { workload, observed } =
        refusal_of(open(&f.state, BOX, PORT, None).await)
    else {
        panic!("expected NoRunningInstance");
    };
    assert_eq!(workload, WorkloadId::new(BOX).expect("workload id"));
    assert_eq!(observed, vec![AllocState::Terminated]);
    assert_eq!(
        refusal_of(open(&f.state, BOX, PORT, Some(&minted(BOX, 3))).await),
        TunnelRefusal::AllocNotRunning
    );
    no_dial_was_made(&f);
}

// ---------------------------------------------------------------------------
// Dial outcomes before the 101
// ---------------------------------------------------------------------------

/// US-OTT-4 / boundary scenario 4 / Quint `replaced_between_select_and_dial`:
/// a Running row is a hint. A row naming an allocation whose lease is not
/// Active (not yet activated, or retired) is `InstanceNotServing`, never a
/// connection to anything; nothing is held afterwards.
///
/// Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_stale_running_row_never_opens_a_tunnel() {
    let f = fixture(1004).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, _session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;
    assert!(f.c.pool.retire(&lease.alloc));
    f.c.owner.teardown(&lease.plan).await.expect("teardown");
    f.c.settle().await;

    assert_eq!(
        refusal_of(open(&f.state, BOX, PORT, None).await),
        TunnelRefusal::InstanceNotServing
    );
    no_dial_was_made(&f);
    assert_eq!(f.state.tunnels.live_count(), 0, "the refused session holds no permit");

    let provisioned = f.c.lease(&minted("payments-box", 0), &[PORT]).await;
    seed_running(&f, &provisioned, "payments-box", 2).await;
    seed_service(&f, "payments-box", &[PORT]).await;
    assert_eq!(
        refusal_of(open(&f.state, "payments-box", PORT, None).await),
        TunnelRefusal::InstanceNotServing,
        "a Provisioned lease is not serving"
    );
    no_dial_was_made(&f);
}

/// US-OTT-1 / C2: the guest's refusal, its connect timeout, the pairing
/// deadline and a gone VMM are four distinct refusals (502, 504, 504, 502),
/// each before any `101`, each leaving no dial, slot or permit behind.
///
/// Boundary scenario: 2. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn each_guest_side_failure_is_its_own_refusal_and_leaves_nothing_held() {
    let f = fixture(1005).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;

    let mut refused = spawn_open(&f.state, BOX, PORT, None);
    parked(&f, &mut refused).await;
    let flow = f.c.dial_flow(0);
    f.c.guest_sends(
        session,
        ControlMessage::Refused {
            flow,
            refusal: FlowRefusal::ApplicationRefused { errno: KernelErrno::ECONNREFUSED },
        },
    );
    f.c.settle().await;
    assert_eq!(refusal_of(finished(refused).await), TunnelRefusal::GuestRefused);

    let mut timed_out = spawn_open(&f.state, BOX, PORT, None);
    parked(&f, &mut timed_out).await;
    let flow = f.c.dial_flow(1);
    f.c.guest_sends(session, ControlMessage::TimedOut { flow, errno: KernelErrno::ETIMEDOUT });
    f.c.settle().await;
    assert_eq!(refusal_of(finished(timed_out).await), TunnelRefusal::GuestTimedOut);

    let mut silent = spawn_open(&f.state, BOX, PORT, None);
    parked(&f, &mut silent).await;
    f.c.advance(GUEST_DIAL_PAIRING_DEADLINE).await;
    assert_eq!(refusal_of(finished(silent).await), TunnelRefusal::GuestTimedOut);

    let observed = f.c.observe().await;
    assert!(observed.cids[&lease.cid].dials.is_empty());
    assert_eq!(observed.cids[&lease.cid].held_flows, 0);
    assert_eq!(f.state.tunnels.live_count(), 0);

    f.c.io.set_auto_deliver(false);
    f.c.io.vm_stop(lease.cid);
    assert_eq!(refusal_of(open(&f.state, BOX, PORT, None).await), TunnelRefusal::GuestUnreachable);
    assert_eq!(f.state.tunnels.live_count(), 0);
}

/// US-OTT-1 (`capacity_refused_before_101`): with the allocation's flow
/// quota held, a tunnel is `Capacity` (503) before any `101`, changes
/// nothing, and holds no permit.
///
/// Boundary scenario: 2. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_exhausted_flow_quota_refuses_the_tunnel_before_any_101() {
    let f = fixture(1006).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, _session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;
    for seq in 1..=GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION {
        let _opened = f.c.open_tcp_flow(&lease, seq, remote(443), 10_000 + seq);
    }
    f.c.settle().await;
    let full = f.c.observe().await;
    assert_eq!(refusal_of(open(&f.state, BOX, PORT, None).await), TunnelRefusal::Capacity);
    assert_eq!(f.c.observe().await, full, "the refusal changes nothing");
    assert_eq!(f.state.tunnels.live_count(), 0);
}

/// US-OTT-3 / C2: node forwarding quiesced is `Unavailable` (503), and so is a
/// request after `serve` began shutting down tunnels; neither dials.
///
/// Boundary scenario: 4. Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn quiescence_and_a_shutting_down_serve_are_unavailable() {
    let f = fixture(1007).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, _session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;

    let (hold, _) = f.c.owner.quiesce().await;
    assert_eq!(refusal_of(open(&f.state, BOX, PORT, None).await), TunnelRefusal::Unavailable);
    f.c.owner.restore(hold).await.expect("restore");
    no_dial_was_made(&f);

    f.state.tunnels.shutdown().await;
    assert_eq!(refusal_of(open(&f.state, BOX, PORT, None).await), TunnelRefusal::Unavailable);
    no_dial_was_made(&f);
}

// ---------------------------------------------------------------------------
// Selection reaches the right instance; siblings are untouched
// ---------------------------------------------------------------------------

/// US-OTT-4 / boundary scenario 3: with two Running instances the tunnel
/// dials the newest and `alloc` dials the pinned one; an unrelated Active
/// instance of another Service sees no dial and no message.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_tunnel_dials_the_selected_instance_and_leaves_an_unrelated_one_alone() {
    let f = fixture(1008).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (old, old_session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    let (new, new_session) = f.c.active_lease(&minted(BOX, 1), &[PORT]).await;
    let (other, _other_session) = f.c.active_lease(&minted("payments-box", 0), &[PORT]).await;
    seed_running(&f, &old, BOX, 1).await;
    seed_running(&f, &new, BOX, 2).await;
    seed_service(&f, "payments-box", &[PORT]).await;
    seed_running(&f, &other, "payments-box", 9).await;
    let before_other = f.c.observe().await.cids[&other.cid].clone();

    let mut newest = spawn_open(&f.state, BOX, PORT, None);
    parked(&f, &mut newest).await;
    assert_eq!(f.c.io.dials()[0].cid, new.cid, "the newest Running instance is dialled");
    let flow = f.c.dial_flow(0);
    f.c.guest_sends(new_session, ControlMessage::Paired { flow });
    f.c.settle().await;
    let response = finished(newest).await.expect("the dial paired");
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);

    let mut pinned = spawn_open(&f.state, BOX, PORT, Some(&minted(BOX, 0)));
    parked(&f, &mut pinned).await;
    assert_eq!(f.c.io.dials()[1].cid, old.cid, "the pin dials that instance");
    let flow = f.c.dial_flow(1);
    f.c.guest_sends(old_session, ControlMessage::Paired { flow });
    f.c.settle().await;
    assert_eq!(finished(pinned).await.expect("paired").status(), StatusCode::SWITCHING_PROTOCOLS);

    assert_eq!(
        f.c.observe().await.cids[&other.cid],
        before_other,
        "the unrelated instance is untouched"
    );
}

// ---------------------------------------------------------------------------
// The 101 and the session's resources
// ---------------------------------------------------------------------------

/// US-OTT-1 / C2 / C5 / boundary scenario 1: the session is admitted before
/// the dial (a permit is live while the dial is pending), no response exists
/// until the guest pairs, and the response is then `101` with
/// `Connection: Upgrade` and `Upgrade: overdrive-tunnel/1`.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_101_is_sent_only_after_the_guest_paired_and_the_session_was_admitted() {
    let f = fixture(1009).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;

    let mut task = spawn_open(&f.state, BOX, PORT, None);
    parked(&f, &mut task).await;
    assert_eq!(f.state.tunnels.live_count(), 1, "the permit is held before the dial finishes");
    assert!(!task.is_finished(), "no response before the guest pairs");
    let flow = f.c.dial_flow(0);
    f.c.guest_sends(session, ControlMessage::Paired { flow });
    f.c.settle().await;
    let response = finished(task).await.expect("the dial paired");
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
    assert_eq!(
        response.headers().get(header::CONNECTION).map(axum::http::HeaderValue::as_bytes),
        Some(&b"Upgrade"[..])
    );
    assert_eq!(
        response.headers().get(header::UPGRADE).map(axum::http::HeaderValue::as_bytes),
        Some(&b"overdrive-tunnel/1"[..])
    );
}

/// US-OTT-3 / C5 (upgrade that never completes): when the connection cannot
/// be upgraded after the `101` was dispatched (here a request with no
/// upgradable connection behind it), the session drops both guest halves and
/// its permit: the slot, the quota place and the watch are released and no
/// listener was ever bound for the tunnel.
///
/// Boundary scenario: 5. Quint run: client_vanishes_mid_dial. Contract
/// shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_session_whose_upgrade_fails_releases_everything_and_binds_no_listener() {
    let f = fixture(1010).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;
    let binds_before =
        f.c.io
            .issued()
            .iter()
            .filter(|e| e.kind == crate::guest_network::flow_io::sim::SimEffectKind::BindListener)
            .count();

    let mut task = spawn_open(&f.state, BOX, PORT, None);
    parked(&f, &mut task).await;
    let flow = f.c.dial_flow(0);
    f.c.guest_sends(session, ControlMessage::Paired { flow });
    f.c.settle().await;
    drop(finished(task).await.expect("the dial paired"));
    f.c.settle().await;

    assert_eq!(f.state.tunnels.live_count(), 0, "no permit outlives the failed upgrade");
    let observed = f.c.observe().await;
    assert!(observed.cids[&lease.cid].dials.is_empty());
    assert_eq!(observed.cids[&lease.cid].held_flows, 0);
    assert_eq!(f.c.io.forwarder_inventory().live_watches, 0);
    let binds_after =
        f.c.io
            .issued()
            .iter()
            .filter(|e| e.kind == crate::guest_network::flow_io::sim::SimEffectKind::BindListener)
            .count();
    assert_eq!(binds_after, binds_before, "a tunnel creates no listening socket");
}

/// US-OTT-3 / C5 / C6 / boundary scenario 4 (late success after supervisor
/// close), Quint run `shutdown_cancels_dial_in_flight`: `serve` shutting down
/// while a dial is pending ends the dial, never answers `101`, releases the
/// slot and the quota place, and `shutdown` returns with no session live.
///
/// Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn shutdown_cancels_a_dial_in_flight_and_releases_its_place() {
    let f = fixture(1011).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;

    let mut task = spawn_open(&f.state, BOX, PORT, None);
    parked(&f, &mut task).await;
    let flow = f.c.dial_flow(0);
    let draining = {
        let tunnels = Arc::clone(&f.state.tunnels);
        tokio::spawn(async move { tunnels.shutdown().await })
    };
    f.c.settle().await;
    draining.await.expect("shutdown does not panic");
    assert_eq!(f.state.tunnels.live_count(), 0, "shutdown returns with no session live");
    let result = finished(task).await;
    assert!(
        !matches!(&result, Ok(response) if response.status() == StatusCode::SWITCHING_PROTOCOLS),
        "a dial cancelled by shutdown never becomes a 101"
    );

    f.c.guest_sends(session, ControlMessage::Paired { flow });
    let ended = f.c.observe().await;
    assert!(ended.cids[&lease.cid].dials.is_empty());
    assert_eq!(ended.cids[&lease.cid].held_flows, 0);
    assert_eq!(f.c.io.forwarder_inventory().live_watches, 0);
}

/// US-OTT-3 / boundary scenario 5, Quint run `client_vanishes_mid_dial`: a
/// handler future dropped while its dial is pending (the operator's
/// connection closed) releases the permit, the quota place and the watch, and
/// a late `Paired` yields nothing.
///
/// Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_client_that_vanishes_mid_dial_releases_the_permit_and_the_slot() {
    let f = fixture(1012).await;
    seed_service(&f, BOX, &[PORT]).await;
    let (lease, session) = f.c.active_lease(&minted(BOX, 0), &[PORT]).await;
    seed_running(&f, &lease, BOX, 1).await;

    let mut task = spawn_open(&f.state, BOX, PORT, None);
    parked(&f, &mut task).await;
    let flow = f.c.dial_flow(0);
    task.abort();
    f.c.settle().await;
    assert_eq!(f.state.tunnels.live_count(), 0);
    let ended = f.c.observe().await;
    assert!(ended.cids[&lease.cid].dials.is_empty());
    assert_eq!(ended.cids[&lease.cid].held_flows, 0);
    f.c.guest_sends(session, ControlMessage::Paired { flow });
    assert_eq!(f.c.observe().await, ended, "a late Paired changes nothing");
}
