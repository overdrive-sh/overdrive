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
//! Pending-test RED: each refusal test panics on the contract assertion
//! (`assert_refused_with_the_named_cause`) in every state before gate G-1 lands: while the spec
//! parser still refuses `[vm] nested_virtualization` as an unknown field (the deploy is an
//! `InvalidSpec`, not the 409), and once the field parses but the node admits the opted-in deploy
//! (an `Ok` outcome, not the 409). The `should_panic` text is the contract assertion's own prefix,
//! so it holds in both states.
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
    service_toml_on(id, nested, 8080)
}

fn service_toml_on(id: &str, nested: Option<&str>, port: u16) -> String {
    let opt = nested.map_or_else(String::new, |v| format!("nested_virtualization = {v}\n"));
    format!(
        "[service]\nid = \"{id}\"\nreplicas = 1\n\n[vm]\ncommand = \"/bin/server\"\nargs = []\n\
         kernel = \"/kernel\"\nrootfs = \"/rootfs\"\n{opt}\n[resources]\ncpu = '100m'\nmemory = '128MiB'\n\n\
         [[listener]]\nport = {port}\nprotocol = \"tcp\"\n"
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

/// The VIP the control plane reports for a Service through `workload describe`.
async fn vip_of(boot: &Boot, id: &str) -> u32 {
    let out =
        describe(DescribeArgs { id: id.to_owned(), config_path: config_path(boot.tmp.path()) })
            .await
            .expect("describe an admitted Service");
    let vip = out.snapshot.vip.unwrap_or_else(|| panic!("the Service {id} has an issued VIP"));
    u32::from(vip.parse::<std::net::Ipv4Addr>().expect("the issued VIP is IPv4"))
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
#[should_panic(
    expected = "an opted-in deploy on a node that does not declare nested virtualization must be refused 409 with the named cause"
)]
async fn sad_an_opted_in_job_is_refused_on_a_node_that_does_not_declare_nesting() {
    let boot = running(NO_DECLARATION).await;
    assert_refused_with_the_named_cause(
        deploy_spec(&boot, "nested-probe.toml", &job_toml("nested-probe", Some("true"))).await,
    );
    // The same refusal on a repeated deploy: the node holds no state of the first attempt.
    assert_refused_with_the_named_cause(
        deploy_spec(&boot, "nested-probe.toml", &job_toml("nested-probe", Some("true"))).await,
    );
    assert_unknown(&boot, "nested-probe").await;
    let (keys, _tmp) = intent_keys(boot).await;
    assert!(keys.iter().all(|k| !k.contains("nested-probe")), "no intent written: {keys:?}");
}

/// AC-7, AC-9 (Service kind): the gate is not per kind; the Service refuses alike, and the refusal
/// allocates no VIP.
/// CONTRACT_SHAPE: unbounded-preservation (a refused deploy changes neither the store nor the VIP pool).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(
    expected = "an opted-in deploy on a node that does not declare nested virtualization must be refused 409 with the named cause"
)]
async fn sad_an_opted_in_service_is_refused_on_a_node_that_does_not_declare_nesting() {
    let boot = running(NO_DECLARATION).await;
    // A plain Service first, so the allocator has an issued VIP to compare the next one against.
    deploy_spec(&boot, "plain-a.toml", &service_toml_on("plain-a", None, 8081))
        .await
        .unwrap_or_else(|e| panic!("a plain Service must be admitted: {e}"));
    let vip_a = vip_of(&boot, "plain-a").await;
    assert_refused_with_the_named_cause(
        deploy_spec(&boot, "nested-svc.toml", &service_toml("nested-svc", Some("true"))).await,
    );
    assert_unknown(&boot, "nested-svc").await;
    // The refusal consumed no VIP: the allocator hands the next plain Service the very next
    // address (it scans the pool for the first free one).
    deploy_spec(&boot, "plain-b.toml", &service_toml_on("plain-b", None, 8082))
        .await
        .unwrap_or_else(|e| panic!("a plain Service must be admitted after the refusal: {e}"));
    assert_eq!(
        vip_of(&boot, "plain-b").await,
        vip_a + 1,
        "the refused Service must not have allocated a VIP"
    );
    let (keys, _tmp) = intent_keys(boot).await;
    assert!(keys.iter().all(|k| !k.contains("nested-svc")), "no intent written: {keys:?}");
}

/// AC-7 (Sad): a node file that declares `nested_virtualization = false` is not a declaration; it
/// refuses like an absent one, and the refused workload is unknown and has no intent key.
/// CONTRACT_SHAPE: unbounded-preservation (a refused deploy changes nothing the store holds).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(
    expected = "an opted-in deploy on a node that does not declare nested virtualization must be refused 409 with the named cause"
)]
async fn sad_an_explicit_false_declaration_refuses_like_an_absent_one() {
    let boot = running("[node]\nnested_virtualization = false\n").await;
    assert_refused_with_the_named_cause(
        deploy_spec(&boot, "nested-probe.toml", &job_toml("nested-probe", Some("true"))).await,
    );
    assert_unknown(&boot, "nested-probe").await;
    let (keys, _tmp) = intent_keys(boot).await;
    assert!(keys.iter().all(|k| !k.contains("nested-probe")), "no intent written: {keys:?}");
}

/// AC-8 (US-NV-3): on the same node a plain VM is admitted; `nested_virtualization = false` and an
/// absent field are the same plain spec. The refusal of a sibling leaves it unaffected, and the
/// store holds the plain workloads and not the refused one.
/// CONTRACT_SHAPE: bounded-change (the plain workloads' intents and nothing for the refused one).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(
    expected = "an opted-in deploy on a node that does not declare nested virtualization must be refused 409 with the named cause"
)]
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
    assert_unknown(&boot, "nested-probe").await;
    let (keys, _tmp) = intent_keys(boot).await;
    assert!(keys.iter().any(|k| k.contains("plain-probe")), "{keys:?}");
    assert!(keys.iter().any(|k| k.contains("explicit-false")), "{keys:?}");
    assert!(
        keys.iter().all(|k| !k.contains("nested-probe")),
        "no intent for the refused: {keys:?}"
    );
}

/// AC-4 precondition, boundary 1 (Job and Service): on a node whose file declares nested
/// virtualization an opted-in workload is admitted. The guest's behaviour is the Tier-3 test
/// `nested_virtualization_guest`.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
#[should_panic(
    expected = "an opted-in deploy on a node that declares nested virtualization must be admitted (nested-probe): invalid job spec: field `toml`"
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
