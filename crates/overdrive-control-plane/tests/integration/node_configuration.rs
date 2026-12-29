//! US-NV-0 — the node configuration file (`--node-config <PATH>`) applied to a booted node (AC-1,
//! AC-2; ADR-0370, GH #327): the boot facts the file sets.
//!
//! Driving path: the node file is applied through the pub `load_node_config`, then `run_server`
//! boots (`node_adapters::boot_with_node_file`); `GET /v1/nodes` is the read surface. Nothing is
//! installed that production does not install: the file is the operator's own, written to a
//! tempdir; the only replaced ports are the dataplane and the KEK, as in every `serve` test.
//!
//! Evidence tier: layer 3/4 (real in-process server, real file), example-only. The loader's
//! per-section matrix is in `node_config_loader`; the CLI's refusal of a bad file before the
//! server starts is in `overdrive-cli`.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use overdrive_control_plane::api::AllocStatusRowBody;
use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput, VmInput};
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::nested_virtualization_restart::Node;
use super::node_adapters::{VmPorts, boot_with_node_file, node_adapters_with_vm, test_config};

/// A booted node and its operator surface, with the directories it used.
pub(super) struct Booted {
    pub(super) node: Node,
    pub(super) tmp: TempDir,
}

/// Boots from a node file holding `body` and attaches the operator's client.
pub(super) async fn booted_from_node_file(body: &str) -> Booted {
    let (result, tmp, _node_file) = boot_with_node_file(body).await;
    let handle = result.expect("a valid node file boots");
    let node = Node::attach(handle, &tmp.path().join("conf")).await;
    Booted { node, tmp }
}

/// US-NV-0 walking scenario (AC-1, AC-2): the file's node id and region are the booted node's id and
/// region, in the node-health row `node list` reads.
/// CONTRACT_SHAPE: bounded-change (the booted node's identity; nothing else is promised).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn the_node_id_and_region_in_the_file_are_the_booted_nodes() {
    let booted = booted_from_node_file("[node]\nid = \"edge-1\"\nregion = \"eu-west-1\"\n").await;
    let rows = booted.node.nodes().await.rows;
    let row = rows.first().expect("one node row");
    assert_eq!(row.node_id, "edge-1", "the [node] id in the file must be the booted node's id");
    assert_eq!(row.region, "eu-west-1", "the [node] region in the file must be the booted node's");
    booted.node.shutdown().await.expect("clean shutdown");
}

/// AC-2: with no `[node] id` the node's id is `local`, everywhere it appears.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn without_a_node_id_in_the_file_the_nodes_id_is_local() {
    let booted = booted_from_node_file("[node]\nregion = \"eu-west-1\"\n").await;
    let rows = booted.node.nodes().await.rows;
    let id = rows.first().expect("one node row").node_id.clone();
    booted.node.shutdown().await.expect("clean shutdown");
    assert_eq!(id, "local", "with no [node] id the node's id must be \"local\"");
}

/// AC-1 (PORTS-CONFIG, ruling L-6): the `[vsock]` ports in the file are the ports the booted node's
/// listeners bound, as `ServerHandle::vsock_ports()` reports them. The triple is fixed and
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
    let data_dir = tmp.path().join("data");
    let config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::create_dir_all(&config_dir).expect("create operator config dir");
    let config = overdrive_control_plane::load_node_config(
        Some(&node_file),
        test_config(data_dir, config_dir),
    )
    .await
    .expect("a valid node file loads");
    // The beacon listener binds only when a `Vm` driver is composed, so the boot carries the host
    // VMM and beacon ports, as the sibling VM tests do.
    let adapters = node_adapters_with_vm(
        &config,
        VmPorts {
            vmm: Some(std::sync::Arc::new(overdrive_sim::SimVmm::new(std::sync::Arc::new(
                overdrive_sim::adapters::clock::SimClock::new(),
            )))),
            beacon: Some(std::sync::Arc::new(overdrive_host::VsockBeaconIo::new())),
        },
    );
    let handle = overdrive_control_plane::run_server(config, adapters)
        .await
        .expect("a valid node file boots");
    let bound = handle.vsock_ports();
    handle
        .shutdown(super::nested_virtualization_restart::DRAIN_DEADLINE)
        .await
        .expect("clean shutdown");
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
    let booted = booted_from_node_file("[node]\nid = \"edge-1\"\n").await;
    let spec = JobSpecInput {
        id: "payments".to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(512 * 1024 * 1024),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/bin/true".to_owned(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    };
    let accepted = booted.node.submit(SubmitSpecInput::Job(spec)).await;
    assert!(accepted.status().is_success(), "deploy: {}", accepted.status());
    let mut rows: Vec<AllocStatusRowBody> = Vec::new();
    for _ in 0..150 {
        rows = booted.node.describe("payments").await.rows;
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    booted.node.shutdown().await.expect("clean shutdown");
    assert!(!rows.is_empty(), "the deployed workload must be given an allocation");
    assert!(
        rows.iter().all(|row| row.node_id == "edge-1"),
        "every allocation must be placed on the configured node id edge-1: {rows:?}"
    );
}
