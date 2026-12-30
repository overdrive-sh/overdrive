//! A production server in a disposable guest, with the guest kit's workload
//! image and the guest application, driven through the public HTTPS API.
//!
//! [`GuestLane`] is [`GuestWorld`] plus what a test that runs a guest program
//! needs: the workload image, VM Job submission, allocation-row polling and the
//! guest console. A submission the server refuses comes back as a [`Refusal`]
//! carrying the HTTP status the operator would see.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use overdrive_control_plane::api::AllocStatusRowBody;
use overdrive_core::id::AllocationId;
use overdrive_core::vm::config::VmRunDir;
use overdrive_testing::guest_app::GUEST_PEER_GUEST_PATH;
use overdrive_testing::guest_kit::{GuestImage, GuestImageSpec, GuestKit, kvm_module_files};
use overdrive_testing::vm_fixture::default_staging_root;
use overdrive_testing::vmm_process::{
    hypervisor_argv_for_alloc, hypervisor_pid_for_alloc, no_cloud_hypervisor_process_for_alloc,
};

use crate::PublicApi;
use crate::guest_stack::{RemoteIdentity, V6ClientSpec, prepare_remote_identity};
use crate::guest_world::{BootOptions, DataDirSeed, GuestWorld, VM_RUN_ROOT};
use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse};
use overdrive_core::aggregate::WorkloadSpecInput;
use overdrive_testing::guest_app::{
    V6_APP_PORT, V6_CLIENT_ADMISSION_PORT, V6_HTTP_PROBE_PORT, V6_POPULATION_BASE_PORT,
    V6_TCP_PROBE_PORT,
};
use std::fmt::Write as _;

/// Guest RAM of every lane VM (the kit's stock kernel boots in it).
const LANE_VM_MEMORY: &str = "128MiB";

/// A submission the server refused: the HTTP status and the response body.
#[derive(Debug, Clone)]
pub struct Refusal {
    /// The HTTP status of the refusal.
    pub status: u16,
    /// The response body, as text.
    pub body: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {}: {}", self.status, self.body)
    }
}

fn retained_consoles() -> &'static Mutex<BTreeMap<String, Vec<u8>>> {
    static CONSOLES: OnceLock<Mutex<BTreeMap<String, Vec<u8>>>> = OnceLock::new();
    CONSOLES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Read observer for the production console file. The natural-exit watcher
/// removes the run directory before it emits the `ExitEvent` that makes the
/// terminal row observable, so a post-terminal path read is necessarily empty.
/// It retains only bytes the console file exposed before accepted cleanup;
/// production still owns and removes the file on its own schedule.
struct ConsoleCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ConsoleCapture {
    fn start() -> Self {
        retained_consoles().lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("guest-lane-console-capture".to_owned())
            .spawn(move || {
                while !thread_stop.load(Ordering::SeqCst) {
                    if let Ok(entries) = std::fs::read_dir(VM_RUN_ROOT) {
                        for entry in entries.flatten() {
                            let alloc = entry.file_name().to_string_lossy().into_owned();
                            let Ok(bytes) = std::fs::read(entry.path().join("console.log")) else {
                                continue;
                            };
                            if bytes.is_empty() {
                                continue;
                            }
                            let mut consoles = retained_consoles()
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            let retained = consoles.entry(alloc).or_default();
                            if bytes.len() >= retained.len() {
                                *retained = bytes;
                            }
                            drop(consoles);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
            .expect("spawn the console capture");
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for ConsoleCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The allocation id of one row.
#[must_use]
pub fn alloc_of(row: &AllocStatusRowBody) -> AllocationId {
    AllocationId::new(&row.alloc_id).expect("a valid allocation id")
}

/// The allocation's guest console so far (or what the capture retained after
/// the run directory went away).
#[must_use]
pub fn console_of(alloc: &AllocationId) -> String {
    let path = VmRunDir::for_alloc(Path::new(VM_RUN_ROOT), alloc).console_log();
    let live = std::fs::read(path).unwrap_or_default();
    let bytes = if live.is_empty() {
        retained_consoles()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&alloc.to_string())
            .cloned()
            .unwrap_or_default()
    } else {
        live
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

/// One production server in a guest with the guest kit's workload image.
pub struct GuestLane {
    world: GuestWorld,
    kit: GuestKit,
    image: GuestImage,
    _console_capture: ConsoleCapture,
}

impl GuestLane {
    /// Boot the production server and build the workload image `name` in the
    /// world's directory (the same filesystem as the data directory: the VM
    /// driver reflinks the rootfs master into it).
    pub async fn boot(name: &str) -> Self {
        Self::boot_with_node_file(name, None).await
    }

    /// As [`Self::boot`], with the node configuration file body `node_file`
    /// applied to the server (the nested-virtualization declaration lives
    /// there).
    pub async fn boot_with_node_file(name: &str, node_file: Option<&str>) -> Self {
        Self::boot_with(
            name,
            BootOptions { node_file: node_file.map(str::to_owned), adapters: None },
            None,
        )
        .await
    }

    /// As [`Self::boot`], with the persisted workload CA seeded before the first start and an
    /// external identity issued under it: the identity a remote mTLS peer presents to the guest.
    pub async fn boot_with_remote_identity(name: &str) -> (Self, RemoteIdentity) {
        let issued: Arc<Mutex<Option<RemoteIdentity>>> = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&issued);
        let seed: DataDirSeed = Arc::new(move |data_dir| {
            let slot = Arc::clone(&slot);
            Box::pin(async move {
                let identity = prepare_remote_identity(&data_dir).await;
                *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(identity);
            })
        });
        let lane = Self::boot_with(name, BootOptions::default(), Some(seed)).await;
        let identity = issued
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .expect("the seed ran before the first start");
        (lane, identity)
    }

    async fn boot_with(name: &str, options: BootOptions, seed: Option<DataDirSeed>) -> Self {
        let kit = GuestKit::provision(&default_staging_root())
            .expect("precondition: the guest kit provisions (run `cargo xtask guest-kit-prepare`)");
        let world = GuestWorld::boot_seeded(options, seed).await;
        let image = kit
            .image(
                world.root(),
                name,
                &GuestImageSpec { extra: kvm_module_files(), ..GuestImageSpec::workload() },
            )
            .expect("the workload image");
        Self { world, kit, image, _console_capture: ConsoleCapture::start() }
    }

    fn job_spec(&self, id: &str, args: &[&str], nested: bool) -> serde_json::Value {
        let mut vm = serde_json::json!({
            "command": GUEST_PEER_GUEST_PATH,
            "args": args,
            "kernel": self.kit.kernel_path,
            "rootfs": self.image.rootfs,
        });
        if nested {
            vm["nested_virtualization"] = serde_json::json!(true);
        }
        serde_json::json!({ "spec": {
            "kind": "job",
            "id": id,
            "replicas": 1,
            "resources": { "cpu": "500m", "memory": LANE_VM_MEMORY },
            "vm": vm,
        } })
    }

    async fn submit_job(&self, id: &str, args: &[&str], nested: bool) -> Result<String, Refusal> {
        let response = self
            .world
            .public_api()
            .post_json("/v1/workloads", &self.job_spec(id, args, nested))
            .await
            .expect("the submit request reaches the server");
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(Refusal { status: status.as_u16(), body });
        }
        let accepted: serde_json::Value = response.json().await.expect("decode the submit answer");
        Ok(accepted["workload_id"].as_str().expect("an accepted workload id").to_owned())
    }

    /// Deploys a VM Job whose operator command is the guest application with
    /// `args`; returns the workload id.
    pub async fn deploy_job(&self, id: &str, args: &[&str]) -> String {
        self.submit_job(id, args, false).await.unwrap_or_else(|e| panic!("deploy {id}: {e}"))
    }

    /// As [`Self::deploy_job`] with `nested_virtualization = true` in the VM
    /// declaration; the refusal is returned.
    ///
    /// # Errors
    ///
    /// The server's refusal of the submission.
    pub async fn try_deploy_nested_job(&self, id: &str, args: &[&str]) -> Result<String, Refusal> {
        self.submit_job(id, args, true).await
    }

    /// Polls until `done` holds over the workload's allocation rows, or panics
    /// with the last rows and the last failure of the status request.
    pub async fn wait_rows(
        &self,
        id: &str,
        bound: Duration,
        what: &str,
        done: impl Fn(&[AllocStatusRowBody]) -> bool,
    ) -> Vec<AllocStatusRowBody> {
        let deadline = tokio::time::Instant::now() + bound;
        loop {
            let (rows, failure) = match self.world.public_api().try_alloc_status(id).await {
                Ok(status) => (status.rows, None),
                Err(cause) => (Vec::new(), Some(cause)),
            };
            if done(&rows) {
                return rows;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "workload {id}: {what} not reached within {bound:?}; rows: {rows:#?}; last \
                 status failure: {failure:?}"
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// The public API of the running server.
    #[must_use]
    pub const fn public_api(&self) -> &PublicApi {
        self.world.public_api()
    }

    /// The world of the lane: its server is killed and rebooted through it.
    pub const fn world_mut(&mut self) -> &mut GuestWorld {
        &mut self.world
    }

    /// Submits the Service `body` describes, as `overdrive deploy` would: the probes and listeners
    /// are the production parser's output for `body` (the default startup gate included), the VM
    /// is the guest application with `args`.
    async fn deploy_service_toml(&self, id: &str, args: &[&str], body: &str) -> String {
        let service = match WorkloadSpecInput::from_toml_str(body)
            .unwrap_or_else(|error| panic!("the Service {id} spec parses: {error}"))
        {
            WorkloadSpecInput::Service(service) => service,
            other => panic!("a [service] spec parsed as {:?}", other.kind()),
        };
        let listeners: Vec<serde_json::Value> = service
            .listeners
            .iter()
            .map(|l| serde_json::json!({ "port": l.port.get(), "protocol": l.protocol.as_str() }))
            .collect();
        let request = serde_json::json!({ "spec": {
            "kind": "service",
            "id": id,
            "replicas": 1,
            "resources": { "cpu": "500m", "memory": LANE_VM_MEMORY },
            "vm": {
                "command": GUEST_PEER_GUEST_PATH,
                "args": args,
                "kernel": self.kit.kernel_path,
                "rootfs": self.image.rootfs,
            },
            "listeners": listeners,
            "startup_probes": serde_json::to_value(&service.startup_probes)
                .expect("encode the startup probes"),
            "readiness_probes": serde_json::to_value(&service.readiness_probes)
                .expect("encode the readiness probes"),
            "liveness_probes": serde_json::to_value(&service.liveness_probes)
                .expect("encode the liveness probes"),
        }});
        let response = self
            .world
            .public_api()
            .post_json("/v1/workloads", &request)
            .await
            .expect("the submit request reaches the server");
        let status = response.status();
        assert!(status.is_success(), "deploy Service {id}: {status} {:?}", response.text().await);
        id.to_owned()
    }

    /// Deploys a one-replica Service whose operator command is the guest application with `args`
    /// and which declares one TCP listener per entry of `listeners`; returns the workload id.
    pub async fn deploy_service(&self, id: &str, listeners: &[u16], args: &[&str]) -> String {
        let args_toml = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(", ");
        let mut body = format!(
            "[service]\nid = \"{id}\"\nreplicas = 1\n\n[vm]\ncommand = \"{GUEST_PEER_GUEST_PATH}\"\n\
             args = [{args_toml}]\nkernel = \"{}\"\nrootfs = \"{}\"\n\n[resources]\n\
             cpu = \"500m\"\nmemory = \"{LANE_VM_MEMORY}\"\n",
            self.kit.kernel_path.display(),
            self.image.rootfs.display(),
        );
        for port in listeners {
            write!(&mut body, "\n[[listener]]\nport = {port}\nprotocol = \"tcp\"\n")
                .expect("write listener TOML to a String");
        }
        self.deploy_service_toml(id, args, &body).await
    }

    /// Deploys the fault matrix's long-running `hold` workload as a Service.
    /// RESTART-SSOT finalizes a naturally crashed Job, while a Service below
    /// its restart ceiling places a successor. The declared listener is the
    /// Service admission shape only; the fault oracle observes the guest's
    /// outbound hold flow.
    pub async fn deploy_hold_service(&self, id: &str, args: &[&str]) -> String {
        const ADMISSION_PORT: u16 = 8080;
        let args_toml = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(", ");
        let body = format!(
            "[service]\nid = \"{id}\"\nreplicas = 1\n\n[vm]\ncommand = \"{GUEST_PEER_GUEST_PATH}\"\n\
             args = [{args_toml}]\nkernel = \"{}\"\nrootfs = \"{}\"\n\n[resources]\n\
             cpu = \"500m\"\nmemory = \"{LANE_VM_MEMORY}\"\n\n[[listener]]\n\
             port = {ADMISSION_PORT}\nprotocol = \"tcp\"\n",
            self.kit.kernel_path.display(),
            self.image.rootfs.display(),
        );
        self.deploy_service_toml(id, args, &body).await
    }

    /// Deploys the V6 peer Service with `population` listeners and its TCP and HTTP readiness
    /// probes.
    pub async fn deploy_v6_peer(&self, id: &str, population: u16) -> String {
        let mut listeners = format!(
            "[[listener]]\nport = {V6_APP_PORT}\nprotocol = \"tcp\"\n\n\
             [[listener]]\nport = {V6_TCP_PROBE_PORT}\nprotocol = \"tcp\"\n\n\
             [[listener]]\nport = {V6_HTTP_PROBE_PORT}\nprotocol = \"tcp\"\n\n"
        );
        for index in 0..population {
            write!(
                &mut listeners,
                "[[listener]]\nport = {}\nprotocol = \"tcp\"\n\n",
                V6_POPULATION_BASE_PORT + index
            )
            .expect("write listener TOML to String");
        }
        let body = format!(
            "[service]\nid = \"{id}\"\nreplicas = 1\n\n[vm]\n\
             command = \"{GUEST_PEER_GUEST_PATH}\"\nargs = [\"v6-peer\", \"{population}\"]\n\
             kernel = \"{}\"\nrootfs = \"{}\"\n\n[resources]\ncpu = \"500m\"\n\
             memory = \"{LANE_VM_MEMORY}\"\n\n{listeners}\
             [[health_check.readiness]]\ntype = \"tcp\"\nhost = \"0.0.0.0\"\n\
             port = {V6_TCP_PROBE_PORT}\ninterval_seconds = 1\ntimeout_seconds = 1\n\
             max_attempts = 30\nfailure_threshold = 1\nsuccess_threshold = 1\n\n\
             [[health_check.readiness]]\ntype = \"http\"\npath = \"/healthz\"\n\
             port = {V6_HTTP_PROBE_PORT}\ninterval_seconds = 1\ntimeout_seconds = 1\n\
             max_attempts = 30\nfailure_threshold = 1\nsuccess_threshold = 1\n",
            self.kit.kernel_path.display(),
            self.image.rootfs.display(),
        );
        let population_arg = population.to_string();
        self.deploy_service_toml(id, &["v6-peer", &population_arg], &body).await
    }

    /// Deploys the V6 client Service.
    pub async fn deploy_v6_client(&self, spec: V6ClientSpec<'_>) -> String {
        let V6ClientSpec { id, peer_name, peer_vip, off_tcp, off_udp, population, tag } = spec;
        let body = format!(
            "[service]\nid = \"{id}\"\nreplicas = 1\n\n[vm]\n\
             command = \"{GUEST_PEER_GUEST_PATH}\"\nargs = [\"v6-client\", \"{peer_name}\", \
             \"{peer_vip}\", \"{off_tcp}\", \"{off_udp}\", \"{population}\", \"{tag}\"]\n\
             kernel = \"{}\"\nrootfs = \"{}\"\n\n[resources]\ncpu = \"500m\"\n\
             memory = \"{LANE_VM_MEMORY}\"\n\n[[listener]]\n\
             port = {V6_CLIENT_ADMISSION_PORT}\nprotocol = \"tcp\"\n",
            self.kit.kernel_path.display(),
            self.image.rootfs.display(),
        );
        let (off_tcp, off_udp, population, tag) =
            (off_tcp.to_string(), off_udp.to_string(), population.to_string(), tag.to_owned());
        let peer_vip = peer_vip.to_string();
        self.deploy_service_toml(
            id,
            &["v6-client", peer_name, &peer_vip, &off_tcp, &off_udp, &population, &tag],
            &body,
        )
        .await
    }

    /// Stops a workload through the public API.
    pub async fn stop(&self, id: &str) {
        self.world.public_api().stop_workload(id).await;
    }

    /// `workload restart` through the public API; the request must be accepted.
    pub async fn restart(&self, id: &str) {
        let response = self.world.public_api().restart_workload(id).await;
        assert!(response.status().is_success(), "workload restart of {id}: {}", response.status());
    }

    /// An HTTP/1 upgrade client for the tunnel route, pinned to the running server's trust triple.
    #[must_use]
    pub fn upgrade_client(&self) -> crate::tunnel_client::UpgradeClient {
        crate::tunnel_client::UpgradeClient::from_trust_config(&self.world.trust_config_path())
            .unwrap_or_else(|error| panic!("the tunnel client builds: {error}"))
    }

    /// The workload's status snapshot.
    pub async fn snapshot(&self, id: &str) -> AllocStatusResponse {
        self.world.public_api().describe_once(id).await
    }

    /// The first allocation of `id` once it is Running.
    pub async fn running_alloc(&self, id: &str, bound: Duration) -> AllocationId {
        let rows = self
            .wait_rows(id, bound, "a Running allocation", |rows| {
                rows.iter().any(|r| r.state == AllocStateWire::Running)
            })
            .await;
        let row = rows.iter().find(|r| r.state == AllocStateWire::Running).expect("a Running row");
        alloc_of(row)
    }

    /// A Running allocation of `id` whose console satisfies `done`, with that console.
    pub async fn running_alloc_with_console(
        &self,
        id: &str,
        bound: Duration,
        done: impl Fn(&str) -> bool,
    ) -> (AllocationId, String) {
        let deadline = tokio::time::Instant::now() + bound;
        let mut last = Vec::new();
        loop {
            let rows = self.snapshot(id).await.rows;
            last.clear();
            for row in rows.iter().filter(|row| row.state == AllocStateWire::Running) {
                let alloc = alloc_of(row);
                let console = console_of(&alloc);
                if done(&console) {
                    return (alloc, console);
                }
                last.push((alloc, console));
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "workload {id}: no Running allocation reached the console outcome within \
                 {bound:?}; running consoles: {last:#?}; rows: {rows:#?}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Waits for the console of `alloc` to satisfy `done`; the error carries every console seen.
    ///
    /// # Errors
    ///
    /// The console text at the bound when `done` never held.
    pub async fn wait_console(
        &self,
        alloc: &AllocationId,
        bound: Duration,
        done: impl Fn(&str) -> bool,
    ) -> Result<String, String> {
        wait_console(alloc, bound, done).await.map_err(|console| {
            format!(
                "allocation={alloc}\n{console}\nall allocation consoles:\n{}",
                all_console_diagnostics()
            )
        })
    }

    /// Graceful shutdown of the server.
    pub async fn shutdown(mut self) {
        self.world.shutdown().await.expect("clean shutdown");
    }
}

/// The pid and argv of the live `cloud-hypervisor` process of `alloc`, or `None` when none runs.
#[must_use]
pub fn hypervisor_of(alloc: &AllocationId) -> Option<(u32, String)> {
    if no_cloud_hypervisor_process_for_alloc(alloc) {
        return None;
    }
    Some((hypervisor_pid_for_alloc(alloc), hypervisor_argv_for_alloc(alloc)))
}

/// Polls the console of `alloc` until `done` holds; the console at the bound otherwise.
///
/// # Errors
///
/// The console text when `done` never held within `bound`.
async fn wait_console(
    alloc: &AllocationId,
    bound: Duration,
    done: impl Fn(&str) -> bool,
) -> Result<String, String> {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        let console = console_of(alloc);
        if done(&console) {
            return Ok(console);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(console);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn all_console_diagnostics() -> String {
    let consoles = retained_consoles().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut output = String::new();
    for (alloc, bytes) in consoles.iter() {
        writeln!(&mut output, "--- allocation={alloc} ---").expect("write console heading");
        output.push_str(&String::from_utf8_lossy(bytes));
        if !output.ends_with('\n') {
            output.push('\n');
        }
    }
    drop(consoles);
    output
}
