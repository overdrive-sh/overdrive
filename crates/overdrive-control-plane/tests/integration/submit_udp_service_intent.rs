//! A UDP Service submitted to the control plane is committed with exactly one
//! UDP listener on its declared port and no TCP listener (S-04-A, the server
//! half; the C3 guard at the submit-to-intent boundary).
//!
//! The operator-facing half, that `overdrive deploy` renders the acceptance and
//! puts the UDP listener on the wire, is proven against a scripted control
//! plane in `overdrive-cli`. This half boots the control plane, submits the
//! Service through `POST /v1/workloads`, and reads the committed
//! `WorkloadIntent::Service` back from the intent store.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the HTTP status of the submit and
//! the listeners of the persisted Service intent.

#![allow(
    clippy::doc_markdown,
    reason = "the required per-test CONTRACT_SHAPE declaration is a literal protocol marker"
)]

use std::str::FromStr;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use overdrive_control_plane::api::{SubmitWorkloadRequest, SubmitWorkloadResponse};
use overdrive_core::aggregate::{DriverInput, IntentKey, ResourcesInput, VmInput, WorkloadIntent};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::dataplane::backend_key::Proto;
use overdrive_core::id::WorkloadId;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_store_local::LocalIntentStore;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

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

/// The single-UDP-listener Service the operator's `dns-resolver.toml`
/// projects to: a UDP listener on 5353.
fn dns_resolver_udp() -> ServiceSpecInput {
    ServiceSpecInput {
        id: "dns-resolver".to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(250),
            memory: ByteSize::new(67_108_864),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/opt/dns-resolver/bin/resolver".to_owned(),
            args: vec!["--listen".to_owned(), "5353".to_owned()],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: vec![ListenerInput { port: 5353, protocol: "udp".to_owned() }],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    }
}

/// S-04-A (server half) — the committed Service intent carries exactly one UDP
/// listener on port 5353 and no TCP listener: the operator's `protocol = "udp"`
/// is not replaced by a TCP literal anywhere between the submit and the store.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn deploy_udp_service_is_accepted_and_persisted_intent_carries_proto_udp() {
    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let operator_config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create the data dir");
    std::fs::create_dir_all(&operator_config_dir).expect("create the operator config dir");
    let config = super::node_adapters::test_config(data_dir.clone(), operator_config_dir.clone());
    let handle = super::node_adapters::boot(config).await.expect("run_server");
    let bound = handle.local_addr().await.expect("bound addr");
    let client = client_trusting_the_trust_triple(&operator_config_dir);

    let response = client
        .post(format!("https://localhost:{}/v1/workloads", bound.port()))
        .json(&SubmitWorkloadRequest { spec: SubmitSpecInput::Service(dns_resolver_udp()) })
        .send()
        .await
        .expect("POST /v1/workloads");
    assert_eq!(response.status(), reqwest::StatusCode::OK, "the UDP Service submit is accepted");
    let body: SubmitWorkloadResponse = response.json().await.expect("decode the acknowledgement");
    assert_eq!(body.workload_id, "dns-resolver");

    handle.shutdown(Duration::from_secs(2)).await.expect("clean server shutdown");

    let intent_path = data_dir.join("intent.redb");
    let store = LocalIntentStore::open(&intent_path).expect("open the committed intent store");
    let workload_id = WorkloadId::from_str("dns-resolver").expect("a valid workload id");
    let bytes = store
        .get(IntentKey::for_workload(&workload_id).as_bytes())
        .await
        .expect("read the committed intent")
        .expect("the Service submit must commit the intent at workloads/dns-resolver");
    let intent = WorkloadIntent::from_store_bytes(&bytes, &intent_path, None)
        .expect("decode the committed intent");
    let WorkloadIntent::Service(service) = intent else {
        panic!("a Service submit must commit WorkloadIntent::Service");
    };

    let udp: Vec<_> = service.listeners.iter().filter(|l| l.protocol == Proto::Udp).collect();
    assert_eq!(
        udp.len(),
        1,
        "exactly one UDP listener must be committed; listeners = {:?}",
        service.listeners
    );
    assert_eq!(udp[0].port.get(), 5353, "the UDP listener keeps the declared port");
    assert!(
        !service.listeners.iter().any(|l| l.protocol == Proto::Tcp),
        "no TCP listener may appear on a UDP-only Service; listeners = {:?}",
        service.listeners
    );
}
