//! US-OTT-1 and US-OTT-4 refusals of `operator-tcp-tunnel` that need no guest:
//! an unknown service, a non-VM workload, a Service with no running instance,
//! and a request that is not an HTTP/1.1 upgrade. Each is answered before
//! `101` as a typed refusal, and the messages differ.
//!
//! The control plane booted through `run_server` over the simulated dataplane
//! (no VM driver is composed, so a declared VM Service never reaches Running),
//! the real operator HTTPS route, and the operator's own client: a plain
//! reqwest GET carrying the upgrade headers, trusting the CA the boot wrote
//! into the trust triple (never `danger_accept_invalid_certs`). The CLI's half,
//! that a refusal prints nothing to stdout, is
//! `overdrive-cli`'s `a_scripted_tunnel_refusal_prints_nothing_to_stdout`.
//!
//! **Gap recorded, not worked around.** A tunnel that reaches a *simulated*
//! guest through production entry points does not exist in this lane:
//! `run_server` composes the real guest-flow owner's `OwnerDial`. So the
//! guest-reaching scenarios live in the guest-group lane of the CLI's
//! `operator_tunnel_session.rs`, `_teardown.rs` and `_routing.rs`.
//!
//! CONTRACT_SHAPE: pure-function on the refusal. Universe: the refusal's HTTP
//! status and typed `ErrorBody` (`error`, `message`, `field`).
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::path::Path;

use base64::Engine as _;
use overdrive_control_plane::api::ErrorBody;
use overdrive_control_plane::tunnel::wire::TUNNEL_UPGRADE_TOKEN;
use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput, VmInput};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::nested_virtualization_restart::{Node, deploy_job};
use super::node_adapters::{boot, client_trusting_the_trust_triple, test_config};

fn vm_driver(command: &str, args: &[&str]) -> DriverInput {
    DriverInput::Vm(VmInput {
        volume: None,
        command: command.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        kernel: "/kernel".to_owned(),
        rootfs: "/rootfs".to_owned(),
        nested_virtualization: false,
    })
}

/// The Service the operator's `[service]` `herdr-box` + `[vm]` TOML projects to: one TCP listener on 22.
fn vm_service() -> ServiceSpecInput {
    ServiceSpecInput {
        id: "herdr-box".to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        driver: vm_driver("/bin/sleep", &["300"]),
        listeners: vec![ListenerInput { port: 22, protocol: "tcp".to_owned() }],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    }
}

/// The Job `payments`: a workload that is not a VM Service.
fn vm_job() -> JobSpecInput {
    JobSpecInput {
        id: "payments".to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(64 * 1024 * 1024),
        },
        driver: vm_driver("/bin/true", &[]),
    }
}

/// A booted node, the operator's tunnel client onto it, and the directories it used.
struct Booted {
    node: Node,
    tmp: TempDir,
    base: String,
}

async fn booted() -> Booted {
    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let operator_config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create the data dir");
    std::fs::create_dir_all(&operator_config_dir).expect("create the operator config dir");
    let handle = boot(test_config(data_dir, operator_config_dir.clone()))
        .await
        .expect("the control plane boots");
    let node = Node::attach(handle, &operator_config_dir).await;
    let port = node.handle.local_addr().await.expect("bound addr").port();
    Booted { node, tmp, base: format!("https://localhost:{port}") }
}

async fn deploy_service(booted: &Booted) {
    let response = booted.node.submit(SubmitSpecInput::Service(vm_service())).await;
    assert!(response.status().is_success(), "deploy herdr-box: {}", response.status());
}

/// An HTTP/1.1-only client trusting the CA of the trust triple under `operator_config_dir`:
/// the tunnel route answers an upgrade only to HTTP/1.1. (The shared helper's client negotiates
/// HTTP/2.)
fn http1_client_trusting_the_trust_triple(operator_config_dir: &Path) -> reqwest::Client {
    let text = std::fs::read_to_string(operator_config_dir.join(".overdrive").join("config"))
        .expect("read the trust triple");
    let doc: toml::Value = toml::from_str(&text).expect("parse the trust triple");
    let ca_b64 = doc
        .get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|contexts| contexts.first())
        .and_then(|context| context.get("ca"))
        .and_then(toml::Value::as_str)
        .expect("a ca field");
    let ca = base64::engine::general_purpose::STANDARD.decode(ca_b64).expect("base64 ca");
    reqwest::Client::builder()
        .add_root_certificate(reqwest::Certificate::from_pem(&ca).expect("CA PEM"))
        .https_only(true)
        .use_rustls_tls()
        .http1_only()
        .build()
        .expect("client")
}

/// The refusal the tunnel route answers for `workload` and `port`, to a request carrying the
/// upgrade headers.
async fn refusal(booted: &Booted, workload: &str, port: u16) -> (u16, ErrorBody) {
    let client = http1_client_trusting_the_trust_triple(&booted.tmp.path().join("conf"));
    let response = client
        .get(format!("{}/v1/workloads/{workload}/tunnel?port={port}", booted.base))
        .header(reqwest::header::CONNECTION, "Upgrade")
        .header(reqwest::header::UPGRADE, TUNNEL_UPGRADE_TOKEN)
        .send()
        .await
        .unwrap_or_else(|e| panic!("GET tunnel {workload}: {e}"));
    let status = response.status().as_u16();
    let body: ErrorBody = response.json().await.expect("a typed ErrorBody");
    (status, body)
}

/// US-OTT-1 UAT "Unknown service name is refused clearly" (D6, K5): a typo'd
/// service is a 404 `not_found` whose message names the unknown service and
/// lists the declared services; nothing is dialled.
/// Tier 1-3 composition over `run_server`; placement guest `cgroup-default`.
/// Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_service_is_refused_naming_it_and_listing_the_declared_services() {
    let booted = booted().await;
    deploy_service(&booted).await;

    let (status, body) = refusal(&booted, "herdr-bxo", 22).await;
    assert_eq!((status, body.error.as_str()), (404, "not_found"));
    assert!(body.message.contains("herdr-bxo"), "names the unknown service: {}", body.message);
    assert!(body.message.contains("herdr-box"), "lists the declared ones: {}", body.message);
    booted.node.shutdown().await.expect("shutdown");
}

/// US-OTT-4 UAT "A non-VM workload is refused" (D6): a Job is not a VM
/// Service; the refusal says tunnels need a VM Service, with its own error code.
/// Tier 1-3 composition over `run_server`; placement guest `cgroup-default`.
/// Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_is_refused_because_tunnels_need_a_vm_service() {
    let booted = booted().await;
    deploy_job(&booted.node, "payments", vm_job(), "the Job is admitted").await;

    let (status, body) = refusal(&booted, "payments", 8080).await;
    assert_eq!((status, body.error.as_str()), (409, "tunnel_not_vm_service"));
    assert!(body.message.contains("VM Service"), "says what a tunnel needs: {}", body.message);
    booted.node.shutdown().await.expect("shutdown");
}

/// US-OTT-1 UAT "Service not Running is refused clearly" (D6): a declared VM
/// Service with a declared port but no Running instance (no VM driver is
/// composed here) is refused with the message naming
/// `overdrive workload restart herdr-box`; distinct from the unknown-service
/// and not-VM refusals.
/// Tier 1-3 composition over `run_server`; placement guest `cgroup-default`.
/// Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_with_no_running_instance_is_refused_naming_the_restart_verb() {
    let booted = booted().await;
    deploy_service(&booted).await;
    deploy_job(&booted.node, "payments", vm_job(), "the Job is admitted").await;

    let (status, body) = refusal(&booted, "herdr-box", 22).await;
    assert_eq!((status, body.error.as_str()), (409, "tunnel_no_running_instance"));
    assert!(
        body.message.contains("overdrive workload restart herdr-box"),
        "names the next step: {}",
        body.message
    );

    let (_, unknown) = refusal(&booted, "herdr-bxo", 22).await;
    let (_, job) = refusal(&booted, "payments", 22).await;
    let messages = [body.message, unknown.message, job.message];
    let distinct: std::collections::BTreeSet<_> = messages.iter().collect();
    assert_eq!(distinct.len(), 3, "three refusal classes, three messages: {messages:#?}");
    booted.node.shutdown().await.expect("shutdown");
}

/// HTTP/1.1 upgrade guard (DD-2, C2): a request to the tunnel route that is
/// not an HTTP/1.1 request carrying `Upgrade: overdrive-tunnel/1` is refused
/// before selection or any dial with the existing `validation` refusal whose
/// field is `upgrade`: an HTTP/2 request (the default ALPN) and an HTTP/1.1
/// request without the upgrade token both get it, even though the Service has
/// no running instance (so the guard ran before selection).
/// Tier 1-3 composition over `run_server`; placement guest `cgroup-default`.
/// Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_is_not_an_http1_upgrade_is_refused_before_selection() {
    let booted = booted().await;
    deploy_service(&booted).await;
    let operator_config_dir = booted.tmp.path().join("conf");
    let url = format!("{}/v1/workloads/herdr-box/tunnel?port=22", booted.base);

    for (what, client) in [
        ("HTTP/2 request", client_trusting_the_trust_triple(&operator_config_dir)),
        ("HTTP/1.1 without upgrade", http1_client_trusting_the_trust_triple(&operator_config_dir)),
    ] {
        let response = client.get(&url).send().await.unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(response.status().as_u16(), 400, "{what}");
        let body: ErrorBody = response.json().await.expect("a typed ErrorBody");
        assert_eq!(
            (body.error.as_str(), body.field.as_deref()),
            ("validation", Some("upgrade")),
            "{what}: refused by the upgrade guard, before selection"
        );
    }
    booted.node.shutdown().await.expect("shutdown");
}
