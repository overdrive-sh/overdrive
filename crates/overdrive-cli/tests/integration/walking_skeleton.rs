//! Walking-skeleton CLI surface for phase-1-control-plane-core: how the CLI
//! maps what a control plane answers to its typed results, against a scripted
//! control plane (`crates/overdrive-cli/CLAUDE.md`: no subprocess, no server).
//!
//! The handlers are called directly. The test keeps its name,
//! `walking_skeleton_ws1_ws2_ws3_post_adr_0020_wire_shape`, so its selection is unchanged, but only
//! WS-1's CLI half stays here: the submit and describe mappings. WS-2 (`cluster status`: mode,
//! region, reconciler registry, broker) and WS-3 (the idempotent resubmit: `Unchanged`, the stable
//! digest, the 409 for a different spec) moved to the control plane under D12. Their covering
//! tests are `cluster_status_booted_registry` (WS-2), `idempotent_resubmit` and
//! `submit_round_trip` (WS-3), and `describe_round_trip` (the describe digest and the 404 body),
//! all in `overdrive-control-plane`; the trust triple surviving serve shutdown is
//! `trust_triple_survives_shutdown` there.
//!
//! Acceptance coverage:
//!   (a) deploy then describe through direct handler calls: the submit output
//!       names the workload and its intent key, the request the CLI sent
//!       carries the spec, and the describe output counts exactly the rows it
//!       carries, with the empty-state diagnosis only when there are none
//!   (b) a describe answered 404 is `CliError::HttpStatus { status: 404, .. }`
//!       with the server's actionable message

use std::path::{Path, PathBuf};

use overdrive_cli::commands::deploy::DeployArgs;
use overdrive_cli::commands::workload::{DescribeArgs, WorkloadDescribeOutput};
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::{
    AllocStateWire, AllocStatusResponse, AllocStatusRowBody, ErrorBody, ResourcesBody,
    SubmitWorkloadRequest,
};
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{
    Answer, ScriptedControlPlane, TrustCa, submit_acknowledgement,
};

placement!(host_pure);

const DIGEST: &str = "d3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

const fn payments_toml_spec_str() -> &'static str {
    r#"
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
"#
}

fn write_toml(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write toml");
    path
}

fn row(workload: &str, index: usize) -> AllocStatusRowBody {
    AllocStatusRowBody {
        alloc_id: format!("alloc-{workload}-{index}"),
        workload_id: workload.to_owned(),
        node_id: "local".to_owned(),
        state: AllocStateWire::Pending,
        reason: None,
        resources: ResourcesBody {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(512 * 1024 * 1024),
        },
        workload_addr: None,
        started_at: None,
        exit_code: None,
        last_transition: None,
        error: None,
        last_terminated: None,
        terminal: None,
        network_cleanup_pending: false,
        svid_issue_failures: 0,
        last_svid_issue_failure: None,
        restart_count: 0,
    }
}

fn snapshot(rows: Vec<AllocStatusRowBody>) -> Answer {
    let body = AllocStatusResponse {
        workload_id: Some("payments".to_owned()),
        spec_digest: Some(DIGEST.to_owned()),
        replicas_desired: 3,
        rows,
        ..AllocStatusResponse::default()
    };
    Answer::Json { status: 200, body: serde_json::to_string(&body).expect("the snapshot") }
}

async fn describe(plane: &ScriptedControlPlane) -> WorkloadDescribeOutput {
    overdrive_cli::commands::workload::describe(DescribeArgs {
        id: "payments".to_string(),
        config_path: plane.config_path(),
    })
    .await
    .expect("workload::describe")
}

// -------------------------------------------------------------------
// (a) WALKING-SKELETON — deploy then describe via direct handler calls under
// the post-ADR-0020 wire shape, against scripted answers.
// -------------------------------------------------------------------

#[tokio::test]
async fn walking_skeleton_ws1_ws2_ws3_post_adr_0020_wire_shape() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads", submit_acknowledgement("payments", DIGEST));
    plane.on("GET", "/v1/allocs", snapshot(vec![]));

    let spec_path = write_toml(tmp.path(), "payments.toml", payments_toml_spec_str());
    let submit_output = overdrive_cli::commands::deploy::deploy(DeployArgs {
        spec: spec_path,
        config_path: plane.config_path(),
    })
    .await
    .expect("deploy::deploy");
    assert_eq!(submit_output.workload_id, "payments");
    assert_eq!(submit_output.intent_key, "workloads/payments");

    // The request the CLI built carries the operator's spec.
    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "one request reaches the control plane: {requests:?}");
    assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("POST", "/v1/workloads"));
    let request: SubmitWorkloadRequest =
        serde_json::from_slice(&requests[0].body).expect("the body is a SubmitWorkloadRequest");
    let SubmitSpecInput::Job(job) = &request.spec else {
        panic!("a spec with no [service] section is sent as SubmitSpecInput::Job");
    };
    assert_eq!((job.id.as_str(), job.replicas), ("payments", 3));

    // No row yet: the output counts what the snapshot carries and diagnoses the empty state.
    let empty = describe(&plane).await;
    assert_eq!(empty.workload_id, "payments", "describe output must echo workload id");
    assert_eq!(
        empty.allocations_total,
        empty.snapshot.rows.len(),
        "allocations_total must count exactly the rows in the snapshot",
    );
    assert_eq!(empty.allocations_total, 0);
    assert_eq!(empty.spec_digest, DIGEST, "the control plane's digest is mapped unchanged");
    assert!(
        empty.empty_state_message.contains("0 allocations for workload"),
        "empty_state_message must diagnose the zero-allocation state; got: {}",
        empty.empty_state_message,
    );
    assert!(
        empty.empty_state_message.contains("converged"),
        "empty_state_message must explain the workload has not yet converged; got: {}",
        empty.empty_state_message,
    );

    // A row exists: the diagnosis is gone, and every row belongs to the described workload.
    plane.on("GET", "/v1/allocs", snapshot(vec![row("payments", 0)]));
    let populated = describe(&plane).await;
    assert_eq!(populated.allocations_total, populated.snapshot.rows.len());
    assert_eq!(populated.allocations_total, 1);
    assert!(
        populated.snapshot.rows.iter().all(|row| row.workload_id == "payments"),
        "every allocation row must belong to the described workload; got: {:?}",
        populated.snapshot.rows,
    );
    assert!(
        populated.empty_state_message.is_empty(),
        "empty_state_message must be empty once allocation rows exist; got: {}",
        populated.empty_state_message,
    );
}

// -------------------------------------------------------------------
// (b) workload::describe for unknown workload → typed 404 with actionable message
// -------------------------------------------------------------------

#[tokio::test]
async fn describe_for_unknown_workload_returns_typed_http_status_404_with_actionable_message() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let body = ErrorBody {
        error: "not_found".to_owned(),
        message: "workloads/mystery".to_owned(),
        field: None,
    };
    plane.on(
        "GET",
        "/v1/allocs",
        Answer::Json { status: 404, body: serde_json::to_string(&body).expect("the body") },
    );

    let err = overdrive_cli::commands::workload::describe(DescribeArgs {
        id: "mystery".to_string(),
        config_path: plane.config_path(),
    })
    .await
    .expect_err("workload::describe must fail for an unknown workload");

    match &err {
        CliError::HttpStatus { status, body } => {
            assert_eq!(*status, 404_u16, "expected HTTP 404 for unknown workload; got {}", *status);
            assert_eq!(body.error, "not_found", "error class must be `not_found`");
            // Message must name the offending workload id so the operator can act.
            assert!(
                body.message.contains("mystery") || body.message.contains("workloads/mystery"),
                "ErrorBody.message must name `mystery`; got: {}",
                body.message,
            );
        }
        other => panic!(
            "expected CliError::HttpStatus {{ status: 404, .. }} for unknown workload, got {other:?}"
        ),
    }
    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "one request reaches the control plane: {requests:?}");
    assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("GET", "/v1/allocs"));
}
