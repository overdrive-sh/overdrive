//! `overdrive_cli::commands::cluster::status` and `overdrive_cli::commands::node::list`:
//! the CLI's own surface, its handlers against values a scripted control plane
//! sends (no server is started; `crates/overdrive-cli/CLAUDE.md`).
//!
//! Acceptance coverage:
//!   (a) `cluster::status` maps a scripted `/v1/cluster/info` body to a typed
//!       `ClusterStatusOutput` carrying `mode`, `region`, the reconciler registry
//!       and the typed broker counters. What a booted control plane reports is
//!       proven in `overdrive-control-plane`'s `cluster_status_booted_registry`.
//!   (b) `node::list` carries the no-nodes diagnostic in `empty_state_message`
//!       (it names `self-register`, not the stale `phase-1-first-workload`
//!       forward-pointer, #219). That a booted node reports one row is proven in
//!       `overdrive-control-plane`'s `node_health_writer_runs_at_boot`.
//!   (c) `cluster::status` with no server returns `CliError::Transport` whose
//!       Display names the endpoint so the operator can act on it.
//!
//! CONTRACT_SHAPE: pure-function (a scripted answer in, a typed result out; the
//! handlers change nothing). Universe: the typed handler result and the requests
//! the scripted plane recorded.

#![allow(
    clippy::doc_markdown,
    reason = "the required per-test CONTRACT_SHAPE declaration is a literal protocol marker"
)]

use std::path::Path;

use overdrive_cli::commands::cluster::StatusArgs;
use overdrive_cli::commands::node::{ListArgs, NodeListOutput};
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::{BrokerCountersBody, ClusterStatus, NodeList};
use overdrive_testing::placement;

use crate::scripted_control_plane::{Answer, ScriptedControlPlane, TrustCa};

placement!(host_pure);

/// Points the operator config at `new_endpoint`, an address nobody listens on.
fn point_config_at(config_path: &Path, new_endpoint: &str) {
    let original = std::fs::read_to_string(config_path).expect("read existing trust-triple config");
    let mut doc: toml::Value = toml::from_str(&original).expect("parse existing config toml");
    let contexts =
        doc.get_mut("contexts").and_then(|c| c.as_array_mut()).expect("contexts array present");
    for ctx in contexts.iter_mut() {
        if let Some(tbl) = ctx.as_table_mut() {
            tbl.insert("endpoint".to_owned(), toml::Value::String(new_endpoint.to_owned()));
        }
    }
    std::fs::write(config_path, toml::to_string(&doc).expect("reserialise config toml"))
        .expect("write rewritten config");
}

// -------------------------------------------------------------------
// (a) cluster::status renders the typed output of a scripted answer
// -------------------------------------------------------------------

/// Given the control plane answers `GET /v1/cluster/info` with mode `single`,
/// region `scripted-region-7`, two reconcilers and broker counters 3 / 2 / 5
/// When the operator reads the cluster status
/// Then every field of the typed output equals the scripted value, and exactly
///      one request, `GET /v1/cluster/info`, was issued.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn cluster_status_renders_typed_output_from_scripted_cluster_info() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let scripted = ClusterStatus {
        mode: "single".to_owned(),
        region: "scripted-region-7".to_owned(),
        reconcilers: vec!["noop-heartbeat".to_owned(), "scripted-reconciler".to_owned()],
        broker: BrokerCountersBody { queued: 3, cancelled: 2, dispatched: 5 },
    };
    plane.on(
        "GET",
        "/v1/cluster/info",
        Answer::Json {
            status: 200,
            body: serde_json::to_string(&scripted).expect("the status serialises"),
        },
    );

    let output =
        overdrive_cli::commands::cluster::status(StatusArgs { config_path: plane.config_path() })
            .await
            .expect("cluster::status");

    assert_eq!(output.mode, "single");
    assert_eq!(output.region, "scripted-region-7", "the region is the scripted one, not a default");
    assert_eq!(output.reconcilers, vec!["noop-heartbeat", "scripted-reconciler"]);
    assert_eq!(output.broker.queued, 3_u64);
    assert_eq!(output.broker.cancelled, 2_u64);
    assert_eq!(output.broker.dispatched, 5_u64);

    let requests = plane.requests();
    assert_eq!(requests.len(), 1, "exactly one request is issued; got {requests:?}");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/cluster/info");
}

// -------------------------------------------------------------------
// (b) node::list carries the no-nodes-diagnostic empty-state message
// -------------------------------------------------------------------

/// Given the control plane answers `GET /v1/nodes` with no rows
/// When the operator lists nodes
/// Then the empty-state message names `self-register` and not the stale
///      `phase-1-first-workload` forward-pointer (#219).
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn node_list_against_in_process_server_returns_boot_time_row_with_no_nodes_diagnostic_message()
 {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on(
        "GET",
        "/v1/nodes",
        Answer::Json {
            status: 200,
            body: serde_json::to_string(&NodeList::default()).expect("the list serialises"),
        },
    );

    let output: NodeListOutput =
        overdrive_cli::commands::node::list(ListArgs { config_path: plane.config_path() })
            .await
            .expect("node::list");

    assert!(
        output.empty_state_message.contains("self-register")
            && !output.empty_state_message.contains("phase-1-first-workload"),
        "empty-state message field must carry the no-nodes diagnostic and NOT the \
         stale `phase-1-first-workload` forward-pointer (#219); got: {}",
        output.empty_state_message,
    );
    assert_eq!(plane.requests().len(), 1, "exactly one request is issued");
}

// -------------------------------------------------------------------
// (c) cluster::status with no server returns CliError::Transport
// -------------------------------------------------------------------

/// Given the operator config names an endpoint nobody listens on
/// When the operator reads the cluster status
/// Then the error is `CliError::Transport` naming that endpoint.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test]
async fn cluster_status_with_no_server_returns_transport_error() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    point_config_at(&plane.config_path(), "https://127.0.0.1:1");

    let err =
        overdrive_cli::commands::cluster::status(StatusArgs { config_path: plane.config_path() })
            .await
            .expect_err("no server → cluster::status must fail");

    match &err {
        CliError::Transport { endpoint: ep, .. } => {
            assert!(
                ep.contains("127.0.0.1:1"),
                "Transport.endpoint must name the endpoint; got {ep}"
            );
        }
        other => panic!("expected CliError::Transport, got {other:?}"),
    }
}
