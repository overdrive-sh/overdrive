//! US-OTT-1 and US-OTT-4 refusals of `operator-tcp-tunnel` that need no guest:
//! an unknown service, a non-VM workload, a Service with no running instance,
//! and a request that is not an HTTP/1.1 upgrade. Each is answered before
//! `101` as a typed refusal, stdout stays empty, and the messages differ.
//!
//! Real `overdrive serve` over the simulated dataplane (no VM driver is
//! composed, so a declared VM Service never reaches Running), the real
//! operator HTTPS route, and the CLI library surface (C1) with injected stdio.
//! No subprocess. Default lane of the integration feature (no `kvm-tests`).
//!
//! **Gap recorded, not worked around.** A tunnel that reaches a *simulated*
//! guest through production entry points does not exist in this lane:
//! `run_server` composes the real guest-flow owner's `OwnerDial` (or, on the
//! supplied-owner path, an unbound dial answering `NotServing`). So the
//! guest-reaching scenarios live in the guest-group lane of
//! `operator_tunnel_session.rs`, `_teardown.rs` and `_routing.rs`.

#![cfg(feature = "integration-tests")]
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use overdrive_cli::commands::deploy::{DeployArgs, deploy};
use overdrive_cli::commands::serve::ServeHandle;
use overdrive_cli::commands::tunnel::{TunnelArgs, TunnelCliError, tunnel};
use overdrive_cli::http_client::{ApiClient, CliError};
use overdrive_control_plane::api::ErrorBody;
use overdrive_core::id::WorkloadId;
use overdrive_core::net::ListenPort;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

const BOUND: Duration = Duration::from_secs(30);

const VM_SERVICE: &str = r#"
[service]
id = "herdr-box"
replicas = 1

[[listener]]
port = 22
protocol = "tcp"

[vm]
command = "/bin/sleep"
args = ["300"]
kernel = "/kernel"
rootfs = "/rootfs"

[resources]
cpu = '100m'
memory = '64MiB'
"#;

const VM_JOB: &str = r#"
[job]
id = "payments"

[vm]
command = "/bin/true"
args = []
kernel = "/kernel"
rootfs = "/rootfs"

[resources]
cpu = '100m'
memory = '64MiB'
"#;

async fn spawn_server() -> (ServeHandle, TempDir) {
    let tmp = TempDir::new().expect("tempdir");
    let bind: SocketAddr = "127.0.0.1:0".parse().expect("bind addr");
    let data_dir = tmp.path().join("data");
    let config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    let args = super::serve_fixture::serve_args(bind, data_dir, config_dir);
    let handle = super::serve_fixture::serve(args, super::serve_fixture::DataplaneChoice::Sim)
        .await
        .expect("serve starts");
    (handle, tmp)
}

fn config_path(tmp: &Path) -> PathBuf {
    tmp.join("conf").join(".overdrive").join("config")
}

async fn deploy_toml(tmp: &Path, name: &str, body: &str) {
    let spec = tmp.join(name);
    std::fs::write(&spec, body).expect("write spec");
    deploy(DeployArgs { spec, config_path: config_path(tmp) })
        .await
        .unwrap_or_else(|e| panic!("deploy {name}: {e}"));
}

/// Runs the tunnel verb with injected stdio; returns the result and what
/// stdout received (must be empty for a refusal).
async fn run_tunnel(cfg: &Path, workload: &str, port: u16) -> (Result<(), CliError>, Vec<u8>) {
    use tokio::io::AsyncReadExt as _;
    let args = TunnelArgs {
        workload: WorkloadId::new(workload).expect("valid id"),
        port: ListenPort::new(port).expect("non-zero port"),
        alloc: None,
        config_path: cfg.to_path_buf(),
    };
    let (_stdin_peer, stdin) = tokio::io::duplex(1024);
    let (stdout, mut stdout_peer) = tokio::io::duplex(1024);
    let task = tokio::spawn(async move { tunnel(args, stdin, stdout).await });
    let result = match tokio::time::timeout(BOUND, task).await.expect("the tunnel ends") {
        Ok(result) => result,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => panic!("tunnel task: {e}"),
    };
    let mut out = Vec::new();
    stdout_peer.read_to_end(&mut out).await.expect("read stdout");
    (result, out)
}

fn refusal(result: Result<(), CliError>) -> (u16, ErrorBody) {
    match result {
        Err(CliError::Tunnel { source: TunnelCliError::Refused { status, body } }) => {
            (status, body)
        }
        other => panic!("expected a refusal before 101, got {other:?}"),
    }
}

/// US-OTT-1 UAT "Unknown service name is refused clearly" (D6, K5): a typo'd
/// service is a 404 `not_found` whose message names the unknown service and
/// lists the declared services; nothing is dialled and stdout is empty.
/// Tier 1-3 composition over `serve`; placement guest `cgroup-default`.
/// Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[should_panic(expected = "RED scaffold")]
async fn an_unknown_service_is_refused_naming_it_and_listing_the_declared_services() {
    let (handle, tmp) = spawn_server().await;
    deploy_toml(tmp.path(), "herdr-box.toml", VM_SERVICE).await;

    let (result, stdout) = run_tunnel(&config_path(tmp.path()), "herdr-bxo", 22).await;
    let (status, body) = refusal(result);
    assert_eq!((status, body.error.as_str()), (404, "not_found"));
    assert!(body.message.contains("herdr-bxo"), "names the unknown service: {}", body.message);
    assert!(body.message.contains("herdr-box"), "lists the declared ones: {}", body.message);
    assert!(stdout.is_empty(), "stdout is empty on a refusal");
    handle.shutdown().await.expect("shutdown");
}

/// US-OTT-4 UAT "A non-VM workload is refused" (D6): a Job is not a VM
/// Service; the refusal says tunnels need a VM Service, with its own error
/// code, and stdout is empty.
/// Tier 1-3 composition over `serve`; placement guest `cgroup-default`.
/// Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[should_panic(expected = "RED scaffold")]
async fn a_job_is_refused_because_tunnels_need_a_vm_service() {
    let (handle, tmp) = spawn_server().await;
    deploy_toml(tmp.path(), "payments.toml", VM_JOB).await;

    let (result, stdout) = run_tunnel(&config_path(tmp.path()), "payments", 8080).await;
    let (status, body) = refusal(result);
    assert_eq!((status, body.error.as_str()), (409, "tunnel_not_vm_service"));
    assert!(body.message.contains("VM Service"), "says what a tunnel needs: {}", body.message);
    assert!(stdout.is_empty());
    handle.shutdown().await.expect("shutdown");
}

/// US-OTT-1 UAT "Service not Running is refused clearly" (D6): a declared VM
/// Service with a declared port but no Running instance (no VM driver is
/// composed here) is refused with the message naming
/// `overdrive workload restart herdr-box`; distinct from the unknown-service
/// and not-VM refusals; stdout empty.
/// Tier 1-3 composition over `serve`; placement guest `cgroup-default`.
/// Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[should_panic(expected = "RED scaffold")]
async fn a_service_with_no_running_instance_is_refused_naming_the_restart_verb() {
    let (handle, tmp) = spawn_server().await;
    deploy_toml(tmp.path(), "herdr-box.toml", VM_SERVICE).await;
    deploy_toml(tmp.path(), "payments.toml", VM_JOB).await;
    let cfg = config_path(tmp.path());

    let (result, stdout) = run_tunnel(&cfg, "herdr-box", 22).await;
    let (status, body) = refusal(result);
    assert_eq!((status, body.error.as_str()), (409, "tunnel_no_running_instance"));
    assert!(
        body.message.contains("overdrive workload restart herdr-box"),
        "names the next step: {}",
        body.message
    );
    assert!(stdout.is_empty());

    let (unknown, _) = run_tunnel(&cfg, "herdr-bxo", 22).await;
    let (job, _) = run_tunnel(&cfg, "payments", 22).await;
    let messages = [body.message, refusal(unknown).1.message, refusal(job).1.message];
    let distinct: std::collections::BTreeSet<_> = messages.iter().collect();
    assert_eq!(distinct.len(), 3, "three refusal classes, three messages: {messages:#?}");
    handle.shutdown().await.expect("shutdown");
}

/// HTTP/1.1 upgrade guard (DD-2, C2): a request to the tunnel route that is
/// not an HTTP/1.1 request carrying `Upgrade: overdrive-tunnel/1` is refused
/// before selection or any dial with the existing `validation` refusal whose
/// field is `upgrade`: an HTTP/2 request (the default ALPN) and an HTTP/1.1
/// request without the upgrade token both get it, even though the Service has
/// no running instance (so the guard ran before selection).
/// Tier 1-3 composition over `serve`; placement guest `cgroup-default`.
/// Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[should_panic(expected = "HTTP/2 request")]
async fn a_request_that_is_not_an_http1_upgrade_is_refused_before_selection() {
    let (handle, tmp) = spawn_server().await;
    deploy_toml(tmp.path(), "herdr-box.toml", VM_SERVICE).await;
    let cfg = config_path(tmp.path());
    let base = ApiClient::from_config(&cfg).expect("trust triple").base_url().to_string();
    let url = format!("{}/v1/workloads/herdr-box/tunnel?port=22", base.trim_end_matches('/'));

    let text = std::fs::read_to_string(&cfg).expect("trust triple");
    let doc: toml::Value = toml::from_str(&text).expect("parse trust triple");
    let ca_b64 = doc
        .get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("ca"))
        .and_then(toml::Value::as_str)
        .expect("a ca field");
    let ca = base64::engine::general_purpose::STANDARD.decode(ca_b64).expect("base64 ca");
    let build = |h1: bool| {
        let mut builder = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(&ca).expect("CA PEM"))
            .https_only(true)
            .use_rustls_tls();
        if h1 {
            builder = builder.http1_only();
        }
        builder.build().expect("client")
    };

    for (what, client) in
        [("HTTP/2 request", build(false)), ("HTTP/1.1 without upgrade", build(true))]
    {
        let response = client.get(&url).send().await.unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(response.status().as_u16(), 400, "{what}");
        let body: ErrorBody = response.json().await.expect("a typed ErrorBody");
        assert_eq!(
            (body.error.as_str(), body.field.as_deref()),
            ("validation", Some("upgrade")),
            "{what}: refused by the upgrade guard, before selection"
        );
    }
    handle.shutdown().await.expect("shutdown");
}
