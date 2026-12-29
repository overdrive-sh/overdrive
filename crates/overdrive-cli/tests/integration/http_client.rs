//! Integration tests for `overdrive_cli::http_client::ApiClient` — the
//! hand-rolled reqwest client per ADR-0014.
//!
//! These cover the client's own surface: how it loads the trust triple, how it
//! encodes and decodes what a control plane answers, and how it maps transport,
//! trust and status failures to `CliError`. They run against a scripted
//! control plane over real TLS and real reqwest; no server is started
//! (`crates/overdrive-cli/CLAUDE.md`). What a booted control plane answers is
//! proven in `overdrive-control-plane` (`submit_round_trip`,
//! `describe_round_trip`, `node_health_writer_runs_at_boot`).
//!
//! Acceptance coverage:
//!   (a) `from_config` loads + pins CA + builds a client that completes a handshake
//!   (c) `submit_workload` + `describe_workload` encode and decode over the wire
//!   (d) `cluster_status` with no server → typed `CliError::Transport`
//!       with actionable (non-leaky) Display
//!   (e) a 400 answer naming a field maps to `CliError::HttpStatus`
//!   (f) `from_config` with malformed base64 CA → `CliError::ConfigLoad`
//!       with non-raw cause
//!   (g) a pinned CA that did not sign the served certificate → `CliError::Transport`
//!       naming TLS / certificate
//!
//! CONTRACT_SHAPE: pure-function (a scripted answer in, a typed result out; the
//! client changes nothing). Universe: the typed client result and the requests
//! the scripted plane recorded.

#![allow(
    clippy::doc_markdown,
    reason = "the required per-test CONTRACT_SHAPE declaration is a literal protocol marker"
)]

use std::path::Path;

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;

use overdrive_cli::http_client::{ApiClient, CliError};
use overdrive_control_plane::api::{
    BrokerCountersBody, ClusterStatus, ErrorBody, SubmitWorkloadRequest, WorkloadDescription,
};
use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput};
use overdrive_core::api::describe::DescribeSpecOutput;
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{
    Answer, ScriptedControlPlane, TrustCa, submit_acknowledgement,
};

placement!(host_pure);

/// The 64-character digest the scripted plane acknowledges with.
const SCRIPTED_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn build_client_for(config_path: &Path) -> ApiClient {
    ApiClient::from_config(config_path).expect("build ApiClient from trust triple")
}

/// A cluster-status answer the client decodes.
fn cluster_info_answer() -> Answer {
    let body = ClusterStatus {
        mode: "single".to_owned(),
        region: "local".to_owned(),
        reconcilers: vec!["noop-heartbeat".to_owned()],
        broker: BrokerCountersBody { queued: 0, cancelled: 0, dispatched: 1 },
    };
    Answer::Json { status: 200, body: serde_json::to_string(&body).expect("status serialises") }
}

/// Points the operator config at `new_endpoint`, an address nobody listens on.
fn point_config_at(config_path: &Path, new_endpoint: &str) {
    let original = std::fs::read_to_string(config_path).expect("read existing trust-triple config");
    let mut doc: toml::Value = toml::from_str(&original).expect("parse existing config toml");
    let contexts =
        doc.get_mut("contexts").and_then(|c| c.as_array_mut()).expect("contexts array present");
    for ctx in contexts.iter_mut() {
        if let Some(tbl) = ctx.as_table_mut() {
            tbl.insert("endpoint".to_owned(), toml::Value::String(new_endpoint.to_owned()));
        }
    }
    std::fs::write(config_path, toml::to_string(&doc).expect("reserialise config toml"))
        .expect("write rewritten config");
}

fn payments_spec(replicas: u32) -> JobSpecInput {
    JobSpecInput {
        id: "payments".to_owned(),
        replicas,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(536_870_912),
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

// -------------------------------------------------------------------
// (a) from_config loads the trust triple and builds a client
// -------------------------------------------------------------------

/// Given a trust triple pinning the CA that signed the certificate the plane serves
/// When the client is built from it and issues a request
/// Then the base URL is https and the handshake completes (the pinned CA is the right one).
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn from_config_loads_trust_triple_and_builds_client() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("GET", "/v1/cluster/info", cluster_info_answer());

    let client = ApiClient::from_config(&plane.config_path()).expect("build ApiClient from config");

    assert!(!client.base_url().as_str().is_empty(), "base URL must not be empty");
    assert_eq!(client.base_url().scheme(), "https", "must be HTTPS per ADR-0010");

    // Proves the client is not merely "constructed": it reaches the plane over TLS.
    // Kills a mutation where `from_config` returns a client that trusts the wrong CA.
    let status = client.cluster_status().await.expect("a request over the pinned CA completes");
    assert_eq!(status.mode, "single");
    assert_eq!(plane.requests().len(), 1, "the request reached the plane");
}

// -------------------------------------------------------------------
// (c) submit_workload + describe_workload over the wire
// -------------------------------------------------------------------

/// Given the plane acknowledges a submit and describes the workload it holds
/// When the client submits the Job and describes it
/// Then the submit request carries the Job spec, the acknowledgement and the
///      description decode into their typed forms, and the describe request
///      names the acknowledged workload id.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn submit_job_then_describe_round_trips_via_http_client() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let spec = payments_spec(3);
    plane.on("POST", "/v1/workloads", submit_acknowledgement("payments", SCRIPTED_DIGEST));
    let description = WorkloadDescription {
        spec: DescribeSpecOutput::Job(spec.clone()),
        spec_digest: SCRIPTED_DIGEST.to_owned(),
    };
    plane.on(
        "GET",
        "/v1/workloads/:id",
        Answer::Json {
            status: 200,
            body: serde_json::to_string(&description).expect("description serialises"),
        },
    );
    let client = build_client_for(&plane.config_path());

    let submit_resp = client
        .submit_workload(SubmitWorkloadRequest { spec: SubmitSpecInput::Job(spec.clone()) })
        .await
        .expect("submit_workload");
    assert_eq!(submit_resp.workload_id, "payments", "the acknowledgement decodes");
    assert_eq!(submit_resp.spec_digest, SCRIPTED_DIGEST);

    let described: WorkloadDescription =
        client.describe_workload(&submit_resp.workload_id).await.expect("describe_workload");
    assert_eq!(
        described.spec,
        DescribeSpecOutput::Job(spec.clone()),
        "the description decodes into the Job arm",
    );
    assert_eq!(described.spec_digest, SCRIPTED_DIGEST);

    let requests = plane.requests();
    assert_eq!(requests.len(), 2, "one submit and one describe; got {requests:?}");
    assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("POST", "/v1/workloads"));
    let sent: SubmitWorkloadRequest =
        serde_json::from_slice(&requests[0].body).expect("the submit body decodes");
    assert!(
        matches!(&sent.spec, SubmitSpecInput::Job(sent_spec) if *sent_spec == spec),
        "the client encodes the Job spec it was given; got {:?}",
        sent.spec,
    );
    assert_eq!(
        (requests[1].method.as_str(), requests[1].path.as_str()),
        ("GET", "/v1/workloads/payments"),
        "describe names the acknowledged workload id",
    );
}

// -------------------------------------------------------------------
// (d) no server → CliError::Transport with actionable, non-leaky Display
// -------------------------------------------------------------------

/// Given the operator config names an endpoint nobody listens on
/// When the client reads the cluster status
/// Then the error is `CliError::Transport` naming the endpoint, without raw transport tokens.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn cluster_status_with_no_server_returns_transport_error_with_actionable_message() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    point_config_at(&plane.config_path(), "https://127.0.0.1:1");
    // `from_config` does NOT attempt to connect — it only loads the trust material.
    let client = build_client_for(&plane.config_path());

    let err = client.cluster_status().await.expect_err("no server → transport error");

    match &err {
        CliError::Transport { endpoint, .. } => {
            assert!(
                endpoint.contains("127.0.0.1:1"),
                "Transport.endpoint must name the endpoint; got {endpoint}",
            );
        }
        other => panic!("expected CliError::Transport, got {other:?}"),
    }

    let rendered = format!("{err}");
    assert!(
        rendered.contains("127.0.0.1") || rendered.contains("localhost"),
        "Display must name the endpoint so operators can act on the error; got: {rendered}"
    );
    assert!(
        !rendered.contains("ECONNREFUSED"),
        "Display must not leak raw `ECONNREFUSED` token; got: {rendered}",
    );
    assert!(
        !rendered.contains("reqwest::Error"),
        "Display must not leak reqwest::Error Debug format; got: {rendered}",
    );
}

// -------------------------------------------------------------------
// (e) a 400 answer → CliError::HttpStatus
// -------------------------------------------------------------------

/// Given the plane answers a submit with 400 `validation` naming `replicas`
/// When the client submits a Job with zero replicas
/// Then the error is `CliError::HttpStatus` carrying status 400 and the answered `ErrorBody`.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn submit_with_invalid_spec_returns_http_status_400_with_error_body() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let answered = ErrorBody {
        error: "validation".to_owned(),
        message: "replica count must be at least 1".to_owned(),
        field: Some("replicas".to_owned()),
    };
    plane.on(
        "POST",
        "/v1/workloads",
        Answer::Json {
            status: 400,
            body: serde_json::to_string(&answered).expect("the error body serialises"),
        },
    );
    let client = build_client_for(&plane.config_path());

    let err = client
        .submit_workload(SubmitWorkloadRequest { spec: SubmitSpecInput::Job(payments_spec(0)) })
        .await
        .expect_err("bad spec");

    match &err {
        CliError::HttpStatus { status, body } => {
            assert_eq!(*status, 400, "must map HTTP 400 to HttpStatus with status 400");
            assert_eq!(body.error, "validation", "error kind must be 'validation'");
            assert_eq!(
                body.field.as_deref(),
                Some("replicas"),
                "field must name the offending spec field; got {:?}",
                body.field,
            );
            assert!(
                body.message.contains("replica"),
                "message must name the offending field (substring `replica`); got {:?}",
                body.message,
            );
        }
        other => panic!("expected CliError::HttpStatus, got {other:?}"),
    }
}

// -------------------------------------------------------------------
// (f) malformed base64 CA → CliError::ConfigLoad
// -------------------------------------------------------------------

#[tokio::test]
async fn from_config_with_malformed_base64_ca_returns_config_load_error() {
    let tmp = TempDir::new().expect("tempdir");
    let overdrive_dir = tmp.path().join(".overdrive");
    std::fs::create_dir_all(&overdrive_dir).expect("create .overdrive dir");
    let config_path = overdrive_dir.join("config");

    // Write a Talos-shape YAML whose `ca` field is deliberately
    // corrupt base64 — contains invalid characters that no base64
    // decoder will accept.
    let corrupt_yaml = "context: local
contexts:
  local:
    endpoint: https://127.0.0.1:7001
    ca: not-base64!!@#$%
    crt: dmFsaWQgZW5vdWdo
    key: dmFsaWQgZW5vdWdo
";
    std::fs::write(&config_path, corrupt_yaml).expect("write corrupt config");

    let err = ApiClient::from_config(&config_path).expect_err("malformed base64 must fail");

    match &err {
        CliError::ConfigLoad { path, .. } => {
            assert!(
                path.contains(config_path.file_name().unwrap().to_str().unwrap())
                    || path.contains(".overdrive"),
                "ConfigLoad.path must name the config file; got {path}",
            );
        }
        other => panic!("expected CliError::ConfigLoad, got {other:?}"),
    }

    // Display must be actionable (names the path) and not leak decoder
    // Debug format.
    let rendered = format!("{err}");
    assert!(
        rendered.contains(".overdrive") || rendered.contains("config"),
        "Display must name the config path; got: {rendered}",
    );
    assert!(
        !rendered.contains("DecodeError"),
        "Display must not leak base64::DecodeError Debug format; got: {rendered}",
    );
}

// -------------------------------------------------------------------
// (g) TLS handshake failure (mismatched CA) → CliError::Transport
//     with TLS-handshake-specific cause distinct from TCP-refused
//
// Pins the classifier split in `stringify_reqwest_error` so a rustls
// cert-verification error in the `reqwest::Error` source chain renders
// as 'TLS handshake' / 'certificate' rather than collapsing into the
// 'could not connect to server' message reserved for pure
// TCP-`ECONNREFUSED`. Without the split the operator chases a network
// problem when the real fault is trust material.
//
// The plane serves a certificate signed by CA #1; the trust triple the client
// reads pins CA #2 (`TrustCa::Mismatched`). The TCP handshake completes; the
// TLS handshake fails.
// -------------------------------------------------------------------

/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn stringify_reqwest_error_reports_tls_handshake_distinctly_from_tcp_refused() {
    let plane = ScriptedControlPlane::start(TrustCa::Mismatched).await;
    plane.on("GET", "/v1/cluster/info", cluster_info_answer());

    // `from_config` succeeds — the file is well-formed; the mismatch
    // only manifests on the wire during the TLS handshake.
    let client = ApiClient::from_config(&plane.config_path())
        .expect("from_config: mismatched-CA triple is structurally valid");
    let port = client.base_url().port().expect("the endpoint names a port");

    let err = client.cluster_status().await.expect_err("mismatched CA → TLS handshake must fail");

    let rendered = match &err {
        CliError::Transport { endpoint, cause } => {
            assert!(
                endpoint.contains(&port.to_string()),
                "Transport.endpoint must name the live endpoint; got {endpoint}",
            );
            format!("{err} | cause={cause}")
        }
        other => panic!("expected CliError::Transport for TLS handshake failure, got {other:?}"),
    };

    // Either token alone is sufficient — they describe the same root cause from
    // slightly different angles, and rustls' wording shifts across versions.
    let names_tls_or_cert = rendered.contains("TLS handshake") || rendered.contains("certificate");
    assert!(
        names_tls_or_cert,
        "TLS handshake failure must render with 'TLS handshake' or 'certificate' in the \
         message so operators recognise the trust-material fault distinctly from \
         TCP-refused; got: {rendered}",
    );
    assert!(
        !rendered.contains("could not connect to server"),
        "TLS handshake failure must NOT render as 'could not connect to server' — that \
         message is reserved for pure TCP-refused; got: {rendered}",
    );
    assert!(
        rendered.contains("overdrive serve"),
        "TLS-handshake message must hint at re-running `overdrive serve` since \
         the canonical trust-material write site is `serve`; got: {rendered}",
    );
    assert!(plane.requests().is_empty(), "the handshake failed before any request was served");
}
