//! How `overdrive workload delete` ends its stream (feature `workload-deletion`,
//! DD-9 "The delete stream ends where the server ends it"): a clean end of the
//! stream without the terminal `deleted` event is the delete still running on
//! the control plane (`StillDeleting`, exit 0), the terminal event is
//! `Deleted`, and a failure of the connection in the middle of the stream stays
//! an error.
//!
//! A TLS server answers `DELETE /v1/workloads/:id` with an NDJSON body the test
//! scripts. The client function is called directly; the CLI never spawns a
//! subprocess here (`crates/overdrive-cli/CLAUDE.md`).
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the typed end of the stream, the
//! events the caller saw, and the error variant of a broken stream.

#![allow(clippy::expect_used, clippy::unwrap_used)]
#![allow(clippy::doc_markdown)]

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Response, header};
use axum::routing::delete;
use bytes::Bytes;
use futures::StreamExt as _;
use overdrive_cli::commands::workload::{DeleteArgs, DeleteStreamEnd, delete_streaming};
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::DeleteEvent;
use overdrive_control_plane::tls_bootstrap::{
    load_server_tls_config, mint_ephemeral_ca, write_trust_triple,
};
use overdrive_core::aggregate::lineage::TeardownStage;
use overdrive_testing::placement;
use tempfile::TempDir;

placement!(host_pure);

const ACCEPTED: &[u8] =
    b"{\"event\":\"accepted\",\"workload_id\":\"nightly-report\",\"volumes\":false,\"routes\":[]}\n";
const PROGRESS: &[u8] = b"{\"event\":\"progress\",\"remaining\":[\"purging_service\"]}\n";
const DELETED: &[u8] = b"{\"event\":\"deleted\",\"workload_id\":\"nightly-report\"}\n";

/// What the server's body does after its lines.
#[derive(Clone, Copy)]
enum Ending {
    /// The body ends cleanly.
    Closes,
    /// The connection fails after the lines.
    Breaks,
}

/// A control plane whose delete stream sends `lines` and then `ending`.
fn endpoint(lines: &'static [&'static [u8]], ending: Ending) -> (PathBuf, TempDir) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let material = mint_ephemeral_ca().expect("an ephemeral CA");
    let server_config = load_server_tls_config(&material).expect("the server TLS config");
    let app = Router::new().route(
        "/v1/workloads/:id",
        delete(move || async move {
            let sent = futures::stream::iter(
                lines.iter().map(|line| Ok::<_, std::io::Error>(Bytes::from_static(line))),
            );
            let body = match ending {
                Ending::Closes => Body::from_stream(sent),
                Ending::Breaks => Body::from_stream(sent.chain(futures::stream::once(async {
                    Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset"))
                }))),
            };
            Response::builder()
                .header(header::CONTENT_TYPE, "application/x-ndjson")
                .body(body)
                .expect("a response")
        }),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("non-blocking");
    let port = listener.local_addr().expect("addr").port();
    let rustls = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(server_config));
    tokio::spawn(async move {
        let _ = axum_server::from_tcp_rustls(listener, rustls).serve(app.into_make_service()).await;
    });
    let config_dir = TempDir::new().expect("tempdir");
    write_trust_triple(config_dir.path(), &format!("https://127.0.0.1:{port}"), &material)
        .expect("trust triple");
    (config_dir.path().join(".overdrive").join("config"), config_dir)
}

fn args(config_path: PathBuf) -> DeleteArgs {
    DeleteArgs { id: "nightly-report".to_owned(), volumes: false, config_path }
}

#[tokio::test]
async fn a_stream_that_closes_without_deleted_is_still_deleting_not_an_error() {
    let (config, _dir) = endpoint(&[ACCEPTED, PROGRESS], Ending::Closes);
    let mut seen = Vec::new();
    let end = delete_streaming(args(config), |event| seen.push(event.clone()))
        .await
        .expect("a clean end of the stream is not an error");
    assert_eq!(end, DeleteStreamEnd::StillDeleting);
    assert_eq!(
        seen,
        vec![
            DeleteEvent::Accepted {
                workload_id: "nightly-report".to_owned(),
                volumes: false,
                routes: Vec::new(),
            },
            DeleteEvent::Progress { remaining: vec![TeardownStage::PurgingService] },
        ]
    );
}

#[tokio::test]
async fn a_stream_that_delivers_deleted_ends_deleted() {
    let (config, _dir) = endpoint(&[ACCEPTED, PROGRESS, DELETED], Ending::Closes);
    let mut seen = 0_usize;
    let end = delete_streaming(args(config), |_| seen += 1).await.expect("the delete completes");
    assert_eq!(end, DeleteStreamEnd::Deleted);
    assert_eq!(seen, 3);
}

#[tokio::test]
async fn a_connection_that_fails_mid_stream_stays_a_transport_error() {
    let (config, _dir) = endpoint(&[ACCEPTED], Ending::Breaks);
    let outcome = delete_streaming(args(config), |_| {}).await;
    assert!(
        matches!(outcome, Err(CliError::Transport { .. })),
        "a broken stream is an error, not still-deleting; got {outcome:?}"
    );
}
