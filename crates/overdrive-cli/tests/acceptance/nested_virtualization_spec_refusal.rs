//! US-NV-3 (AC-7, spec shape): `overdrive deploy` refuses a non-boolean `[vm] nested_virtualization`
//! as an invalid spec on the client, before any request is sent.
//!
//! Driving port: the `deploy` handler with no server configured; the refusal is client-side, so no
//! node, guest or network is involved (`crates/overdrive-cli/CLAUDE.md`: tests never spawn the binary).
//! The refusal's wording (`expected a boolean`) is pinned at the parser, in
//! `vm_nested_virtualization_spec_field`; the deploy lane reports any `[job]` parse failure through
//! its flat-spec fall-through (`commands/deploy.rs`), so this file pins only the client-side refusal.
//!
//! GUARDs: both tests pass today (the unknown-field refusal is also an `InvalidSpec` refusal) and must
//! keep passing once the field exists.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::path::Path;

use overdrive_cli::commands::deploy::{DeployArgs, deploy};
use overdrive_cli::http_client::CliError;
use overdrive_testing::placement;

placement!(host_pure);

fn job_toml(value: &str) -> String {
    format!(
        "[job]\nid = \"bad\"\n\n[vm]\ncommand = \"/bin/probe\"\nargs = []\n\
         kernel = \"/kernel\"\nrootfs = \"/rootfs\"\nnested_virtualization = {value}\n\n\
         [resources]\ncpu = '500m'\nmemory = '128MiB'\n"
    )
}

async fn assert_refused_as_an_invalid_spec(dir: &Path, name: &str, value: &str) {
    let spec = dir.join("bad.toml");
    std::fs::write(&spec, job_toml(value)).expect("write spec");
    // No server and no trust triple: only a client-side refusal can produce `InvalidSpec`.
    let result = deploy(DeployArgs {
        spec,
        config_path: dir.join("conf").join(".overdrive").join("config"),
    })
    .await;
    assert!(
        matches!(result, Err(CliError::InvalidSpec { .. })),
        "a non-boolean nested_virtualization must be refused client-side as an invalid spec ({name}): {result:?}"
    );
}

/// AC-7 (Sad): a string value is refused client-side as an invalid spec. GUARD.
/// CONTRACT_SHAPE: pure-function (spec text in, typed refusal out; no state touched).
#[tokio::test]
async fn sad_a_string_nested_virtualization_is_refused_as_an_invalid_spec() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    assert_refused_as_an_invalid_spec(tmp.path(), "string", "\"yes\"").await;
}

/// AC-7 (Sad): an integer value is refused client-side as an invalid spec. GUARD.
/// CONTRACT_SHAPE: pure-function (spec text in, typed refusal out; no state touched).
#[tokio::test]
async fn sad_an_integer_nested_virtualization_is_refused_as_an_invalid_spec() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    assert_refused_as_an_invalid_spec(tmp.path(), "integer", "1").await;
}
