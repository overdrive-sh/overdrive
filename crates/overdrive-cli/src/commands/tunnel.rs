//! `overdrive tunnel <WORKLOAD> <PORT> [--alloc <ALLOC_ID>]` — the operator
//! TCP tunnel client (feature `operator-tcp-tunnel`, contract C1).
//!
//! Per `crates/overdrive-cli/CLAUDE.md` the handler is a plain `async fn`
//! that tests call directly with injected stdio.

use std::io;
use std::path::PathBuf;

use bytes::Bytes;
use overdrive_control_plane::api::ErrorBody;
use overdrive_control_plane::tunnel::wire::{
    FrameDecoder, TUNNEL_MAX_DATA, TunnelEnd, TunnelFrame, encode_frame,
};
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::net::ListenPort;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use crate::http_client::{ApiClient, CliError};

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
/// The two directions are independent: stdin to connection never waits on
/// connection to stdout, and the reverse. End of stdin sends `HALF_CLOSE` and
/// does not end the session; the session ends on `END`, on a lost connection,
/// or on a local I/O error.
///
/// # Errors
///
/// [`CliError::Tunnel`] for a refusal, an abnormal ending or a protocol
/// violation; other [`CliError`] variants for plumbing failures.
pub async fn tunnel<R, W>(args: TunnelArgs, stdin: R, stdout: W) -> Result<(), CliError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let client = ApiClient::from_config(&args.config_path)?;
    let stream = match client.open_tunnel(&args.workload, args.port, args.alloc.as_ref()).await {
        Ok(stream) => stream,
        Err(CliError::HttpStatus { status, body }) => {
            return Err(TunnelCliError::Refused { status, body }.into());
        }
        Err(other) => return Err(other),
    };
    let (from_connection, to_connection) = tokio::io::split(stream);
    let mut upstream = tokio::spawn(pump_stdin_to_connection(stdin, to_connection));
    let downstream = pump_connection_to_stdout(from_connection, stdout);
    tokio::pin!(downstream);

    let mut upstream_running = true;
    let outcome = loop {
        tokio::select! {
            ended = &mut downstream => break ended,
            finished = &mut upstream, if upstream_running => {
                upstream_running = false;
                match finished {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => break Err(error),
                    Err(joined) => break Err(TunnelCliError::LocalIo {
                        source: io::Error::other(joined),
                    }),
                }
            }
        }
    };
    // Dropping the handle detaches the stdin pump; it may be parked in a stdin
    // read that cannot be interrupted, and process exit ends it.
    drop(upstream);
    outcome.map_err(CliError::from)
}

/// stdin to the connection: `DATA` frames, then one `HALF_CLOSE` at end of
/// input. A failed write to the connection ends this direction quietly: the
/// connection's own ending (`END` or loss) is what the session reports.
async fn pump_stdin_to_connection<R, C>(
    mut stdin: R,
    mut connection: C,
) -> Result<(), TunnelCliError>
where
    R: AsyncRead + Unpin,
    C: AsyncWrite + Unpin,
{
    let mut chunk = vec![0_u8; TUNNEL_MAX_DATA];
    let mut encoded = Vec::with_capacity(TUNNEL_MAX_DATA + 8);
    loop {
        let read =
            stdin.read(&mut chunk).await.map_err(|source| TunnelCliError::LocalIo { source })?;
        encoded.clear();
        let frame = if read == 0 {
            TunnelFrame::HalfClose
        } else {
            TunnelFrame::Data(Bytes::copy_from_slice(&chunk[..read]))
        };
        encode_frame(&frame, &mut encoded).unwrap_or_else(|_| {
            unreachable!("a non-empty read of at most TUNNEL_MAX_DATA bytes is an in-bound frame")
        });
        if connection.write_all(&encoded).await.is_err() || connection.flush().await.is_err() {
            return Ok(());
        }
        if read == 0 {
            return Ok(());
        }
    }
}

/// The connection to stdout: `DATA` payloads are written verbatim, and the
/// session's outcome is decided by its `END` frame. A connection that ends
/// with no `END` is lost. Stdout is flushed and closed whatever the outcome.
async fn pump_connection_to_stdout<C, W>(
    mut connection: C,
    mut stdout: W,
) -> Result<(), TunnelCliError>
where
    C: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let outcome = relay_frames(&mut connection, &mut stdout).await;
    let closed = async {
        stdout.flush().await?;
        stdout.shutdown().await
    }
    .await;
    outcome?;
    closed.map_err(|source| TunnelCliError::LocalIo { source })
}

/// Reads frames until `END`, writing `DATA` payloads to `stdout`.
async fn relay_frames<C, W>(connection: &mut C, stdout: &mut W) -> Result<(), TunnelCliError>
where
    C: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut decoder = FrameDecoder::new();
    let mut chunk = vec![0_u8; TUNNEL_MAX_DATA];
    let mut peer_half_closed = false;
    loop {
        // A read error and a clean EOF with no `END` are both a lost connection.
        let read = match connection.read(&mut chunk).await {
            Ok(0) | Err(_) => return Err(TunnelCliError::ConnectionLost),
            Ok(read) => read,
        };
        decoder.push(&chunk[..read]);
        while let Some(frame) = decoder
            .next_frame()
            .map_err(|error| TunnelCliError::Protocol { detail: error.to_string() })?
        {
            match frame {
                TunnelFrame::Data(payload) => {
                    if peer_half_closed {
                        return Err(TunnelCliError::Protocol {
                            detail: "data after the server's half-close".to_owned(),
                        });
                    }
                    stdout
                        .write_all(&payload)
                        .await
                        .map_err(|source| TunnelCliError::LocalIo { source })?;
                }
                TunnelFrame::HalfClose => peer_half_closed = true,
                TunnelFrame::End(TunnelEnd::Completed) => return Ok(()),
                TunnelFrame::End(cause) => return Err(TunnelCliError::Ended { cause }),
            }
        }
        stdout.flush().await.map_err(|source| TunnelCliError::LocalIo { source })?;
    }
}
