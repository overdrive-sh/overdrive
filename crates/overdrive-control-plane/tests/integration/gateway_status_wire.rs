//! `GET /v1/gateway/status` over the production composition: the wire projection
//! the operator reads, behind `run_server` with the gateway enabled or disabled.
//!
//! The owner rows are tested in `overdrive-gateway`; the CLI's mapping of the
//! answers is the CLI's own surface (`crates/overdrive-cli`). This file owns what
//! the status handler projects onto the wire.
//!
//! Every body boots `run_server` over the host bundle and enters through the real
//! operator HTTPS surface: the Service and the Route are posted through
//! `POST /v1/workloads` and `POST /v1/routes`. The Sim pair stands at the gateway's
//! driven ports and the custody codec resolves a hermetic KEK. Faults enter through
//! the existing driven port, a delegating observation store (`IssueFaultStore`),
//! with every fault disarmed until a test arms it.
//!
//! # Bind-address table
//!
//! | octet | test |
//! |---|---|
//! | 172 | `the_gateway_status_projects_enabled_and_the_configured_address` |
//! | 173 | `a_status_point_read_failure_is_a_redacted_500_and_the_next_read_recovers` |
//! | 174 | `a_gateway_whose_issuance_keeps_failing_reports_the_count_and_cause_on_the_status_body` |
//! | 175 | `a_disabled_node_answers_the_fixed_body_without_reading_a_stale_row` (the enabled boot) |

#![allow(clippy::doc_markdown, reason = "CONTRACT_SHAPE metadata tags")]

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use overdrive_control_plane::api::{
    GatewayIdentityStatusBody, GatewayStatusResponse, SubmitWorkloadRequest,
    SvidIssueFailureCauseBody,
};
use overdrive_control_plane::{GatewayAdapters, ServerHandle};
use overdrive_core::aggregate::{DriverInput, ResourcesInput, VmInput};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::ca::kek::KEK_LEN;
use overdrive_core::ca::root_key_envelope::KekId;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::id::PublicCertifiedKeyId;
use overdrive_core::public_ingress::{PublicRouteInput, ServiceListenerReferenceInput};
use overdrive_gateway::{GatewayConfig, ManualCertifiedKeyConfig};
use overdrive_host::ca::PublicCertifiedKeyAeadCodec;
use overdrive_sim::adapters::gateway::SimGatewayAdapters;
use overdrive_sim::adapters::kek::SimKek;
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

use super::issue_fault_store::{ISSUE_FAULT_MARKER, IssueFaultStore};
use super::node_adapters::{client_trusting_the_trust_triple, node_adapters, test_config};

const CERTIFIED_KEY_ID: &str = "api-origin";
const HOSTNAME: &str = "api.example.test";

/// A booted node and the pieces a test reads it through.
struct Node {
    handle: ServerHandle,
    client: reqwest::Client,
    base: String,
    faults: Arc<IssueFaultStore>,
}

/// The operator's public key material: a leaf for [`HOSTNAME`], leaf-first chain, PKCS#8 key at
/// mode 0600.
fn write_public_key_files(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;
    let chain_path = dir.join("api-origin-chain.pem");
    let key_path = dir.join("api-origin-key.pem");
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("test key");
    let mut params =
        rcgen::CertificateParams::new(vec![HOSTNAME.to_owned()]).expect("certificate params");
    params.is_ca = rcgen::IsCa::NoCa;
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(2100, 1, 1);
    let cert = params.self_signed(&key).expect("test certificate");
    std::fs::write(&chain_path, cert.pem()).expect("write certificate");
    std::fs::write(&key_path, key.serialize_pem()).expect("write private key");
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600))
        .expect("private-key mode");
    (chain_path, key_path)
}

/// Boot `run_server` over the directories under `root` (so a second boot over the same `root` is a
/// restart of the same node). With `gateway_octet` the gateway is enabled on `127.<octet>.0.1`;
/// without it the node is gateway-disabled. `audit_fault` arms the `issued_certificates` audit
/// write failure before the boot, so the first gateway SVID issuance fails.
async fn spawn_node(root: &Path, gateway_octet: Option<u8>, audit_fault: bool) -> Node {
    let data_dir = root.join("data");
    let config_dir = root.join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::create_dir_all(&config_dir).expect("create operator config dir");
    let mut config = test_config(data_dir, config_dir.clone());
    if let Some(octet) = gateway_octet {
        let (chain, key) = write_public_key_files(root);
        config.gateway = Some(GatewayConfig::new(
            Ipv4Addr::new(127, octet, 0, 1),
            ManualCertifiedKeyConfig::new(
                PublicCertifiedKeyId::new(CERTIFIED_KEY_ID).expect("certified key id"),
                chain,
                key,
            ),
        ));
    }

    let mut adapters = node_adapters(&config);
    if gateway_octet.is_some() {
        let sim = SimGatewayAdapters::new(Arc::clone(&adapters.boot.clock));
        adapters.boot.gateway = GatewayAdapters {
            certified_key_codec: Arc::new(PublicCertifiedKeyAeadCodec::new(Arc::new(
                SimKek::new().with(
                    &KekId::new("overdrive-public-certified-key").expect("custody KEK id"),
                    [0x5a; KEK_LEN],
                ),
            ))),
            client_mtls: sim.client_mtls(),
            relay: sim.relay(),
        };
    }
    let faults = IssueFaultStore::over(Arc::clone(&adapters.boot.observation));
    faults.fail_issued_certificate_writes.store(audit_fault, Ordering::SeqCst);
    adapters.boot.observation = faults.clone();

    let handle =
        overdrive_control_plane::run_server(config, adapters).await.expect("run_server boots");
    let bound = handle.local_addr().await.expect("bound operator address");
    let client = client_trusting_the_trust_triple(&config_dir);
    let base = format!("https://localhost:{}", bound.port());
    Node { handle, client, base, faults }
}

impl Node {
    async fn status(&self) -> (u16, String) {
        let response = self
            .client
            .get(format!("{}/v1/gateway/status", self.base))
            .send()
            .await
            .expect("GET /v1/gateway/status");
        (response.status().as_u16(), response.text().await.expect("status body"))
    }

    /// The healthy status read, decoded.
    async fn healthy_status(&self) -> GatewayStatusResponse {
        let (code, body) = self.status().await;
        assert_eq!(code, 200, "the status read is healthy: {body}");
        serde_json::from_str(&body).expect("the status body decodes")
    }

    /// Poll the status until `predicate` accepts the parsed response.
    async fn status_until(
        &self,
        what: &str,
        predicate: impl Fn(&GatewayStatusResponse) -> bool,
    ) -> (GatewayStatusResponse, String) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let (code, body) = self.status().await;
            assert_eq!(code, 200, "the status read is healthy: {body}");
            let parsed: GatewayStatusResponse = serde_json::from_str(&body).expect("status body");
            if predicate(&parsed) {
                return (parsed, body);
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}; last body {body}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// `POST /v1/workloads` for the Service `api` with one TCP listener on 8080.
    async fn deploy_api_service(&self) {
        let spec = SubmitSpecInput::Service(ServiceSpecInput {
            id: "api".to_owned(),
            replicas: 1,
            resources: ResourcesInput {
                cpu: CpuQuantity::from_millis(250),
                memory: ByteSize::new(67_108_864),
            },
            driver: DriverInput::Vm(VmInput {
                volume: None,
                command: "/opt/api/bin/api".to_owned(),
                args: Vec::new(),
                kernel: "/kernel".to_owned(),
                rootfs: "/rootfs".to_owned(),
                nested_virtualization: false,
            }),
            listeners: vec![ListenerInput { port: 8080, protocol: "tcp".to_owned() }],
            startup_probes: Vec::new(),
            readiness_probes: Vec::new(),
            liveness_probes: Vec::new(),
        });
        let response = self
            .client
            .post(format!("{}/v1/workloads", self.base))
            .json(&SubmitWorkloadRequest { spec })
            .send()
            .await
            .expect("POST /v1/workloads");
        assert!(response.status().is_success(), "the Service is admitted: {response:?}");
    }

    /// `POST /v1/routes` for the Route `public-api` naming the Service `api`.
    async fn declare_route(&self) {
        let input = PublicRouteInput {
            id: "public-api".to_owned(),
            hostname: HOSTNAME.to_owned(),
            path: "/".to_owned(),
            path_match: "segment_prefix".to_owned(),
            certified_key: CERTIFIED_KEY_ID.to_owned(),
            target: ServiceListenerReferenceInput {
                service: "api".to_owned(),
                port: 8080,
                protocol: "tcp".to_owned(),
            },
        };
        let response = self
            .client
            .post(format!("{}/v1/routes", self.base))
            .json(&input)
            .send()
            .await
            .expect("POST /v1/routes");
        assert!(response.status().is_success(), "the Route is accepted: {response:?}");
    }

    async fn shutdown(self) {
        self.handle.shutdown(Duration::from_secs(5)).await.expect("clean shutdown");
    }
}

/// `GET /v1/gateway/status` on a node booted with the gateway enabled on `127.172.0.1` projects
/// `enabled` and the configured bind address `127.172.0.1:443`.
///
/// CONTRACT_SHAPE: pure-function. Universe: the response body.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn the_gateway_status_projects_enabled_and_the_configured_address() {
    let root = TempDir::new().expect("tempdir");
    let node = spawn_node(root.path(), Some(172), false).await;

    let status = node.healthy_status().await;
    assert!(status.enabled, "the gateway is enabled");
    assert_eq!(
        status.configured_address.map(|address| address.to_string()),
        Some("127.172.0.1:443".to_owned()),
        "the configured bind is reported"
    );
    node.shutdown().await;
}

/// A point-read failure behind `GET /v1/gateway/status` (the Gateway Application row alone, the
/// certified-key row alone, or both) is a server error, and once the fault is lifted the next read
/// is the normal 200 projection. The fault is a delegating observation store at the existing
/// driven port; the redacted body of the 500 is pinned by
/// `acceptance/gateway_status_read_error_mapping.rs`.
///
/// CONTRACT_SHAPE: unbounded-preservation. Universe: the status code of each read and the
/// projection after recovery.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn a_status_point_read_failure_is_a_redacted_500_and_the_next_read_recovers() {
    let root = TempDir::new().expect("tempdir");
    let node = spawn_node(root.path(), Some(173), false).await;
    assert!(node.healthy_status().await.enabled, "the baseline projection is served");

    // (application read fails, certified-key read fails)
    for (application_fails, certified_key_fails) in [(true, false), (false, true), (true, true)] {
        node.faults.fail_gateway_status_reads.store(application_fails, Ordering::SeqCst);
        node.faults.fail_certified_key_status_reads.store(certified_key_fails, Ordering::SeqCst);
        let case = format!("application={application_fails} certified_key={certified_key_fails}");

        let (code, body) = node.status().await;
        assert_eq!(code, 500, "a failed point read is a server error ({case}): {body}");

        node.faults.fail_gateway_status_reads.store(false, Ordering::SeqCst);
        node.faults.fail_certified_key_status_reads.store(false, Ordering::SeqCst);
        let recovered = node.healthy_status().await;
        assert!(recovered.enabled, "the normal projection is served again ({case})");
    }
    node.shutdown().await;
}

/// A gateway whose SVID issuance keeps failing (the audit write cannot be made durable) reports it
/// on `GET /v1/gateway/status`: the identity reads `Absent`, `issue_failures` is above zero and
/// `last_issue_failure` names the `Audit` cause with an instant; the body carries none of the
/// injected error text or the audit table. Recovery and retention of the count are the gateway
/// owner's tests; this row owns the wire projection through `run_server`.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the status body.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn a_gateway_whose_issuance_keeps_failing_reports_the_count_and_cause_on_the_status_body() {
    let root = TempDir::new().expect("tempdir");
    let node = spawn_node(root.path(), Some(174), true).await;
    node.deploy_api_service().await;
    // The owner writes no status row until a Route exists, so the operator declares one before the
    // failure can be read back.
    node.declare_route().await;

    let (failing, body) = node
        .status_until("a recorded issuance failure", |status| {
            status.application.as_ref().is_some_and(|application| application.issue_failures >= 1)
        })
        .await;
    let application = failing.application.expect("an application projection");
    assert!(matches!(application.gateway_identity, GatewayIdentityStatusBody::Absent));
    let last = application.last_issue_failure.expect("the latest failure");
    assert_eq!(last.cause, SvidIssueFailureCauseBody::Audit);
    for forbidden in [
        ISSUE_FAULT_MARKER,
        "issued_certificates",
        "audit row",
        "CaIssuanceError",
        "api-origin-key.pem",
        "PRIVATE KEY",
    ] {
        assert!(!body.contains(forbidden), "the status body leaks {forbidden:?}: {body}");
    }
    node.shutdown().await;
}

/// A node whose earlier enabled boot left a gateway status row, rebooted over the same directories
/// with the gateway disabled, answers `GET /v1/gateway/status` with the fixed disabled body without
/// reading a status row (neither the gateway nor the certified-key status point read), projects
/// nothing from the stale row, and writes no gateway status row of its own.
///
/// CONTRACT_SHAPE: unbounded-preservation. Universe: the status body, the status point-read count
/// and the gateway status rows offered to the store.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn a_disabled_node_answers_the_fixed_body_without_reading_a_stale_row() {
    let root = TempDir::new().expect("tempdir");

    let enabled = spawn_node(root.path(), Some(175), false).await;
    enabled.deploy_api_service().await;
    // No status row exists until a Route does, so the enabled boot declares one to leave a row
    // behind.
    enabled.declare_route().await;
    enabled
        .status_until("the enabled boot's status row", |status| status.application.is_some())
        .await;
    // Shutdown releases every store handle the node opened, but the test must also release the ones
    // it owns: the fault store wraps the booted observation store, so it is dropped with the client
    // before the same-directory reboot, which is immediate, with no sleep or retry.
    let Node { handle, client, faults, .. } = enabled;
    drop(faults);
    drop(client);
    handle.shutdown(Duration::from_secs(5)).await.expect("clean shutdown of the enabled boot");

    let disabled = spawn_node(root.path(), None, false).await;
    let reads_before = disabled.faults.status_point_read_count();
    let (code, body) = disabled.status().await;
    assert_eq!(code, 200, "{body}");
    let parsed: serde_json::Value = serde_json::from_str(&body).expect("status body");
    assert_eq!(parsed["enabled"], false);
    assert_eq!(parsed["configured_address"], serde_json::Value::Null);
    assert_eq!(parsed["listener_bound"], false);
    assert_eq!(parsed["application"], serde_json::Value::Null, "the stale row is not projected");
    assert_eq!(parsed["certified_key"], serde_json::Value::Null);
    assert_eq!(
        disabled.faults.status_point_read_count(),
        reads_before,
        "a disabled status request issues neither status point read",
    );
    assert!(
        disabled.faults.offered_gateway_status_rows().is_empty(),
        "a disabled boot writes no gateway status row",
    );
    disabled.shutdown().await;
}
