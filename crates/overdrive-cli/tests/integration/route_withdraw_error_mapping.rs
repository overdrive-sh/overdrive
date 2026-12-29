//! How `overdrive route withdraw <ID>` maps what the control plane answers
//! (feature `refuse-delete-of-a-routed-service`, US-RDR-1, AC1.1 to AC1.3,
//! AC1.5, AC1.6): the CLI's own surface, its handler against values a scripted
//! control plane sends. What the control plane decides (a withdrawn Route
//! stops serving, a different live Route id is refused, a disabled gateway
//! answers `gateway_disabled`) is system behaviour and is proven through the public API in
//! `tests/conformance/tests/route_withdrawal.rs`.
//!
//! A scripted control plane answers `DELETE /v1/routes/:id` with the status and
//! body the test scripts and records the path it received. The handler is called
//! directly; no subprocess is spawned (`crates/overdrive-cli/CLAUDE.md`).
//!
//! CONTRACT_SHAPE: pure-function (a scripted answer in, a typed result out;
//! the handler changes nothing). Universe: the typed handler result, the
//! rendered text, and the id the scripted server received.

#![allow(clippy::expect_used, clippy::unwrap_used)]
#![allow(clippy::doc_markdown)]

use std::path::PathBuf;

use overdrive_cli::commands::route::{WithdrawRouteArgs, withdraw};
use overdrive_cli::http_client::CliError;
use overdrive_core::public_ingress::RouteWithdrawOutcome;
use overdrive_testing::placement;

use crate::scripted_control_plane::{Answer, ScriptedControlPlane, TrustCa};

placement!(host_pure);

/// A scripted control plane that answers every `DELETE /v1/routes/:id` with `status` and `body`.
async fn control_plane(status: u16, body: &str) -> ScriptedControlPlane {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("DELETE", "/v1/routes/:id", Answer::Json { status, body: body.to_owned() });
    plane
}

/// The request paths the plane served, in order.
fn served_paths(plane: &ScriptedControlPlane) -> Vec<String> {
    plane.requests().into_iter().map(|request| request.path).collect()
}

fn args(id: &str, config_path: PathBuf) -> WithdrawRouteArgs {
    WithdrawRouteArgs { id: id.to_owned(), config_path }
}

/// AC1.1. Given the control plane answers that the Route was withdrawn
/// When Ana runs `overdrive route withdraw public-api`
/// Then the typed output is `Withdrawn` for `public-api`, issued to the
///      endpoint the trust triple names, and the id on the wire is `public-api`.
#[tokio::test]
async fn a_withdrawn_answer_is_a_withdrawn_output_for_the_typed_id() {
    let plane = control_plane(200, r#"{"route_id":"public-api","outcome":"Withdrawn"}"#).await;

    let out = withdraw(args("public-api", plane.config_path()))
        .await
        .unwrap_or_else(|error| panic!("withdraw failed: {error:?}"));

    assert_eq!(out.route_id, "public-api");
    assert_eq!(out.outcome, RouteWithdrawOutcome::Withdrawn);
    assert_eq!(served_paths(&plane), vec!["/v1/routes/public-api".to_owned()]);
}

/// AC1.2. Given the control plane answers that no Route was declared
/// When Ana runs `overdrive route withdraw public-api`
/// Then the call succeeds with the `Unchanged` output.
#[tokio::test]
async fn an_unchanged_answer_is_an_unchanged_output_not_an_error() {
    let plane = control_plane(200, r#"{"route_id":"public-api","outcome":"Unchanged"}"#).await;

    let out = withdraw(args("public-api", plane.config_path()))
        .await
        .unwrap_or_else(|error| panic!("withdraw failed: {error:?}"));

    assert_eq!(out.outcome, RouteWithdrawOutcome::Unchanged);
}

/// AC1.3. Given the control plane refuses with 409 `conflict` naming two Route ids
/// When Ana runs `overdrive route withdraw docs-site`
/// Then the error is the typed HTTP-status error carrying the server's body.
#[tokio::test]
async fn a_conflict_answer_is_the_typed_status_error_with_the_servers_body() {
    let plane = control_plane(
        409,
        r#"{"error":"conflict","message":"Route 'docs-site' is not the declared Route 'public-api'","field":null}"#,
    )
    .await;

    match withdraw(args("docs-site", plane.config_path())).await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 409);
            assert_eq!(body.error, "conflict");
            assert!(
                body.message.contains("docs-site") && body.message.contains("public-api"),
                "the message names both Route ids: {}",
                body.message
            );
        }
        other => panic!("expected the typed 409, got {other:?}"),
    }
}

/// AC1.5. Given the control plane answers 400 `validation` naming the `id` field
/// When Ana runs `overdrive route withdraw "Not A Valid Route Id"`
/// Then the id reaches the control plane exactly as typed (the CLI does not
///      pre-validate it) and the error is the server's typed validation error,
///      never the client-side `InvalidSpec`.
#[tokio::test]
async fn a_malformed_route_id_is_sent_as_typed_and_the_servers_validation_error_is_returned() {
    let plane =
        control_plane(400, r#"{"error":"validation","message":"invalid Route id","field":"id"}"#)
            .await;

    match withdraw(args("Not A Valid Route Id", plane.config_path())).await {
        Err(CliError::HttpStatus { status, body }) => {
            assert_eq!(status, 400);
            assert_eq!(body.error, "validation");
            assert_eq!(body.field.as_deref(), Some("id"));
        }
        Err(CliError::InvalidSpec { .. }) => {
            panic!("the client must not pre-validate the Route id (R-53)")
        }
        other => panic!("expected the typed 400, got {other:?}"),
    }
    assert_eq!(
        served_paths(&plane),
        vec!["/v1/routes/Not%20A%20Valid%20Route%20Id".to_owned()],
        "the id reached the control plane as typed (percent-encoded on the wire)"
    );
}

/// AC1.6. Given the endpoint the trust triple names is unreachable
/// When Ana runs `overdrive route withdraw public-api`
/// Then the error is `CliError::Transport` naming that endpoint, rendered by
///      the same `cli_error` path as `deploy`.
#[tokio::test]
async fn an_unreachable_endpoint_is_a_transport_error_naming_it_as_deploy_renders_it() {
    let plane = control_plane(200, r#"{"route_id":"public-api","outcome":"Withdrawn"}"#).await;
    let config = plane.config_path();
    let original = std::fs::read_to_string(&config).expect("read the trust triple");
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
    std::fs::write(&config, toml::to_string(&doc).expect("reserialise")).expect("write the config");

    match withdraw(args("public-api", plane.config_path())).await {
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
        other => panic!("expected the transport error, got {other:?}"),
    }
    assert!(plane.requests().is_empty(), "the request never reached the scripted control plane");
}
