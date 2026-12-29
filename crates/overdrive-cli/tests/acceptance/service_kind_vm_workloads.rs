//! Service VM deploy-lane acceptance tests: the CLI's side of deploying a
//! Service with a `[vm]` driver, against a scripted control plane.
//!
//! What the control plane commits for such a Service (the persisted driver)
//! is server behaviour; it is proven in `overdrive-control-plane`
//! (`submit_service_vm_driver_intent.rs`).

#![allow(
    clippy::doc_markdown,
    reason = "the required per-test CONTRACT_SHAPE declaration is a literal protocol marker"
)]

use std::path::{Path, PathBuf};

use overdrive_cli::commands::deploy::DeployArgs;
use overdrive_control_plane::api::{IdempotencyOutcome, SubmitWorkloadRequest};
use overdrive_control_plane::streaming::ServiceSubmitEvent;
use overdrive_core::aggregate::DriverInput;
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::transition_reason::{ProbeWitness, StoppedBy};
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{
    Answer, ScriptedControlPlane, TrustCa, submit_acknowledgement,
};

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

fn write_vm_service(dir: &Path) -> PathBuf {
    let path = dir.join("vm-service.toml");
    std::fs::write(&path, VM_SERVICE_TOML).expect("write VM Service TOML");
    path
}

fn assert_vm_driver_input_preserved(driver: DriverInput) {
    let DriverInput::Vm(vm) = driver;
    assert_eq!(vm.command, "/bin/server");
    assert_eq!(vm.args, ["--serve"]);
    assert_eq!(vm.kernel, "/kernel");
    assert_eq!(vm.rootfs, "/rootfs");
}

/// The Service the plane's one `POST /v1/workloads` carried, with its VM driver checked.
fn the_one_submitted_service(plane: &ScriptedControlPlane) -> SubmitWorkloadRequest {
    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "exactly one request reaches the control plane: {requests:?}");
    assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("POST", "/v1/workloads"));
    let request: SubmitWorkloadRequest =
        serde_json::from_slice(&requests[0].body).expect("the body is a SubmitWorkloadRequest");
    let SubmitSpecInput::Service(service) = &request.spec else {
        panic!("the Service deploy lanes must submit SubmitSpecInput::Service");
    };
    assert_vm_driver_input_preserved(service.driver.clone());
    request
}

fn accepted_event() -> ServiceSubmitEvent {
    ServiceSubmitEvent::Accepted {
        spec_digest: "a".repeat(64),
        intent_key: "workloads/vm-service".to_owned(),
        outcome: IdempotencyOutcome::Inserted,
    }
}

fn ndjson(events: &[ServiceSubmitEvent]) -> Answer {
    Answer::Ndjson {
        lines: events
            .iter()
            .map(|event| serde_json::to_string(event).expect("the event serialises"))
            .collect(),
    }
}

/// S-SVM-23 (CLI half) — the detached `deploy` driving port reports the
/// scripted acknowledgement and sends the Service request with its VM driver
/// arm intact. What the control plane then commits is proven server-side.
/// CONTRACT_SHAPE: bounded-change.
/// Scripted answer: `POST /v1/workloads` answers 200 with an acknowledgement for `vm-service`.
#[tokio::test]
async fn detached_service_deploy_with_vm_driver_reports_accepted_and_workload_id() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads", submit_acknowledgement("vm-service", &"a".repeat(64)));

    let output = overdrive_cli::commands::deploy::deploy(DeployArgs {
        spec: write_vm_service(tmp.path()),
        config_path: plane.config_path(),
    })
    .await
    .expect("detached VM Service deploy must receive the scripted JSON acknowledgement");

    assert_eq!(output.workload_id, "vm-service");
    assert_eq!(output.outcome, IdempotencyOutcome::Inserted, "the acknowledged outcome is mapped");
    assert_eq!(
        output.spec_digest,
        "a".repeat(64),
        "the control plane's digest is mapped unchanged"
    );
    assert!(overdrive_cli::render::workload_submit_accepted(&output).contains("Accepted."));
    the_one_submitted_service(&plane);
}

/// S-SVM-24 — the streaming `deploy_streaming` driving port sends the same
/// existing Service request and retains its established terminal rendering and
/// exit-code result while preserving the selected VM driver arm.
/// CONTRACT_SHAPE: bounded-change.
/// Scripted answer: `POST /v1/workloads` streams `Accepted` then `Stopped` by the operator.
#[tokio::test]
async fn streaming_service_deploy_has_driver_projection_parity_with_detached_lane() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on(
        "POST",
        "/v1/workloads",
        ndjson(&[
            accepted_event(),
            ServiceSubmitEvent::Stopped {
                alloc_id: "alloc-vm-service".to_owned(),
                by: StoppedBy::Operator,
            },
        ]),
    );

    let output = overdrive_cli::commands::deploy::deploy_streaming(DeployArgs {
        spec: write_vm_service(tmp.path()),
        config_path: plane.config_path(),
    })
    .await
    .expect("streaming VM Service deploy must consume the terminal response");

    assert_eq!(output.workload_id, "vm-service");
    assert_eq!(output.exit_code, 0);
    assert_eq!(output.summary, "Service 'vm-service' was stopped by operator.\n");
    the_one_submitted_service(&plane);
}

/// S-SVM-25 — a successful Service stream returns the existing Accepted
/// acknowledgement before its existing Stable detail in one summary.
/// CONTRACT_SHAPE: bounded-change.
/// Outcome anchor: DISCUSS Elevator Pitch.
/// Scripted answer: `POST /v1/workloads` streams `Accepted` then `Stable` (37 ms, tcp startup probe).
#[tokio::test]
async fn streaming_service_success_summary_orders_one_accepted_before_one_stable() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let witness = ProbeWitness {
        probe_idx: 0,
        role: "startup".to_owned(),
        mechanic_summary: "tcp 0.0.0.0:8080".to_owned(),
    };
    plane.on(
        "POST",
        "/v1/workloads",
        ndjson(&[
            accepted_event(),
            ServiceSubmitEvent::Stable {
                alloc_id: "alloc-vm-service".to_owned(),
                settled_in_ms: 37,
                witness: witness.clone(),
            },
        ]),
    );

    let output = overdrive_cli::commands::deploy::deploy_streaming(DeployArgs {
        spec: write_vm_service(tmp.path()),
        config_path: plane.config_path(),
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
    let expected_stable =
        overdrive_cli::render::format_service_stable_summary("vm-service", 37, &witness);
    let accepted_at = output.summary.find(&expected_accepted).expect("one Accepted block");
    let stable_at = output.summary.find(&expected_stable).expect("one Stable detail");
    assert_eq!(output.summary, format!("{expected_accepted}{expected_stable}"));
    assert_eq!(output.summary.matches("Accepted.").count(), 1);
    assert_eq!(output.summary.matches("Service 'vm-service' is stable").count(), 1);
    assert!(accepted_at < stable_at, "Accepted must precede Stable: {}", output.summary);
    the_one_submitted_service(&plane);
}
