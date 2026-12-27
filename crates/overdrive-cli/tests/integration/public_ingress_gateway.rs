//! Public-ingress gateway — the operator CLI against the production handlers,
//! in-process (S-PIG-36).
//!
//! Every test boots `serve` through the one crate fixture
//! ([`super::serve_fixture`]): `SimDataplaneComposer` over a `SimDataplane`,
//! the real stores, the real operator listener. No subprocess is spawned; the
//! CLI handler (`deploy_resource`) is called directly.
//!
//! **Authored here.** The gateway-disabled composition (`ServerConfig.gateway
//! == None`, which is what the `serve` fixture builds): a Route deploy is
//! rejected with the typed disabled error before the spec is validated and
//! without an intent write (S-PIG-36); and, behind an *enabled* composition
//! (the `--gateway-*` arguments complete, the gateway driven ports the Sim
//! pair, custody over a KEK the custody codec resolves), S-PIG-34 (Route
//! deploy is one-shot for both stream modes), S-PIG-35 (declare, conflict,
//! invalid id, withdraw and the status read) and S-PIG-42 (a status point-read
//! failure is a redacted 500, then a healthy read recovers).
//!
//! The enabled bodies enter through the same production `run_with_adapters`
//! and call `deploy_resource` and `ApiClient::submit_route`. The operator
//! client carries the route withdraw and gateway status methods
//! (`ApiClient::withdraw_route` and `ApiClient::gateway_status`), so the
//! bodies drive them through the client's trust handling and `CliError`
//! typing.
//!
//! # Bind-address table (R-6)
//!
//! This file owns second octets 170..=179 for the enabled compositions.
//!
//! | `T` | test |
//! |---|---|
//! | 170 | S-PIG-34 (stream mode off) |
//! | 171 | S-PIG-34 (stream mode on) |
//! | 172 | S-PIG-35 |
//! | 173 | S-PIG-42 |
//! | 174 | SVID issuance failure on the gateway status body (O-SIF-G1, G2) |
//! | 175 | the enabled boot that leaves a status row (O-SIF-G4) |
//! | 176 | S-PIG-34 operator text (stream mode off) |
//! | 177 | S-PIG-34 operator text (stream mode on) |
//! | 178 | S-PIG-35 document shape |

#![allow(clippy::doc_markdown, reason = "CONTRACT_SHAPE metadata tags")]

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use base64::Engine as _;

use overdrive_cli::commands::deploy::{DeployArgs, DeployResourceOutput, deploy_resource};
use overdrive_cli::commands::serve::{self, run_with_adapters};
use overdrive_cli::http_client::{ApiClient, CliError};
use overdrive_control_plane::api::{
    GatewayIdentityStatusBody, GatewayStatusResponse, SvidIssueFailureCauseBody,
    WithdrawRouteResponse,
};
use overdrive_control_plane::{GatewayAdapters, NodeAdapters};
use overdrive_core::ca::kek::KEK_LEN;
use overdrive_core::ca::root_key_envelope::KekId;
use overdrive_core::id::PublicCertifiedKeyId;
use overdrive_core::public_ingress::{
    PublicRouteInput, RouteApplyOutcome, RouteWithdrawOutcome, ServiceListenerReferenceInput,
};
use overdrive_host::RealCgroupFs;
use overdrive_host::ca::PublicCertifiedKeyAeadCodec;
use overdrive_sim::adapters::SimDataplaneComposer;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::gateway::SimGatewayAdapters;
use overdrive_sim::adapters::kek::SimKek;
use overdrive_store_local::{IntentStore, LocalIntentStore};
use overdrive_testing::overdrive_test;
use tempfile::TempDir;

/// A grammar-valid Route document.
const VALID_ROUTE: &str = r#"
[route]
id = "public-api"
hostname = "api.example.test"
path = "/"
path_match = "segment_prefix"
certified_key = "api-origin"

[route.target]
service = "api"
port = 8080
protocol = "tcp"
"#;

/// A Route document the server's Route validation refuses (the hostname is not
/// a valid public hostname). With the gateway enabled this is a 400 from
/// validation; with it disabled it must never reach validation.
const UNPARSABLE_ROUTE: &str = r#"
[route]
id = "public-api"
hostname = "NOT A HOST NAME"
path = "relative-path"
path_match = "segment_prefix"
certified_key = "api-origin"

[route.target]
service = "api"
port = 8080
protocol = "tcp"
"#;

async fn spawn_gateway_disabled_server() -> (serve::ServeHandle, TempDir) {
    let tmp = TempDir::new().expect("tempdir");
    let bind: SocketAddr = "127.0.0.1:0".parse().expect("parse bind addr");
    let data_dir = tmp.path().join("data");
    let config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::create_dir_all(&config_dir).expect("create operator config dir");
    let args = super::serve_fixture::serve_args(bind, data_dir, config_dir);
    let handle = super::serve_fixture::serve(args, super::serve_fixture::DataplaneChoice::Sim)
        .await
        .expect("serve with the gateway disabled");
    (handle, tmp)
}

fn config_path(tmp: &Path) -> PathBuf {
    tmp.join("conf").join(".overdrive").join("config")
}

fn write_spec(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write route spec");
    path
}

/// The Service `VALID_ROUTE` names: id `api`, one TCP listener on 8080. A Route
/// is admitted only for a Declared Service that exposes its listener, so every
/// test that declares `VALID_ROUTE` (or `route_input`, which names the same
/// Service) deploys it first.
const API_SERVICE: &str = r#"
[service]
id = "api"
replicas = 1

[vm]
command = "/opt/api/bin/api"
args    = []
kernel  = "/kernel"
rootfs  = "/rootfs"

[resources]
cpu = '250m'
memory = '64MiB'

[[listener]]
port = 8080
protocol = "tcp"
"#;

/// Deploy [`API_SERVICE`] to the node whose operator config lives under `dir`.
async fn deploy_api_service_at(dir: &Path) {
    let spec = write_spec(dir, "api.toml", API_SERVICE);
    deploy_resource(DeployArgs { spec, config_path: config_path(dir) }, false)
        .await
        .expect("the Service `api` deploys");
}

/// Every key of the intent store under `data_dir`, read after the server that
/// owned it has shut down.
async fn intent_keys(data_dir: &Path) -> Vec<String> {
    let store =
        LocalIntentStore::open(data_dir.join("intent.redb")).expect("open committed intent store");
    let snapshot = store.export_snapshot().await.expect("export intent snapshot");
    snapshot
        .entries
        .iter()
        .map(|(key, _)| String::from_utf8_lossy(key.as_ref()).into_owned())
        .collect()
}

/// S-PIG-36 — with the gateway disabled by composition, `overdrive deploy
/// <ROUTE_SPEC>` is rejected with the typed disabled error for a valid Route
/// document and for one the Route validation would refuse, in both stream
/// modes; the refusal comes before the spec is validated, so the unparsable
/// document never reaches a validation error, and the intent store gains no
/// Route key.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn route_deploy_on_a_gateway_disabled_node_is_rejected_before_the_spec_is_parsed() {
    let (handle, tmp) = spawn_gateway_disabled_server().await;
    let config = config_path(tmp.path());

    for (name, body) in
        [("valid-route.toml", VALID_ROUTE), ("unparsable-route.toml", UNPARSABLE_ROUTE)]
    {
        let spec = write_spec(tmp.path(), name, body);
        for stream_workloads in [false, true] {
            let result: Result<DeployResourceOutput, CliError> = deploy_resource(
                DeployArgs { spec: spec.clone(), config_path: config.clone() },
                stream_workloads,
            )
            .await;

            match result {
                Err(CliError::HttpStatus { status, body: error }) => {
                    assert_eq!(status, 409, "{name} (stream={stream_workloads}): status");
                    assert_eq!(error.error, "gateway_disabled", "{name}: error code");
                    assert_eq!(
                        error.message, "public ingress gateway is disabled",
                        "{name}: message"
                    );
                    assert_eq!(error.field, None, "{name}: no offending field is named");
                }
                other => panic!(
                    "{name} (stream={stream_workloads}): expected the typed disabled-gateway \
                     rejection (HTTP 409), got {other:?}"
                ),
            }
        }
    }

    handle.shutdown().await.expect("clean shutdown");
    let keys = intent_keys(&tmp.path().join("data")).await;
    let route_keys: Vec<&String> = keys
        .iter()
        .filter(|key| key.to_ascii_lowercase().contains("route") || key.contains("gateway"))
        .collect();
    assert!(
        route_keys.is_empty(),
        "a gateway-disabled node must write no Route or gateway intent, found {route_keys:?}"
    );
}

/// S-PIG-36 (second test) — with the gateway disabled by composition, the
/// route DELETE through `ApiClient::withdraw_route` is rejected with the typed
/// disabled error before the id is parsed: an id the server could not parse
/// (`Not A Valid Route Id`) gets 409 `gateway_disabled` (a parse-first server
/// would answer 400), and the intent store gains no Route or gateway key.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn route_withdraw_on_a_gateway_disabled_node_is_rejected_before_the_id_is_parsed() {
    let (handle, tmp) = spawn_gateway_disabled_server().await;
    let client = ApiClient::from_config(&config_path(tmp.path())).expect("client from config");

    let id = "Not A Valid Route Id";
    match client.withdraw_route(id).await {
        Err(CliError::HttpStatus { status, body: error }) => {
            assert_eq!(status, 409, "status");
            assert_eq!(error.error, "gateway_disabled", "error code");
            assert_eq!(error.message, "public ingress gateway is disabled", "message");
            assert_eq!(error.field, None, "no offending field is named");
        }
        other => {
            panic!("expected the typed disabled-gateway rejection (HTTP 409), got {other:?}")
        }
    }

    handle.shutdown().await.expect("clean shutdown");
    let keys = intent_keys(&tmp.path().join("data")).await;
    let route_keys: Vec<&String> = keys
        .iter()
        .filter(|key| key.to_ascii_lowercase().contains("route") || key.contains("gateway"))
        .collect();
    assert!(
        route_keys.is_empty(),
        "a gateway-disabled node must write no Route or gateway intent, found {route_keys:?}"
    );
}

// ===========================================================================
// The enabled composition behind the operator listener
// ===========================================================================

/// The public Certified Key the operator names with the `--gateway-*` flags:
/// a self-signed ECDSA P-256 leaf for `api.example.com` valid until 2108, and
/// its PKCS#8 key. Operator-supplied input, not material production installs.
const PUBLIC_CHAIN_PEM: &str = "-----BEGIN CERTIFICATE-----
MIIBozCCAUqgAwIBAgIUcJWe3NwUDOSMTSWEHYX0OsMcrVIwCgYIKoZIzj0EAwIw
GjEYMBYGA1UEAwwPYXBpLmV4YW1wbGUuY29tMCAXDTI2MTEwMzIxMTQ1NloYDzIx
MDgxMjIzMjExNDU2WjAaMRgwFgYDVQQDDA9hcGkuZXhhbXBsZS5jb20wWTATBgcq
hkjOPQIBBggqhkjOPQMBBwNCAAQqxeyHoEg9FTRwBy9HyeByLZbhneiVTTukWYSI
AA/tiiAoI+oXQK9vJcrnW2l41dCuXf4V40qfHB9Uf0wgjVi9o2wwajAdBgNVHQ4E
FgQUvDacuGJeAaMRQoKN/yDhrxArdOwwHwYDVR0jBBgwFoAUvDacuGJeAaMRQoKN
/yDhrxArdOwwGgYDVR0RBBMwEYIPYXBpLmV4YW1wbGUuY29tMAwGA1UdEwEB/wQC
MAAwCgYIKoZIzj0EAwIDRwAwRAIgEFZ9Z/ezSRgY6iyiHuLzektgde9INoTHOPO+
9MVfV7sCIBKgCma8MEtOBeoqVjETVZggcDFFUTcRBriEi+wYYNVd
-----END CERTIFICATE-----
";
const PUBLIC_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgelOtw0sTNGEeCOvN
d5rRQwMKHKioSztHuMpss4D2yomhRANCAAQqxeyHoEg9FTRwBy9HyeByLZbhneiV
TTukWYSIAA/tiiAoI+oXQK9vJcrnW2l41dCuXf4V40qfHB9Uf0wgjVi9
-----END PRIVATE KEY-----
";
const CERTIFIED_KEY_ID: &str = "api-origin";

/// [`VALID_ROUTE`] with a changed path: the same Route ID, new fields.
const VALID_ROUTE_NEW_PATH: &str = r#"
[route]
id = "public-api"
hostname = "api.example.test"
path = "/v2"
path_match = "segment_prefix"
certified_key = "api-origin"

[route.target]
service = "api"
port = 8080
protocol = "tcp"
"#;

/// A booted enabled node and the pieces a test reads it through.
struct EnabledNode {
    handle: serve::ServeHandle,
    tmp: TempDir,
    faults: Arc<super::issue_fault_store::IssueFaultStore>,
}

/// Boot `serve` through the production `run_with_adapters` with the gateway
/// enabled by the four `--gateway-*` arguments on `127.<octet>.0.1`. The
/// dataplane composer and the gateway relay and client are the Sim pair; the
/// custody codec resolves a hermetic KEK; the observation store is wrapped by
/// the scoped-fault store (every fault disarmed until a test arms it).
#[expect(
    clippy::result_large_err,
    reason = "the bundle builder returns the boot's typed `ControlPlaneError` unboxed, as `run_server` does"
)]
async fn spawn_gateway_enabled_server(octet: u8) -> EnabledNode {
    overdrive_testing::forwarder_module::expect_forwarder_module();
    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let config_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::create_dir_all(&config_dir).expect("create operator config dir");
    let chain = tmp.path().join("api-origin-chain.pem");
    let key = tmp.path().join("api-origin-key.pem");
    std::fs::write(&chain, PUBLIC_CHAIN_PEM).expect("write the certificate chain");
    std::fs::write(&key, PUBLIC_KEY_PEM).expect("write the private key");
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600))
            .expect("private-key mode");
    }
    let mut args = super::serve_fixture::serve_args(
        "127.0.0.1:0".parse().expect("parse bind addr"),
        data_dir,
        config_dir.clone(),
    );
    args.gateway_address = Some(Ipv4Addr::new(127, octet, 0, 1));
    args.gateway_certified_key_id =
        Some(PublicCertifiedKeyId::new(CERTIFIED_KEY_ID).expect("certified key id"));
    args.gateway_certificate_chain = Some(chain);
    args.gateway_private_key = Some(key);

    let slot = Arc::new(std::sync::Mutex::new(None));
    let slot_in = Arc::clone(&slot);
    let handle = run_with_adapters(args, Arc::new(RealCgroupFs::new()), move |config, fs| {
        let mut adapters = NodeAdapters::host(config, fs, Arc::new(SimKek::for_boot()), 1_048_576)?;
        adapters.boot.dataplane =
            Arc::new(SimDataplaneComposer::new(Arc::new(SimDataplane::new()), Ipv4Addr::LOCALHOST));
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
        let faults =
            super::issue_fault_store::IssueFaultStore::over(Arc::clone(&adapters.boot.observation));
        adapters.boot.observation = faults.clone();
        *slot_in.lock().expect("fault store slot") = Some(faults);
        Ok(adapters)
    })
    .await
    .expect("serve with the gateway enabled");
    let faults = slot.lock().expect("fault store slot").take().expect("the composition ran");
    EnabledNode { handle, tmp, faults }
}

/// An HTTPS client that trusts the CA the server wrote to the trust triple.
fn trusting_client(config_dir: &Path) -> reqwest::Client {
    let text = std::fs::read_to_string(config_dir.join(".overdrive").join("config"))
        .expect("read the trust triple");
    let doc: toml::Value = toml::from_str(&text).expect("parse the trust triple");
    let ca_b64 = doc
        .get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|contexts| contexts.first())
        .and_then(|context| context.get("ca"))
        .and_then(toml::Value::as_str)
        .expect("a context with a ca field");
    let ca = base64::engine::general_purpose::STANDARD.decode(ca_b64).expect("base64 ca");
    reqwest::Client::builder()
        .add_root_certificate(reqwest::Certificate::from_pem(&ca).expect("parse CA PEM"))
        .https_only(true)
        .use_rustls_tls()
        .build()
        .expect("build reqwest client")
}

fn route_input(id: &str, path: &str) -> PublicRouteInput {
    PublicRouteInput {
        id: id.to_owned(),
        hostname: "api.example.test".to_owned(),
        path: path.to_owned(),
        path_match: "segment_prefix".to_owned(),
        certified_key: CERTIFIED_KEY_ID.to_owned(),
        target: ServiceListenerReferenceInput {
            service: "api".to_owned(),
            port: 8080,
            protocol: "tcp".to_owned(),
        },
    }
}

/// S-PIG-34 — `overdrive deploy <ROUTE_SPEC>` is a one-shot POST with no
/// streaming wait, and its outcome is identical for both stream modes: a first
/// deploy of a document is `Declared` in either mode (same Route ID and
/// canonical generation), an identical re-deploy is `Unchanged` in the other
/// mode, a changed document with the same ID is `Replaced`, and the Route Set
/// holds the Route after the server stops.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn route_deploy_is_one_shot_with_the_same_outcome_in_both_stream_modes() {
    let mut first_outcomes = Vec::new();
    for (stream_workloads, octet) in [(false, 170_u8), (true, 171_u8)] {
        let node = spawn_gateway_enabled_server(octet).await;
        deploy_api_service_at(node.tmp.path()).await;
        let config = config_path(node.tmp.path());
        let spec = write_spec(node.tmp.path(), "route.toml", VALID_ROUTE);

        let started = Instant::now();
        let declared = deploy_resource(
            DeployArgs { spec: spec.clone(), config_path: config.clone() },
            stream_workloads,
        )
        .await
        .expect("the Route deploy succeeds");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "a Route deploy is one-shot and waits for no stream"
        );
        let DeployResourceOutput::Route(declared) = declared else {
            panic!("a Route document yields the one-shot Route output, got {declared:?}");
        };
        assert_eq!(declared.outcome, RouteApplyOutcome::Declared, "stream={stream_workloads}");
        assert_eq!(declared.route_id, "public-api");
        first_outcomes.push((declared.route_id.clone(), declared.route_generation.clone()));

        // The identical document again, in the opposite mode: Unchanged.
        let again = deploy_resource(
            DeployArgs { spec: spec.clone(), config_path: config.clone() },
            !stream_workloads,
        )
        .await
        .expect("the identical Route deploy succeeds");
        let DeployResourceOutput::Route(again) = again else { panic!("Route output expected") };
        assert_eq!(again.outcome, RouteApplyOutcome::Unchanged, "an identical re-apply");
        assert_eq!(again.route_generation, declared.route_generation);

        // Same ID, new path: Replaced with a new generation.
        let changed = write_spec(node.tmp.path(), "route-v2.toml", VALID_ROUTE_NEW_PATH);
        let replaced = deploy_resource(
            DeployArgs { spec: changed, config_path: config.clone() },
            stream_workloads,
        )
        .await
        .expect("the changed Route deploy succeeds");
        let DeployResourceOutput::Route(replaced) = replaced else {
            panic!("Route output expected")
        };
        assert_eq!(replaced.outcome, RouteApplyOutcome::Replaced);
        assert_ne!(replaced.route_generation, declared.route_generation);

        let data_dir = node.tmp.path().join("data");
        node.handle.shutdown().await.expect("clean shutdown");
        let keys = intent_keys(&data_dir).await;
        assert!(
            keys.iter().any(|key| key.to_ascii_lowercase().contains("route")),
            "the Route Set holds the Route: {keys:?}"
        );
        drop(node.tmp);
    }
    assert_eq!(first_outcomes[0], first_outcomes[1], "both modes declare the same Route");
}

/// S-PIG-34 (operator output, R-71) — the operator text of a Route deploy is
/// exactly three newline-terminated lines, `Route '<id>' <outcome>.`,
/// `Generation:   <generation>` and `Endpoint:     <endpoint>`, with the
/// outcome in its lowercase label (`declared`, `unchanged`, `replaced`), and
/// the text is the same whether or not the deploy streams (a Route is a
/// one-shot POST; `--detach` changes nothing).
///
/// Two nodes, one per stream mode, each driven through declare, identical
/// re-apply and changed re-apply. Across the two nodes the declared text is
/// byte-identical once the node's own endpoint is factored out.
///
/// CONTRACT_SHAPE: pure-function.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn route_deploy_operator_text_is_the_pinned_three_lines_in_both_stream_modes() {
    let mut declared_by_mode = Vec::new();
    for (stream_workloads, octet) in [(false, 176_u8), (true, 177_u8)] {
        let node = spawn_gateway_enabled_server(octet).await;
        deploy_api_service_at(node.tmp.path()).await;
        let config = config_path(node.tmp.path());
        let endpoint = ApiClient::from_config(&config).expect("operator client").base_url().clone();
        let spec = write_spec(node.tmp.path(), "route.toml", VALID_ROUTE);
        let changed = write_spec(node.tmp.path(), "route-v2.toml", VALID_ROUTE_NEW_PATH);

        let mut rendered = Vec::new();
        for (path, label) in [(&spec, "declared"), (&spec, "unchanged"), (&changed, "replaced")] {
            let output = deploy_resource(
                DeployArgs { spec: path.clone(), config_path: config.clone() },
                stream_workloads,
            )
            .await
            .expect("the Route deploy succeeds");
            let DeployResourceOutput::Route(output) = output else {
                panic!("a Route document yields the one-shot Route output, got {output:?}");
            };
            let text = overdrive_cli::render::route_deploy_accepted(&output);
            assert_eq!(
                text,
                format!(
                    "Route 'public-api' {label}.\nGeneration:   {}\nEndpoint:     {endpoint}\n",
                    output.route_generation
                ),
                "stream={stream_workloads}: the {label} deploy renders the pinned three lines"
            );
            rendered.push(text);
        }
        declared_by_mode.push(rendered[0].replace(endpoint.as_str(), "<endpoint>"));
        node.handle.shutdown().await.expect("clean shutdown");
    }
    assert_eq!(
        declared_by_mode[0], declared_by_mode[1],
        "the operator text is identical in --detach and streaming mode"
    );
}

/// S-PIG-35 (document shape, R-73) — a Route document is exactly one top-level
/// `[route]` table, and a document that is not is rejected by the CLI as a
/// typed `InvalidSpec` before any request is made:
///
/// - `[route]` beside a `[job]` table: `InvalidSpec { field: "route" }` whose
///   message names the offending key `job`;
/// - an unknown field inside `[route]`: `InvalidSpec { field: "route" }` whose
///   message names the unknown field;
/// - a TOML syntax error: `InvalidSpec { field: "toml" }` with the message
///   `failed to parse TOML: ...`, never classified as a workload document.
///
/// Nothing is deployed by any of the three: the gateway answers the valid
/// Route that follows as `Declared` (not `Replaced` or `Unchanged`), and the
/// intent store holds a Route key only after that deploy.
///
/// CONTRACT_SHAPE: unbounded-preservation.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn a_route_document_that_is_not_exactly_one_route_table_is_rejected_and_deploys_nothing() {
    let rejected: [(&str, String, &str, &str); 3] = [
        (
            "route-with-job.toml",
            format!("{VALID_ROUTE}\n[job]\nid = \"payments\"\ncommand = \"/bin/true\"\n"),
            "route",
            "job",
        ),
        (
            "route-with-unknown-field.toml",
            VALID_ROUTE.replace("[route]\n", "[route]\nbogus_field = 1\n"),
            "route",
            "bogus_field",
        ),
        (
            "route-with-syntax-error.toml",
            format!("{VALID_ROUTE}\n[route.extra\n"),
            "toml",
            "failed to parse TOML: ",
        ),
    ];

    let node = spawn_gateway_enabled_server(178).await;
    deploy_api_service_at(node.tmp.path()).await;
    let config = config_path(node.tmp.path());
    let data_dir = node.tmp.path().join("data");

    for (name, body, expected_field, expected_in_message) in &rejected {
        let spec = write_spec(node.tmp.path(), name, body);
        for stream_workloads in [false, true] {
            let result = deploy_resource(
                DeployArgs { spec: spec.clone(), config_path: config.clone() },
                stream_workloads,
            )
            .await;
            match result {
                Err(CliError::InvalidSpec { field, message }) => {
                    assert_eq!(field, *expected_field, "{name} (stream={stream_workloads}): field");
                    assert!(
                        message.contains(expected_in_message),
                        "{name} (stream={stream_workloads}): the message must contain \
                         `{expected_in_message}`, got `{message}`"
                    );
                }
                other => panic!(
                    "{name} (stream={stream_workloads}): expected the typed InvalidSpec \
                     rejection, got {other:?}"
                ),
            }
        }
    }

    let valid = write_spec(node.tmp.path(), "route.toml", VALID_ROUTE);
    let first = deploy_resource(DeployArgs { spec: valid, config_path: config }, false)
        .await
        .expect("the valid Route deploy succeeds");
    let DeployResourceOutput::Route(first) = first else { panic!("Route output expected") };
    assert_eq!(
        first.outcome,
        RouteApplyOutcome::Declared,
        "no rejected document deployed anything: the first valid Route is a fresh declaration"
    );

    node.handle.shutdown().await.expect("clean shutdown");
    let keys = intent_keys(&data_dir).await;
    let route_keys = keys.iter().filter(|key| key.to_ascii_lowercase().contains("route")).count();
    assert_eq!(route_keys, 1, "only the valid Route's key is in the intent store: {keys:?}");
}

/// S-PIG-35 — through the operator client against the production handlers: a
/// declare is 201 `Declared`; a different Route ID while one is live is a 409
/// kept as the typed `CliError::HttpStatus`; an invalid Route ID is a 400; a
/// withdrawal is 200 `Withdrawn`, a repeat is 200 `Unchanged`; and the status
/// read is the redacted `GatewayStatusResponse` (enabled, configured address),
/// apart from the typed client errors.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn the_operator_client_declares_conflicts_and_rejects_withdraws_and_reads_status() {
    let node = spawn_gateway_enabled_server(172).await;
    deploy_api_service_at(node.tmp.path()).await;
    let api = ApiClient::from_config(&config_path(node.tmp.path())).expect("operator client");

    let declared =
        api.submit_route(route_input("public-api", "/")).await.expect("declare the first Route");
    assert_eq!(declared.outcome, RouteApplyOutcome::Declared);

    match api.submit_route(route_input("other-api", "/")).await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 409, "a different Route while one is live conflicts");
            assert_eq!(body.error, "conflict");
        }
        other => panic!("expected the typed 409 conflict, got {other:?}"),
    }
    match api.submit_route(route_input("Not A Valid Route Id", "/")).await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 400, "an invalid Route ID is a validation error");
            assert_eq!(body.error, "validation");
        }
        other => panic!("expected the typed 400 validation error, got {other:?}"),
    }

    let withdrawn: WithdrawRouteResponse =
        api.withdraw_route("public-api").await.expect("withdraw the live Route");
    assert_eq!(withdrawn.route_id, "public-api");
    assert_eq!(withdrawn.outcome, RouteWithdrawOutcome::Withdrawn);
    let repeated: WithdrawRouteResponse =
        api.withdraw_route("public-api").await.expect("repeat the withdrawal");
    assert_eq!(repeated.outcome, RouteWithdrawOutcome::Unchanged, "the set is already empty");

    let status: GatewayStatusResponse = api.gateway_status().await.expect("the status read");
    assert!(status.enabled, "the gateway is enabled");
    assert_eq!(
        status.configured_address.map(|address| address.to_string()),
        Some("127.172.0.1:443".to_owned()),
        "the configured bind is reported"
    );
    node.handle.shutdown().await.expect("clean shutdown");
}

/// S-PIG-42 — a point-read failure behind `GET /v1/gateway/status` is a 500
/// with the fixed redacted body `gateway_status_read` / "gateway status could
/// not be read" and no field: it carries none of the injected error text, no
/// path, no key or ciphertext text. The body is identical whichever point read
/// fails (the Gateway Application row alone, the certified-key row alone, or
/// both), and once the fault is lifted the next read is the normal 200
/// projection.
///
/// The fault is a delegating observation store at the existing driven port;
/// the status is read through the operator client, so the 500 surfaces as the
/// typed `CliError::HttpStatus` carrying the server's `ErrorBody`.
///
/// CONTRACT_SHAPE: unbounded-preservation.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn a_status_point_read_failure_is_a_redacted_500_and_the_next_read_recovers() {
    let node = spawn_gateway_enabled_server(173).await;
    let api = ApiClient::from_config(&config_path(node.tmp.path())).expect("operator client");
    let healthy = api.gateway_status().await.expect("the baseline read is healthy");
    assert!(healthy.enabled, "the baseline projection is served");

    // (application read fails, certified-key read fails)
    for (application_fails, certified_key_fails) in [(true, false), (false, true), (true, true)] {
        node.faults.fail_gateway_status_reads.store(application_fails, Ordering::SeqCst);
        node.faults.fail_certified_key_status_reads.store(certified_key_fails, Ordering::SeqCst);
        let case = format!("application={application_fails} certified_key={certified_key_fails}");

        let Err(CliError::HttpStatus { status: code, body }) = api.gateway_status().await else {
            panic!("a failed point read is a typed server error ({case})");
        };
        assert_eq!(code, 500, "a failed point read is a server error ({case})");
        assert_eq!(body.error, "gateway_status_read", "the fixed error code ({case})");
        assert_eq!(body.message, "gateway status could not be read", "the fixed message ({case})");
        assert_eq!(body.field, None, "no field is named ({case})");
        let rendered = serde_json::to_string(&body).expect("the error body serialises");
        for forbidden in [
            super::issue_fault_store::ISSUE_FAULT_MARKER,
            "api-origin-chain.pem",
            "api-origin-key.pem",
            "PRIVATE KEY",
            "BEGIN CERTIFICATE",
            "ciphertext",
            "intent.redb",
        ] {
            assert!(
                !rendered.contains(forbidden),
                "the 500 body leaks {forbidden:?} ({case}): {rendered}"
            );
        }

        node.faults.fail_gateway_status_reads.store(false, Ordering::SeqCst);
        node.faults.fail_certified_key_status_reads.store(false, Ordering::SeqCst);
        let recovered = api.gateway_status().await.expect("the next healthy read recovers");
        assert!(recovered.enabled, "the normal projection is served again ({case})");
    }
    node.handle.shutdown().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------------
// SVID issuance failure occurrence on the gateway status body (R-45, R-47)
// ---------------------------------------------------------------------------

/// A booted node and the pieces a test reads it through.
struct Node {
    handle: serve::ServeHandle,
    client: reqwest::Client,
    base: String,
    faults: Arc<super::issue_fault_store::IssueFaultStore>,
}

/// Boot `serve` through the production `run_with_adapters` over the directories
/// under `root` (so a second boot over the same `root` is a restart of the same
/// node). With `gateway_octet` the gateway is enabled on `127.<octet>.0.1`;
/// without it the node is gateway-disabled. The observation store is wrapped by
/// the scoped fault store; `audit_fault` arms the `issued_certificates` audit
/// write failure before the boot, so the first gateway SVID issuance fails.
#[expect(
    clippy::result_large_err,
    reason = "the bundle builder returns the boot's typed `ControlPlaneError` unboxed, as `run_server` does"
)]
async fn spawn_node(root: &Path, gateway_octet: Option<u8>, audit_fault: bool) -> Node {
    overdrive_testing::forwarder_module::expect_forwarder_module();
    let data_dir = root.join("data");
    let config_dir = root.join("conf");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::create_dir_all(&config_dir).expect("create operator config dir");
    let mut args = super::serve_fixture::serve_args(
        "127.0.0.1:0".parse().expect("parse bind addr"),
        data_dir,
        config_dir.clone(),
    );
    if let Some(octet) = gateway_octet {
        let chain = root.join("api-origin-chain.pem");
        let key = root.join("api-origin-key.pem");
        std::fs::write(&chain, PUBLIC_CHAIN_PEM).expect("write the certificate chain");
        std::fs::write(&key, PUBLIC_KEY_PEM).expect("write the private key");
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600))
                .expect("private-key mode");
        }
        args.gateway_address = Some(Ipv4Addr::new(127, octet, 0, 1));
        args.gateway_certified_key_id =
            Some(PublicCertifiedKeyId::new(CERTIFIED_KEY_ID).expect("certified key id"));
        args.gateway_certificate_chain = Some(chain);
        args.gateway_private_key = Some(key);
    }

    let slot = Arc::new(std::sync::Mutex::new(None));
    let slot_in = Arc::clone(&slot);
    let handle = run_with_adapters(args, Arc::new(RealCgroupFs::new()), move |config, fs| {
        let mut adapters = NodeAdapters::host(config, fs, Arc::new(SimKek::for_boot()), 1_048_576)?;
        adapters.boot.dataplane =
            Arc::new(SimDataplaneComposer::new(Arc::new(SimDataplane::new()), Ipv4Addr::LOCALHOST));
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
        let faults =
            super::issue_fault_store::IssueFaultStore::over(Arc::clone(&adapters.boot.observation));
        faults.fail_issued_certificate_writes.store(audit_fault, Ordering::SeqCst);
        adapters.boot.observation = faults.clone();
        *slot_in.lock().expect("fault store slot") = Some(faults);
        Ok(adapters)
    })
    .await
    .expect("serve");
    let faults = slot.lock().expect("fault store slot").take().expect("the composition ran");
    let client = trusting_client(&config_dir);
    let base = handle.endpoint().as_str().trim_end_matches('/').to_owned();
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
}

/// O-SIF-G1, O-SIF-G2 — a gateway whose SVID issuance keeps failing (the audit
/// write cannot be made durable) reports it on `GET /v1/gateway/status`: the
/// identity reads `Absent`, `issue_failures` is above zero and
/// `last_issue_failure` names the `Audit` cause with an instant; the body
/// carries none of the injected error text or the audit table. Recovery and
/// retention of the count are the gateway owner's tests; this row owns the wire
/// projection through `serve`.
///
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn a_gateway_whose_issuance_keeps_failing_reports_the_count_and_cause_on_the_status_body() {
    let root = TempDir::new().expect("tempdir");
    let node = spawn_node(root.path(), Some(174), true).await;
    deploy_api_service_at(root.path()).await;
    // R-58: the owner writes no status row until a Route exists, so the
    // operator declares one before the failure can be read back.
    ApiClient::from_config(&config_path(root.path()))
        .expect("operator client")
        .submit_route(route_input("public-api", "/"))
        .await
        .expect("declare the Route");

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
        super::issue_fault_store::ISSUE_FAULT_MARKER,
        "issued_certificates",
        "audit row",
        "CaIssuanceError",
        "api-origin-key.pem",
        "PRIVATE KEY",
    ] {
        assert!(!body.contains(forbidden), "the status body leaks {forbidden:?}: {body}");
    }
    node.handle.shutdown().await.expect("clean shutdown");
}

/// O-SIF-G4 (R-47) — a node whose earlier enabled boot left a gateway status
/// row, rebooted over the same directories with the gateway disabled, answers
/// `GET /v1/gateway/status` with the fixed disabled body without reading a status
/// row (neither the gateway nor the certified-key status point read), projects nothing from the stale row, and writes no
/// gateway status row of its own.
///
/// CONTRACT_SHAPE: unbounded-preservation.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test]
async fn a_disabled_node_answers_the_fixed_body_without_reading_a_stale_row() {
    let root = TempDir::new().expect("tempdir");

    let enabled = spawn_node(root.path(), Some(175), false).await;
    deploy_api_service_at(root.path()).await;
    // R-58: no status row exists until a Route does, so the enabled boot
    // declares one to leave a row behind.
    ApiClient::from_config(&config_path(root.path()))
        .expect("operator client")
        .submit_route(route_input("public-api", "/"))
        .await
        .expect("declare the Route");
    enabled
        .status_until("the enabled boot's status row", |status| status.application.is_some())
        .await;
    // R-69: shutdown releases every store handle the node opened, but the test
    // must also release the ones it owns. The fault store wraps the booted
    // observation store, so it is dropped (with the operator client) before the
    // same-directory reboot; the reboot below is immediate, with no sleep or retry.
    let Node { handle, client, faults, .. } = enabled;
    drop(faults);
    drop(client);
    handle.shutdown().await.expect("clean shutdown of the enabled boot");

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
    disabled.handle.shutdown().await.expect("clean shutdown of the disabled boot");
}
