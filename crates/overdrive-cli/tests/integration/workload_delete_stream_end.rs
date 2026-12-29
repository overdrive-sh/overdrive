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

use overdrive_cli::commands::workload::{DeleteArgs, DeleteStreamEnd, delete_streaming};
use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::DeleteEvent;
use overdrive_core::aggregate::lineage::TeardownStage;
use overdrive_testing::placement;

use crate::scripted_control_plane::{Answer, ScriptedControlPlane, TrustCa};

placement!(host_pure);

const ACCEPTED: &str =
    "{\"event\":\"accepted\",\"workload_id\":\"nightly-report\",\"volumes\":false}";
const PROGRESS: &str = "{\"event\":\"progress\",\"remaining\":[\"purging_service\"]}";
const DELETED: &str = "{\"event\":\"deleted\",\"workload_id\":\"nightly-report\"}";

/// What the server's body does after its lines.
#[derive(Clone, Copy)]
enum Ending {
    /// The body ends cleanly.
    Closes,
    /// The connection fails after the lines.
    Breaks,
}

/// A control plane whose delete stream sends `lines` and then `ending`.
async fn endpoint(lines: &[&str], ending: Ending) -> ScriptedControlPlane {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    let lines = lines.iter().map(|line| (*line).to_owned()).collect();
    let answer = match ending {
        Ending::Closes => Answer::Ndjson { lines },
        Ending::Breaks => Answer::NdjsonThenBreak { lines },
    };
    plane.on("DELETE", "/v1/workloads/:id", answer);
    plane
}

fn args(config_path: PathBuf) -> DeleteArgs {
    DeleteArgs { id: "nightly-report".to_owned(), volumes: false, config_path }
}

#[tokio::test]
async fn a_stream_that_closes_without_deleted_is_still_deleting_not_an_error() {
    let plane = endpoint(&[ACCEPTED, PROGRESS], Ending::Closes).await;
    let mut seen = Vec::new();
    let end = delete_streaming(args(plane.config_path()), |event| seen.push(event.clone()))
        .await
        .expect("a clean end of the stream is not an error");
    assert_eq!(end, DeleteStreamEnd::StillDeleting);
    assert_eq!(
        seen,
        vec![
            DeleteEvent::Accepted { workload_id: "nightly-report".to_owned(), volumes: false },
            DeleteEvent::Progress { remaining: vec![TeardownStage::PurgingService] },
        ]
    );
}

#[tokio::test]
async fn a_stream_that_delivers_deleted_ends_deleted() {
    let plane = endpoint(&[ACCEPTED, PROGRESS, DELETED], Ending::Closes).await;
    let mut seen = 0_usize;
    let end = delete_streaming(args(plane.config_path()), |_| seen += 1)
        .await
        .expect("the delete completes");
    assert_eq!(end, DeleteStreamEnd::Deleted);
    assert_eq!(seen, 3);
}

#[tokio::test]
async fn a_connection_that_fails_mid_stream_stays_a_transport_error() {
    let plane = endpoint(&[ACCEPTED], Ending::Breaks).await;
    let mut seen = Vec::new();
    let outcome =
        delete_streaming(args(plane.config_path()), |event| seen.push(event.clone())).await;
    assert!(
        matches!(outcome, Err(CliError::Transport { .. })),
        "a broken stream is an error, not still-deleting; got {outcome:?}"
    );
    assert_eq!(
        seen,
        vec![DeleteEvent::Accepted { workload_id: "nightly-report".to_owned(), volumes: false }],
        "the line sent before the break reached the CLI before the transport error",
    );
}
