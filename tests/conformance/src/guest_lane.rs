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

use crate::TraceHistory;
use crate::guest_world::{BootOptions, GuestWorld};

/// Where the VM driver keeps each allocation's run directory (and the console
/// log the VMM writes there).
const VM_RUN_ROOT: &str = "/run/overdrive/vm";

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
        let kit = GuestKit::provision(&default_staging_root())
            .expect("precondition: the guest kit provisions (run `cargo xtask guest-kit-prepare`)");
        let trace = TraceHistory::install_global();
        let world = GuestWorld::boot_with(
            &trace,
            BootOptions { node_file: node_file.map(str::to_owned), adapters: None },
        )
        .await;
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
    /// with the last rows.
    pub async fn wait_rows(
        &self,
        id: &str,
        bound: Duration,
        what: &str,
        done: impl Fn(&[AllocStatusRowBody]) -> bool,
    ) -> Vec<AllocStatusRowBody> {
        let deadline = tokio::time::Instant::now() + bound;
        loop {
            let status = self.world.public_api().alloc_status(id).await;
            let rows = status.map(|s| s.rows).unwrap_or_default();
            if done(&rows) {
                return rows;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "workload {id}: {what} not reached within {bound:?}; rows: {rows:#?}"
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Graceful shutdown of the server.
    pub async fn shutdown(mut self) {
        self.world.shutdown().await.expect("clean shutdown");
    }
}
