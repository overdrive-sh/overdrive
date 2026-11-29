//! The node configuration file loader (US-NV-0, AC-1, AC-2, AC-3, AC-7 precondition; ADR-0370).
//!
//! Driving port: `overdrive_control_plane::load_node_config(Option<&Path>, ServerConfig)`, the
//! function `serve` calls first, before the cgroup probe and any store or bind. The loader returns
//! a `ServerConfig` or an error before any boot effect, so a refusal cannot leave a boot effect
//! behind; the test asserts the typed error and, for the no-flag case, the unchanged config.
//! Real I/O: the file is a real file under a tempdir (`integration-tests` lane). The `serve`-level
//! effect of each value (node id, region, nested declaration on the booted node) is covered in
//! `overdrive-cli`'s `node_configuration` integration test.
//!
//! Evidence tier: layer 3 (real file), example-only: every refusal is its own named test
//! (testing.md, Mandate 11).
//!
//! The scaffold returns `base` unchanged for every input and never refuses.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::path::{Path, PathBuf};

use overdrive_control_plane::dataplane_config::DataplaneConfig;
use overdrive_control_plane::{NodeConfigError, ServerConfig, load_node_config};
use overdrive_core::guest_transport::{NodeVsockPortConfig, VsockListenPort};
use overdrive_core::vm::config::VsockPort;
use overdrive_testing::placement;

placement!(host_pure);

const FULL_FILE: &str = r#"
[node]
id = "edge-1"
region = "eu-west-1"
cpu_milli = 4000
memory_bytes = 8589934592
nested_virtualization = true

[dataplane]
client_iface = "eth0"
backend_iface = "eth1"

[vsock]
beacon_port = 2000
flow_stream_port = 2001
flow_control_port = 2002
"#;

fn write_file(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("node.toml");
    std::fs::write(&path, body).expect("write the node configuration file");
    path
}

async fn load(body: &str) -> (PathBuf, Result<ServerConfig, NodeConfigError>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write_file(dir.path(), body);
    let result = load_node_config(Some(&path), ServerConfig::new()).await;
    (path, result)
}

fn refused(result: Result<ServerConfig, NodeConfigError>, what: &str) -> NodeConfigError {
    match result {
        Err(error) => error,
        Ok(_) => panic!("the loader must refuse {what}"),
    }
}

/// AC-1: every section of the file is applied through its parser; the returned `ServerConfig`
/// carries the file's values. CONTRACT_SHAPE: pure-function (the loader's only effect is the read).
#[tokio::test]
async fn the_file_sets_the_node_the_dataplane_and_the_vsock_ports() {
    let (_path, result) = load(FULL_FILE).await;
    let config = result.expect("a valid node configuration file loads");
    assert_eq!(
        config.node.id_override.as_deref(),
        Some("edge-1"),
        "the [node] id in the file must be the loaded node's id"
    );
    assert_eq!(config.node.region, "eu-west-1", "the [node] region must apply");
    assert!(config.node.nested_virtualization, "[node] nested_virtualization = true must apply");
    assert_eq!(
        config.dataplane,
        Some(DataplaneConfig { client_iface: "eth0".into(), backend_iface: "eth1".into() }),
        "the [dataplane] section must apply"
    );
    let ports = [2000_u32, 2001, 2002].map(|p| VsockListenPort::Fixed(VsockPort::new(p)));
    assert_eq!(
        config.vsock_ports,
        NodeVsockPortConfig::new(ports[0], ports[1], ports[2]).expect("valid"),
        "the [vsock] ports must apply"
    );
}

/// GUARD (AC-1, "without the flag the defaults are today's"): no path reads no file and returns the
/// base configuration unchanged.
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn without_a_node_configuration_file_the_base_configuration_is_returned_unchanged() {
    let mut base = ServerConfig::new();
    base.node.region = "base-region".to_owned();
    base.vsock_ports = NodeVsockPortConfig::kernel_assigned();
    let loaded = load_node_config(None, base).await.expect("no file means no refusal");
    assert_eq!(loaded.node.region, "base-region");
    assert_eq!(loaded.vsock_ports, NodeVsockPortConfig::kernel_assigned());
    assert!(!loaded.node.nested_virtualization, "no file, no declaration");
}

/// GUARD: a file that omits `[node]` and `[vsock]` leaves the base values in place; an absent
/// section never resets the base to its defaults.
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn a_file_that_omits_a_section_keeps_the_base_value() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path =
        write_file(dir.path(), "[dataplane]\nclient_iface = \"eth0\"\nbackend_iface = \"eth1\"\n");
    let mut base = ServerConfig::new();
    base.node.region = "base-region".to_owned();
    base.vsock_ports = NodeVsockPortConfig::kernel_assigned();
    let loaded = load_node_config(Some(&path), base).await.expect("the file loads");
    assert_eq!(loaded.node.region, "base-region", "an absent [node] must keep the base node");
    assert_eq!(
        loaded.vsock_ports,
        NodeVsockPortConfig::kernel_assigned(),
        "an absent [vsock] must keep the base ports"
    );
}

/// GUARD (ADR-0365): a file that does not declare nested virtualization leaves the node not
/// offering it, for an absent key, an absent `[node]` and an explicit `false`.
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn a_file_without_the_declaration_does_not_offer_nesting() {
    for body in ["", "[node]\nregion = \"eu-west-1\"\n", "[node]\nnested_virtualization = false\n"]
    {
        let (_path, result) = load(body).await;
        let config = result.expect("a file without the declaration loads");
        assert!(!config.node.nested_virtualization, "declaration absent or false: {body:?}");
    }
}

/// AC-1 (declaration true): `[node] nested_virtualization = true` is the node's offer.
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn a_file_declaring_nested_virtualization_offers_it() {
    let (_path, result) = load("[node]\nnested_virtualization = true\n").await;
    let config = result.expect("the declaration loads");
    assert!(
        config.node.nested_virtualization,
        "the file's nested declaration must reach the loaded configuration"
    );
}

/// AC-3 (Sad): an invalid `[vsock]` port refuses, naming the section and the key and the path.
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn sad_a_reserved_vsock_port_refuses_naming_the_section_and_key() {
    let (path, result) = load("[vsock]\nbeacon_port = 80\n").await;
    let error = refused(result, "a reserved [vsock] beacon_port");
    assert_eq!(
        error.path, path,
        "the loader must refuse a reserved [vsock] beacon_port naming the file: {error:?}"
    );
    assert_eq!(
        error.section.as_deref(),
        Some("vsock"),
        "the loader must refuse a reserved [vsock] beacon_port naming the section: {error:?}"
    );
    assert_eq!(
        error.key.as_deref(),
        Some("beacon_port"),
        "the loader must refuse a reserved [vsock] beacon_port naming the key: {error:?}"
    );
}

/// AC-3 (Sad): an invalid `[node] id` refuses at the loader, naming `[node]` and `id`, not at a late
/// observation write.
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn sad_an_invalid_node_id_refuses_naming_the_section_and_key() {
    let (_path, result) = load("[node]\nid = \"edge 1\"\n").await;
    let error = refused(result, "an invalid [node] id");
    assert_eq!(
        error.section.as_deref(),
        Some("node"),
        "the loader must refuse an invalid [node] id naming the section: {error:?}"
    );
    assert_eq!(
        error.key.as_deref(),
        Some("id"),
        "the loader must refuse an invalid [node] id naming the key: {error:?}"
    );
}

/// AC-3 (Sad): a `[node]` key of the wrong type refuses naming the section (the key is in the cause).
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn sad_a_wrongly_typed_nested_declaration_refuses_naming_the_section() {
    let (_path, result) = load("[node]\nnested_virtualization = \"true\"\n").await;
    let error = refused(result, "a string where nested_virtualization is a boolean");
    assert_eq!(
        error.section.as_deref(),
        Some("node"),
        "the loader must refuse a string where nested_virtualization is a boolean naming the \
         section: {error:?}"
    );
    assert!(
        error.cause.contains("nested_virtualization")
            || error.key.as_deref() == Some("nested_virtualization"),
        "the loader must refuse a string where nested_virtualization is a boolean naming the \
         key: {error:?}"
    );
}

/// AC-3 (Sad): a `[dataplane]` section missing a required key refuses naming `[dataplane]`.
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn sad_an_incomplete_dataplane_section_refuses_naming_the_section() {
    let (_path, result) = load("[dataplane]\nclient_iface = \"eth0\"\n").await;
    let error = refused(result, "a [dataplane] section without backend_iface");
    assert_eq!(
        error.section.as_deref(),
        Some("dataplane"),
        "the loader must refuse a [dataplane] section without backend_iface naming the section: \
         {error:?}"
    );
}

/// AC-3 (Sad): a file that is not TOML refuses, naming the path.
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn sad_a_file_that_is_not_toml_refuses_naming_the_path() {
    let (path, result) = load("[node\nid = ").await;
    let error = refused(result, "a file that is not TOML");
    assert_eq!(
        error.path, path,
        "the loader must refuse a file that is not TOML naming the path: {error:?}"
    );
}

/// AC-3 (Sad): a named file that cannot be read refuses, naming the path and no section.
/// CONTRACT_SHAPE: pure-function (the loader reads one file and returns a configuration or a typed refusal; nothing is written).
#[tokio::test]
async fn sad_a_missing_file_refuses_naming_the_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("missing.toml");
    let result = load_node_config(Some(&missing), ServerConfig::new()).await;
    let error = refused(result, "a named file that does not exist");
    assert_eq!(
        error.path, missing,
        "the loader must refuse a named file that does not exist naming the path: {error:?}"
    );
    assert_eq!(
        error.section, None,
        "the loader must refuse a named file that does not exist, naming no section: {error:?}"
    );
}
