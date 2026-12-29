//! Step 01-03e3-fix — the CLI's submit-side dispatch of a Service-kind TOML.
//!
//! 01-03e3 migrated the CLI consumer match arms to `ServiceSubmitEvent` but
//! missed the submit-side dispatch path at
//! `crates/overdrive-cli/src/commands/deploy.rs::deploy_streaming`. Before the
//! fix, a Service-kind TOML was routed through the Job submission path and
//! returned `CliError::InvalidSpec` synchronously instead of reaching the
//! Service-kind streaming consumer.
//!
//! **S-SHCP-CLI-DISPATCH-01** — a Service-kind TOML fed through
//! `deploy_streaming` routes to the `ServiceSubmitEvent` consumer: the scripted
//! stream of `Accepted` then `Stable` renders as the Service summary, never a
//! Job summary, and the request carries the Service variant.
//!
//! Per `crates/overdrive-cli/CLAUDE.md` this calls the handler directly (no
//! subprocess) against a scripted control plane; no server is started.

use std::path::{Path, PathBuf};

use overdrive_cli::commands::deploy::DeployArgs;
use overdrive_control_plane::api::{IdempotencyOutcome, SubmitWorkloadRequest};
use overdrive_control_plane::streaming::ServiceSubmitEvent;
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::transition_reason::ProbeWitness;
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{Answer, ScriptedControlPlane, TrustCa};

placement!(host_pure);

fn write_toml(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write toml");
    path
}

// A valid Service-kind TOML per ADR-0047 / ADR-0057 / ADR-0058 — the
// `[service]` table is the kind discriminator and selects the
// `WorkloadSpecInput::Service(_)` arm of the parser.
const SERVICE_TOML: &str = r#"
[service]
id = "svc-dispatch-1"
replicas = 1

[[listener]]
port = 18080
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

// ===========================================================================
// S-SHCP-CLI-DISPATCH-01 — Service TOML routes to ServiceSubmitEvent
// ===========================================================================

/// A Service-kind TOML fed through `deploy_streaming` MUST route to
/// `deploy_streaming_service` (the `ServiceSubmitEvent` consumer surface): the
/// summary is the Service-vocabulary stable summary, and is never a
/// Job-vocabulary summary (cross-routing regression guard).
///
/// Scripted answer: `POST /v1/workloads` streams `Accepted` then `Stable` for `svc-dispatch-1`.
#[tokio::test]
async fn cli_submit_streaming_service_routes_to_service_submit_event_consumer() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let witness = ProbeWitness {
        probe_idx: 0,
        role: "startup".to_owned(),
        mechanic_summary: "tcp 0.0.0.0:18080".to_owned(),
    };
    let events = [
        ServiceSubmitEvent::Accepted {
            spec_digest: "e".repeat(64),
            intent_key: "workloads/svc-dispatch-1".to_owned(),
            outcome: IdempotencyOutcome::Inserted,
        },
        ServiceSubmitEvent::Stable {
            alloc_id: "alloc-svc-dispatch-1".to_owned(),
            settled_in_ms: 12,
            witness: witness.clone(),
        },
    ];
    plane.on(
        "POST",
        "/v1/workloads",
        Answer::Ndjson {
            lines: events
                .iter()
                .map(|event| serde_json::to_string(event).expect("the event serialises"))
                .collect(),
        },
    );

    let output = overdrive_cli::commands::deploy::deploy_streaming(DeployArgs {
        spec: write_toml(tmp.path(), "svc-dispatch-1.toml", SERVICE_TOML),
        config_path: plane.config_path(),
    })
    .await
    .expect("a Service TOML must reach the Service consumer and consume Accepted then Stable");

    let expected_stable =
        overdrive_cli::render::format_service_stable_summary("svc-dispatch-1", 12, &witness);
    assert!(
        output.summary.contains(&expected_stable),
        "S-SHCP-CLI-DISPATCH-01: the summary must carry the Service stable summary \
         {expected_stable:?}; got: {:?}",
        output.summary,
    );
    assert!(
        !output.summary.contains("Job '"),
        "S-SHCP-CLI-DISPATCH-01: Service TOML must NOT produce a Job-vocabulary summary; got: {:?}",
        output.summary,
    );
    assert_eq!(output.exit_code, 0, "a stable Service exits 0");

    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "exactly one request reaches the control plane: {requests:?}");
    let request: SubmitWorkloadRequest =
        serde_json::from_slice(&requests[0].body).expect("the body is a SubmitWorkloadRequest");
    assert!(
        matches!(&request.spec, SubmitSpecInput::Service(service) if service.id == "svc-dispatch-1"),
        "the Service TOML must be submitted as the Service variant; got {:?}",
        request.spec,
    );
}
