//! Regression test for `fix-cli-endpoint-config-only`.
//!
//! Before this fix, `--endpoint` carried a clap `default_value` of
//! `http://127.0.0.1:7001`, which made `args.endpoint` always set, which
//! made every handler pass `Some(args.endpoint.as_str())` to
//! `ApiClient::from_config_with_endpoint`, which short-circuited the
//! config-file fallback. The operator config at `~/.overdrive/config`
//! was never consulted for endpoint resolution — the scheme (`http` vs
//! `https`) in the error message was the smoking gun.
//!
//! The fix removes the override surface entirely (no `--endpoint`, no
//! `OVERDRIVE_ENDPOINT`). The operator config is the sole source of
//! the client endpoint.
//!
//! This test pins that contract against a scripted control plane: the trust
//! triple names the plane's ephemeral port, `deploy::deploy` is invoked without
//! any endpoint argument (the field no longer exists), and the POST reaches the
//! plane, proving the client read the endpoint from the config rather than from
//! a hardcoded default.
//!
//! Per `crates/overdrive-cli/CLAUDE.md` this is a direct handler call, not a
//! subprocess.

use std::path::{Path, PathBuf};

use overdrive_cli::commands::deploy::{DeployArgs, DeployOutput};
use overdrive_control_plane::api::IdempotencyOutcome;
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{ScriptedControlPlane, TrustCa, submit_acknowledgement};

placement!(host_pure);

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

/// When the operator config names the plane's endpoint, `deploy::deploy` —
/// invoked WITHOUT any endpoint argument — reads that endpoint from the config
/// and the POST reaches the plane.
///
/// Pins the fix for the bug where a clap `default_value` on `--endpoint`
/// short-circuited the config-file fallback. Removing the override surface
/// means the handler can only reach the endpoint the config names; if that
/// endpoint is wrong, this test fails.
///
/// Scripted answer: `POST /v1/workloads` answers 200 with an acknowledgement for `payments`.
#[tokio::test]
async fn job_submit_reads_endpoint_from_config_when_no_override_is_provided() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads", submit_acknowledgement("payments", &"d".repeat(64)));
    let cfg = plane.config_path();

    let args = DeployArgs { spec: write_valid_payments_toml(tmp.path()), config_path: cfg.clone() };
    let output: DeployOutput =
        overdrive_cli::commands::deploy::deploy(args).await.expect("deploy::deploy");

    // The POST reached the plane the config names.
    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "the scripted control plane must be hit once: {requests:?}");
    assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("POST", "/v1/workloads"));

    // The resolved endpoint MUST match the one the config records — proving
    // the client read it from disk rather than from a hardcoded default. The
    // scheme is `https`, not the pre-fix `http` default.
    assert_eq!(
        output.endpoint.as_str().trim_end_matches('/'),
        config_endpoint(&cfg),
        "DeployOutput.endpoint must echo the endpoint recorded in the operator config",
    );
    assert_eq!(output.endpoint.scheme(), "https");
    assert_eq!(output.outcome, IdempotencyOutcome::Inserted, "the acknowledged outcome is mapped");
    assert_eq!(
        output.spec_digest,
        "d".repeat(64),
        "the control plane's digest is mapped unchanged"
    );
}
