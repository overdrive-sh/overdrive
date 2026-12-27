//! How `overdrive route withdraw <ID>` maps what the control plane answers
//! (feature `refuse-delete-of-a-routed-service`, US-RDR-1, AC1.1 to AC1.6): the
//! CLI's own surface, its handler against values a scripted control plane
//! sends. What the control plane decides (a withdrawn Route stops serving, a
//! different live Route id is refused, the disabled gateway answers first)
//! is system behaviour and is proven through the public API in
//! `tests/conformance/tests/route_withdrawal.rs`.
//!
//! A TLS server answers `DELETE /v1/routes/:id` with the status and body the
//! test scripts and records the id it received. The handler is called
//! directly; no subprocess is spawned (`crates/overdrive-cli/CLAUDE.md`).
//!
//! Pending: the handler is a RED scaffold, so each body fails at its
//! `withdraw` call with the scaffold marker until the verb exists.
//!
//! CONTRACT_SHAPE: pure-function. Universe: the typed handler result, the
//! rendered text, and the id the scripted server received.

#![allow(clippy::expect_used, clippy::unwrap_used)]
#![allow(clippy::doc_markdown)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::delete;
use overdrive_cli::commands::route::{WithdrawRouteArgs, withdraw};
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::tls_bootstrap::{
    load_server_tls_config, mint_ephemeral_ca, write_trust_triple,
};
use overdrive_core::public_ingress::RouteWithdrawOutcome;
use overdrive_testing::placement;
use tempfile::TempDir;

placement!(host_pure);

const SCAFFOLD: &str = "RED scaffold: commands::route::withdraw is not implemented";

/// A scripted control plane and what it saw.
struct Scripted {
    config: PathBuf,
    _dir: TempDir,
    received: Arc<Mutex<Vec<String>>>,
}

/// A control plane that answers every `DELETE /v1/routes/:id` with `status` and `body`.
fn control_plane(status: u16, body: &'static str) -> Scripted {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let material = mint_ephemeral_ca().expect("an ephemeral CA");
    let server_config = load_server_tls_config(&material).expect("the server TLS config");
    let received = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&received);
    let app = Router::new().route(
        "/v1/routes/:id",
        delete(move |Path(id): Path<String>| {
            let seen = Arc::clone(&seen);
            async move {
                seen.lock().expect("the log locks").push(id);
                (
                    StatusCode::from_u16(status).expect("a status"),
                    [(header::CONTENT_TYPE, "application/json")],
                    body,
                )
                    .into_response()
            }
        }),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("non-blocking");
    let port = listener.local_addr().expect("addr").port();
    let rustls = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(server_config));
    tokio::spawn(async move {
        let _ = axum_server::from_tcp_rustls(listener, rustls).serve(app.into_make_service()).await;
    });
    let dir = TempDir::new().expect("tempdir");
    write_trust_triple(dir.path(), &format!("https://127.0.0.1:{port}"), &material)
        .expect("trust triple");
    Scripted { config: dir.path().join(".overdrive").join("config"), _dir: dir, received }
}

fn args(id: &str, config_path: PathBuf) -> WithdrawRouteArgs {
    WithdrawRouteArgs { id: id.to_owned(), config_path }
}

/// AC1.1. Given the control plane answers that the Route was withdrawn
/// When Ana runs `overdrive route withdraw public-api`
/// Then the typed output is `Withdrawn` for `public-api`, issued to the
///      endpoint the trust triple names, and the id on the wire is `public-api`.
#[tokio::test]
#[should_panic(expected = "RED scaffold: commands::route::withdraw is not implemented")]
async fn a_withdrawn_answer_is_a_withdrawn_output_for_the_typed_id() {
    let plane = control_plane(200, r#"{"route_id":"public-api","outcome":"Withdrawn"}"#);

    let out = withdraw(args("public-api", plane.config.clone()))
        .await
        .unwrap_or_else(|error| panic!("{SCAFFOLD}: {error:?}"));

    assert_eq!(out.route_id, "public-api");
    assert_eq!(out.outcome, RouteWithdrawOutcome::Withdrawn);
    assert_eq!(*plane.received.lock().expect("the log locks"), vec!["public-api".to_owned()]);
}

/// AC1.2. Given the control plane answers that no Route was declared
/// When Ana runs `overdrive route withdraw public-api`
/// Then the call succeeds with the `Unchanged` output.
#[tokio::test]
#[should_panic(expected = "RED scaffold: commands::route::withdraw is not implemented")]
async fn an_unchanged_answer_is_an_unchanged_output_not_an_error() {
    let plane = control_plane(200, r#"{"route_id":"public-api","outcome":"Unchanged"}"#);

    let out = withdraw(args("public-api", plane.config.clone()))
        .await
        .unwrap_or_else(|error| panic!("{SCAFFOLD}: {error:?}"));

    assert_eq!(out.outcome, RouteWithdrawOutcome::Unchanged);
}

/// AC1.3. Given the control plane refuses with 409 `conflict` naming two Route ids
/// When Ana runs `overdrive route withdraw docs-site`
/// Then the error is the typed HTTP-status error carrying the server's body.
#[tokio::test]
#[should_panic(expected = "RED scaffold: commands::route::withdraw is not implemented")]
async fn a_conflict_answer_is_the_typed_status_error_with_the_servers_body() {
    let plane = control_plane(
        409,
        r#"{"error":"conflict","message":"Route 'docs-site' is not the declared Route 'public-api'","field":null}"#,
    );

    match withdraw(args("docs-site", plane.config.clone())).await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 409);
            assert_eq!(body.error, "conflict");
            assert!(
                body.message.contains("docs-site") && body.message.contains("public-api"),
                "the message names both Route ids: {}",
                body.message
            );
        }
        other => panic!("{SCAFFOLD}: expected the typed 409, got {other:?}"),
    }
}

/// AC1.4. Given the control plane answers 409 `gateway_disabled`
/// When Ana runs `overdrive route withdraw public-api`
/// Then the error is the typed HTTP-status error with that code and message.
#[tokio::test]
#[should_panic(expected = "RED scaffold: commands::route::withdraw is not implemented")]
async fn a_gateway_disabled_answer_is_the_typed_status_error() {
    let plane = control_plane(
        409,
        r#"{"error":"gateway_disabled","message":"public ingress gateway is disabled","field":null}"#,
    );

    match withdraw(args("public-api", plane.config.clone())).await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 409);
            assert_eq!(body.error, "gateway_disabled");
            assert_eq!(body.message, "public ingress gateway is disabled");
        }
        other => panic!("{SCAFFOLD}: expected the typed disabled error, got {other:?}"),
    }
}

/// AC1.5. Given the control plane answers 400 `validation` naming the `id` field
/// When Ana runs `overdrive route withdraw "Not A Valid Route Id"`
/// Then the id reaches the control plane exactly as typed (the CLI does not
///      pre-validate it) and the error is the server's typed validation error,
///      never the client-side `InvalidSpec`.
#[tokio::test]
#[should_panic(expected = "RED scaffold: commands::route::withdraw is not implemented")]
async fn a_malformed_route_id_is_sent_as_typed_and_the_servers_validation_error_is_returned() {
    let plane =
        control_plane(400, r#"{"error":"validation","message":"invalid Route id","field":"id"}"#);

    match withdraw(args("Not A Valid Route Id", plane.config.clone())).await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 400);
            assert_eq!(body.error, "validation");
            assert_eq!(body.field.as_deref(), Some("id"));
        }
        Err(CliError::InvalidSpec { .. }) => {
            panic!("the client must not pre-validate the Route id (R-53)")
        }
        other => panic!("{SCAFFOLD}: expected the typed 400, got {other:?}"),
    }
    assert_eq!(
        *plane.received.lock().expect("the log locks"),
        vec!["Not A Valid Route Id".to_owned()],
        "the id reached the control plane as typed"
    );
}

/// AC1.6. Given the endpoint the trust triple names is unreachable
/// When Ana runs `overdrive route withdraw public-api`
/// Then the error is `CliError::Transport` naming that endpoint, rendered by
///      the same `cli_error` path as `deploy`.
#[tokio::test]
#[should_panic(expected = "RED scaffold: commands::route::withdraw is not implemented")]
async fn an_unreachable_endpoint_is_a_transport_error_naming_it_as_deploy_renders_it() {
    let plane = control_plane(200, r#"{"route_id":"public-api","outcome":"Withdrawn"}"#);
    let original = std::fs::read_to_string(&plane.config).expect("read the trust triple");
    let mut doc: toml::Value = toml::from_str(&original).expect("parse the trust triple");
    for context in doc
        .get_mut("contexts")
        .and_then(toml::Value::as_array_mut)
        .expect("contexts array")
        .iter_mut()
    {
        if let Some(table) = context.as_table_mut() {
            table.insert(
                "endpoint".to_owned(),
                toml::Value::String("https://127.0.0.1:1".to_owned()),
            );
        }
    }
    std::fs::write(&plane.config, toml::to_string(&doc).expect("reserialise"))
        .expect("write the config");

    match withdraw(args("public-api", plane.config.clone())).await {
        Err(error @ CliError::Transport { .. }) => {
            let CliError::Transport { endpoint, .. } = &error else { unreachable!() };
            assert!(endpoint.contains("127.0.0.1:1"), "the error names the endpoint: {endpoint}");
            let rendered = overdrive_cli::render::cli_error(&error);
            assert!(
                rendered.contains("127.0.0.1:1")
                    && rendered.contains("Verify the endpoint in `~/.overdrive/config`"),
                "the rendering is deploy's: {rendered}"
            );
        }
        other => panic!("{SCAFFOLD}: expected the transport error, got {other:?}"),
    }
    assert!(
        plane.received.lock().expect("the log locks").is_empty(),
        "the request never reached the scripted control plane"
    );
}
