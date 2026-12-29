//! US-NV-3 / G-1 — the nested admission gate (AC-7, AC-8, AC-9; ADR-0366), and the opted-in
//! admission on a node that declares it (US-NV-1's precondition).
//!
//! Driving path: the real in-process `run_server` composition booted from a node configuration
//! file (`boot_with_node_file`), then `POST /v1/workloads` and the describe route `GET
//! /v1/allocs?job=<id>` through the operator's HTTPS client. The refusing state is the default node
//! configuration (a file that does not declare nested virtualization), not a fabricated flag. No VM
//! driver is needed: the gate runs before every effect of `submit_workload`, so the node composes
//! none and none is consulted.
//!
//! Oracle: the typed refusal on the wire (409, `ErrorBody`), the absence of the workload in
//! describe (404), and the intent store holding no key for the refused workload after the node is
//! shut down.
//!
//! Evidence tier: layer 3/4, example-only; every refusal a named test (Mandate 11).
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use overdrive_control_plane::api::{ErrorBody, IdempotencyOutcome, SubmitWorkloadResponse};
use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput, VmInput};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::overdrive_test;

use super::node_configuration::{Booted, booted_from_node_file};

const NO_DECLARATION: &str = "[node]\nregion = \"eu-west-1\"\n";
const DECLARED: &str = "[node]\nnested_virtualization = true\n";

fn vm_driver(command: &str, nested: bool) -> DriverInput {
    DriverInput::Vm(VmInput {
        volume: None,
        command: command.to_owned(),
        args: vec![],
        kernel: "/kernel".to_owned(),
        rootfs: "/rootfs".to_owned(),
        nested_virtualization: nested,
    })
}

/// A Job; `nested = false` is the same plain spec as a file that omits the field.
fn job_spec(id: &str, nested: bool) -> SubmitSpecInput {
    SubmitSpecInput::Job(JobSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        driver: vm_driver("/bin/probe", nested),
    })
}

fn service_spec(id: &str, nested: bool) -> SubmitSpecInput {
    service_spec_on(id, nested, 8080)
}

fn service_spec_on(id: &str, nested: bool, port: u16) -> SubmitSpecInput {
    SubmitSpecInput::Service(ServiceSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        driver: vm_driver("/bin/server", nested),
        listeners: vec![ListenerInput { port, protocol: "tcp".to_owned() }],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    })
}

/// A submit the node admitted: the acknowledgement.
async fn admitted(booted: &Booted, spec: SubmitSpecInput) -> SubmitWorkloadResponse {
    let response = booted.node.submit(spec).await;
    let status = response.status();
    assert!(status.is_success(), "the submit must be admitted: {status}");
    response.json().await.expect("decode the acknowledgement")
}

/// The VIP the control plane reports for a Service through the describe route.
async fn vip_of(booted: &Booted, id: &str) -> u32 {
    let described = booted.node.describe(id).await;
    let vip = described.vip.unwrap_or_else(|| panic!("the Service {id} has an issued VIP"));
    u32::from(vip.parse::<std::net::Ipv4Addr>().expect("the issued VIP is IPv4"))
}

async fn running(body: &str) -> Booted {
    booted_from_node_file(body).await
}

/// The refusal contract: 409, the typed body, the field, and text naming the declaration.
async fn assert_refused_with_the_named_cause(response: reqwest::Response) {
    let status = response.status();
    assert_eq!(
        status,
        reqwest::StatusCode::CONFLICT,
        "an opted-in deploy on a node that does not declare nesting is a 409"
    );
    let body: ErrorBody = response.json().await.unwrap_or_else(|e| {
        panic!(
            "an opted-in deploy on a node that does not declare nested virtualization must be \
             refused 409 with the named cause, as a typed body: {e}"
        )
    });
    assert_eq!(body.error, "nested_virtualization_not_offered");
    assert_eq!(body.field.as_deref(), Some("vm.nested_virtualization"));
    assert!(
        body.message.contains("[node] nested_virtualization"),
        "the error names the missing declaration: {}",
        body.message
    );
}

async fn assert_unknown(booted: &Booted, id: &str) {
    let response = booted.node.describe_response(id).await;
    assert_eq!(
        response.status(),
        reqwest::StatusCode::NOT_FOUND,
        "no workload {id} exists after a refused deploy"
    );
}

/// Every key of the intent store, read after the node is shut down.
async fn intent_keys(booted: Booted) -> (Vec<String>, tempfile::TempDir) {
    let Booted { node, tmp } = booted;
    node.shutdown().await.expect("clean shutdown");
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
async fn sad_an_opted_in_job_is_refused_on_a_node_that_does_not_declare_nesting() {
    let booted = running(NO_DECLARATION).await;
    assert_refused_with_the_named_cause(booted.node.submit(job_spec("nested-probe", true)).await)
        .await;
    // The same refusal on a repeated deploy: the node holds no state of the first attempt.
    assert_refused_with_the_named_cause(booted.node.submit(job_spec("nested-probe", true)).await)
        .await;
    assert_unknown(&booted, "nested-probe").await;
    let (keys, _tmp) = intent_keys(booted).await;
    assert!(keys.iter().all(|k| !k.contains("nested-probe")), "no intent written: {keys:?}");
}

/// AC-7, AC-9 (Service kind): the gate is not per kind; the Service refuses alike, and the refusal
/// allocates no VIP.
/// CONTRACT_SHAPE: unbounded-preservation (a refused deploy changes neither the store nor the VIP pool).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn sad_an_opted_in_service_is_refused_on_a_node_that_does_not_declare_nesting() {
    let booted = running(NO_DECLARATION).await;
    // A plain Service first, so the allocator has an issued VIP to compare the next one against.
    admitted(&booted, service_spec_on("plain-a", false, 8081)).await;
    let vip_a = vip_of(&booted, "plain-a").await;
    assert_refused_with_the_named_cause(booted.node.submit(service_spec("nested-svc", true)).await)
        .await;
    assert_unknown(&booted, "nested-svc").await;
    // The refusal consumed no VIP: the allocator hands the next plain Service the very next
    // address (it scans the pool for the first free one).
    admitted(&booted, service_spec_on("plain-b", false, 8082)).await;
    assert_eq!(
        vip_of(&booted, "plain-b").await,
        vip_a + 1,
        "the refused Service must not have allocated a VIP"
    );
    let (keys, _tmp) = intent_keys(booted).await;
    assert!(keys.iter().all(|k| !k.contains("nested-svc")), "no intent written: {keys:?}");
}

/// AC-7 (Sad): a node file that declares `nested_virtualization = false` is not a declaration; it
/// refuses like an absent one, and the refused workload is unknown and has no intent key.
/// CONTRACT_SHAPE: unbounded-preservation (a refused deploy changes nothing the store holds).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn sad_an_explicit_false_declaration_refuses_like_an_absent_one() {
    let booted = running("[node]\nnested_virtualization = false\n").await;
    assert_refused_with_the_named_cause(booted.node.submit(job_spec("nested-probe", true)).await)
        .await;
    assert_unknown(&booted, "nested-probe").await;
    let (keys, _tmp) = intent_keys(booted).await;
    assert!(keys.iter().all(|k| !k.contains("nested-probe")), "no intent written: {keys:?}");
}

/// AC-8 (US-NV-3): on the same node a plain VM is admitted; `nested_virtualization = false` and an
/// absent field are the same plain spec. The refusal of a sibling leaves it unaffected, and the
/// store holds the plain workloads and not the refused one.
/// CONTRACT_SHAPE: bounded-change (the plain workloads' intents and nothing for the refused one).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn plain_vms_are_unaffected_on_a_node_that_does_not_declare_nesting() {
    let booted = running(NO_DECLARATION).await;
    let plain = admitted(&booted, job_spec("plain-probe", false)).await;
    assert_eq!(plain.outcome, IdempotencyOutcome::Inserted);
    // The opted-in sibling is refused; the plain one above is untouched.
    assert_refused_with_the_named_cause(booted.node.submit(job_spec("nested-probe", true)).await)
        .await;
    // `nested_virtualization = false` is the same plain spec as an absent field.
    let explicit = admitted(&booted, job_spec("explicit-false", false)).await;
    assert_eq!(explicit.outcome, IdempotencyOutcome::Inserted);
    assert_unknown(&booted, "nested-probe").await;
    let (keys, _tmp) = intent_keys(booted).await;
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
async fn an_opted_in_workload_is_admitted_on_a_node_that_declares_nesting() {
    let booted = running(DECLARED).await;
    for (name, spec) in [
        ("nested-probe", job_spec("nested-probe", true)),
        ("nested-svc", service_spec("nested-svc", true)),
    ] {
        let out = admitted(&booted, spec).await;
        assert_eq!(out.outcome, IdempotencyOutcome::Inserted, "{name}");
    }
    booted.node.shutdown().await.expect("clean shutdown");
}
