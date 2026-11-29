//! Service VM deploy-lane acceptance tests.

#![allow(
    clippy::doc_markdown,
    reason = "the required per-test CONTRACT_SHAPE declaration is a literal protocol marker"
)]
#![cfg_attr(
    not(feature = "integration-tests"),
    allow(
        dead_code,
        unused_imports,
        reason = "S-SVM-23 boots a real `serve` (real phase-1 forwarder probe and vsock \
                  listeners), so it and its helpers are integration-tests only"
    )
)]

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, State};
use axum::http::header;
use axum::routing::post;
use axum_server::tls_rustls::RustlsConfig;
use overdrive_cli::commands::deploy::DeployArgs;
use overdrive_cli::commands::serve::{ServeArgs, ServeHandle};
use overdrive_control_plane::api::{IdempotencyOutcome, SubmitWorkloadRequest};
use overdrive_control_plane::streaming::ServiceSubmitEvent;
use overdrive_control_plane::tls_bootstrap::{mint_ephemeral_ca, write_trust_triple};
use overdrive_core::aggregate::{DriverInput, IntentKey, WorkloadDriver, WorkloadIntent};
use overdrive_core::id::WorkloadId;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::transition_reason::{ProbeWitness, StoppedBy};
use overdrive_store_local::LocalIntentStore;
use serial_test::serial;
use tempfile::TempDir;
use tokio::sync::Mutex;

#[cfg(feature = "integration-tests")]
use overdrive_testing::overdrive_test;
use overdrive_testing::placement;

placement!(host_pure);

const VM_SERVICE_TOML: &str = r#"
[service]
id = "vm-service"
replicas = 1

[vm]
command = "/bin/server"
args = ["--serve"]
kernel = "/kernel"
rootfs = "/rootfs"

[resources]
cpu = '100m'
memory = '1MiB'

[[listener]]
port = 8080
protocol = "tcp"
"#;

/// Boots `serve` in-process through the CLI's one entry point (GH #295,
/// NO-OVERRIDE-SEAMS / STORES-IN / PORTS-CONFIG): the real cgroupfs adapter,
/// and a builder that takes the host bundle over the very `&ServerConfig`
/// the boot receives and replaces by name only what this lane simulates —
/// a hermetic `SimKek` (C1-AMEND) and a `SimDataplaneComposer` over a
/// `SimDataplane` with `host_ipv4` 127.0.0.1 (the former
/// `run_with_dataplane(.., SimDataplane, ..)`). Kernel-assigned vsock ports,
/// so this boot never collides with another `serve` on the host. The boot
/// runs the real phase-1 forwarder probe and the real flow and control
/// listeners, so it is real infrastructure: `integration-tests` only, after
/// the `ovd_fwd` lane prerequisite check (FWD-PREREQ).
#[cfg(feature = "integration-tests")]
#[expect(
    clippy::result_large_err,
    reason = "the bundle builder returns the boot's typed `ControlPlaneError` unboxed, as `run_server` does"
)]
async fn spawn_server() -> (ServeHandle, TempDir) {
    use overdrive_control_plane::NodeAdapters;
    use overdrive_host::RealCgroupFs;
    use overdrive_sim::adapters::dataplane::SimDataplane;
    use overdrive_sim::adapters::{SimDataplaneComposer, SimKek};

    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data directory");
    std::fs::create_dir_all(&config_dir).expect("create config directory");

    // PORTS-CONFIG: the node file is the one operator source of the vsock
    // ports; kernel-assigned so this boot never collides with another `serve`.
    let node_config = config_dir.join("node.toml");
    std::fs::write(
        &node_config,
        "[vsock]\nbeacon_port = 0\nflow_stream_port = 0\nflow_control_port = 0\n",
    )
    .expect("write the node configuration file");

    overdrive_testing::forwarder_module::expect_forwarder_module();
    let handle = overdrive_cli::commands::serve::run_with_adapters(
        ServeArgs {
            bind: "127.0.0.1:0".parse::<SocketAddr>().expect("socket address"),
            data_dir,
            config_dir,
            node_config: Some(node_config),
            gateway_address: None,
            gateway_certified_key_id: None,
            gateway_certificate_chain: None,
            gateway_private_key: None,
        },
        Arc::new(RealCgroupFs::new()),
        |config, fs| {
            let mut adapters =
                NodeAdapters::host(config, fs, Arc::new(SimKek::for_boot()), 1_048_576)?;
            adapters.boot.dataplane = Arc::new(SimDataplaneComposer::new(
                Arc::new(SimDataplane::new()),
                std::net::Ipv4Addr::LOCALHOST,
            ));
            Ok(adapters)
        },
    )
    .await
    .expect("serve must start");

    (handle, tmp)
}

fn config_path(tmp: &Path) -> PathBuf {
    tmp.join("conf").join(".overdrive").join("config")
}

fn intent_path(tmp: &Path) -> PathBuf {
    tmp.join("data").join("intent.redb")
}

fn write_vm_service(tmp: &Path) -> PathBuf {
    let path = tmp.join("vm-service.toml");
    std::fs::write(&path, VM_SERVICE_TOML).expect("write VM Service TOML");
    path
}

async fn stored_vm_driver(tmp: &Path) -> WorkloadDriver {
    let store = LocalIntentStore::open(intent_path(tmp)).expect("open committed intent store");
    let workload_id = WorkloadId::from_str("vm-service").expect("valid workload id");
    let key = IntentKey::for_workload(&workload_id);
    let bytes = store
        .get(key.as_bytes())
        .await
        .expect("read committed intent")
        .expect("the Service request must commit exactly one intent");
    let intent = WorkloadIntent::from_store_bytes(&bytes, &intent_path(tmp), None)
        .expect("decode committed Service intent");
    let WorkloadIntent::Service(service) = intent else {
        panic!("the Service deploy lanes must submit SubmitSpecInput::Service");
    };
    service.driver
}

fn assert_vm_driver_preserved(driver: WorkloadDriver) {
    let WorkloadDriver::Vm(vm) = driver;
    assert_eq!(vm.command, "/bin/server");
    assert_eq!(vm.args, ["--serve"]);
    assert_eq!(vm.kernel, "/kernel");
    assert_eq!(vm.rootfs, "/rootfs");
}

fn assert_vm_driver_input_preserved(driver: DriverInput) {
    let DriverInput::Vm(vm) = driver;
    assert_eq!(vm.command, "/bin/server");
    assert_eq!(vm.args, ["--serve"]);
    assert_eq!(vm.kernel, "/kernel");
    assert_eq!(vm.rootfs, "/rootfs");
}

async fn stream_terminal_response(
    State(request_tx): State<
        Arc<Mutex<Option<tokio::sync::oneshot::Sender<SubmitWorkloadRequest>>>>,
    >,
    Json(request): Json<SubmitWorkloadRequest>,
) -> ([(header::HeaderName, &'static str); 1], String) {
    request_tx
        .lock()
        .await
        .take()
        .expect("the capture server accepts exactly one streaming request")
        .send(request)
        .expect("streaming client must await the captured request");

    let accepted = ServiceSubmitEvent::Accepted {
        spec_digest: "a".repeat(64),
        intent_key: "workloads/vm-service".to_owned(),
        outcome: IdempotencyOutcome::Inserted,
    };
    let stopped = ServiceSubmitEvent::Stopped {
        alloc_id: "alloc-vm-service".to_owned(),
        by: StoppedBy::Operator,
    };
    let response = format!(
        "{}\n{}\n",
        serde_json::to_string(&accepted).expect("Accepted event serialises"),
        serde_json::to_string(&stopped).expect("Stopped event serialises"),
    );

    ([(header::CONTENT_TYPE, "application/x-ndjson")], response)
}

async fn stream_stable_response(
    State(request_tx): State<
        Arc<Mutex<Option<tokio::sync::oneshot::Sender<SubmitWorkloadRequest>>>>,
    >,
    Json(request): Json<SubmitWorkloadRequest>,
) -> ([(header::HeaderName, &'static str); 1], String) {
    request_tx
        .lock()
        .await
        .take()
        .expect("the capture server accepts exactly one streaming request")
        .send(request)
        .expect("streaming client must await the captured request");

    let accepted = ServiceSubmitEvent::Accepted {
        spec_digest: "a".repeat(64),
        intent_key: "workloads/vm-service".to_owned(),
        outcome: IdempotencyOutcome::Inserted,
    };
    let stable = ServiceSubmitEvent::Stable {
        alloc_id: "alloc-vm-service".to_owned(),
        settled_in_ms: 37,
        witness: ProbeWitness {
            probe_idx: 0,
            role: "startup".to_owned(),
            mechanic_summary: "tcp 0.0.0.0:8080".to_owned(),
        },
    };
    let response = format!(
        "{}\n{}\n",
        serde_json::to_string(&accepted).expect("Accepted event serialises"),
        serde_json::to_string(&stable).expect("Stable event serialises"),
    );

    ([(header::CONTENT_TYPE, "application/x-ndjson")], response)
}

async fn spawn_terminal_stream_server(
    tmp: &Path,
) -> (
    tokio::task::JoinHandle<Result<(), std::io::Error>>,
    tokio::sync::oneshot::Receiver<SubmitWorkloadRequest>,
) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let material = mint_ephemeral_ca().expect("mint test TLS material");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test HTTPS listener");
    let endpoint = format!("https://{}", listener.local_addr().expect("listener address"));
    write_trust_triple(&tmp.join("conf"), &endpoint, &material)
        .expect("write test client trust triple");

    let tls = RustlsConfig::from_pem(
        material.server_leaf_cert_pem.into_bytes(),
        material.server_leaf_key_pem.into_bytes(),
    )
    .await
    .expect("load test server certificate");
    let (request_tx, request_rx) = tokio::sync::oneshot::channel();
    let app = Router::new()
        .route("/v1/workloads", post(stream_terminal_response))
        .with_state(Arc::new(Mutex::new(Some(request_tx))));
    let server = axum_server::from_tcp_rustls(listener, tls).serve(app.into_make_service());

    (tokio::spawn(server), request_rx)
}

async fn spawn_stable_stream_server(
    tmp: &Path,
) -> (
    tokio::task::JoinHandle<Result<(), std::io::Error>>,
    tokio::sync::oneshot::Receiver<SubmitWorkloadRequest>,
) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let material = mint_ephemeral_ca().expect("mint test TLS material");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test HTTPS listener");
    let endpoint = format!("https://{}", listener.local_addr().expect("listener address"));
    write_trust_triple(&tmp.join("conf"), &endpoint, &material)
        .expect("write test client trust triple");

    let tls = RustlsConfig::from_pem(
        material.server_leaf_cert_pem.into_bytes(),
        material.server_leaf_key_pem.into_bytes(),
    )
    .await
    .expect("load test server certificate");
    let (request_tx, request_rx) = tokio::sync::oneshot::channel();
    let app = Router::new()
        .route("/v1/workloads", post(stream_stable_response))
        .with_state(Arc::new(Mutex::new(Some(request_tx))));
    let server = axum_server::from_tcp_rustls(listener, tls).serve(app.into_make_service());

    (tokio::spawn(server), request_rx)
}

/// S-SVM-23 — the detached `deploy` driving port sends exactly the existing
/// Service request and preserves every field in its selected VM driver arm.
/// CONTRACT_SHAPE: bounded-change.
#[cfg(feature = "integration-tests")]
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[serial(workload_cgroup)]
async fn detached_service_deploy_forwards_vm_driver_without_parallel_request_shape() {
    let (handle, tmp) = spawn_server().await;
    let output = overdrive_cli::commands::deploy::deploy(DeployArgs {
        spec: write_vm_service(tmp.path()),
        config_path: config_path(tmp.path()),
    })
    .await
    .expect("detached VM Service deploy must receive the existing JSON acknowledgement");

    assert_eq!(output.workload_id, "vm-service");
    assert!(overdrive_cli::render::workload_submit_accepted(&output).contains("Accepted."));

    handle.shutdown().await.expect("clean server shutdown");
    assert_vm_driver_preserved(stored_vm_driver(tmp.path()).await);
}

/// S-SVM-24 — the streaming `deploy_streaming` driving port sends the same
/// existing Service request and retains its established terminal rendering and
/// exit-code result while preserving the selected VM driver arm.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
#[serial(workload_cgroup)]
async fn streaming_service_deploy_has_driver_projection_parity_with_detached_lane() {
    let tmp = TempDir::new().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join("conf")).expect("create config directory");
    let (server, request_rx) = spawn_terminal_stream_server(tmp.path()).await;
    let config_path = config_path(tmp.path());
    let spec = write_vm_service(tmp.path());
    let output =
        overdrive_cli::commands::deploy::deploy_streaming(DeployArgs { spec, config_path })
            .await
            .expect("streaming VM Service deploy must consume the terminal response");

    assert_eq!(output.workload_id, "vm-service");
    assert_eq!(output.exit_code, 0);
    assert_eq!(output.summary, "Service 'vm-service' was stopped by operator.\n");

    let request = request_rx.await.expect("capture the streaming request");
    let overdrive_core::api::submit::SubmitSpecInput::Service(service) = request.spec else {
        panic!("the streaming deploy lane must submit SubmitSpecInput::Service");
    };
    assert_vm_driver_input_preserved(service.driver);
    server.abort();
}

/// S-SVM-25 — a successful Service stream returns the existing Accepted
/// acknowledgement before its existing Stable detail in one summary.
/// CONTRACT_SHAPE: bounded-change.
/// Outcome anchor: DISCUSS Elevator Pitch.
#[tokio::test]
#[serial(workload_cgroup)]
async fn streaming_service_success_summary_orders_one_accepted_before_one_stable() {
    let tmp = TempDir::new().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join("conf")).expect("create config directory");
    let (server, request_rx) = spawn_stable_stream_server(tmp.path()).await;
    let output = overdrive_cli::commands::deploy::deploy_streaming(DeployArgs {
        spec: write_vm_service(tmp.path()),
        config_path: config_path(tmp.path()),
    })
    .await
    .expect("streaming VM Service deploy must consume Accepted then Stable");

    let expected_accepted = overdrive_cli::render::workload_submit_accepted(
        &overdrive_cli::commands::deploy::DeployOutput {
            workload_id: "vm-service".to_owned(),
            intent_key: "workloads/vm-service".to_owned(),
            spec_digest: "a".repeat(64),
            outcome: IdempotencyOutcome::Inserted,
            endpoint: output.endpoint.clone(),
            next_command: "overdrive workload describe vm-service".to_owned(),
        },
    );
    let expected_stable = overdrive_cli::render::format_service_stable_summary(
        "vm-service",
        37,
        &ProbeWitness {
            probe_idx: 0,
            role: "startup".to_owned(),
            mechanic_summary: "tcp 0.0.0.0:8080".to_owned(),
        },
    );
    let accepted_at = output.summary.find(&expected_accepted).expect("one Accepted block");
    let stable_at = output.summary.find(&expected_stable).expect("one Stable detail");
    assert_eq!(output.summary, format!("{expected_accepted}{expected_stable}"));
    assert_eq!(output.summary.matches("Accepted.").count(), 1);
    assert_eq!(output.summary.matches("Service 'vm-service' is stable").count(), 1);
    assert!(accepted_at < stable_at, "Accepted must precede Stable: {}", output.summary);

    let request = request_rx.await.expect("capture the streaming request");
    let overdrive_core::api::submit::SubmitSpecInput::Service(service) = request.spec else {
        panic!("the streaming deploy lane must submit SubmitSpecInput::Service");
    };
    assert_vm_driver_input_preserved(service.driver);
    server.abort();
}
