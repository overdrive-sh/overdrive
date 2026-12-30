//! The Route surface of the operator CLI against a scripted control plane: how
//! `overdrive deploy <ROUTE_SPEC>` and the operator client's route and gateway
//! status methods map what a control plane answers (and the documents the CLI
//! refuses before asking) to typed results and text.
//!
//! What the control plane decides is system behaviour and is tested where it is
//! owned: the gateway-disabled ordering, the invalid-id answers and the Route
//! outcomes in `tests/conformance/tests/public_ingress_gateway.rs` and
//! `route_reference_admission.rs`; the `GET /v1/gateway/status` projection in
//! `overdrive-control-plane` (`gateway_status_wire`).
//!
//! Every body here serialises the response type the client decodes, or the
//! control plane's own `to_response` of the typed error, so a scripted answer
//! cannot drift from what production sends. No server is started, and the
//! handlers are called directly (`crates/overdrive-cli/CLAUDE.md`).

#![allow(clippy::doc_markdown, reason = "CONTRACT_SHAPE metadata tags")]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use overdrive_cli::commands::deploy::{DeployArgs, DeployResourceOutput, deploy_resource};
use overdrive_cli::http_client::{ApiClient, CliError};
use overdrive_control_plane::api::{
    GatewayStatusResponse, SubmitRouteResponse, WithdrawRouteResponse,
};
use overdrive_control_plane::error::{ControlPlaneError, to_response};
use overdrive_core::public_ingress::{
    PublicRouteInput, RouteApplyOutcome, RouteWithdrawOutcome, ServiceListenerReferenceInput,
};
use overdrive_core::traits::observation_store::ObservationStoreError;
use overdrive_gateway::application::GatewayStatusReadError;
use overdrive_testing::placement;
use tempfile::TempDir;

use crate::scripted_control_plane::{Answer, ScriptedControlPlane, TrustCa};

placement!(host_pure);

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

/// A canonical generation the scripted plane answers with.
const GENERATION: &str = "abababababababababababababababababababababababababababababababab";

fn write_spec(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write route spec");
    path
}

/// An answer: `status` with `body` serialised.
fn json_answer<T: serde::Serialize>(status: u16, body: &T) -> Answer {
    Answer::Json { status, body: serde_json::to_string(body).expect("the body serialises") }
}

/// The answer the control plane gives for the typed error `error`, status and body from its own
/// `to_response`.
fn control_plane_error(error: ControlPlaneError) -> Answer {
    let (status, body) = to_response(error);
    json_answer(status.as_u16(), &body)
}

/// A `POST /v1/routes` answer for `outcome`, with the status the control plane gives it: 201 for a
/// newly declared Route, 200 for a replaced or an unchanged one.
fn route_answer(outcome: RouteApplyOutcome) -> Answer {
    let status = match outcome {
        RouteApplyOutcome::Declared => 201,
        RouteApplyOutcome::Replaced | RouteApplyOutcome::Unchanged => 200,
    };
    json_answer(
        status,
        &SubmitRouteResponse {
            route_id: "public-api".to_owned(),
            route_generation: GENERATION.to_owned(),
            outcome,
        },
    )
}

fn route_input(id: &str, path: &str) -> PublicRouteInput {
    PublicRouteInput {
        id: id.to_owned(),
        hostname: "api.example.test".to_owned(),
        path: path.to_owned(),
        path_match: "segment_prefix".to_owned(),
        certified_key: "api-origin".to_owned(),
        target: ServiceListenerReferenceInput {
            service: "api".to_owned(),
            port: 8080,
            protocol: "tcp".to_owned(),
        },
    }
}

/// `(method, path)` of every request the plane served, in order.
fn served(plane: &ScriptedControlPlane) -> Vec<(String, String)> {
    plane.requests().into_iter().map(|request| (request.method, request.path)).collect()
}

/// `overdrive deploy <ROUTE_SPEC>` is a one-shot POST with no streaming wait, and its
/// result is the Route output for both stream modes: the same Route ID and generation
/// from the same scripted answer, one `POST /v1/routes` per call and no other request.
///
/// CONTRACT_SHAPE: bounded-change. Universe: the deploy result and the request log.
#[tokio::test]
async fn route_deploy_is_one_shot_with_the_same_outcome_in_both_stream_modes() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/routes", route_answer(RouteApplyOutcome::Declared));
    let spec = write_spec(tmp.path(), "route.toml", VALID_ROUTE);

    let mut results = Vec::new();
    for stream_workloads in [false, true] {
        let started = Instant::now();
        let output = deploy_resource(
            DeployArgs { spec: spec.clone(), config_path: plane.config_path() },
            stream_workloads,
        )
        .await
        .expect("the Route deploy succeeds");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "a Route deploy is one-shot and waits for no stream (stream={stream_workloads})"
        );
        let DeployResourceOutput::Route(route) = output else {
            panic!(
                "a Route document yields the one-shot Route output (stream={stream_workloads}), \
                 got {output:?}"
            );
        };
        results.push((route.route_id, route.route_generation));
    }

    assert_eq!(results[0], ("public-api".to_owned(), GENERATION.to_owned()));
    assert_eq!(results[0], results[1], "both stream modes return the same Route");
    assert_eq!(
        served(&plane),
        vec![("POST".to_owned(), "/v1/routes".to_owned()); 2],
        "one POST /v1/routes per call and no stream request"
    );
    for request in plane.requests() {
        let sent: PublicRouteInput =
            serde_json::from_slice(&request.body).expect("the body is a Route input");
        assert_eq!(sent, route_input("public-api", "/"), "the document reaches the wire intact");
    }
}

/// The operator text of a Route deploy is exactly three newline-terminated lines,
/// `Route '<id>' <outcome>.`, `Generation:   <generation>` and `Endpoint:     <endpoint>`,
/// with the outcome in its lowercase label (`declared`, `unchanged`, `replaced`), and the
/// text is the same whether or not the deploy streams. Across two planes the declared
/// text is byte-identical once the plane's own endpoint is factored out.
///
/// CONTRACT_SHAPE: pure-function. Universe: the rendered text.
#[tokio::test]
async fn route_deploy_operator_text_is_the_pinned_three_lines_in_both_stream_modes() {
    let tmp = TempDir::new().expect("tempdir");
    let spec = write_spec(tmp.path(), "route.toml", VALID_ROUTE);
    let changed = write_spec(tmp.path(), "route-v2.toml", VALID_ROUTE_NEW_PATH);

    let mut declared_by_mode = Vec::new();
    for stream_workloads in [false, true] {
        let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
        let endpoint = ApiClient::from_config(&plane.config_path())
            .expect("operator client")
            .base_url()
            .clone();

        let mut rendered = Vec::new();
        for (path, outcome, label) in [
            (&spec, RouteApplyOutcome::Declared, "declared"),
            (&spec, RouteApplyOutcome::Unchanged, "unchanged"),
            (&changed, RouteApplyOutcome::Replaced, "replaced"),
        ] {
            plane.on("POST", "/v1/routes", route_answer(outcome));
            let output = deploy_resource(
                DeployArgs { spec: path.clone(), config_path: plane.config_path() },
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
                    "Route 'public-api' {label}.\nGeneration:   {GENERATION}\nEndpoint:     {endpoint}\n"
                ),
                "stream={stream_workloads}: the {label} deploy renders the pinned three lines"
            );
            rendered.push(text);
        }
        declared_by_mode.push(rendered[0].replace(endpoint.as_str(), "<endpoint>"));
    }
    assert_eq!(
        declared_by_mode[0], declared_by_mode[1],
        "the operator text is identical in --detach and streaming mode"
    );
}

/// A Route document is exactly one top-level `[route]` table, and a document that is not is
/// rejected by the CLI as a typed `InvalidSpec` before any request is made:
///
/// - `[route]` beside a `[job]` table: `InvalidSpec { field: "route" }` whose message names
///   the offending key `job`;
/// - an unknown field inside `[route]`: `InvalidSpec { field: "route" }` whose message names
///   the unknown field;
/// - a TOML syntax error: `InvalidSpec { field: "toml" }` with the message
///   `failed to parse TOML: ...`, never classified as a workload document.
///
/// The scripted plane receives no request from any of the three, in either stream mode; a
/// valid document afterwards does reach it, so the empty log is the CLI's refusal and not a
/// plane that records nothing.
///
/// CONTRACT_SHAPE: unbounded-preservation. Universe: the typed rejection and the request log.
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

    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("POST", "/v1/routes", route_answer(RouteApplyOutcome::Declared));

    for (name, body, expected_field, expected_in_message) in &rejected {
        let spec = write_spec(tmp.path(), name, body);
        for stream_workloads in [false, true] {
            let result = deploy_resource(
                DeployArgs { spec: spec.clone(), config_path: plane.config_path() },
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
    assert!(
        plane.requests().is_empty(),
        "no rejected document reaches the control plane: {:?}",
        plane.requests()
    );

    let valid = write_spec(tmp.path(), "route.toml", VALID_ROUTE);
    deploy_resource(DeployArgs { spec: valid, config_path: plane.config_path() }, false)
        .await
        .expect("the valid Route deploy succeeds");
    assert_eq!(
        served(&plane),
        vec![("POST".to_owned(), "/v1/routes".to_owned())],
        "a valid document does reach the control plane"
    );
}

/// A control plane that answers 409 `gateway_disabled` (the body is its own `to_response` of
/// `ControlPlaneError::GatewayDisabled`) to a Route deploy is kept as the typed
/// `CliError::HttpStatus`, in both stream modes: the stream flag does not change the Route lane,
/// so each mode issues one request to the Route path.
///
/// CONTRACT_SHAPE: pure-function. Universe: the typed result and the request log.
#[tokio::test]
async fn route_deploy_on_a_gateway_disabled_node_maps_409_to_http_status_in_both_stream_modes() {
    let tmp = TempDir::new().expect("tempdir");
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let (scripted_status, scripted) = to_response(ControlPlaneError::GatewayDisabled);
    assert_eq!(scripted_status.as_u16(), 409, "the production answer the plane scripts");
    plane.on("POST", "/v1/routes", json_answer(scripted_status.as_u16(), &scripted));
    let spec = write_spec(tmp.path(), "route.toml", VALID_ROUTE);

    for stream_workloads in [false, true] {
        let result = deploy_resource(
            DeployArgs { spec: spec.clone(), config_path: plane.config_path() },
            stream_workloads,
        )
        .await;
        match result {
            Err(CliError::HttpStatus { status, body }) => {
                assert_eq!(status, 409, "stream={stream_workloads}: status");
                assert_eq!(body.error, scripted.error, "stream={stream_workloads}: error code");
                assert_eq!(body.message, scripted.message, "stream={stream_workloads}: message");
                assert_eq!(body.field, None, "stream={stream_workloads}: no field is named");
            }
            other => panic!(
                "stream={stream_workloads}: expected the typed HTTP 409 rejection, got {other:?}"
            ),
        }
    }
    assert_eq!(
        served(&plane),
        vec![("POST".to_owned(), "/v1/routes".to_owned()); 2],
        "one Route request per stream mode"
    );
}

/// The operator client maps what a control plane answers: `submit_route` keeps a scripted 201 as
/// the typed response and a scripted 409 and 400 as `CliError::HttpStatus` carrying the body's
/// code; `withdraw_route` maps a scripted 200 and puts the id as one path segment;
/// `gateway_status` maps a scripted 200 to the typed projection. Each call issues exactly the
/// request its method names.
///
/// CONTRACT_SHAPE: pure-function. Universe: the typed results and the request log.
#[tokio::test]
async fn the_operator_client_declares_conflicts_and_rejects_withdraws_and_reads_status() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let api = ApiClient::from_config(&plane.config_path()).expect("operator client");

    plane.on("POST", "/v1/routes", route_answer(RouteApplyOutcome::Declared));
    let declared =
        api.submit_route(route_input("public-api", "/")).await.expect("a 201 is the response");
    assert_eq!(declared.route_id, "public-api");
    assert_eq!(declared.route_generation, GENERATION);
    assert_eq!(declared.outcome, RouteApplyOutcome::Declared);

    plane.on(
        "POST",
        "/v1/routes",
        control_plane_error(ControlPlaneError::Conflict {
            message: "a Route is already live".to_owned(),
        }),
    );
    match api.submit_route(route_input("other-api", "/")).await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 409, "a 409 is kept as its status");
            assert_eq!(body.error, "conflict");
            assert_eq!(body.message, "a Route is already live");
        }
        other => panic!("expected the typed 409, got {other:?}"),
    }

    plane.on(
        "POST",
        "/v1/routes",
        control_plane_error(ControlPlaneError::Validation {
            message: "the Route id is not valid".to_owned(),
            field: None,
        }),
    );
    match api.submit_route(route_input("Not A Valid Route Id", "/")).await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 400, "a 400 is kept as its status");
            assert_eq!(body.error, "validation");
            assert_eq!(body.field, None, "the Route submit names no field");
        }
        other => panic!("expected the typed 400, got {other:?}"),
    }

    plane.on(
        "DELETE",
        "/v1/routes/:id",
        json_answer(
            200,
            &WithdrawRouteResponse {
                route_id: "public-api".to_owned(),
                outcome: RouteWithdrawOutcome::Withdrawn,
            },
        ),
    );
    let withdrawn: WithdrawRouteResponse =
        api.withdraw_route("public-api").await.expect("a 200 is the response");
    assert_eq!(withdrawn.route_id, "public-api");
    assert_eq!(withdrawn.outcome, RouteWithdrawOutcome::Withdrawn);

    plane.on(
        "GET",
        "/v1/gateway/status",
        json_answer(
            200,
            &GatewayStatusResponse {
                enabled: true,
                configured_address: Some("127.172.0.1:443".parse().expect("a socket address")),
                listener_bound: false,
                application: None,
                certified_key: None,
            },
        ),
    );
    let status: GatewayStatusResponse = api.gateway_status().await.expect("a 200 is the response");
    assert!(status.enabled, "the scripted projection is returned");
    assert_eq!(
        status.configured_address.map(|address| address.to_string()),
        Some("127.172.0.1:443".to_owned())
    );

    let requests = plane.requests();
    assert_eq!(
        requests.iter().map(|r| (r.method.as_str(), r.path.as_str())).collect::<Vec<_>>(),
        vec![
            ("POST", "/v1/routes"),
            ("POST", "/v1/routes"),
            ("POST", "/v1/routes"),
            ("DELETE", "/v1/routes/public-api"),
            ("GET", "/v1/gateway/status"),
        ],
        "each client call issues exactly the request its method names"
    );
    let sent: PublicRouteInput =
        serde_json::from_slice(&requests[1].body).expect("the body is a Route input");
    assert_eq!(sent.id, "other-api", "the second POST carries the second Route");
}

/// A scripted 500 on `GET /v1/gateway/status` (the body is the control plane's own
/// `to_response` of a failed status point read) is kept as the typed
/// `CliError::HttpStatus` with the body's code, from exactly one request.
///
/// CONTRACT_SHAPE: pure-function. Universe: the typed result and the request log.
#[tokio::test]
async fn a_scripted_status_500_maps_to_http_status() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let (scripted_status, scripted) =
        to_response(ControlPlaneError::GatewayStatusRead(GatewayStatusReadError::Application(
            ObservationStoreError::Unreachable { peer: "scripted".to_owned() },
        )));
    assert_eq!(scripted_status.as_u16(), 500, "the production answer the plane scripts");
    plane.on("GET", "/v1/gateway/status", json_answer(scripted_status.as_u16(), &scripted));
    let api = ApiClient::from_config(&plane.config_path()).expect("operator client");

    match api.gateway_status().await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 500, "a 500 is kept as its status");
            assert_eq!(body.error, "gateway_status_read");
            assert_eq!(body.message, scripted.message);
            assert_eq!(body.field, None);
        }
        other => panic!("expected the typed HTTP 500, got {other:?}"),
    }
    assert_eq!(served(&plane), vec![("GET".to_owned(), "/v1/gateway/status".to_owned())]);
}
