//! The `[node]` section of the node configuration file (US-NV-0, AC-1, AC-3; ADR-0370, ADR-0365).
//!
//! Driving port: `overdrive_worker::parse_node_section(&str) -> Result<NodeConfig, NodeSectionError>`,
//! pure over text (the contract's own boundary; the loader and `serve` that call it are covered in
//! `overdrive-control-plane` and `overdrive-cli`).
//!
//! Evidence tier: layer 1 (pure), property-based where the input space is unbounded.
//!
//! Pending markers: a test of behaviour DELIVER has not built keeps its full body and carries
//! `#[should_panic(expected = ..)]` naming the assertion that fails today (the scaffold returns
//! `NodeConfig::default()` for every input and never refuses). A test that holds today and must keep
//! holding says GUARD.
#![allow(clippy::doc_markdown, clippy::format_push_string, reason = "test text building and prose")]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_worker::{NodeConfig, NodeSectionError, parse_node_section};
use proptest::prelude::*;

const FULL_SECTION: &str = r#"
[node]
id = "edge-1"
region = "eu-west-1"
cpu_milli = 4000
memory_bytes = 8589934592
nested_virtualization = true
"#;

/// AC-1: every `[node]` key in the file lands on the parsed `NodeConfig`.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "the [node] id in the file must become the node's id override")]
fn a_node_section_sets_every_declared_value() {
    let config = parse_node_section(FULL_SECTION).expect("a valid [node] section parses");
    assert_eq!(
        config.id_override.as_deref(),
        Some("edge-1"),
        "the [node] id in the file must become the node's id override"
    );
    assert_eq!(config.region, "eu-west-1", "the [node] region must apply");
    assert_eq!(config.capacity.cpu, CpuQuantity::from_millis(4000), "cpu_milli must apply");
    assert_eq!(config.capacity.memory, ByteSize::new(8_589_934_592), "memory_bytes must apply");
    assert!(config.nested_virtualization, "[node] nested_virtualization = true must apply");
}

/// AC-1 (the unbounded input space): for every valid combination of keys the parsed config equals
/// the values written, and a key left out takes `NodeConfig::default()`'s value.
/// CONTRACT_SHAPE: pure-function. Evidence layer 1: property-based.
#[test]
#[should_panic(expected = "every [node] key written must be the value parsed")]
fn property_every_valid_node_section_parses_to_the_values_written() {
    let config =
        ProptestConfig { cases: 64, failure_persistence: None, ..ProptestConfig::default() };
    proptest!(config, |(
        id in proptest::option::of("[a-z][a-z0-9]{0,15}"),
        region in proptest::option::of("[a-z][a-z0-9]{1,10}"),
        cpu in proptest::option::of(0_u32..64_000),
        memory in proptest::option::of(0_u64..(1 << 40)),
        nested in proptest::option::of(any::<bool>()),
    )| {
        let mut text = String::from("[node]\n");
        if let Some(id) = &id { text.push_str(&format!("id = \"{id}\"\n")); }
        if let Some(region) = &region { text.push_str(&format!("region = \"{region}\"\n")); }
        if let Some(cpu) = cpu { text.push_str(&format!("cpu_milli = {cpu}\n")); }
        if let Some(memory) = memory { text.push_str(&format!("memory_bytes = {memory}\n")); }
        if let Some(nested) = nested { text.push_str(&format!("nested_virtualization = {nested}\n")); }
        let parsed = parse_node_section(&text).expect("a generated valid section parses");
        let default = NodeConfig::default();
        let expected_cpu = cpu.map_or(default.capacity.cpu, CpuQuantity::from_millis);
        let expected_memory = memory.map_or(default.capacity.memory, ByteSize::new);
        prop_assert!(
            parsed.id_override == id
                && parsed.region == region.unwrap_or_else(|| default.region.clone())
                && parsed.capacity.cpu == expected_cpu
                && parsed.capacity.memory == expected_memory
                && parsed.nested_virtualization == nested.unwrap_or(false),
            "every [node] key written must be the value parsed (section: {text:?}, got {parsed:?})"
        );
    });
}

/// GUARD (AC-1, the no-declaration default of ADR-0365): an absent `[node]` table, an empty one, or
/// a file with only other sections leaves every value at `NodeConfig::default()`, so a node that
/// does not declare nested virtualization does not offer it.
/// CONTRACT_SHAPE: pure-function.
#[test]
fn a_node_without_declarations_takes_the_defaults_and_does_not_offer_nesting() {
    for text in [
        "",
        "[node]\n",
        "[vsock]\nbeacon_port = 2000\nflow_stream_port = 2001\nflow_control_port = 2002\n",
    ] {
        let parsed = parse_node_section(text).expect("an absent or empty [node] section parses");
        assert_eq!(parsed.id_override, None, "no [node] id: {text:?}");
        assert!(!parsed.nested_virtualization, "no declaration means not offered: {text:?}");
        assert_eq!(parsed.region, NodeConfig::default().region, "{text:?}");
    }
}

/// AC-1: sections other than `[node]` are ignored by this parser (their own parsers read them), so
/// one file carries all four.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "the [node] region must apply when other sections precede it")]
fn other_sections_in_the_file_do_not_disturb_the_node_section() {
    let text = "[vsock]\nbeacon_port = 80\n[dataplane]\nclient_iface = \"eth0\"\n[node]\nregion = \"eu-west-1\"\n";
    let parsed = parse_node_section(text).expect("[node] parses whatever else the file holds");
    assert_eq!(
        parsed.region, "eu-west-1",
        "the [node] region must apply when other sections precede it"
    );
}

/// AC-3 (Sad): a malformed `[node]` is refused as `Malformed`, never silently defaulted. The pure parser
/// is iterated over each failure mode (unknown key, wrong type for each typed key, broken TOML).
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "a malformed [node] section must be refused as Malformed")]
fn sad_a_malformed_node_section_is_refused_with_the_cause() {
    let cases: [(&str, &str); 7] = [
        ("unknown key", "[node]\nregoin = \"eu-west-1\"\n"),
        ("nested as a string", "[node]\nnested_virtualization = \"yes\"\n"),
        ("nested as an integer", "[node]\nnested_virtualization = 1\n"),
        ("cpu_milli negative", "[node]\ncpu_milli = -5\n"),
        ("memory_bytes as a string", "[node]\nmemory_bytes = \"8GiB\"\n"),
        ("id as an integer", "[node]\nid = 7\n"),
        ("broken TOML", "[node\nid = \"x\"\n"),
    ];
    for (name, text) in cases {
        match parse_node_section(text) {
            Err(NodeSectionError::Malformed { cause }) => {
                assert!(!cause.is_empty(), "{name}: the cause must say what is wrong");
            }
            other => {
                panic!("a malformed [node] section must be refused as Malformed: {name}: {other:?}")
            }
        }
    }
}

/// AC-3 (Sad): a `[node]` id or region the validators reject is refused at parse time, naming the
/// key, so the refusal is the loader's and not a late observation-write failure.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "an invalid [node] value must be refused as InvalidValue")]
fn sad_an_invalid_node_id_or_region_is_refused_naming_the_key() {
    let cases: [(&str, &str, &str); 4] = [
        ("empty id", "[node]\nid = \"\"\n", "id"),
        ("id with a space", "[node]\nid = \"edge 1\"\n", "id"),
        ("id with a slash", "[node]\nid = \"edge/1\"\n", "id"),
        ("empty region", "[node]\nregion = \"\"\n", "region"),
    ];
    for (name, text, key) in cases {
        match parse_node_section(text) {
            Err(NodeSectionError::InvalidValue { key: got, .. }) => {
                assert_eq!(got, key, "{name}: the refusal must name the key");
            }
            other => {
                panic!("an invalid [node] value must be refused as InvalidValue: {name}: {other:?}")
            }
        }
    }
}
