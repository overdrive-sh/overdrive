//! US-NV-0 — `overdrive serve --node-config <PATH>` loads the node configuration file (AC-1, AC-2,
//! AC-3; ADR-0370, GH #327).
//!
//! Driving path: the real in-process `serve` composition (`run_with_adapters`, the one entry point
//! `serve_fixture` boots every test through) with `ServeArgs.node_config` set, then `overdrive node
//! list` as the read surface. Nothing is installed that production does not install: the file is the
//! operator's own, written to a tempdir; the only replaced ports are the dataplane and the KEK, as
//! in every `serve` test.
//!
//! Evidence tier: layer 3/4 (real in-process server, real file), example-only; every refusal is its
//! own named test (Mandate 11). The loader's per-section matrix is in `overdrive-control-plane`
//! (`node_config_loader`).
//!
//! Pending markers: today `serve` ignores the file, so each pending test fails on the assertion that
//! the file's value did not take effect, or that boot was not refused.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use overdrive_cli::commands::deploy::DeployArgs;
use overdrive_cli::commands::node::{ListArgs, NodeListOutput};
use overdrive_cli::commands::serve::ServeHandle;
use overdrive_cli::commands::workload::DescribeArgs;
use overdrive_cli::http_client::CliError;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

/// The result of one `serve --node-config` boot, with the directories it used.
pub(super) struct Boot {
    pub(super) result: Result<ServeHandle, CliError>,
    pub(super) tmp: TempDir,
    pub(super) node_file: PathBuf,
}

/// Boots `serve` with `node_config = Some(<a file holding body>)`.
pub(super) async fn boot_with_node_file(body: &str) -> Boot {
    let tmp = TempDir::new().expect("tempdir");
    let node_file = tmp.path().join("node.toml");
    std::fs::write(&node_file, body).expect("write the node configuration file");
    boot_named_file(tmp, node_file).await
}

/// Boots `serve` naming `node_file` (which may not exist) as the node configuration file.
pub(super) async fn boot_named_file(tmp: TempDir, node_file: PathBuf) -> Boot {
    let bind: SocketAddr = "127.0.0.1:0".parse().expect("parse bind addr");
    let data_dir = tmp.path().join("data");
    let config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::create_dir_all(&config_dir).expect("create operator config dir");
    let mut args = super::serve_fixture::serve_args(bind, data_dir, config_dir);
    args.node_config = Some(node_file.clone());
    let result =
        super::serve_fixture::serve(args, super::serve_fixture::DataplaneChoice::Sim).await;
    Boot { result, tmp, node_file }
}

pub(super) fn config_path(tmp: &Path) -> PathBuf {
    tmp.join("conf").join(".overdrive").join("config")
}

async fn node_rows(boot: &Boot) -> NodeListOutput {
    overdrive_cli::commands::node::list(ListArgs { config_path: config_path(boot.tmp.path()) })
        .await
        .expect("node list")
}

/// A refused boot: the error and the proof that nothing was bound or written.
async fn refused(boot: Boot, what: &str) -> (CliError, TempDir, PathBuf) {
    match boot.result {
        Err(error) => (error, boot.tmp, boot.node_file),
        Ok(handle) => {
            handle.shutdown().await.expect("clean shutdown");
            panic!("boot must be refused for {what}");
        }
    }
}

/// US-NV-0 walking scenario (AC-1, AC-2): the file's node id and region are the booted node's id and
/// region, in the node-health row `node list` reads.
/// CONTRACT_SHAPE: bounded-change (the booted node's identity; nothing else is promised).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn the_node_id_and_region_in_the_file_are_the_booted_nodes() {
    let boot = boot_with_node_file("[node]\nid = \"edge-1\"\nregion = \"eu-west-1\"\n").await;
    assert!(boot.result.is_ok(), "a valid node file boots");
    let rows = node_rows(&boot).await.rows;
    let row = rows.first().expect("one node row");
    assert_eq!(row.node_id, "edge-1", "the [node] id in the file must be the booted node's id");
    assert_eq!(row.region, "eu-west-1", "the [node] region in the file must be the booted node's");
    boot.result.expect("handle").shutdown().await.expect("clean shutdown");
}

/// AC-2: with no `[node] id` the node's id is `local`, everywhere it appears.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn without_a_node_id_in_the_file_the_nodes_id_is_local() {
    let boot = boot_with_node_file("[node]\nregion = \"eu-west-1\"\n").await;
    let rows = node_rows(&boot).await.rows;
    let id = rows.first().expect("one node row").node_id.clone();
    let result = boot.result;
    result.expect("a valid node file boots").shutdown().await.expect("clean shutdown");
    assert_eq!(id, "local", "with no [node] id the node's id must be \"local\"");
}

/// AC-3 (Sad): a `[vsock]` beacon port in the reserved range refuses boot, the error names the file,
/// the `[vsock]` section and the `beacon_port` key, and nothing was bound or written: no trust
/// triple exists, because `serve` writes it only after binding.
/// CONTRACT_SHAPE: unbounded-preservation (a refused boot leaves the data and operator-config
/// directories exactly as they were).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn sad_a_reserved_vsock_port_refuses_boot_naming_the_section_and_key() {
    let boot = boot_with_node_file("[vsock]\nbeacon_port = 80\n").await;
    let (error, tmp, node_file) = refused(boot, "a reserved [vsock] beacon_port").await;
    let text = error.to_string();
    assert!(
        text.contains(&format!("node configuration {}", node_file.display()))
            && text.contains("invalid [vsock] section, key beacon_port"),
        "boot must be refused for a reserved [vsock] beacon_port, naming the file, the section \
         and the key: {text}"
    );
    assert!(
        !config_path(tmp.path()).exists(),
        "boot must be refused for a reserved [vsock] beacon_port, binding nothing: no trust \
         triple was written"
    );
}

/// AC-3 (Sad): an invalid `[node] id` refuses boot naming `[node]` and `id`.
/// CONTRACT_SHAPE: unbounded-preservation (a refused boot leaves the data and operator-config directories as they were).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn sad_an_invalid_node_id_refuses_boot_naming_the_section_and_key() {
    let boot = boot_with_node_file("[node]\nid = \"edge 1\"\n").await;
    let (error, tmp, _file) = refused(boot, "an invalid [node] id").await;
    let text = error.to_string();
    assert!(
        text.contains("invalid [node] section, key id"),
        "boot must be refused for an invalid [node] id, naming the section and key: {text}"
    );
    assert!(
        !config_path(tmp.path()).exists(),
        "boot must be refused for an invalid [node] id, binding nothing"
    );
}

/// AC-3 (Sad): a malformed `[dataplane]` section refuses boot naming `[dataplane]`.
/// CONTRACT_SHAPE: unbounded-preservation (a refused boot leaves the data and operator-config directories as they were).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn sad_an_incomplete_dataplane_section_refuses_boot_naming_the_section() {
    let boot = boot_with_node_file("[dataplane]\nclient_iface = \"eth0\"\n").await;
    let (error, _tmp, _file) = refused(boot, "a [dataplane] section without backend_iface").await;
    assert!(
        error.to_string().contains("invalid [dataplane] section"),
        "boot must be refused for a [dataplane] section without backend_iface, naming it: {error}"
    );
}

/// AC-3 (Sad): a named file that does not exist refuses boot and the error names the path, as
/// "cannot be read" (not as a section fault).
/// CONTRACT_SHAPE: unbounded-preservation (a refused boot leaves the data and operator-config directories as they were).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn sad_a_missing_node_file_refuses_boot_naming_the_path() {
    let tmp = TempDir::new().expect("tempdir");
    let missing = tmp.path().join("missing.toml");
    let boot = boot_named_file(tmp, missing.clone()).await;
    let (error, tmp, _file) = refused(boot, "a named file that does not exist").await;
    let text = error.to_string();
    assert!(
        text.contains(&format!("node configuration {}: cannot be read", missing.display())),
        "boot must be refused for a named file that does not exist, naming the path: {text}"
    );
    assert!(
        !config_path(tmp.path()).exists(),
        "boot must be refused for a named file that does not exist, binding nothing"
    );
}

/// AC-1 (PORTS-CONFIG, ruling L-6): the `[vsock]` ports in the file are the ports the booted node's
/// listeners bound, as `ServeHandle::vsock_ports()` reports them. The triple is fixed and
/// test-unique (47201..47203, above the reserved range); vsock ports are per network namespace and
/// every guest test boots in its own guest, so parallel tests cannot collide.
/// CONTRACT_SHAPE: bounded-change (the bound listener ports; nothing else is promised).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn the_vsock_ports_in_the_file_are_the_ports_the_node_bound() {
    use overdrive_core::guest_transport::GuestFlowPorts;
    use overdrive_core::vm::config::VsockPort;

    let tmp = TempDir::new().expect("tempdir");
    let node_file = tmp.path().join("node.toml");
    std::fs::write(
        &node_file,
        "[vsock]\nbeacon_port = 47201\nflow_stream_port = 47202\nflow_control_port = 47203\n",
    )
    .expect("write the node configuration file");
    let bind: SocketAddr = "127.0.0.1:0".parse().expect("parse bind addr");
    let data_dir = tmp.path().join("data");
    let config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::create_dir_all(&config_dir).expect("create operator config dir");
    let mut args = super::serve_fixture::serve_args(bind, data_dir, config_dir);
    args.node_config = Some(node_file);
    // The beacon listener binds only when a `Vm` driver is composed, so the boot carries the host
    // VMM and beacon ports, as the sibling VM tests do.
    let handle = super::serve_fixture::serve_with_vm(
        args,
        super::serve_fixture::DataplaneChoice::Sim,
        super::serve_fixture::VmPorts {
            vmm: std::sync::Arc::new(overdrive_sim::SimVmm::new(std::sync::Arc::new(
                overdrive_sim::adapters::clock::SimClock::new(),
            ))),
            beacon: std::sync::Arc::new(overdrive_host::VsockBeaconIo::new()),
        },
    )
    .await
    .expect("a valid node file boots");
    let bound = handle.vsock_ports();
    handle.shutdown().await.expect("clean shutdown");
    let flow = GuestFlowPorts::new(VsockPort::new(47_202), VsockPort::new(47_203))
        .expect("valid flow ports");
    assert_eq!(bound.flow, flow, "the [vsock] flow ports in the file must be the bound ports");
    assert_eq!(
        bound.beacon,
        Some(VsockPort::new(47_201)),
        "the [vsock] beacon_port in the file must be the bound beacon port"
    );
}

/// AC-2: the node id in the file is the node placement targets: a deployed workload's allocation
/// is on `edge-1`, not on a hard-coded `local`.
/// CONTRACT_SHAPE: bounded-change (the allocation's node; nothing else is promised).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn a_deployed_workloads_allocation_is_placed_on_the_nodes_configured_id() {
    let boot = boot_with_node_file("[node]\nid = \"edge-1\"\n").await;
    let config = config_path(boot.tmp.path());
    let handle = boot.result.expect("a valid node file boots");
    let spec = boot.tmp.path().join("payments.toml");
    std::fs::write(
        &spec,
        "id = \"payments\"\nreplicas = 1\n\n[resources]\ncpu = '500m'\nmemory = '512MiB'\n\n\
         [vm]\ncommand = \"/bin/true\"\nargs = []\nkernel = \"/kernel\"\nrootfs = \"/rootfs\"\n",
    )
    .expect("write spec");
    overdrive_cli::commands::deploy::deploy(DeployArgs { spec, config_path: config.clone() })
        .await
        .expect("deploy");
    let mut rows = Vec::new();
    for _ in 0..150 {
        let described = overdrive_cli::commands::workload::describe(DescribeArgs {
            id: "payments".to_owned(),
            config_path: config.clone(),
        })
        .await
        .expect("describe");
        rows = described.snapshot.rows;
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    handle.shutdown().await.expect("clean shutdown");
    assert!(!rows.is_empty(), "the deployed workload must be given an allocation");
    assert!(
        rows.iter().all(|row| row.node_id == "edge-1"),
        "every allocation must be placed on the configured node id edge-1: {rows:?}"
    );
}
