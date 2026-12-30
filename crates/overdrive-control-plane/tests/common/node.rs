//! The control plane's boot module for the VM-path tests of this binary
//! (`nested_virtualization_restart`, `guest_activation_bound`, `volume_boot_probe`,
//! `node_configuration`, `nested_virtualization_admission`, `operator_tunnel_refusals`,
//! `trust_triple_survives_shutdown`): [`Node`], [`boot`], [`deploy_job`], and, for the tests that
//! need a real guest (`kvm-tests`), [`recording_vmm`] and [`vm_job`].
//!
//! The VMM and its beacon are replaced in one place, `node_adapters::node_adapters_with_vm`; the
//! workload arrives through the API, nothing is seeded. The items the `kvm-tests` tests alone call
//! carry the `kvm-tests` cfg, so the module compiles warning-free under `integration-tests`.
//!
//! `#[path]`-included into the integration binary only.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::api::{
    AllocStatusResponse, IdempotencyOutcome, SubmitWorkloadRequest, SubmitWorkloadResponse,
};
use overdrive_control_plane::{ServerHandle, ServerShutdownError, load_node_config, run_server};
use overdrive_core::aggregate::JobSpecInput;
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::traits::vmm::Vmm;
use overdrive_core::vm::beacon::BeaconIo;

#[cfg(feature = "kvm-tests")]
use std::sync::Mutex;

#[cfg(feature = "kvm-tests")]
use overdrive_core::aggregate::{DriverInput, ResourcesInput, VmInput};
#[cfg(feature = "kvm-tests")]
use overdrive_core::byte_size::ByteSize;
#[cfg(feature = "kvm-tests")]
use overdrive_core::cpu_quantity::CpuQuantity;
#[cfg(feature = "kvm-tests")]
use overdrive_core::vm::beacon::BeaconConnKey;
#[cfg(feature = "kvm-tests")]
use overdrive_core::vm::config::VsockPort;
#[cfg(feature = "kvm-tests")]
use overdrive_sim::SimVmm;
#[cfg(feature = "kvm-tests")]
use overdrive_sim::adapters::beacon_io::SimBeaconIo;
#[cfg(feature = "kvm-tests")]
use overdrive_testing::vm_fixture::VmFixture;

use super::node_adapters::{
    VmPorts, client_trusting_the_trust_triple, node_adapters_with_vm, test_config,
};

/// The drain deadline of a node's shutdown: in-flight requests complete within it.
pub const DRAIN_DEADLINE: Duration = Duration::from_secs(5);

/// A booted node and the operator's HTTPS surface onto it, authenticated by the trust triple
/// the boot wrote.
pub struct Node {
    pub handle: ServerHandle,
    client: reqwest::Client,
    base: String,
}

impl Node {
    /// The operator's client for a node that booted over `operator_config_dir`.
    pub async fn attach(handle: ServerHandle, operator_config_dir: &Path) -> Self {
        let bound = handle.local_addr().await.expect("bound addr");
        Self {
            client: client_trusting_the_trust_triple(operator_config_dir),
            base: format!("https://localhost:{}", bound.port()),
            handle,
        }
    }

    /// The operator's URL for `path` (starting with `/`) on this node.
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// Graceful shutdown within [`DRAIN_DEADLINE`].
    pub async fn shutdown(self) -> Result<(), ServerShutdownError> {
        self.handle.shutdown(DRAIN_DEADLINE).await
    }

    /// `POST /v1/workloads`: the response as the server answered it.
    pub async fn submit(&self, spec: SubmitSpecInput) -> reqwest::Response {
        self.client
            .post(format!("{}/v1/workloads", self.base))
            .json(&SubmitWorkloadRequest { spec })
            .send()
            .await
            .expect("POST /v1/workloads")
    }

    /// `GET <path>` (starting with `/`): the response as the server answered it.
    pub async fn get(&self, path: &str) -> reqwest::Response {
        self.client.get(self.url(path)).send().await.expect("operator GET")
    }

    /// `POST <path>` (starting with `/`) with `body` as JSON: the response as answered.
    pub async fn post_json<T: serde::Serialize + Sync + ?Sized>(
        &self,
        path: &str,
        body: &T,
    ) -> reqwest::Response {
        self.client.post(self.url(path)).json(body).send().await.expect("operator POST")
    }

    /// `GET /v1/allocs?job=<id>`, the route `workload describe` reads: the response as answered.
    pub async fn describe_response(&self, id: &str) -> reqwest::Response {
        self.client
            .get(format!("{}/v1/allocs", self.base))
            .query(&[("job", id)])
            .send()
            .await
            .expect("GET /v1/allocs")
    }

    /// The describe snapshot of an existing workload.
    pub async fn describe(&self, id: &str) -> AllocStatusResponse {
        let response = self.describe_response(id).await;
        assert_eq!(response.status(), reqwest::StatusCode::OK, "describe {id}");
        response.json().await.expect("decode the describe snapshot")
    }

    /// `POST /v1/workloads/<id>/stop`: the operator's stop, recorded.
    #[cfg(feature = "kvm-tests")]
    pub async fn stop(&self, id: &str) -> reqwest::Response {
        self.client
            .post(format!("{}/v1/workloads/{id}/stop", self.base))
            .json(&serde_json::json!({}))
            .send()
            .await
            .expect("POST /v1/workloads/<id>/stop")
    }

    /// `GET /v1/nodes`: the node-health rows the operator reads.
    pub async fn nodes(&self) -> overdrive_control_plane::api::NodeList {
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
#[cfg(feature = "kvm-tests")]
struct CreateRecordingVmm {
    inner: SimVmm,
    beacon: Arc<SimBeaconIo>,
    guest_dials: bool,
    created: Arc<Mutex<Vec<String>>>,
}

#[cfg(feature = "kvm-tests")]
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
#[cfg(feature = "kvm-tests")]
type RecordingPorts = (Arc<dyn Vmm>, Arc<dyn BeaconIo + Send + Sync>, Arc<Mutex<Vec<String>>>);

#[cfg(feature = "kvm-tests")]
pub fn recording_vmm(guest_dials: bool) -> RecordingPorts {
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

/// Boots `run_server` over `tmp/data` and `tmp/conf` (created when absent), the node file applied
/// through the pub `load_node_config`, the VMM and beacon replaced through `node_adapters_with_vm`.
///
/// The base configuration is `test_config` (`127.0.0.1:0`, the `lo` dataplane, kernel-assigned
/// vsock ports), not the production `ServerConfig` default; the node file is applied over it.
pub async fn boot(
    tmp: &Path,
    node_file: &Path,
    vmm: Arc<dyn Vmm>,
    beacon: Arc<dyn BeaconIo + Send + Sync>,
) -> Node {
    let data_dir = tmp.join("data");
    let operator_config_dir = tmp.join("conf");
    for dir in [&data_dir, &operator_config_dir] {
        std::fs::create_dir_all(dir).expect("create the node's directory");
    }
    let config =
        load_node_config(Some(node_file), test_config(data_dir, operator_config_dir.clone()))
            .await
            .expect("the node file loads");
    let adapters = node_adapters_with_vm(&config, VmPorts { vmm, beacon });
    let handle = run_server(config, adapters).await.expect("serve boots from the node file");
    Node::attach(handle, &operator_config_dir).await
}

#[cfg(feature = "kvm-tests")]
pub fn vm_job(id: &str, nested: bool, fixture: &VmFixture) -> JobSpecInput {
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

/// `POST /v1/workloads` of the Job; the submit must be accepted as a fresh insert.
pub async fn deploy_job(node: &Node, id: &str, spec: JobSpecInput, expectation: &str) {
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
    assert_eq!(
        accepted.outcome,
        IdempotencyOutcome::Inserted,
        "{expectation} ({id}): the deploy must be accepted as a fresh insert"
    );
}
