//! `overdrive tunnel <WORKLOAD> <PORT> [--alloc <ALLOC_ID>]` — the operator
//! TCP tunnel client (feature `operator-tcp-tunnel`, contract C1).
//!
//! Per `crates/overdrive-cli/CLAUDE.md` the handler is a plain `async fn`
//! that tests call directly with injected stdio.
// SCAFFOLD: true
#![allow(
    clippy::missing_const_for_fn,
    clippy::needless_pass_by_value,
    clippy::unused_async,
    clippy::doc_markdown
)]

use std::path::PathBuf;

use overdrive_control_plane::api::ErrorBody;
use overdrive_control_plane::tunnel::wire::TunnelEnd;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::net::ListenPort;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::http_client::CliError;

/// Arguments to [`tunnel`].
#[derive(Debug, Clone)]
pub struct TunnelArgs {
    /// The VM Service to tunnel into.
    pub workload: WorkloadId,
    /// A declared TCP listen port of the Service.
    pub port: ListenPort,
    /// Pins one instance; absent, the server picks the newest Running one.
    pub alloc: Option<AllocationId>,
    /// Path to the trust triple.
    pub config_path: PathBuf,
}

/// Why a tunnel session did not end `Completed`. `Display` is the stderr text
/// after the `overdrive tunnel: ` prefix.
#[derive(Debug, thiserror::Error)]
pub enum TunnelCliError {
    /// The server refused before 101; `body` is the typed `ErrorBody`.
    #[error("{}", body.message)]
    Refused {
        /// The HTTP status of the refusal.
        status: u16,
        /// The typed body.
        body: ErrorBody,
    },
    /// The session ended with a server-reported cause other than `Completed`.
    #[error("{}", ended_text(*cause))]
    Ended {
        /// The `END` cause.
        cause: TunnelEnd,
    },
    /// The connection ended with no `END` frame.
    #[error("lost the connection to overdrive serve")]
    ConnectionLost,
    /// The server sent a frame sequence the protocol forbids.
    #[error("protocol error: {detail}")]
    Protocol {
        /// What was wrong.
        detail: String,
    },
    /// Local stdin/stdout I/O failed.
    #[error("local I/O error: {source}")]
    LocalIo {
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
}

/// The stderr text of an `END` cause (the C1 table). `Completed` is never
/// displayed: it is the clean ending, so it never reaches `Display` through
/// `TunnelCliError::Ended`.
pub(crate) fn ended_text(cause: TunnelEnd) -> &'static str {
    match cause {
        TunnelEnd::GuestReset => "the guest reset the connection",
        TunnelEnd::AllocationEnded => {
            "the instance was stopped, replaced, or its guest network was paused by the node; connection closed"
        }
        TunnelEnd::ServeShutdown => {
            "overdrive serve is shutting down; the connection to serve was lost"
        }
        TunnelEnd::Completed => {
            unreachable!("END(Completed) is the clean ending and is never displayed")
        }
    }
}

/// Opens the tunnel and pumps `stdin` and `stdout` through it until the
/// session ends. `Ok(())` only when the session ended `END(Completed)`.
///
/// # Errors
///
/// [`CliError::Tunnel`] for a refusal, an abnormal ending or a protocol
/// violation; other [`CliError`] variants for plumbing failures.
pub async fn tunnel<R, W>(_args: TunnelArgs, _stdin: R, _stdout: W) -> Result<(), CliError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    panic!("RED scaffold: operator tunnel client is not implemented")
}
