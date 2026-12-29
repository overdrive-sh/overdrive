//! S-CLI-03 — `overdrive deploy | jq -r .spec_digest` pipeline-equivalent.
//!
//! Per `docs/feature/cli-submit-vs-deploy-and-alloc-status/deliver/03-02`
//! step 03-02 acceptance criteria:
//!
//! > When the operator runs
//! >   `overdrive deploy ./payments.toml | jq -r .spec_digest`
//! > Then jq's output is a single line of 64 hex characters
//!
//! ## In-process equivalent (per `crates/overdrive-cli/CLAUDE.md`)
//!
//! This crate never spawns `overdrive` as a child process. The structural
//! property the shell-pipeline form exercises is:
//!
//! > a non-TTY stdout (`stdin` of the next pipeline stage) MUST auto-select the
//! > JSON-ack lane, which emits the control plane's `spec_digest` as a 64-char
//! > lowercase-hex SHA-256.
//!
//! It is exercised in-process against a scripted control plane:
//!
//! 1. The dispatch decision under a pipe is `should_stream(detach=false,
//!    is_terminal=false)`, `false`: the same pure function `main.rs` branches on.
//! 2. The JSON-ack lane is `commands::deploy::deploy`, the lane
//!    `should_stream == false` selects; the plane answers with a JSON
//!    acknowledgement carrying a fixed digest.
//! 3. The typed `DeployOutput.spec_digest` is what `jq -r .spec_digest` would
//!    extract from the response body.

use std::path::{Path, PathBuf};

use overdrive_cli::commands::deploy::{DeployArgs, DeployOutput, should_stream};
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{ScriptedControlPlane, TrustCa, submit_acknowledgement};

placement!(host_pure);

fn write_toml(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write toml");
    path
}

/// Minimal valid spec; the plane answers without running it.
const fn payments_spec_toml() -> &'static str {
    r#"
id = "payments"
replicas = 1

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

/// Scripted answer: `POST /v1/workloads` answers 200 with an acknowledgement
/// for `payments` carrying the fixed digest `0123456789abcdef` repeated.
#[tokio::test]
async fn pipe_redirected_submit_emits_64_char_hex_spec_digest_via_json_lane() {
    let tmp = TempDir::new().expect("tempdir");
    let scripted_digest = "0123456789abcdef".repeat(4);
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/workloads", submit_acknowledgement("payments", &scripted_digest));

    // Step 1 — the dispatch decision under a pipe-redirected stdout. With
    // detach=false and is_terminal=false the lane selected is the JSON-ack lane
    // (truth-table row 3 from architecture.md §6).
    assert!(
        !should_stream(false, false),
        "S-CLI-03 precondition: pipe-redirected stdout (is_terminal=false) without --detach \
         MUST select the JSON-ack lane — got `should_stream == true`, which would route to the \
         streaming consumer instead of the single JSON object the pipeline expects",
    );

    // Step 2 — call the lane the dispatch decision selects (JSON-ack), which
    // is what main.rs would do under the pipeline.
    let output: DeployOutput = overdrive_cli::commands::deploy::deploy(DeployArgs {
        spec: write_toml(tmp.path(), "payments.toml", payments_spec_toml()),
        config_path: plane.config_path(),
    })
    .await
    .expect("S-CLI-03: pipe-redirected `overdrive deploy ./payments.toml` MUST succeed");

    // Step 3 — assert on the field `jq -r .spec_digest` would extract.
    assert_eq!(
        output.spec_digest.len(),
        64,
        "S-CLI-03 KPI: `jq -r .spec_digest` output must be 64 chars (SHA-256 lowercase-hex); \
         got {} chars: `{}`",
        output.spec_digest.len(),
        output.spec_digest,
    );
    assert!(
        output.spec_digest.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "S-CLI-03 KPI: `jq -r .spec_digest` output must be lowercase ASCII hex; got `{}`",
        output.spec_digest,
    );
    assert_eq!(output.spec_digest, scripted_digest, "the digest is the control plane's, unchanged");
}
