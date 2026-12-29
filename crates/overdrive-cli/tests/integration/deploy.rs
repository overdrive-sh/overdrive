//! Tests for `overdrive_cli::commands::deploy::deploy`: how the CLI reads a
//! TOML spec, validates it locally, sends it, and maps the control plane's
//! answer (or its absence) to a typed `DeployOutput` or a typed error.
//!
//! Per `crates/overdrive-cli/CLAUDE.md` these call the handler directly (no
//! subprocess) against a scripted control plane (`scripted_control_plane`); no
//! server is started. What the control plane commits for a submit is proven in
//! `overdrive-control-plane` (`submit_round_trip`, `describe_round_trip`).
//!
//! Coverage:
//!   (a) a valid TOML sent to a control plane that acknowledges it returns a
//!       `DeployOutput` with the acknowledged `workload_id`, the derived
//!       `intent_key`, the endpoint of the operator config, and a
//!       `next_command` naming `overdrive workload describe payments`.
//!   (b) `replicas = 0` returns `CliError::InvalidSpec { field: "replicas", .. }`
//!       before any HTTP call: the plane records no request.
//!   (c) malformed TOML syntax returns `CliError::InvalidSpec`.
//!   (d) an unreachable endpoint returns `CliError::Transport` whose rendering
//!       names the endpoint and lists the concrete next steps.
//!   (e) the rendered Transport form never contains the raw token `reqwest`.
//!   (h) a `[job]`-section TOML sends the Job variant of the request.

use std::path::{Path, PathBuf};

use overdrive_cli::commands::deploy::{DeployArgs, DeployOutput};
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::{IdempotencyOutcome, SubmitWorkloadRequest};
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{
    ScriptedControlPlane, TrustCa, point_config_at, submit_acknowledgement,
};

placement!(host_pure);

/// The `endpoint` the operator config at `config_path` names.
fn config_endpoint(config_path: &Path) -> String {
    let text = std::fs::read_to_string(config_path).expect("read the trust-triple config");
    let doc: toml::Value = toml::from_str(&text).expect("parse the config");
    doc.get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|contexts| contexts.first())
        .and_then(|context| context.get("endpoint"))
        .and_then(toml::Value::as_str)
        .expect("the first context names an endpoint")
        .to_owned()
}

/// Write a valid `payments.toml` into `dir` and return its path.
fn write_valid_payments_toml(dir: &Path) -> PathBuf {
    let spec = r#"
id = "payments"
replicas = 3

[resources]
cpu = '500m'
memory = '512MiB'

[vm]
command = "/bin/true"
args = []
kernel = "/kernel"
rootfs = "/rootfs"
"#;
    let path = dir.join("payments.toml");
    std::fs::write(&path, spec).expect("write payments.toml");
    path
}

// -------------------------------------------------------------------
// (a) a valid TOML, acknowledged → DeployOutput
// -------------------------------------------------------------------

/// Scripted answer: `POST /v1/workloads` answers 200 with an acknowledgement for `payments`.
#[tokio::test]
async fn submit_with_valid_toml_against_in_process_server_returns_submit_output_with_intent_key_and_next_command()
 {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads", submit_acknowledgement("payments", &"b".repeat(64)));
    let cfg = plane.config_path();

    let args = DeployArgs { spec: write_valid_payments_toml(tmp.path()), config_path: cfg.clone() };
    let output: DeployOutput =
        overdrive_cli::commands::deploy::deploy(args).await.expect("deploy::deploy");

    assert_eq!(output.workload_id, "payments", "DeployOutput.workload_id must be 'payments'");
    assert_eq!(
        output.intent_key, "workloads/payments",
        "DeployOutput.intent_key must be 'workloads/payments'",
    );
    assert_eq!(
        output.endpoint.as_str().trim_end_matches('/'),
        config_endpoint(&cfg),
        "DeployOutput.endpoint must echo the endpoint recorded in the operator config",
    );
    assert_eq!(
        output.next_command, "overdrive workload describe payments",
        "DeployOutput.next_command must guide the operator to workload describe",
    );
    assert_eq!(output.outcome, IdempotencyOutcome::Inserted, "the acknowledged outcome is mapped");
    assert_eq!(
        output.spec_digest,
        "b".repeat(64),
        "the control plane's digest is mapped unchanged"
    );

    // The CLI sent what the TOML says: one POST whose body is the Job spec read from it.
    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "exactly one request is issued; got {requests:?}");
    assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("POST", "/v1/workloads"));
    let request: SubmitWorkloadRequest =
        serde_json::from_slice(&requests[0].body).expect("the body is a SubmitWorkloadRequest");
    let SubmitSpecInput::Job(job) = &request.spec else {
        panic!("an id-only TOML must be sent as the Job variant; got {:?}", request.spec);
    };
    assert_eq!(job.id, "payments", "the workload id sent is the TOML's");
    assert_eq!(job.replicas, 3, "the replica count sent is the TOML's");
}

// -------------------------------------------------------------------
// (b) replicas = 0 returns InvalidSpec BEFORE any HTTP call
// -------------------------------------------------------------------

/// Scripted answer: none. The plane would refuse every request, and records none.
#[tokio::test]
async fn submit_with_zero_replicas_returns_invalid_spec_before_any_http_call() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;

    let broken_spec = r#"
id = "payments"
replicas = 0

[resources]
cpu = '500m'
memory = '512MiB'

[vm]
command = "/bin/true"
args = []
kernel = "/kernel"
rootfs = "/rootfs"
"#;
    let spec_path = tmp.path().join("broken.toml");
    std::fs::write(&spec_path, broken_spec).expect("write broken.toml");

    let args = DeployArgs { spec: spec_path, config_path: plane.config_path() };
    let err = overdrive_cli::commands::deploy::deploy(args)
        .await
        .expect_err("replicas=0 must fail local validation");

    match &err {
        CliError::InvalidSpec { field, message } => {
            assert_eq!(field, "replicas", "field must name 'replicas'");
            assert!(
                message.contains("replicas") || message.contains("non-zero"),
                "message must explain the violation; got {message}",
            );
            assert!(
                message.contains('0') || message.contains("non-zero"),
                "message must name the value; got {message}",
            );
        }
        other => {
            panic!(
                "expected CliError::InvalidSpec (local validation), got {other:?} — \
                 this usually means validation leaked through to HTTP"
            );
        }
    }
    assert!(
        plane.requests().is_empty(),
        "local validation must fail before any HTTP call; the plane saw {:?}",
        plane.requests(),
    );
}

// -------------------------------------------------------------------
// (c) malformed TOML syntax returns InvalidSpec
// -------------------------------------------------------------------

/// Scripted answer: none; the spec never reaches the plane.
#[tokio::test]
async fn submit_with_malformed_toml_syntax_returns_invalid_spec() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;

    // Unclosed array bracket — malformed TOML syntax.
    let broken_syntax = r#"
id = "payments"
replicas = [1, 2, 3
cpu = '500m'
"#;
    let spec_path = tmp.path().join("broken_syntax.toml");
    std::fs::write(&spec_path, broken_syntax).expect("write broken_syntax.toml");

    let args = DeployArgs { spec: spec_path, config_path: plane.config_path() };
    let err =
        overdrive_cli::commands::deploy::deploy(args).await.expect_err("malformed TOML must fail");

    match &err {
        CliError::InvalidSpec { .. } => (),
        other => panic!("expected CliError::InvalidSpec for malformed TOML, got {other:?}"),
    }
}

// -------------------------------------------------------------------
// (d) connection-refused endpoint → Transport with two suggestions
// -------------------------------------------------------------------

/// Scripted answer: none; the operator config is pointed at a port nobody listens on.
#[tokio::test]
async fn submit_against_unreachable_endpoint_returns_transport_error_naming_endpoint_with_actionable_suggestions()
 {
    let tmp = TempDir::new().expect("tempdir");
    // The plane writes a valid trust triple, so `ApiClient::from_config`
    // succeeds and the transport layer (not ConfigLoad) is exercised.
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    point_config_at(&plane.config_path(), "https://127.0.0.1:1");

    let args = DeployArgs {
        spec: write_valid_payments_toml(tmp.path()),
        config_path: plane.config_path(),
    };
    let err = overdrive_cli::commands::deploy::deploy(args)
        .await
        .expect_err("unreachable endpoint must fail");

    match &err {
        CliError::Transport { endpoint, .. } => {
            assert!(
                endpoint.contains("127.0.0.1:1"),
                "Transport.endpoint must name the endpoint; got {endpoint}",
            );
        }
        other => panic!("expected CliError::Transport, got {other:?}"),
    }

    // Render through `render::cli_error` — must name the endpoint and
    // list the two concrete next-step suggestions (no override surface
    // exists, so no third suggestion about `--endpoint`).
    let rendered = overdrive_cli::render::cli_error(&err);
    assert!(
        rendered.contains("127.0.0.1:1"),
        "rendered error must name the endpoint; got:\n{rendered}",
    );
    let suggestion_markers = [
        ("verify", "Verify the endpoint in `~/.overdrive/config`"),
        ("start", "Start the control plane"),
    ];
    for (key, marker) in suggestion_markers {
        assert!(
            rendered.to_lowercase().contains(key),
            "rendered error must contain suggestion '{marker}' (key '{key}'); got:\n{rendered}",
        );
    }
    // Negative check: the pre-fix override suggestion must not appear.
    assert!(
        !rendered.contains("--endpoint") && !rendered.contains("OVERDRIVE_ENDPOINT"),
        "rendered error must NOT mention the removed --endpoint / OVERDRIVE_ENDPOINT override; got:\n{rendered}",
    );
}

// -------------------------------------------------------------------
// (e) rendered Transport error does NOT leak raw reqwest token
// -------------------------------------------------------------------

/// Scripted answer: none; the operator config is pointed at a port nobody listens on.
#[tokio::test]
async fn submit_transport_error_display_does_not_contain_raw_reqwest_token() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    point_config_at(&plane.config_path(), "https://127.0.0.1:1");

    let args = DeployArgs {
        spec: write_valid_payments_toml(tmp.path()),
        config_path: plane.config_path(),
    };
    let err = overdrive_cli::commands::deploy::deploy(args)
        .await
        .expect_err("unreachable endpoint must fail");

    assert!(
        matches!(err, CliError::Transport { .. }),
        "the unreachable endpoint must surface as CliError::Transport; got {err:?}"
    );
    let display_form = format!("{err}");
    let rendered = overdrive_cli::render::cli_error(&err);
    assert!(
        !display_form.contains("reqwest"),
        "Display form must not leak `reqwest` token; got:\n{display_form}",
    );
    assert!(
        !rendered.contains("reqwest"),
        "render::cli_error must not leak `reqwest` token; got:\n{rendered}",
    );
}

// -------------------------------------------------------------------
// (h) [job]-section TOML via non-streaming deploy() sends the Job kind —
//     regression for fix-detach-submit-workload-kind
// -------------------------------------------------------------------

/// A `[job]`-section TOML is sent as the Job variant of the request (the CLI's half of
/// `fix-detach-submit-workload-kind`). The name is the pinned one and overstates it: that the Job
/// discriminator is persisted is proven in the control plane (`submit_round_trip`).
/// Scripted answer: `POST /v1/workloads` answers 200 with an acknowledgement for `regression-kind`.
#[tokio::test]
async fn submit_accepts_job_section_toml_and_persists_job_discriminator() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads", submit_acknowledgement("regression-kind", &"b".repeat(64)));

    let spec = r#"
[job]
id = "regression-kind"

[vm]
command = "/bin/true"
args = []
kernel = "/kernel"
rootfs = "/rootfs"

[resources]
cpu = '100m'
memory = '64MiB'
"#;
    let path = tmp.path().join("job-section.toml");
    std::fs::write(&path, spec).expect("write job-section.toml");

    let args = DeployArgs { spec: path, config_path: plane.config_path() };
    let output: DeployOutput = overdrive_cli::commands::deploy::deploy(args)
        .await
        .expect("submit must accept [job]-section TOML");

    assert_eq!(output.workload_id, "regression-kind");
    assert_eq!(output.intent_key, "workloads/regression-kind");
    assert_eq!(output.outcome, IdempotencyOutcome::Inserted);
    assert_eq!(output.spec_digest, "b".repeat(64));

    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "exactly one request reaches the control plane: {requests:?}");
    let request: SubmitWorkloadRequest =
        serde_json::from_slice(&requests[0].body).expect("the body is a SubmitWorkloadRequest");
    assert!(
        matches!(&request.spec, SubmitSpecInput::Job(job) if job.id == "regression-kind"),
        "a [job]-section TOML must send the Job variant; got {:?}",
        request.spec,
    );
}
