//! Direct-handler-call acceptance tests for `overdrive workload restart`
//! against a scripted control plane (`crates/overdrive-cli/CLAUDE.md`: no
//! subprocess, no server).
//!
//! These cover how the CLI maps what the control plane answers: it preserves
//! the label of the `RestartOutcome` the server sent, echoes the endpoint the
//! operator config names, and turns a 404 into a typed error with a non-zero
//! exit code. When a restart answers `Restarted` or `Resumed`, and the sentinel
//! it reads, is asserted in `overdrive-control-plane`.
//!
//! Acceptance coverage:
//!   * S-BIR-CLI-RESTART-SUCCESS (US-BIR-1): a scripted `Restarted` answer for
//!     `payments` reaches the caller as `RestartOutput { workload_id: "payments",
//!     outcome: Restarted }`; the endpoint is the one in the operator config.
//!   * S-BIR-CLI-RESTART-RESUMED (US-BIR-1): a scripted `Resumed` answer reaches
//!     the caller as `Resumed`. With the success scenario this pins BOTH
//!     directions, so neither hardcode can survive: the CLI PRESERVES the
//!     server's label rather than fabricating it.
//!   * S-BIR-CLI-RESTART-UNKNOWN (US-BIR-1 AC5): a scripted 404 returns
//!     `Err(CliError::HttpStatus { status: 404, body.error == "not_found" })`
//!     AND `render::cli_error_to_exit_code(&err)` is non-zero.

use overdrive_cli::commands::workload::{RestartArgs, RestartOutput};
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::{ErrorBody, RestartOutcome, RestartWorkloadResponse};
use overdrive_testing::placement;

use crate::scripted_control_plane::{Answer, ScriptedControlPlane, TrustCa};

placement!(host_pure);

fn restarted_as(outcome: RestartOutcome) -> Answer {
    let body = RestartWorkloadResponse { workload_id: "payments".to_owned(), outcome };
    Answer::Json { status: 200, body: serde_json::to_string(&body).expect("the response") }
}

async fn restart(plane: &ScriptedControlPlane, id: &str) -> Result<RestartOutput, CliError> {
    overdrive_cli::commands::workload::restart(RestartArgs {
        id: id.to_string(),
        config_path: plane.config_path(),
    })
    .await
}

fn assert_one_restart_post(plane: &ScriptedControlPlane, id: &str) {
    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "one request reaches the control plane: {requests:?}");
    assert_eq!(
        (requests[0].method.as_str(), requests[0].path.as_str()),
        ("POST", format!("/v1/workloads/{id}/restart").as_str()),
    );
}

#[tokio::test]
async fn workload_restart_for_declared_workload_returns_restart_output() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads/:id/restart", restarted_as(RestartOutcome::Restarted));

    let output = restart(&plane, "payments")
        .await
        .expect("workload::restart must succeed for a declared workload");

    assert_eq!(
        output.workload_id, "payments",
        "RestartOutput.workload_id must echo the restarted workload id",
    );
    assert_eq!(
        output.outcome,
        RestartOutcome::Restarted,
        "the CLI must preserve the server's Restarted label",
    );
    // The endpoint the POST was issued to must match the one the operator
    // config names: the handler read it from disk, not from a default.
    let config: toml::Value = toml::from_str(
        &std::fs::read_to_string(plane.config_path()).expect("read the operator config"),
    )
    .expect("parse the operator config");
    let configured = config
        .get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|contexts| contexts.first())
        .and_then(|context| context.get("endpoint"))
        .and_then(toml::Value::as_str)
        .expect("the operator config names an endpoint");
    assert_eq!(
        output.endpoint,
        url::Url::parse(configured).expect("a valid endpoint"),
        "RestartOutput.endpoint must echo the endpoint recorded in the operator config",
    );
    assert_one_restart_post(&plane, "payments");
}

#[tokio::test]
async fn workload_restart_of_stopped_workload_returns_resumed() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads/:id/restart", restarted_as(RestartOutcome::Resumed));

    let output =
        restart(&plane, "payments").await.expect("restart of a stopped workload must succeed");

    assert_eq!(
        output.workload_id, "payments",
        "RestartOutput.workload_id must echo the restarted workload id",
    );
    assert_eq!(
        output.outcome,
        RestartOutcome::Resumed,
        "the CLI must preserve the server's Resumed label",
    );
    assert_one_restart_post(&plane, "payments");
}

#[tokio::test]
async fn workload_restart_for_unknown_workload_returns_typed_404_and_nonzero_exit() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let body = ErrorBody {
        error: "not_found".to_owned(),
        message: "workloads/nonexistent".to_owned(),
        field: None,
    };
    plane.on(
        "POST",
        "/v1/workloads/:id/restart",
        Answer::Json { status: 404, body: serde_json::to_string(&body).expect("the body") },
    );

    let err = restart(&plane, "nonexistent")
        .await
        .expect_err("workload::restart must fail for an undeclared workload");

    match &err {
        CliError::HttpStatus { status, body } => {
            assert_eq!(*status, 404_u16, "expected HTTP 404 for unknown workload; got {}", *status);
            assert_eq!(body.error, "not_found", "error class must be `not_found`");
        }
        other => panic!(
            "expected CliError::HttpStatus (status: 404) for unknown workload, got {other:?}"
        ),
    }

    // The CLI maps the 404 to a non-zero exit code — not a silent success.
    let exit_code = overdrive_cli::render::cli_error_to_exit_code(&err);
    assert_ne!(exit_code, 0, "an unknown-workload restart must map to a non-zero exit code");
    assert_one_restart_post(&plane, "nonexistent");
}
