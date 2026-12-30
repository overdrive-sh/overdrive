//! Guest-stack transparent mTLS egress, driven through the server's public API.
//!
//! Three cases over one production server in a guest of its own: a destination outside the
//! workload mesh block is reached in the clear, a describe surfaces the VM workload's own mesh
//! address, and a status 78 after READY and EXEC is an ordinary Job result. No case installs an
//! intercept, route, address, or resolver entry; those effects come exclusively from the
//! production boot and allocation paths. The decoder of the `AF_PACKET` capture lives in
//! `overdrive_system_conformance::wire_capture` with its own tests, and the exact lifecycle
//! delta of a row in `overdrive_system_conformance::guest_stack`.

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::expect_used,
    clippy::missing_const_for_fn,
    clippy::panic,
    clippy::print_stderr,
    clippy::too_many_lines,
    clippy::unwrap_used,
    reason = "conformance fixtures fail fast, and Contract Shape declarations use exact mandated tokens"
)]

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use overdrive_control_plane::api::{
    AllocStateWire, AllocStatusResponse, AllocStatusRowBody, IssuedCertSummary, ResourcesBody,
    RestartBudget, TransitionRecord, TransitionSource, WorkloadLifecycleBody,
};
use overdrive_control_plane::veth_provisioner::WORKLOAD_SUBNET_BASE;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_transport::GuestCid;
use overdrive_core::id::AllocationId;
use overdrive_core::traits::ObservationStore as _;
use overdrive_core::traits::vmm::{
    Result as VmmResult, VmControl, VmProcess, VmTermination, Vmm, VmmProbeError,
};
use overdrive_core::transition_reason::TerminalCondition;
use overdrive_core::vm::config::VmConfig;
use overdrive_core::{SpiffeId, TransitionReason, aggregate::WorkloadKind};
use overdrive_netlink::{Client as NetlinkClient, block_on_host_netlink};
use overdrive_store_local::LocalObservationStore;
use overdrive_system_conformance::PublicApi;
use overdrive_system_conformance::guest_stack::assert_exact_lifecycle_delta;
use overdrive_system_conformance::guest_world::{BootOptions, GuestWorld, staging_tempdir};
use overdrive_testing::cidr_lease::TestCidrLease;
use overdrive_testing::netns::NetNs;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{
    VmFixture, build_spin_binary, build_static_binary, default_staging_root,
    stage_rootfs_with_extra_binary,
};

const NON_MESH_REQUEST: &[u8] =
    b"GTI_NON_MESH_REQUEST_plaintext_passthrough_outside_workload_subnet_0201";
const NON_MESH_RESPONSE: &[u8] =
    b"GTI_NON_MESH_RESPONSE_distinct_clear_reply_reaches_guest_unchanged_0201";
const OPERATOR_MARKER: &str = "/gti-operator-action-ran";
const OPERATOR_CONSOLE_MARKER: &str = "GTI_OPERATOR_ACTION_RAN";

struct VmmSpawnCut {
    config: VmConfig,
    release: tokio::sync::oneshot::Sender<()>,
}

type VmmCutReceiver = Arc<std::sync::Mutex<Receiver<VmmSpawnCut>>>;

struct FailureObservedVmm {
    inner: Arc<dyn Vmm>,
    spawn_cut: Sender<VmmSpawnCut>,
    created: Sender<VmControl>,
    boundary_observed: Sender<GuestBoundaryObservation>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct GuestBeaconTrace {
    ready: usize,
    exec: usize,
    exit: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GuestBoundaryObservation {
    alloc: AllocationId,
    operator_action: bool,
    beacon: GuestBeaconTrace,
}

fn guest_beacon_trace(console: &str) -> GuestBeaconTrace {
    GuestBeaconTrace {
        ready: console.matches("overdrive-init: beacon boundary tx READY").count(),
        exec: console.matches("overdrive-init: beacon boundary rx EXEC").count(),
        exit: console.matches("overdrive-init: beacon boundary tx EXIT").count(),
    }
}

#[async_trait]
impl Vmm for FailureObservedVmm {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }

    async fn probe(&self) -> Result<(), VmmProbeError> {
        self.inner.probe().await
    }

    async fn create(&self, config: &VmConfig, cid: GuestCid) -> VmmResult<VmProcess> {
        let (release, wait) = tokio::sync::oneshot::channel();
        self.spawn_cut.send(VmmSpawnCut { config: config.clone(), release }).map_err(|_| {
            overdrive_core::traits::vmm::VmmError::create(
                "failure observer disappeared before VMM spawn",
            )
        })?;
        wait.await.map_err(|_| {
            overdrive_core::traits::vmm::VmmError::create(
                "failure observer did not acknowledge capture-ready before VMM spawn",
            )
        })?;
        let process = self.inner.create(config, cid).await?;
        self.created.send(process.control.clone()).map_err(|_| {
            overdrive_core::traits::vmm::VmmError::create(
                "failure observer disappeared after VMM spawn",
            )
        })?;
        let VmProcess { control, mut exit, diagnostics } = process;
        let alloc = config.alloc.clone();
        let rootfs = config.rootfs.clone_dest().to_path_buf();
        let console = config.run_dir.console_log();
        let boundary_observed = self.boundary_observed.clone();
        let (exit_tx, exit_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            if let Some(ending) = exit.recv().await {
                let console = std::fs::read_to_string(console).unwrap_or_default();
                let _ = boundary_observed.send(GuestBoundaryObservation {
                    alloc,
                    operator_action: console.contains(OPERATOR_CONSOLE_MARKER)
                        || ext4_path_exists(&rootfs, OPERATOR_MARKER),
                    beacon: guest_beacon_trace(&console),
                });
                let _ = exit_tx.send(ending);
            }
        });
        Ok(VmProcess {
            control,
            exit: overdrive_core::traits::vmm::VmExitWatch::new(exit_rx),
            diagnostics,
        })
    }

    async fn terminate(&self, control: &VmControl, grace: Duration) -> VmmResult<VmTermination> {
        self.inner.terminate(control, grace).await
    }
}

fn ext4_path_exists(rootfs: &Path, path: &str) -> bool {
    let output = Command::new("debugfs")
        .args(["-R", &format!("stat {path}")])
        .arg(rootfs)
        .output()
        .expect("inspect guest rootfs with debugfs");
    output.status.success()
        && !String::from_utf8_lossy(&output.stderr).contains("File not found")
        && String::from_utf8_lossy(&output.stdout).contains("Inode:")
}

fn assert_guest_boundary(
    observations: &Receiver<GuestBoundaryObservation>,
    expected_alloc: &str,
    expected_operator_action: bool,
    expected_beacon: GuestBeaconTrace,
) {
    let observed = observations
        .recv_timeout(Duration::from_secs(30))
        .expect("VMM cleanup emits the exact guest-boundary observation before clone deletion");
    assert_eq!(observed.alloc.to_string(), expected_alloc);
    assert_eq!(
        observed.operator_action, expected_operator_action,
        "operator marker complement for allocation {expected_alloc}",
    );
    assert_eq!(
        observed.beacon, expected_beacon,
        "the real guest boundary must expose the exact READY/EXEC/EXIT history",
    );
}

fn build_exit_78_binary(tmp: &Path) -> PathBuf {
    build_static_binary(
        tmp,
        "gti-exit-78",
        r#"
use std::time::Duration;
use std::fs::OpenOptions;
use std::io::Write;

fn main() {
    eprintln!("GTI_OPERATOR_ACTION_RAN");
    let mut marker = OpenOptions::new().create_new(true).write(true)
        .open("/gti-operator-action-ran").unwrap();
    marker.write_all(b"READY then EXEC reached operator action\n").unwrap();
    marker.sync_all().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    std::process::exit(78);
}
"#,
    )
}

fn build_non_mesh_guest(tmp: &Path, destination: SocketAddr) -> PathBuf {
    let response_len = NON_MESH_RESPONSE.len();
    let source = format!(
        r#"
use std::io::{{Read, Write}};
use std::net::TcpStream;
use std::time::Duration;

fn main() {{
    // Give the operator-side test time to observe Running before the dial.
    std::thread::sleep(Duration::from_secs(2));
    let mut stream = TcpStream::connect("{destination}").unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    stream.write_all(&{NON_MESH_REQUEST:?}).unwrap();
    stream.flush().unwrap();
    let mut got = vec![0_u8; {response_len}];
    if stream.read_exact(&mut got).is_err() || got != {NON_MESH_RESPONSE:?} {{
        std::process::exit(43);
    }}
}}
"#,
    );
    build_static_binary(tmp, "gti-non-mesh-guest", &source)
}

/// The server's observation of the failure-observed VMM: the capture-ready cuts, the created
/// control of each VMM, and the guest-boundary observation at each VMM's exit.
struct FailureObservation {
    cuts: VmmCutReceiver,
    created: Receiver<VmControl>,
    boundary: Receiver<GuestBoundaryObservation>,
}

/// Boot options whose `Vmm` is the real Cloud Hypervisor adapter behind the observing decorator.
/// The adjustment is applied at every boot of the world.
fn failure_observed_boot() -> (BootOptions, FailureObservation) {
    let (spawn_cut, cuts) = std::sync::mpsc::channel();
    let (created_tx, created) = std::sync::mpsc::channel();
    let (boundary_tx, boundary) = std::sync::mpsc::channel();
    let options = BootOptions {
        node_file: None,
        adapters: Some(Arc::new(move |mut adapters| {
            adapters.vm.vmm = Arc::new(FailureObservedVmm {
                inner: Arc::new(overdrive_host::CloudHypervisorVmm::new()),
                spawn_cut: spawn_cut.clone(),
                created: created_tx.clone(),
                boundary_observed: boundary_tx.clone(),
            });
            adapters
        })),
    };
    (options, FailureObservation { cuts: Arc::new(std::sync::Mutex::new(cuts)), created, boundary })
}

async fn genuine_pre_change_contract(
    observation_db: &Path,
    scratch: &Path,
    workload_id: &str,
    spec_digest: &str,
    expected_guest_addr: Ipv4Addr,
) -> AllocStatusResponse {
    // Take an instantaneous CoW snapshot of the production observation DB.
    // The resulting handle is independent of the HTTP response under test and
    // cannot inherit a collateral API projection change from that response.
    let observation_snapshot = scratch.join("observation-pre-change-contract.redb");
    let copied = Command::new("cp")
        .arg("--reflink=always")
        .arg(observation_db)
        .arg(&observation_snapshot)
        .status()
        .expect("snapshot the production observation database");
    assert!(copied.success(), "production observation database snapshot must succeed");

    let observations = LocalObservationStore::open(&observation_snapshot)
        .expect("open the independent observation snapshot");
    let rows = observations.alloc_status_rows().await.expect("read durable allocation rows");
    let [raw] = rows.as_slice() else {
        panic!("pre-change contract requires exactly one durable allocation row; got {rows:#?}");
    };
    assert_eq!(raw.workload_id.to_string(), workload_id);
    assert_eq!(raw.state, overdrive_core::traits::observation_store::AllocState::Running);
    assert_eq!(raw.kind, WorkloadKind::Job);
    assert_eq!(
        raw.workload_addr,
        Some(expected_guest_addr),
        "the durable production fact must be the VM guest address"
    );
    assert!(raw.terminal.is_none());
    assert!(raw.stderr_tail.is_none());
    assert!(raw.last_terminated.is_none());

    let logical_at = format!("(c={},w={})", raw.updated_at.counter, raw.updated_at.writer);
    let state = AllocStateWire::from(raw.state);
    let last_transition = raw.reason.clone().map(|reason| TransitionRecord {
        from: None,
        to: state,
        reason,
        source: TransitionSource::Reconciler,
        at: logical_at.clone(),
    });
    let row = AllocStatusRowBody {
        alloc_id: raw.alloc_id.to_string(),
        workload_id: raw.workload_id.to_string(),
        node_id: raw.node_id.to_string(),
        state,
        reason: raw.reason.clone(),
        resources: ResourcesBody {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(134_217_728),
        },
        // This is the genuine pre-step API contract: every durable input is
        // projected independently, while the one field that did not exist in
        // the pre-change response is absent.
        workload_addr: None,
        started_at: Some(logical_at),
        exit_code: None,
        last_transition,
        error: raw.detail.clone(),
        restart_count: raw.restart_count,
        last_terminated: None,
        terminal: None,
        network_cleanup_pending: false,
        svid_issue_failures: 0,
        last_svid_issue_failure: None,
    };

    let expected_spiffe = SpiffeId::for_workload(&raw.workload_id);
    let issued_rows =
        observations.issued_certificate_rows().await.expect("read durable certificate audit rows");
    let issued = issued_rows
        .iter()
        .filter(|candidate| candidate.spiffe_id == expected_spiffe)
        .max_by_key(|candidate| candidate.issuance_ordinal)
        .expect("production issuance audit contains the Running allocation identity");
    let issued_certificate = IssuedCertSummary {
        serial: issued.serial.clone(),
        spiffe_id: issued.spiffe_id.clone(),
        issuer_serial: issued.issuer_serial.clone(),
        not_after: issued.not_after,
    };

    AllocStatusResponse {
        workload_id: Some(workload_id.to_owned()),
        spec_digest: Some(spec_digest.to_owned()),
        replicas_desired: 1,
        replicas_running: 1,
        rows: vec![row],
        restart_budget: Some(RestartBudget { used: 0, max: 5, exhausted: false }),
        kind: Some(WorkloadKind::Job),
        vip: None,
        listeners: Vec::new(),
        issued_certificates: vec![issued_certificate],
        probes: Vec::new(),
        probe_results: Vec::new(),
        capacity_wait: None,
        ordinals_exhausted: false,
        volume: None,
        lifecycle: WorkloadLifecycleBody::Declared,
    }
}

async fn poll_until_issued_identity(
    api: &PublicApi,
    workload_id: &str,
    budget: Duration,
) -> IssuedCertSummary {
    let expected = SpiffeId::new(&format!("spiffe://overdrive.local/workload/{workload_id}"))
        .expect("allocation-shaped SPIFFE ID");
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        let described = api.describe_once(workload_id).await;
        if let Some(summary) =
            described.issued_certificates.into_iter().find(|summary| summary.spiffe_id == expected)
        {
            return summary;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "production IdentityMgr must issue and audit {expected} while the allocation is Running"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn receive_vmm_cut(cuts: &VmmCutReceiver) -> VmmSpawnCut {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let received = cuts.lock().expect("VMM capture receiver mutex is not poisoned").try_recv();
        match received {
            Ok(cut) => return cut,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the production VM reaches the capture-ready cut within 30s"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                panic!("the VMM capture channel remains connected until the cut is released")
            }
        }
    }
}

async fn release_vmm_without_capture(cuts: &VmmCutReceiver) -> VmConfig {
    let cut = receive_vmm_cut(cuts).await;
    let config = cut.config.clone();
    cut.release.send(()).expect("release the real VMM spawn");
    config
}

async fn durable_alloc_snapshot(
    observation_db: &Path,
    scratch: &Path,
    alloc_id: &str,
    label: &str,
    ordinal: u64,
) -> Option<overdrive_core::traits::observation_store::AllocStatusRow> {
    let snapshot = scratch.join(format!("{label}-{ordinal}.redb"));
    let copied = Command::new("cp")
        .arg("--reflink=always")
        .arg(observation_db)
        .arg(&snapshot)
        .status()
        .expect("snapshot the production observation database");
    assert!(copied.success(), "observation database snapshot succeeds");
    let observations = LocalObservationStore::open(&snapshot).expect("open observation snapshot");
    let row = observations
        .alloc_status_rows()
        .await
        .expect("read durable allocation rows")
        .into_iter()
        .find(|row| row.alloc_id.as_str() == alloc_id);
    drop(observations);
    std::fs::remove_file(snapshot).expect("remove consumed observation snapshot");
    row
}

/// A host-routable plaintext endpoint that is not local to the host: a
/// namespace behind a veth, addressed from a `TestCidrLease` (the
/// `10.250.0.0/16` fixture pool, disjoint from the production workload
/// subnet). The host's FIB route type for `address` is `unicast`.
struct RemoteNonMeshEndpoint {
    address: Ipv4Addr,
    namespace: NetNs,
    host_link: String,
    _lease: TestCidrLease,
}

impl RemoteNonMeshEndpoint {
    fn create() -> Self {
        let lease = TestCidrLease::acquire("guest-stack-non-mesh-endpoint")
            .expect("lease a fixture CIDR for the non-mesh endpoint");
        let namespace = NetNs::create("gti-nonmesh").expect("create non-mesh endpoint netns");
        let host_link = "gtinm-h".to_owned();
        let peer_link = "gtinm-p".to_owned();
        let prefix = lease.prefix_len();
        let gateway = lease.host_gateway();
        let (host, peer, ns_name) = (host_link.clone(), peer_link.clone(), namespace.name.clone());
        block_on_host_netlink(|| async move {
            let client = NetlinkClient::new()?;
            // A veth end left by an aborted run would collide on the name.
            client.del_link(&host).await?;
            client.add_veth_pair(&host, &peer).await?;
            client.move_link_to_netns(&peer, &ns_name).await?;
            client.add_addr(&host, gateway, prefix).await?;
            client.set_link_up(&host).await
        })
        .expect("build the non-mesh endpoint veth");
        namespace
            .assign_ip_and_up(&peer_link, &format!("{}/{prefix}", lease.workload_addr()))
            .expect("address the non-mesh endpoint veth");
        Self { address: lease.workload_addr(), namespace, host_link, _lease: lease }
    }

    /// Bind a plaintext listener inside the endpoint namespace. A socket
    /// belongs to the namespace it was created in, so a short-lived thread
    /// enters it, binds, and hands the listener back.
    fn bind_listener(&self) -> TcpListener {
        use std::os::fd::AsRawFd as _;
        let ns_file = std::fs::File::open(format!("/var/run/netns/{}", self.namespace.name))
            .expect("open non-mesh endpoint netns");
        let address = self.address;
        std::thread::spawn(move || {
            // SAFETY: setns on this thread's own namespace association with a
            // valid netns fd; the thread exits right after the bind.
            let rc = unsafe { libc::setns(ns_file.as_raw_fd(), libc::CLONE_NEWNET) };
            assert_eq!(rc, 0, "enter non-mesh endpoint netns: {}", std::io::Error::last_os_error());
            TcpListener::bind((address, 0)).expect("bind non-mesh plaintext endpoint")
        })
        .join()
        .expect("bind thread")
    }
}

impl Drop for RemoteNonMeshEndpoint {
    fn drop(&mut self) {
        let host = self.host_link.clone();
        let _ =
            block_on_host_netlink(|| async move { NetlinkClient::new()?.del_link(&host).await });
    }
}

/// S-GTI-04 — a destination outside the workload mesh block is classified
/// NonMesh and reached unchanged over a clear TCP connection.
///
/// Outcome anchor: DISCUSS Elevator Pitch
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_guest_reaches_a_non_mesh_destination_in_the_clear() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision shared VM fixture");
    let tmp = staging_tempdir("gti-non-mesh-");
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();

    // The endpoint must be a destination the host reaches over a unicast
    // route: the guest-flow owner refuses every destination the host kernel
    // would deliver locally, including the host's own interface addresses
    // (ADR-0167). So the plaintext listener lives in its own namespace behind
    // a veth, on a lease from the test pool disjoint from the workload subnet.
    let remote = RemoteNonMeshEndpoint::create();
    assert!(
        !WORKLOAD_SUBNET_BASE.contains(&remote.address),
        "non-mesh fixture endpoint must be outside {WORKLOAD_SUBNET_BASE}, got {}",
        remote.address
    );
    let listener = remote.bind_listener();
    listener.set_nonblocking(true).expect("make non-mesh accept bounded");
    let destination = listener.local_addr().expect("non-mesh endpoint address");
    let endpoint = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
                    let mut got = vec![0_u8; NON_MESH_REQUEST.len()];
                    stream.read_exact(&mut got).unwrap();
                    stream.write_all(NON_MESH_RESPONSE).unwrap();
                    stream.flush().unwrap();
                    return got;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "guest must connect to the non-mesh endpoint within 30s"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept non-mesh endpoint: {error}"),
            }
        }
    });

    let guest = build_non_mesh_guest(tmp.path(), destination);
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &guest, "gti-non-mesh-guest");
    let id = api
        .deploy_vm_job("gti-non-mesh", "/sbin/gti-non-mesh-guest", &fixture.kernel_path, &rootfs)
        .await;
    let running = api
        .poll_until_running(&id, Duration::from_secs(60))
        .await
        .rows
        .into_iter()
        .next()
        .expect("one Running non-mesh VM row");
    let terminal = api.poll_until_terminal(&id, Duration::from_secs(60)).await;
    let endpoint_result = endpoint.join();
    let terminal = terminal.rows.into_iter().next().expect("one terminal non-mesh VM row");
    world.shutdown().await.expect("clean mTLS serve shutdown");

    let received = endpoint_result.expect("join non-mesh plaintext endpoint");
    assert_eq!(
        received, NON_MESH_REQUEST,
        "plain endpoint must receive the guest-authored bytes unchanged"
    );
    assert_eq!(
        terminal.state,
        AllocStateWire::Terminated,
        "the guest terminates cleanly only after receiving the distinct clear response unchanged"
    );
    // Observable universe: every field of AllocStatusRowBody. The byte oracle
    // above plus the exact lifecycle delta and complete complement close the
    // non-mesh behavior surface.
    assert_exact_lifecycle_delta(&running, &terminal);
}

/// S-GTI-07 — workload describe surfaces the VM's canonical shared-network
/// address.
///
/// The response is compared with a pre-change contract reconstructed from a CoW snapshot of the
/// production durable inputs plus exactly the one permitted `workload_addr` fact. The render of
/// the response is the CLI's own surface and is asserted in the CLI suite
/// (`render_workload_describe_surfaces_the_persisted_canonical_address`).
///
/// Outcome anchor: DISCUSS Elevator Pitch
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_operator_sees_the_microvm_workloads_own_mesh_address_not_its_transit_hop() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision shared VM fixture");
    let tmp = staging_tempdir("gti-describe-");
    let spin = build_spin_binary(tmp.path());
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &spin, "gti-spin");
    let mut world = GuestWorld::boot().await;
    let api = world.public_api();

    let body = serde_json::json!({ "spec": {
        "kind": "job",
        "id": "gti-describe",
        "replicas": 1,
        "resources": { "cpu": "500m", "memory": "128MiB" },
        "vm": {
            "command": "/sbin/gti-spin",
            "args": [],
            "kernel": fixture.kernel_path,
            "rootfs": rootfs,
        },
    } });
    let response =
        api.post_json("/v1/workloads", &body).await.expect("deploy long-lived VM for describe");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let acknowledgement: serde_json::Value =
        response.json().await.expect("decode the submit answer");
    assert_eq!(acknowledgement["workload_id"], "gti-describe");
    assert_eq!(acknowledgement["outcome"], "inserted");
    let workload_id = "gti-describe";
    let spec_digest =
        acknowledgement["spec_digest"].as_str().expect("an acknowledged spec digest").to_owned();

    let running = api.poll_until_running(workload_id, Duration::from_secs(60)).await;
    let _ = running.rows.first().expect("one Running VM row");
    let _ = poll_until_issued_identity(api, workload_id, Duration::from_secs(10)).await;
    let described = api.describe_once(workload_id).await;

    let row = described.rows.first().expect("one Running VM row");
    let guest_addr = row.workload_addr.expect("Running VM exposes its canonical address");
    assert_eq!(
        row.workload_addr,
        Some(guest_addr),
        "describe must project the persisted shared-network address"
    );
    // Response observable universe: the entire serialized API snapshot. The
    // pre-change contract is independently reconstructed from a CoW snapshot
    // of the production durable inputs; it never reads or clones this
    // post-change HTTP result. Add exactly the one permitted workload_addr
    // fact, then require whole-response equality.
    let pre_change_contract = genuine_pre_change_contract(
        &world.data_dir().join("observation.redb"),
        tmp.path(),
        workload_id,
        &spec_digest,
        guest_addr,
    )
    .await;
    assert_eq!(
        described.rows.len(),
        pre_change_contract.rows.len(),
        "the response lists exactly the one durable allocation"
    );
    let mut expected_post_change = pre_change_contract.clone();
    expected_post_change.rows[0].workload_addr = Some(guest_addr);
    let post_change = serde_json::to_value(&described).expect("post-change snapshot JSON");
    let expected_post_change = serde_json::to_value(&expected_post_change)
        .expect("independent expected post-change snapshot JSON");
    assert_eq!(
        post_change, expected_post_change,
        "adding workload_addr must leave the complete pre-change response complement unchanged"
    );

    api.stop_workload(workload_id).await;
    let _ = api.poll_until_terminal(workload_id, Duration::from_secs(30)).await;
    world.shutdown().await.expect("clean mTLS serve shutdown");
}

/// S-GTI-08b — status 78 after READY and EXEC is an ordinary Job result.
/// Outcome anchor: DISCUSS Elevator Pitch
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_exit_78_after_ready_is_an_ordinary_result() {
    let fixture = VmFixture::provision(&default_staging_root()).expect("provision VM fixture");
    let tmp = staging_tempdir("gti-exit-78-");
    let exit_78 = build_exit_78_binary(tmp.path());
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &exit_78, "gti-exit-78");
    let (options, observation) = failure_observed_boot();
    let FailureObservation { cuts, created, boundary: marker_observed } = observation;
    let mut world = GuestWorld::boot_with(options).await;
    let api = world.public_api();
    let id =
        api.deploy_vm_job("gti-exit-78", "/sbin/gti-exit-78", &fixture.kernel_path, &rootfs).await;
    let _config = release_vmm_without_capture(&cuts).await;
    let _control = created.recv_timeout(Duration::from_secs(30)).expect("observe exit-78 VMM");
    let running = api.poll_until_running(&id, Duration::from_secs(60)).await;
    assert_eq!(running.rows[0].restart_count, 0);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let final_row = loop {
        let described = api.describe_once(&id).await;
        if let Some(row) = described.rows.first()
            && row.state == AllocStateWire::Failed
            && row.exit_code == Some(78)
        {
            break row.clone();
        }
        assert!(tokio::time::Instant::now() < deadline, "exit 78 must finalize within 60s");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(
        matches!(
            final_row.reason,
            Some(TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(78),
                signal: None,
                ..
            })
        ),
        "post-READY EXIT 78 remains the guest's ordinary operator result: {:?}",
        final_row.reason
    );
    assert_eq!(final_row.exit_code, Some(78));
    let durable = durable_alloc_snapshot(
        &world.data_dir().join("observation.redb"),
        tmp.path(),
        &final_row.alloc_id,
        "exit-78-final",
        1,
    )
    .await
    .expect("durable exit-78 allocation row");
    assert_eq!(durable.terminal, Some(TerminalCondition::Failed { exit_code: Some(78) }));
    assert_eq!(final_row.restart_count, 0);
    assert!(final_row.started_at.is_some(), "READY produced the prior Running row");
    assert_guest_boundary(
        &marker_observed,
        &final_row.alloc_id,
        true,
        GuestBeaconTrace { ready: 1, exec: 1, exit: 1 },
    );
    world.shutdown().await.expect("clean exit-78 server shutdown");
}
