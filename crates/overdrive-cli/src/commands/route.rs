//! `overdrive route withdraw <id>` — the operator-facing public Route
//! namespace.
//!
//! The route id is sent as the operator typed it; the server owns validation.

use std::path::PathBuf;

use overdrive_core::public_ingress::RouteWithdrawOutcome;
use url::Url;

use crate::http_client::{ApiClient, CliError};

/// Arguments to [`withdraw`].
#[derive(Debug, Clone)]
pub struct WithdrawRouteArgs {
    /// The Route id as the operator typed it. Not validated by the client.
    pub id: String,
    /// Path to the trust triple; the only source of the endpoint.
    pub config_path: PathBuf,
}

/// Typed output of `overdrive route withdraw`.
#[derive(Debug, Clone)]
pub struct WithdrawRouteOutput {
    /// The canonical Route id the server echoed.
    pub route_id: String,
    /// `Withdrawn`, or `Unchanged` when no Route was declared.
    pub outcome: RouteWithdrawOutcome,
    /// The endpoint the request was issued to.
    pub endpoint: Url,
}

/// Withdraw the public Route `args.id` via `DELETE /v1/routes/{id}`.
///
/// # Errors
///
/// The [`CliError`] variants of the other commands: `ConfigLoad`,
/// `Transport`, `HttpStatus` (409 `gateway_disabled` or a different live
/// Route, 400 for a malformed id) and `BodyDecode`.
pub async fn withdraw(args: WithdrawRouteArgs) -> Result<WithdrawRouteOutput, CliError> {
    let client = ApiClient::from_config(&args.config_path)?;
    let endpoint = client.base_url().clone();
    let response = client.withdraw_route(&args.id).await?;
    Ok(WithdrawRouteOutput { route_id: response.route_id, outcome: response.outcome, endpoint })
}
