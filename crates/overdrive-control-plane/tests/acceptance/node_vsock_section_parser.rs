//! The `[vsock]` section of the node configuration file (US-NV-0, AC-1, AC-3; ADR-0370, ADR-0218).
//!
//! Driving port: `overdrive_control_plane::parse_vsock_section(&str)`, pure over text. The loader and
//! `serve` that call it are covered in `node_config_loader` (integration) and `overdrive-cli`.
//! Evidence tier: layer 1 (pure); the input space of ports is unbounded, so one property covers it
//! and the refusals are enumerated example by example.
//!
//! The scaffold returns `NodeVsockPortConfig::default()` for every input and never refuses; a
//! pending test fails on the assertion that names the missing behaviour.

#![allow(clippy::doc_markdown)]

use overdrive_control_plane::error::ControlPlaneError;
use overdrive_control_plane::parse_vsock_section;
use overdrive_core::guest_transport::{NodeVsockPortConfig, VsockListenPort};
use overdrive_core::vm::config::VsockPort;
use overdrive_testing::placement;
use proptest::prelude::*;

placement!(host_pure);

const fn fixed(port: u32) -> VsockListenPort {
    VsockListenPort::Fixed(VsockPort::new(port))
}

/// GUARD (AC-1): a file with no `[vsock]` section leaves the three ports at the ADR-0218 defaults
/// (1234 / 1240 / 1243), so a node that names none behaves as today.
/// CONTRACT_SHAPE: pure-function.
#[test]
fn an_absent_vsock_section_takes_the_default_ports() {
    let parsed = parse_vsock_section("[node]\nregion = \"eu-west-1\"\n").expect("absent section");
    assert_eq!(parsed, NodeVsockPortConfig::default(), "absent [vsock] means the defaults");
}

/// AC-1: the three ports in the file are the node's three listener ports; `0` for all three asks
/// the kernel to assign them.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "the [vsock] ports in the file must be the node's listener ports")]
fn a_vsock_section_sets_the_listener_ports() {
    let named = parse_vsock_section(
        "[vsock]\nbeacon_port = 2000\nflow_stream_port = 2001\nflow_control_port = 2002\n",
    )
    .expect("three fixed ports parse");
    assert_eq!(
        named,
        NodeVsockPortConfig::new(fixed(2000), fixed(2001), fixed(2002)).expect("valid ports"),
        "the [vsock] ports in the file must be the node's listener ports"
    );
    let kernel = parse_vsock_section(
        "[vsock]\nbeacon_port = 0\nflow_stream_port = 0\nflow_control_port = 0\n",
    )
    .expect("three kernel-assigned ports parse");
    assert_eq!(kernel, NodeVsockPortConfig::kernel_assigned(), "0 means kernel-assigned");
}

/// AC-1, property: any three distinct ports above the reserved range are accepted and become the
/// listener ports in file order.
/// CONTRACT_SHAPE: pure-function. Evidence layer 1: property-based.
#[test]
#[should_panic(expected = "any three distinct fixed ports above 1023 must round-trip")]
fn property_any_three_distinct_fixed_ports_round_trip() {
    let config =
        ProptestConfig { cases: 64, failure_persistence: None, ..ProptestConfig::default() };
    proptest!(config, |(a in 1024_u32..65_535, b in 1024_u32..65_535, c in 1024_u32..65_535)| {
        prop_assume!(a != b && b != c && a != c);
        let text = format!(
            "[vsock]\nbeacon_port = {a}\nflow_stream_port = {b}\nflow_control_port = {c}\n"
        );
        let parsed = parse_vsock_section(&text).expect("distinct ports above 1023 are valid");
        prop_assert_eq!(
            parsed,
            NodeVsockPortConfig::new(fixed(a), fixed(b), fixed(c)).expect("valid"),
            "any three distinct fixed ports above 1023 must round-trip (section: {:?})", text
        );
    });
}

/// AC-3 (Sad, the pure parser iterated over each refusal of `NodeVsockPortConfig::new` plus the parse
/// refusals; a failure names the case):
/// each is `Validation` and names the `[vsock]` key at fault (ADR-0370 mapping): `Reserved` and
/// `PortAny` name the listener's key; `Collision` names the second listener's key and the message
/// names both; `Mixed` names `vsock`.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "a refused [vsock] section must be a Validation error")]
fn sad_each_refused_vsock_section_names_the_key_at_fault() {
    let cases: [(&str, &str, &str); 6] = [
        ("reserved beacon port", "[vsock]\nbeacon_port = 80\n", "vsock.beacon_port"),
        (
            "reserved flow control port",
            "[vsock]\nflow_control_port = 1023\n",
            "vsock.flow_control_port",
        ),
        (
            "VMADDR_PORT_ANY as a fixed port",
            "[vsock]\nflow_stream_port = 4294967295\n",
            "vsock.flow_stream_port",
        ),
        (
            "two listeners on one port",
            "[vsock]\nbeacon_port = 2001\nflow_stream_port = 2000\nflow_control_port = 2000\n",
            "vsock.flow_control_port",
        ),
        (
            "kernel-assigned beside fixed",
            "[vsock]\nbeacon_port = 0\nflow_stream_port = 2000\nflow_control_port = 2001\n",
            "vsock",
        ),
        ("an unknown key", "[vsock]\nbeacon = 2000\n", "vsock"),
    ];
    for (name, text, field) in cases {
        match parse_vsock_section(text) {
            Err(ControlPlaneError::Validation { field: Some(got), message }) => {
                assert!(
                    got == field || (name == "an unknown key" && got.starts_with("vsock")),
                    "{name}: the refusal must name {field}, got {got}"
                );
                assert!(!message.is_empty(), "{name}: the message must say why");
                if name == "two listeners on one port" {
                    assert!(
                        message.contains("flow_stream") && message.contains("flow_control"),
                        "{name}: the collision message names both listeners: {message}"
                    );
                }
            }
            other => {
                panic!("a refused [vsock] section must be a Validation error: {name}: {other:?}")
            }
        }
    }
}

/// AC-3 (Sad): a `[vsock]` value of the wrong type is refused, not defaulted.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "a [vsock] port of the wrong type must be refused")]
fn sad_a_vsock_port_of_the_wrong_type_is_refused() {
    for text in [
        "[vsock]\nbeacon_port = \"2000\"\n",
        "[vsock]\nbeacon_port = -1\n",
        "[vsock]\nbeacon_port = 2000.5\n",
        "[vsock\nbeacon_port = 2000\n",
    ] {
        assert!(
            parse_vsock_section(text).is_err(),
            "a [vsock] port of the wrong type must be refused: {text:?}"
        );
    }
}
