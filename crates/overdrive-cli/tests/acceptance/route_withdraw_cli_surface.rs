//! The argv surface and operator text of `overdrive route withdraw <ID>`
//! (feature `refuse-delete-of-a-routed-service`, DDD-5, US-RDR-1). Default
//! lane, in-process, pure: `Cli::try_parse_from` and the render function.
//! Placement: host-pure. Contract shape: pure-function.
//!
//! The argv test is a guard that passes on the declarative clap scaffold. The
//! render tests are pending: their body runs on every run and fails on the
//! scaffold marker until the renderer exists.

use clap::Parser as _;
use overdrive_cli::cli::{Cli, Command, RouteCommand};
use overdrive_cli::commands::route::WithdrawRouteOutput;
use overdrive_cli::render::route_withdrawn;
use overdrive_core::public_ingress::RouteWithdrawOutcome;
use overdrive_testing::placement;
use url::Url;

placement!(host_pure);

/// The endpoint as the trust triple names it; `Url` renders it with the
/// trailing slash, as every sibling output does.
const ENDPOINT: &str = "https://127.0.0.1:7001";
const RENDERED_ENDPOINT: &str = "https://127.0.0.1:7001/";

fn output(outcome: RouteWithdrawOutcome) -> WithdrawRouteOutput {
    WithdrawRouteOutput {
        route_id: "public-api".to_owned(),
        outcome,
        endpoint: Url::parse(ENDPOINT).expect("a valid endpoint"),
    }
}

/// US-RDR-1 (AC1.1 argv): `overdrive route withdraw public-api` parses to the
/// withdraw verb carrying the id exactly as typed; the id is not validated by
/// the client (AC1.5), so a string the server would refuse still parses.
#[test]
fn route_withdraw_parses_the_id_as_typed_without_validating_it() {
    for typed in ["public-api", "Not A Valid Route Id"] {
        let cli = Cli::try_parse_from(["overdrive", "route", "withdraw", typed])
            .expect("`overdrive route withdraw <ID>` must parse");
        match cli.command {
            Command::Route(RouteCommand::Withdraw { id }) => assert_eq!(id, typed),
            other => panic!("expected the route withdraw verb, got {other:?}"),
        }
    }
}

/// US-RDR-1 (AC1.1): a withdrawn Route renders `Route '<id>' withdrawn.` then
/// `Endpoint: <endpoint>`, each newline-terminated, nothing else.
#[test]
#[should_panic(expected = "RED scaffold: render::route_withdrawn is not implemented")]
fn a_withdrawn_route_renders_the_withdrawn_line_then_the_endpoint() {
    assert_eq!(
        route_withdrawn(&output(RouteWithdrawOutcome::Withdrawn)),
        format!("Route 'public-api' withdrawn.\nEndpoint: {RENDERED_ENDPOINT}\n"),
    );
}

/// US-RDR-1 (AC1.2): a withdrawal that found no Route renders
/// `Route '<id>' was already withdrawn.` then the endpoint.
#[test]
#[should_panic(expected = "RED scaffold: render::route_withdrawn is not implemented")]
fn an_already_withdrawn_route_renders_the_replay_line_then_the_endpoint() {
    assert_eq!(
        route_withdrawn(&output(RouteWithdrawOutcome::Unchanged)),
        format!("Route 'public-api' was already withdrawn.\nEndpoint: {RENDERED_ENDPOINT}\n"),
    );
}
