//! A booted control plane reports its own cluster status: mode `single`, region
//! `local`, a settled evaluation broker and the reconciler registry it composed
//! (the server half of the CLI's `cluster status` test; the CLI's own rendering
//! of a scripted answer is proven in `overdrive-cli`).
//!
//! This part boots `run_server`, reads `GET /v1/cluster/info` through the public
//! API over HTTPS with the trust triple the boot wrote, and asserts the typed
//! `ClusterStatus` body. `dispatched` is not asserted here: that the boot resync
//! pass dispatches an evaluation is covered by
//! `workload_lifecycle/convergence_loop_spawned_in_production_boot.rs`.
//!
//! CONTRACT_SHAPE: pure-function (a booted node in, its status read out; the read
//! changes nothing). Universe: the `ClusterStatus` body of `GET /v1/cluster/info`.

#![allow(
    clippy::doc_markdown,
    reason = "the required per-test CONTRACT_SHAPE declaration is a literal protocol marker"
)]

use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use overdrive_control_plane::api::ClusterStatus;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

/// Bound on how long a freshly booted server may take to drain its boot resync pass.
const BOOT_SETTLE_BOUND: Duration = Duration::from_secs(10);

/// The client the operator config would build: HTTPS, trusting the CA the
/// control plane wrote into its trust triple.
fn client_trusting_the_trust_triple(operator_config_dir: &std::path::Path) -> reqwest::Client {
    let text = std::fs::read_to_string(operator_config_dir.join(".overdrive").join("config"))
        .expect("read the trust triple");
    let doc: toml::Value = toml::from_str(&text).expect("parse the trust triple");
    let ca_b64 = doc
        .get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|contexts| {
            contexts.iter().find(|c| c.get("name").and_then(toml::Value::as_str) == Some("local"))
        })
        .and_then(|context| context.get("ca"))
        .and_then(toml::Value::as_str)
        .expect("the local context carries a ca");
    let ca_pem = BASE64.decode(ca_b64).expect("base64 decode the ca");
    let cert = reqwest::Certificate::from_pem(&ca_pem).expect("parse the CA PEM");
    reqwest::Client::builder()
        .add_root_certificate(cert)
        .https_only(true)
        .use_rustls_tls()
        .build()
        .expect("build the client")
}

/// Reads `GET /v1/cluster/info` until the broker has nothing queued, bounded by
/// [`BOOT_SETTLE_BOUND`]; panics naming the last counters otherwise.
async fn settled_cluster_status(client: &reqwest::Client, port: u16) -> ClusterStatus {
    let started = Instant::now();
    loop {
        let status: ClusterStatus = client
            .get(format!("https://localhost:{port}/v1/cluster/info"))
            .send()
            .await
            .expect("GET /v1/cluster/info")
            .json()
            .await
            .expect("decode the cluster status");
        if status.broker.queued == 0 {
            return status;
        }
        assert!(
            started.elapsed() < BOOT_SETTLE_BOUND,
            "boot resync pass did not settle within {BOOT_SETTLE_BOUND:?}; last broker \
             counters: queued={} cancelled={} dispatched={}",
            status.broker.queued,
            status.broker.cancelled,
            status.broker.dispatched,
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A booted single-node control plane reports mode `single`, region `local`, a
/// settled broker (nothing queued, nothing cancelled) and a registry carrying
/// `noop-heartbeat`.
/// CONTRACT_SHAPE: pure-function.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn cluster_status_against_in_process_server_returns_typed_output_with_reconciler_registry() {
    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let operator_config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create the data dir");
    std::fs::create_dir_all(&operator_config_dir).expect("create the operator config dir");
    let config = super::node_adapters::test_config(data_dir, operator_config_dir.clone());
    let handle = super::node_adapters::boot(config).await.expect("run_server");
    let bound = handle.local_addr().await.expect("bound addr");
    let client = client_trusting_the_trust_triple(&operator_config_dir);

    let status = settled_cluster_status(&client, bound.port()).await;

    assert_eq!(status.mode, "single", "Phase 1 control plane mode must be `single`");
    assert_eq!(status.region, "local", "Phase 1 region must be `local`");
    assert!(
        status.reconcilers.contains(&"noop-heartbeat".to_string()),
        "reconciler registry must contain `noop-heartbeat`; got {:?}",
        status.reconcilers,
    );
    assert_eq!(status.broker.queued, 0_u64, "settled broker must report queued=0");
    assert_eq!(status.broker.cancelled, 0_u64, "settled broker must report cancelled=0");

    handle.shutdown(Duration::from_secs(2)).await.expect("clean server shutdown");
}
