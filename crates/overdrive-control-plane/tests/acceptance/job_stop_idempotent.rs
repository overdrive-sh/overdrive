//! Step 02-04 / Slice 3B scenario 3.10 —
//! `stop_on_already_stopped_job_returns_already_stopped_outcome`.
//!
//! After a successful `POST /v1/workloads/<id>/stop`, a second call with
//! the same `<id>` must return 200 OK with `outcome =
//! "already_stopped"` rather than failing or re-stopping.
//!
//! Default-lane (in-memory). Per ADR-0027 the `put_if_absent` on the
//! `IntentKey::for_workload_stop` key gives idempotent semantics for free.

#![allow(clippy::expect_used, clippy::expect_fun_call, clippy::unwrap_used)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::net::SocketAddr;
use std::time::Duration;

use overdrive_control_plane::ServerHandle;
use overdrive_control_plane::api::{
    IdempotencyOutcome, SubmitWorkloadRequest, SubmitWorkloadResponse,
};
use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput};
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_testing::overdrive_test;
use serde::Deserialize;
use tempfile::TempDir;

fn client_trusting(ca_pem: &str) -> reqwest::Client {
    let cert = reqwest::Certificate::from_pem(ca_pem.as_bytes()).expect("parse CA PEM");
    reqwest::Client::builder()
        .add_root_certificate(cert)
        .https_only(true)
        .use_rustls_tls()
        .build()
        .expect("build reqwest client")
}

fn read_ca_from_trust_triple(operator_config_dir: &std::path::Path) -> String {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;

    let config_path = operator_config_dir.join(".overdrive").join("config");
    let text = std::fs::read_to_string(&config_path)
        .expect(&format!("read trust triple at {}", config_path.display()));
    let doc: toml::Value = toml::from_str(&text).expect("parse trust triple TOML");
    let ca_b64 = doc
        .get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|arr| {
            arr.iter().find(|c| c.get("name").and_then(toml::Value::as_str) == Some("local"))
        })
        .and_then(|c| c.get("ca"))
        .and_then(toml::Value::as_str)
        .expect("[[contexts]] with name=\"local\" must carry a ca field");
    let ca_bytes = BASE64.decode(ca_b64).expect("base64 decode ca");
    String::from_utf8(ca_bytes).expect("ca PEM is UTF-8")
}

async fn spawn_server() -> (ServerHandle, SocketAddr, TempDir, String) {
    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let operator_config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::create_dir_all(&operator_config_dir).expect("create operator config dir");
    let config = super::node_adapters::test_config(data_dir, operator_config_dir.clone());
    let handle = super::node_adapters::boot(config).await.expect("run_server");
    let bound = handle.local_addr().await.expect("bound addr");
    let ca_pem = read_ca_from_trust_triple(&operator_config_dir);
    (handle, bound, tmp, ca_pem)
}

fn payments_spec() -> JobSpecInput {
    JobSpecInput {
        id: "payments".to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(256 * 1024 * 1024),
        },
        driver: DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/bin/true".to_string(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    }
}

/// Local mirror of the wire shape `POST /v1/workloads/<id>/stop` returns.
/// Defined here in the test to pin the contract — the production type
/// lives in `overdrive_control_plane::api` (`StopWorkloadResponse`).
#[derive(Debug, Deserialize)]
struct StopWorkloadResponseBody {
    workload_id: String,
    outcome: String,
}

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn stop_on_already_stopped_job_returns_already_stopped_outcome() {
    let (handle, bound, _tmp, ca_pem) = spawn_server().await;
    let client = client_trusting(&ca_pem);
    let submit_url = format!("https://localhost:{}/v1/workloads", bound.port());
    let stop_url = format!("https://localhost:{}/v1/workloads/payments/stop", bound.port());

    // Submit the job first.
    let submit_resp = client
        .post(&submit_url)
        .json(&SubmitWorkloadRequest { spec: SubmitSpecInput::Job(payments_spec()) })
        .send()
        .await
        .expect("POST /v1/workloads");
    assert_eq!(submit_resp.status(), reqwest::StatusCode::OK);
    let submit_body: SubmitWorkloadResponse = submit_resp.json().await.expect("decode submit");
    assert_eq!(submit_body.outcome, IdempotencyOutcome::Inserted);

    // First stop — must succeed with outcome=stopped.
    let resp_first = client.post(&stop_url).send().await.expect("first stop");
    assert_eq!(resp_first.status(), reqwest::StatusCode::OK);
    let body_first: StopWorkloadResponseBody =
        resp_first.json().await.expect("decode first stop body");
    assert_eq!(body_first.workload_id, "payments");
    assert_eq!(body_first.outcome, "stopped", "first stop must report outcome=stopped");

    // Second stop — must succeed with outcome=already_stopped.
    let resp_second = client.post(&stop_url).send().await.expect("second stop");
    assert_eq!(resp_second.status(), reqwest::StatusCode::OK);
    let body_second: StopWorkloadResponseBody =
        resp_second.json().await.expect("decode second stop body");
    assert_eq!(body_second.workload_id, "payments");
    assert_eq!(
        body_second.outcome, "already_stopped",
        "second stop must report outcome=already_stopped"
    );

    handle.shutdown(Duration::from_secs(2)).await.expect("clean server shutdown");
}
