//! US-NV-3 / G-1 — the nested admission gate (AC-7, AC-8, AC-9; ADR-0366), and the opted-in
//! admission on a node that declares it (US-NV-1's precondition).
//!
//! Driving path: the real in-process `serve` composition booted from a node configuration file
//! (`serve --node-config`), then `overdrive deploy <SPEC>` and `overdrive workload describe <ID>`
//! through the CLI handlers. The refusing state is the default node configuration (a file that does
//! not declare nested virtualization), not a fabricated flag. No VM driver is needed: the gate runs
//! before every effect of `submit_workload`, so the node composes none and none is consulted.
//!
//! Faults and oracle (testing.md, DISTILL composed-system requirement): see the feature-delta table
//! "Composed-system fault table". Oracle: the typed refusal on the wire (409, `ErrorBody`), the
//! absence of the workload in `describe` (404), and the intent store holding no key for the refused
//! workload after the node is shut down.
//!
//! Evidence tier: layer 3/4, example-only; every refusal a named test (Mandate 11).
//!
//! Today the spec parser refuses `[vm] nested_virtualization` as an unknown field, so each pending
//! test fails on the first assertion that the opted-in spec reached the node.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::path::{Path, PathBuf};

use overdrive_cli::commands::deploy::{DeployArgs, DeployOutput, deploy};
use overdrive_cli::commands::workload::{DescribeArgs, describe};
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::IdempotencyOutcome;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::overdrive_test;

use super::node_configuration::{Boot, boot_with_node_file, config_path};

const NO_DECLARATION: &str = "[node]\nregion = \"eu-west-1\"\n";
const DECLARED: &str = "[node]\nnested_virtualization = true\n";

fn job_toml(id: &str, nested: Option<&str>) -> String {
    let opt = nested.map_or_else(String::new, |v| format!("nested_virtualization = {v}\n"));
    format!(
        "[job]\nid = \"{id}\"\n\n[vm]\ncommand = \"/bin/probe\"\nargs = []\n\
         kernel = \"/kernel\"\nrootfs = \"/rootfs\"\n{opt}\n[resources]\ncpu = '500m'\nmemory = '128MiB'\n"
    )
}

fn service_toml(id: &str, nested: Option<&str>) -> String {
    let opt = nested.map_or_else(String::new, |v| format!("nested_virtualization = {v}\n"));
    format!(
        "[service]\nid = \"{id}\"\nreplicas = 1\n\n[vm]\ncommand = \"/bin/server\"\nargs = []\n\
         kernel = \"/kernel\"\nrootfs = \"/rootfs\"\n{opt}\n[resources]\ncpu = '100m'\nmemory = '128MiB'\n\n\
         [[listener]]\nport = 8080\nprotocol = \"tcp\"\n"
    )
}

fn spec_file(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write spec");
    path
}

async fn deploy_spec(boot: &Boot, name: &str, body: &str) -> Result<DeployOutput, CliError> {
    let spec = spec_file(boot.tmp.path(), name, body);
    deploy(DeployArgs { spec, config_path: config_path(boot.tmp.path()) }).await
}

async fn running(body: &str) -> Boot {
    let boot = boot_with_node_file(body).await;
    assert!(boot.result.is_ok(), "the node boots from its file");
    boot
}

/// The refusal contract: 409, the typed body, the field, and text naming the declaration.
fn assert_refused_with_the_named_cause(result: Result<DeployOutput, CliError>) {
    match result {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(
                status, 409,
                "an opted-in deploy on a node that does not declare nesting is a 409"
            );
            assert_eq!(body.error, "nested_virtualization_not_offered");
            assert_eq!(body.field.as_deref(), Some("vm.nested_virtualization"));
            assert!(
                body.message.contains("[node] nested_virtualization"),
                "the error names the missing declaration: {}",
                body.message
            );
        }
        other => panic!(
            "an opted-in deploy on a node that does not declare nested virtualization must be \
             refused 409 with the named cause: {other:?}"
        ),
    }
}

async fn assert_unknown(boot: &Boot, id: &str) {
    let result =
        describe(DescribeArgs { id: id.to_owned(), config_path: config_path(boot.tmp.path()) })
            .await;
    assert!(
        matches!(result, Err(CliError::HttpStatus { status: 404, .. })),
        "no workload {id} exists after a refused deploy: {result:?}"
    );
}

/// Every key of the intent store, read after the node is shut down.
async fn intent_keys(boot: Boot) -> (Vec<String>, tempfile::TempDir) {
    let Boot { result, tmp, .. } = boot;
    result.expect("running node").shutdown().await.expect("clean shutdown");
    let store = LocalIntentStore::open(tmp.path().join("data").join("intent.redb"))
        .expect("open the committed intent store");
    let keys = store
        .scan_prefix(b"")
        .await
        .expect("scan intent")
        .into_iter()
        .map(|(key, _)| String::from_utf8_lossy(&key).into_owned())
        .collect();
    (keys, tmp)
}

/// AC-7, AC-9 (US-NV-3, Job): a Job that opts in, deployed to a node whose file does not declare
/// nested virtualization, is refused with the named cause, is unknown to `describe`, and has no
/// intent key.
/// CONTRACT_SHAPE: unbounded-preservation (a refused deploy changes nothing the store holds).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(expected = "must be refused 409 with the named cause")]
async fn sad_an_opted_in_job_is_refused_on_a_node_that_does_not_declare_nesting() {
    let boot = running(NO_DECLARATION).await;
    assert_refused_with_the_named_cause(
        deploy_spec(&boot, "nested-probe.toml", &job_toml("nested-probe", Some("true"))).await,
    );
    assert_unknown(&boot, "nested-probe").await;
    let (keys, _tmp) = intent_keys(boot).await;
    assert!(keys.iter().all(|k| !k.contains("nested-probe")), "no intent written: {keys:?}");
}

/// AC-7, AC-9 (Service kind): the gate is not per kind; the Service refuses alike.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(expected = "must be refused 409 with the named cause")]
async fn sad_an_opted_in_service_is_refused_on_a_node_that_does_not_declare_nesting() {
    let boot = running(NO_DECLARATION).await;
    assert_refused_with_the_named_cause(
        deploy_spec(&boot, "nested-svc.toml", &service_toml("nested-svc", Some("true"))).await,
    );
    assert_unknown(&boot, "nested-svc").await;
    let (keys, _tmp) = intent_keys(boot).await;
    assert!(keys.iter().all(|k| !k.contains("nested-svc")), "no intent written: {keys:?}");
}

/// AC-7 (Sad): a node file that declares `nested_virtualization = false` is not a declaration; it
/// refuses like an absent one.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(expected = "must be refused 409 with the named cause")]
async fn sad_an_explicit_false_declaration_refuses_like_an_absent_one() {
    let boot = running("[node]\nnested_virtualization = false\n").await;
    assert_refused_with_the_named_cause(
        deploy_spec(&boot, "nested-probe.toml", &job_toml("nested-probe", Some("true"))).await,
    );
    boot.result.expect("running node").shutdown().await.expect("clean shutdown");
}

/// AC-8 (US-NV-3): on the same node a plain VM is admitted; `nested_virtualization = false` and an
/// absent field are the same plain spec. The refusal of a sibling leaves it unaffected, and the
/// store holds the plain workloads and not the refused one.
/// CONTRACT_SHAPE: bounded-change (the plain workloads' intents and nothing for the refused one).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(expected = "must be refused 409 with the named cause")]
async fn plain_vms_are_unaffected_on_a_node_that_does_not_declare_nesting() {
    let boot = running(NO_DECLARATION).await;
    let plain = deploy_spec(&boot, "plain-probe.toml", &job_toml("plain-probe", None))
        .await
        .unwrap_or_else(|e| panic!("a plain VM must be admitted: {e}"));
    assert_eq!(plain.outcome, IdempotencyOutcome::Inserted);
    // The opted-in sibling is refused (the pending assertion); the plain one above is untouched.
    assert_refused_with_the_named_cause(
        deploy_spec(&boot, "nested-probe.toml", &job_toml("nested-probe", Some("true"))).await,
    );
    // `nested_virtualization = false` is the same plain spec as an absent field.
    let explicit =
        deploy_spec(&boot, "explicit-false.toml", &job_toml("explicit-false", Some("false")))
            .await
            .unwrap_or_else(|e| {
                panic!("a VM with nested_virtualization = false must be admitted: {e}")
            });
    assert_eq!(explicit.outcome, IdempotencyOutcome::Inserted);
    let (keys, _tmp) = intent_keys(boot).await;
    assert!(keys.iter().any(|k| k.contains("plain-probe")), "{keys:?}");
    assert!(keys.iter().any(|k| k.contains("explicit-false")), "{keys:?}");
}

/// AC-4 precondition, boundary 1 (Job and Service): on a node whose file declares nested
/// virtualization an opted-in workload is admitted. The guest's behaviour is the Tier-3 test
/// `nested_virtualization_guest`.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(
    expected = "an opted-in deploy on a node that declares nested virtualization must be admitted"
)]
async fn an_opted_in_workload_is_admitted_on_a_node_that_declares_nesting() {
    let boot = running(DECLARED).await;
    for (name, body) in [
        ("nested-probe", job_toml("nested-probe", Some("true"))),
        ("nested-svc", service_toml("nested-svc", Some("true"))),
    ] {
        let out = deploy_spec(&boot, &format!("{name}.toml"), &body).await.unwrap_or_else(|e| {
            panic!(
                "an opted-in deploy on a node that declares nested virtualization must be \
                 admitted ({name}): {e}"
            )
        });
        assert_eq!(out.outcome, IdempotencyOutcome::Inserted, "{name}");
    }
    boot.result.expect("running node").shutdown().await.expect("clean shutdown");
}

/// AC-7 (Sad, spec shape): a non-boolean `nested_virtualization` is refused at deploy as an invalid
/// spec before any request is sent, and says it expects a boolean (not "unknown field").
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(expected = "a non-boolean nested_virtualization must be refused as a type error")]
async fn sad_a_non_boolean_nested_virtualization_is_refused_as_an_invalid_spec() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    for (name, value) in [("string", "\"yes\""), ("integer", "1")] {
        let spec = spec_file(tmp.path(), "bad.toml", &job_toml("bad", Some(value)));
        // No server: the spec is refused client-side before any HTTP call.
        let result = deploy(DeployArgs {
            spec,
            config_path: tmp.path().join("conf").join(".overdrive").join("config"),
        })
        .await;
        match result {
            Err(CliError::InvalidSpec { message, .. }) => assert!(
                message.contains("boolean") || message.contains("bool"),
                "a non-boolean nested_virtualization must be refused as a type error ({name}): {message}"
            ),
            other => panic!(
                "a non-boolean nested_virtualization must be refused as a type error ({name}): {other:?}"
            ),
        }
    }
}
