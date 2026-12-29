//! The operator trust triple a boot writes outlives the server's shutdown: an
//! operator who stops `serve` keeps the config naming its endpoint and CA.
//!
//! The control plane booted through `run_server`; the file is the one
//! `tls_bootstrap::write_trust_triple` wrote under the operator config dir
//! (`tls_bootstrap.rs` tests the file's shape, not its persistence).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the existence of the trust triple
//! file before and after the node's graceful shutdown.
#![allow(clippy::doc_markdown, reason = "protocol names in prose")]

use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::nested_virtualization_restart::DRAIN_DEADLINE;
use super::node_adapters::{boot, test_config};

#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn config_file_remains_on_disk_after_serve_shutdown() {
    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let operator_config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create the data dir");
    std::fs::create_dir_all(&operator_config_dir).expect("create the operator config dir");
    let handle = boot(test_config(data_dir, operator_config_dir.clone()))
        .await
        .expect("the control plane boots");
    let cfg_path = operator_config_dir.join(".overdrive").join("config");
    assert!(
        cfg_path.exists(),
        "trust-triple config must be written by the boot at {}",
        cfg_path.display()
    );
    handle.shutdown(DRAIN_DEADLINE).await.expect("clean shutdown");
    assert!(
        cfg_path.exists(),
        "trust-triple config must persist after serve shutdown at {}",
        cfg_path.display()
    );
}
