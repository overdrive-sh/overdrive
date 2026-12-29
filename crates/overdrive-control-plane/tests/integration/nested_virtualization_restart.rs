//! US-NV-3 / G-2 — the nested launch gate (AC-10; ADR-0371, ND-8): a node restarted with its
//! declaration withdrawn launches no guest of an already-admitted opted-in workload, and leaves
//! plain workloads unaffected.
//!
//! Driving path (composed system, production boot twice over one data directory): the node file
//! (declares nesting) -> `run_server` -> `POST /v1/workloads` of the opted-in `nested-probe` ->
//! node shut down -> the operator removes the declaration from the file -> `run_server` again over
//! the same stores. The only replaced ports are the VMM (a `SimVmm` that counts `create` calls, a
//! decorator at the `Vmm` port), its beacon, the dataplane and the KEK, replaced in one place:
//! `node_adapters::node_adapters_with_vm`. The workload arrives through the API; nothing is seeded.
//!
//! This module is also the control plane's boot module for the VM-path tests of this binary
//! (`guest_activation_bound`, `volume_boot_probe`, `node_configuration`,
//! `nested_virtualization_admission`): `Node`, `boot`, `deploy_job`, `recording_vmm` and `vm_job`.
//! The helpers compile under `integration-tests`; the tests that need a real guest are `kvm-tests`.
//!
//! Fault stimulus: the withdrawn declaration (the reachable "does not offer" state). Outcome oracle:
//! the failed allocation row of the opted-in workload and the VMM double's `create` count for each
//! workload. Evidence tier: layer 2/3 in-process composition with `SimVmm` (control-plane logic, no
//! kernel effect), gated like every VM-fixture test.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]
#![allow(dead_code, reason = "the helpers are used by the kvm-tests importers and tests only")]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use overdrive_control_plane::api::{
    AllocStatusResponse, SubmitWorkloadRequest, SubmitWorkloadResponse,
};
use overdrive_control_plane::{ServerHandle, ServerShutdownError, load_node_config, run_server};
use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput, VmInput};
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::traits::vmm::Vmm;
use overdrive_core::vm::beacon::{BeaconConnKey, BeaconIo};
use overdrive_core::vm::config::VsockPort;
use overdrive_sim::SimVmm;
use overdrive_sim::adapters::beacon_io::SimBeaconIo;
use overdrive_testing::vm_fixture::VmFixture;

#[cfg(feature = "kvm-tests")]
use overdrive_control_plane::api::AllocStateWire;
#[cfg(feature = "kvm-tests")]
use overdrive_testing::overdrive_test;
#[cfg(feature = "kvm-tests")]
use serial_test::serial;

use super::node_adapters::{
    VmPorts, client_trusting_the_trust_triple, node_adapters_with_vm, test_config,
};

/// The drain deadline of a node's shutdown: in-flight requests complete within it.
pub(super) const DRAIN_DEADLINE: Duration = Duration::from_secs(5);

/// The contract this test pins; every failure that stands for it starts with this text.
#[cfg(feature = "kvm-tests")]
const CONTRACT: &str =
    "a withdrawn nested declaration must stop an admitted opted-in workload launching";
#[cfg(feature = "kvm-tests")]
const NESTED_ADMITTED: &str =
    "the opted-in workload must be admitted while the node declares nested virtualization";

/// A booted node and the operator's HTTPS surface onto it, authenticated by the trust triple
/// the boot wrote.
pub(super) struct Node {
    pub(super) handle: ServerHandle,
    client: reqwest::Client,
    base: String,
}

impl Node {
    /// The operator's client for a node that booted over `operator_config_dir`.
    pub(super) async fn attach(handle: ServerHandle, operator_config_dir: &Path) -> Self {
        let bound = handle.local_addr().await.expect("bound addr");
        Self {
            client: client_trusting_the_trust_triple(operator_config_dir),
            base: format!("https://localhost:{}", bound.port()),
            handle,
        }
    }

    /// Graceful shutdown within [`DRAIN_DEADLINE`].
    pub(super) async fn shutdown(self) -> Result<(), ServerShutdownError> {
        self.handle.shutdown(DRAIN_DEADLINE).await
    }

    /// `POST /v1/workloads`: the response as the server answered it.
    pub(super) async fn submit(&self, spec: SubmitSpecInput) -> reqwest::Response {
        self.client
            .post(format!("{}/v1/workloads", self.base))
            .json(&SubmitWorkloadRequest { spec })
            .send()
            .await
            .expect("POST /v1/workloads")
    }

    /// `GET /v1/allocs?job=<id>`, the route `workload describe` reads: the response as answered.
    pub(super) async fn describe_response(&self, id: &str) -> reqwest::Response {
        self.client
            .get(format!("{}/v1/allocs", self.base))
            .query(&[("job", id)])
            .send()
            .await
            .expect("GET /v1/allocs")
    }

    /// The describe snapshot of an existing workload.
    pub(super) async fn describe(&self, id: &str) -> AllocStatusResponse {
        let response = self.describe_response(id).await;
        assert_eq!(response.status(), reqwest::StatusCode::OK, "describe {id}");
        response.json().await.expect("decode the describe snapshot")
    }

    /// `POST /v1/workloads/<id>/stop`: the operator's stop, recorded.
    pub(super) async fn stop(&self, id: &str) -> reqwest::Response {
        self.client
            .post(format!("{}/v1/workloads/{id}/stop", self.base))
            .json(&serde_json::json!({}))
            .send()
            .await
            .expect("POST /v1/workloads/<id>/stop")
    }

    /// `GET /v1/nodes`: the node-health rows the operator reads.
    pub(super) async fn nodes(&self) -> overdrive_control_plane::api::NodeList {
        let response =
            self.client.get(format!("{}/v1/nodes", self.base)).send().await.expect("GET /v1/nodes");
        assert_eq!(response.status(), reqwest::StatusCode::OK, "node list");
        response.json().await.expect("decode the node list")
    }
}

/// A `Vmm` over `SimVmm` that records the allocation of every `create`. When `guest_dials` it also
/// plays the guest's READY on the coupled `SimBeaconIo` once the driver has registered the launch
/// (the token is the one the driver put on the kernel command line), so the launch reaches Running
/// as it does with a real guest. The first node start leaves `guest_dials` off: that boot only
/// proves the opted-in launch happens, and a Running simulated guest never answers the node's
/// shutdown.
struct CreateRecordingVmm {
    inner: SimVmm,
    beacon: Arc<SimBeaconIo>,
    guest_dials: bool,
    created: Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl Vmm for CreateRecordingVmm {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }

    async fn probe(&self) -> Result<(), overdrive_core::traits::vmm::VmmProbeError> {
        self.inner.probe().await
    }

    async fn create(
        &self,
        config: &overdrive_core::vm::config::VmConfig,
        cid: overdrive_core::guest_transport::GuestCid,
    ) -> overdrive_core::traits::vmm::Result<overdrive_core::traits::vmm::VmProcess> {
        self.created.lock().expect("created lock").push(config.alloc.to_string());
        let process = self.inner.create(config, cid).await?;
        if !self.guest_dials {
            return Ok(process);
        }
        let launch = config
            .cmdline
            .as_str()
            .split([' ', ','])
            .find_map(|token| token.strip_prefix("launch="))
            .expect("the platform command line carries the launch token");
        let ready = format!("READY pid=1 port=1234 launch={launch}");
        // The guest-side source vsock port of the simulated beacon connection.
        let key = BeaconConnKey { peer_cid: cid, peer_port: VsockPort::new(49_152) };
        // The driver registers the launch only after `create` returns, and that registration is
        // not observable through any test-support surface. The guest therefore dials until the
        // driver keeps its connection: the intake closes a READY that arrives before the launch
        // is registered (`NoLiveLaunch`), and the sim records that close
        // (`guest_lines_unread_at_close`), so the guest redials on that explicit signal, within
        // one overall deadline. No fixed pre-dial delay decides the outcome.
        let beacon = Arc::clone(&self.beacon);
        let pid = process.control.pid;
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            'dial: while tokio::time::Instant::now() < deadline {
                if beacon.queue_connection(key, pid, &[ready.as_str()]).is_err() {
                    // Listener not bound yet, or the previous connection is still open.
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }
                for _ in 0..50 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    if beacon.guest_lines_unread_at_close(key).is_some() {
                        continue 'dial;
                    }
                }
                return;
            }
        });
        Ok(process)
    }

    async fn terminate(
        &self,
        control: &overdrive_core::traits::vmm::VmControl,
        grace: Duration,
    ) -> overdrive_core::traits::vmm::Result<overdrive_core::traits::vmm::VmTermination> {
        self.inner.terminate(control, grace).await
    }
}

// Kept as an alias: the inlined tuple trips `clippy::type_complexity` under `-D warnings`.
type RecordingPorts = (Arc<dyn Vmm>, Arc<dyn BeaconIo + Send + Sync>, Arc<Mutex<Vec<String>>>);

pub(super) fn recording_vmm(guest_dials: bool) -> RecordingPorts {
    let created = Arc::new(Mutex::new(Vec::new()));
    let inner = SimVmm::new(Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    // A simulated VMM travels with the simulated beacon coupled to it (DG-4).
    let beacon = Arc::new(SimBeaconIo::new(inner.clone()));
    let vmm = CreateRecordingVmm {
        inner,
        beacon: Arc::clone(&beacon),
        guest_dials,
        created: Arc::clone(&created),
    };
    (Arc::new(vmm), beacon, created)
}

/// Boots `run_server` over `tmp/data` and `tmp/conf`, the node file applied through the pub
/// `load_node_config`, the VMM and beacon replaced through `node_adapters_with_vm`.
pub(super) async fn boot(
    tmp: &Path,
    node_file: &Path,
    vmm: Arc<dyn Vmm>,
    beacon: Arc<dyn BeaconIo + Send + Sync>,
) -> Node {
    let operator_config_dir = tmp.join("conf");
    let config = load_node_config(
        Some(node_file),
        test_config(tmp.join("data"), operator_config_dir.clone()),
    )
    .await
    .expect("the node file loads");
    let adapters = node_adapters_with_vm(&config, VmPorts { vmm: Some(vmm), beacon: Some(beacon) });
    let handle = run_server(config, adapters).await.expect("serve boots from the node file");
    Node::attach(handle, &operator_config_dir).await
}

pub(super) fn vm_job(id: &str, nested: bool, fixture: &VmFixture) -> JobSpecInput {
    JobSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/sbin/true".to_owned(),
            args: vec![],
            kernel: fixture.kernel_path.display().to_string(),
            rootfs: fixture.rootfs_path.display().to_string(),
            nested_virtualization: nested,
        }),
    }
}

/// `POST /v1/workloads` of the Job; the submit must be accepted.
pub(super) async fn deploy_job(node: &Node, id: &str, spec: JobSpecInput, expectation: &str) {
    let response = node.submit(SubmitSpecInput::Job(spec)).await;
    let status = response.status();
    assert!(
        status.is_success(),
        "{expectation} ({id}): the submit answered {status}: {}",
        response.text().await.unwrap_or_default()
    );
    let accepted: SubmitWorkloadResponse =
        response.json().await.expect("decode the acknowledgement");
    assert_eq!(accepted.workload_id, id, "{expectation}");
}

#[cfg(feature = "kvm-tests")]
async fn describe_until(
    node: &Node,
    id: &str,
    wanted: impl Fn(&AllocStatusResponse) -> bool,
) -> AllocStatusResponse {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let out = node.describe(id).await;
        if wanted(&out) {
            return out;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting on {id}: {out:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// AC-10, G-2, boundary 5 (restart): `nested-probe` was admitted and launched while the file
/// declared nesting; after the declaration is withdrawn and the node restarted, no guest of it is
/// launched, its allocation fails, and `plain-probe` on the same node is launched.
/// CONTRACT_SHAPE: bounded-change (the opted-in workload's allocation row; no VMM `create` for it).
#[cfg(feature = "kvm-tests")]
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn a_restart_that_withdraws_the_declaration_stops_admitted_opted_in_workloads_launching() {
    let fixture = VmFixture::provision(&overdrive_testing::vm_fixture::default_staging_root())
        .expect("fixture");
    let tmp = tempfile::Builder::new()
        .prefix("nested-restart-")
        .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
        .expect("tempdir on the staging root");
    for dir in ["data", "conf"] {
        std::fs::create_dir_all(tmp.path().join(dir)).expect("dir");
    }
    let node_file = tmp.path().join("node.toml");

    // First start: the file declares nesting; the opted-in workload is admitted and launched.
    std::fs::write(&node_file, "[node]\nnested_virtualization = true\n").expect("node file");
    let (vmm1, beacon1, created1) = recording_vmm(false);
    let first = boot(tmp.path(), &node_file, vmm1, beacon1).await;
    deploy_job(&first, "nested-probe", vm_job("nested-probe", true, &fixture), NESTED_ADMITTED)
        .await;
    let launched = tokio::time::Instant::now() + Duration::from_secs(60);
    while created1.lock().expect("lock").is_empty() {
        assert!(
            tokio::time::Instant::now() < launched,
            "the admitted opted-in workload must launch while the node declares nesting"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Every allocation id the opted-in workload has had on the first start.
    let before_restart = describe_until(&first, "nested-probe", |out| !out.rows.is_empty()).await;
    let mut nested_ids: Vec<String> =
        before_restart.rows.iter().map(|row| row.alloc_id.clone()).collect();
    first.shutdown().await.expect("clean shutdown");

    // The operator withdraws the declaration and restarts the node.
    std::fs::write(&node_file, "[node]\nregion = \"eu-west-1\"\n")
        .expect("withdraw the declaration");
    let (vmm2, beacon2, created2) = recording_vmm(true);
    let second = boot(tmp.path(), &node_file, vmm2, beacon2).await;
    deploy_job(
        &second,
        "plain-probe",
        vm_job("plain-probe", false, &fixture),
        "a plain workload must be admitted on the restarted node",
    )
    .await;

    // The opted-in workload either ends in a failed allocation (the gate) or is created by the
    // VMM (no gate); either settles the wait. Anything else (no allocation settles) is the
    // contract unmet too.
    let settle = tokio::time::Instant::now() + Duration::from_secs(60);
    let failed = loop {
        let out = second.describe("nested-probe").await;
        let created = created2.lock().expect("lock").clone();
        let created_nested = out.rows.iter().any(|row| created.contains(&row.alloc_id));
        if created_nested || out.rows.iter().any(|r| r.state == AllocStateWire::Failed) {
            break out;
        }
        assert!(
            tokio::time::Instant::now() < settle,
            "{CONTRACT}: nested-probe never reached a failed allocation naming the withdrawn \
             declaration: {out:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let created_for_nested: Vec<String> = {
        let created = created2.lock().expect("lock");
        failed.rows.iter().map(|r| r.alloc_id.clone()).filter(|id| created.contains(id)).collect()
    };
    assert!(
        created_for_nested.is_empty(),
        "{CONTRACT}: the VMM created guests for the opted-in workload on the restarted node: \
         {created_for_nested:?}"
    );
    let plain_launched = tokio::time::Instant::now() + Duration::from_secs(60);
    while created2.lock().expect("lock").is_empty() {
        assert!(tokio::time::Instant::now() < plain_launched, "plain-probe must still launch");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    nested_ids.extend(failed.rows.iter().map(|row| row.alloc_id.clone()));
    // `plain-probe` is launched and reaches a started state (not `Failed`), and the restarted
    // node's `create` calls name its allocation and none of the opted-in workload's.
    let plain = describe_until(&second, "plain-probe", |out| {
        out.rows
            .iter()
            .any(|row| matches!(row.state, AllocStateWire::Running | AllocStateWire::Terminated))
    })
    .await;
    assert!(
        plain.rows.iter().all(|row| row.state != AllocStateWire::Failed),
        "plain-probe is unaffected by the withdrawn declaration: {plain:?}"
    );
    let plain_ids: Vec<String> = plain.rows.iter().map(|row| row.alloc_id.clone()).collect();
    let created = created2.lock().expect("lock").clone();
    assert!(
        plain_ids.iter().any(|id| created.contains(id)),
        "the restarted node created a guest for plain-probe ({plain_ids:?}); created: {created:?}"
    );
    assert!(
        nested_ids.iter().all(|id| !created.contains(id)),
        "the restarted node created no guest for nested-probe ({nested_ids:?}); created: {created:?}"
    );
    second.shutdown().await.expect("clean shutdown");
}
