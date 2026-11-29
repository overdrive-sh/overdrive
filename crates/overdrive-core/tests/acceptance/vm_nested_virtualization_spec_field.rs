//! US-NV-1 / ADR-0364 — the `[vm] nested_virtualization` spec field (AC-4's input; AC-5's default).
//!
//! Driving port: `WorkloadSpecInput::from_toml_str`, the one parser every consumer routes through
//! (ADR-0047 §2). The observable is the parsed `[vm]` block's wire form (`serde_json`): the field is
//! carried when `true` and omitted when `false`, so an absent field and an explicit `false` are the
//! same plain spec (`#[serde(default)]`, omitted when `false`, `deny_unknown_fields` stays).
//!
//! The persisted-type fork (`VmV2` to `VmV3`, ADR-0048), its rkyv round-trip proptest and its
//! golden-bytes fixture are NOT in this file: the type does not exist yet and ADR-0048's version-bump
//! procedure lands them in one commit (DELIVER). Evidence tier: layer 1 (pure), property-based over
//! the finite kind x flag product.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use overdrive_core::aggregate::{ParserDriverInput as DriverInput, WorkloadSpecInput};
use proptest::prelude::*;
use serde_json::Value;

fn spec(kind: &str, nested: Option<&str>) -> String {
    let opt = nested.map_or_else(String::new, |v| format!("nested_virtualization = {v}\n"));
    let header = match kind {
        "job" => "[job]\nid = \"probe\"\n".to_owned(),
        _ => "[service]\nid = \"probe\"\nreplicas = 1\n".to_owned(),
    };
    let listener =
        if kind == "job" { "" } else { "\n[[listener]]\nport = 8080\nprotocol = \"tcp\"\n" };
    format!(
        "{header}\n[vm]\ncommand = \"/bin/probe\"\nargs = []\nkernel = \"/kernel\"\nrootfs = \"/rootfs\"\n\
         {opt}\n[resources]\ncpu = '100m'\nmemory = '128MiB'\n{listener}"
    )
}

fn vm_wire(source: &str) -> Result<Value, String> {
    let driver = match WorkloadSpecInput::from_toml_str(source).map_err(|e| e.to_string())? {
        WorkloadSpecInput::Job(job) => job.driver,
        WorkloadSpecInput::Service(service) => service.driver,
        other @ WorkloadSpecInput::Schedule(_) => return Err(format!("unexpected kind {other:?}")),
    };
    let DriverInput::Vm(_) = &driver;
    Ok(serde_json::to_value(&driver).expect("driver serialises")["vm"].clone())
}

/// AC-4 input: `nested_virtualization = true` is accepted for a Job and for a Service and reaches the
/// parsed `[vm]` block.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "a [vm] nested_virtualization = true must parse and be carried")]
fn the_opt_in_is_accepted_and_carried_for_a_job_and_a_service() {
    for kind in ["job", "service"] {
        let wire = vm_wire(&spec(kind, Some("true"))).unwrap_or_else(|e| {
            panic!("a [vm] nested_virtualization = true must parse and be carried ({kind}): {e}")
        });
        assert_eq!(wire["nested_virtualization"], Value::Bool(true), "{kind}");
    }
}

/// AC-5: an absent field and an explicit `false` are the same plain spec; neither carries the field
/// on the wire (omitted when false), so the plain workload's wire form and digest are today's.
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "an explicit nested_virtualization = false must parse as a plain spec")]
fn an_absent_field_and_an_explicit_false_are_the_same_plain_spec() {
    for kind in ["job", "service"] {
        let absent = vm_wire(&spec(kind, None)).expect("an absent field parses");
        assert!(absent.get("nested_virtualization").is_none(), "absent is omitted: {kind}");
        let explicit = vm_wire(&spec(kind, Some("false"))).unwrap_or_else(|e| {
            panic!(
                "an explicit nested_virtualization = false must parse as a plain spec ({kind}): {e}"
            )
        });
        assert_eq!(explicit, absent, "explicit false equals absent: {kind}");
    }
}

/// AC-4 (property): for either kind and either flag value, the parsed wire form carries the flag
/// exactly when it is true.
/// CONTRACT_SHAPE: pure-function. Evidence layer 1: property-based.
#[test]
#[should_panic(expected = "the flag must be carried exactly when it is true")]
fn property_the_flag_is_carried_exactly_when_it_is_true() {
    let config =
        ProptestConfig { cases: 16, failure_persistence: None, ..ProptestConfig::default() };
    proptest!(config, |(job in any::<bool>(), nested in any::<bool>())| {
        let kind = if job { "job" } else { "service" };
        let text = if nested { "true" } else { "false" };
        let wire = vm_wire(&spec(kind, Some(text))).map_err(|e| {
            TestCaseError::fail(format!("the flag must be carried exactly when it is true: {e}"))
        })?;
        prop_assert_eq!(
            wire.get("nested_virtualization") == Some(&Value::Bool(true)),
            nested,
            "the flag must be carried exactly when it is true ({} {})", kind, text
        );
    });
}

/// AC-7 (Sad): a non-boolean `nested_virtualization` is refused as a type error for each wrong type
/// (the pure parser is iterated; a failure names the case), and says it expects a boolean (so it is not the "unknown field" refusal of today).
/// CONTRACT_SHAPE: pure-function.
#[test]
#[should_panic(expected = "a non-boolean nested_virtualization must be refused as a type error")]
fn sad_a_non_boolean_opt_in_is_refused_as_a_type_error() {
    for (name, value) in
        [("string", "\"yes\""), ("integer", "1"), ("array", "[true]"), ("table", "{ on = true }")]
    {
        match vm_wire(&spec("job", Some(value))) {
            Err(message) => assert!(
                message.contains("expected a boolean") || message.contains("invalid type"),
                "a non-boolean nested_virtualization must be refused as a type error ({name}): {message}"
            ),
            Ok(wire) => {
                panic!("a non-boolean nested_virtualization must be refused ({name}): {wire}")
            }
        }
    }
}
