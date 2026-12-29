//! S-04-A driving-adapter companion — `overdrive deploy <udp-spec>` through
//! the direct-handler path, against a scripted control plane.
//!
//! Per `crates/overdrive-cli/CLAUDE.md` this calls
//! `overdrive_cli::commands::deploy::deploy(DeployArgs { ... })` directly, the
//! in-process handler behind `overdrive deploy <SPEC>` in the detached / non-TTY
//! (JSON-ack) lane. No subprocess, no server.
//!
//! The CLI's half of the C3 guard: the operator's `protocol = "udp"` reaches the
//! wire as exactly one UDP listener on 5353 and no TCP listener, and the
//! acceptance renders as `Accepted.`. That the committed intent keeps the UDP
//! listener is proven in `overdrive-control-plane` (`submit_udp_service_intent`).

use std::path::{Path, PathBuf};

use overdrive_cli::commands::deploy::DeployArgs;
use overdrive_control_plane::api::{IdempotencyOutcome, SubmitWorkloadRequest};
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{ScriptedControlPlane, TrustCa, submit_acknowledgement};

placement!(host_pure);

/// A single-UDP-listener Service spec, the deploy half of S-04-A's
/// `dns-resolver.toml` (udp listener on 5353, backend bound on 5353).
const fn dns_resolver_udp_toml() -> &'static str {
    r#"
[service]
id = "dns-resolver"
replicas = 1

[vm]
command = "/opt/dns-resolver/bin/resolver"
args    = ["--listen", "5353"]
kernel  = "/kernel"
rootfs  = "/rootfs"

[resources]
cpu = '250m'
memory = '64MiB'

[[listener]]
port = 5353
protocol = "udp"
"#
}

fn write_toml(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write toml");
    path
}

/// Scripted answer: `POST /v1/workloads` answers 200 with an acknowledgement for `dns-resolver`.
#[tokio::test]
async fn deploy_udp_service_renders_accepted_with_workload_id() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads", submit_acknowledgement("dns-resolver", &"c".repeat(64)));

    let spec_path = write_toml(tmp.path(), "dns-resolver.toml", dns_resolver_udp_toml());
    let output = overdrive_cli::commands::deploy::deploy(DeployArgs {
        spec: spec_path,
        config_path: plane.config_path(),
    })
    .await
    .expect("deploy::deploy must accept the single-UDP-listener Service spec");

    // The deploy is accepted and renders the `workload_submit_accepted` shape,
    // exactly what `main.rs` prints for the detached / non-TTY deploy lane.
    let rendered = overdrive_cli::render::workload_submit_accepted(&output);
    assert!(
        rendered.contains("Accepted."),
        "deploy of a UDP Service must render the workload_submit_accepted shape; got:\n{rendered}",
    );
    assert_eq!(output.workload_id, "dns-resolver", "echoed workload_id must equal the spec id");
    assert_eq!(output.outcome, IdempotencyOutcome::Inserted, "the acknowledged outcome is mapped");
    assert_eq!(
        output.spec_digest,
        "c".repeat(64),
        "the control plane's digest is mapped unchanged"
    );

    // The CLI-boundary form of "the request carries proto UDP".
    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "exactly one request reaches the control plane: {requests:?}");
    assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("POST", "/v1/workloads"));
    let request: SubmitWorkloadRequest =
        serde_json::from_slice(&requests[0].body).expect("the body is a SubmitWorkloadRequest");
    let SubmitSpecInput::Service(service) = &request.spec else {
        panic!("a [service] spec must be sent as SubmitSpecInput::Service");
    };
    assert_eq!(
        service.listeners.len(),
        1,
        "exactly one listener, UDP on 5353, must be sent; listeners = {:?}",
        service.listeners,
    );
    assert_eq!(service.listeners[0].port, 5353);
    assert!(
        service.listeners[0].protocol.eq_ignore_ascii_case("udp"),
        "the listener must carry the operator's protocol, not a TCP literal; listeners = {:?}",
        service.listeners,
    );
}
