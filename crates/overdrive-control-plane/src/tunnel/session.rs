//! One tunnel session after the `101` (C3 rules 1 to 6, C5, C6).
//!
//! The session is one task owning the permit, the guest stream and the
//! upgraded connection. It runs three roles over the split halves:
//!
//! - the **upstream pump** reads the operator's frames and relays them to the
//!   guest's write half;
//! - the **downstream pump** reads the guest's read half and writes `DATA` and
//!   `HALF_CLOSE` frames to the operator;
//! - the **conductor** observes the first terminal event of either pump or of
//!   the supervisor's cancel, and owns the one terminal `END` frame.
//!
//! The two pumps are independent futures the conductor polls together, so a
//! pump blocked on its direction (a guest that never reads, an operator that
//! stopped reading) never delays the other (DD-4). Cancellation is
//! cooperative: the conductor asks the downstream pump to stop between frames
//! and never drops it mid-frame when it still has to write `END` after it.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use hyper::upgrade::OnUpgrade;
use overdrive_core::guest_transport::dial::{
    GuestReadHalf, GuestStream, GuestStreamEnd, GuestWriteHalf,
};
use overdrive_core::traits::clock::Clock;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::supervisor::SessionPermit;
use super::upgraded::UpgradedIo;
use super::wire::{FrameDecoder, TunnelEnd, TunnelFrame, encode_frame};

/// The one deadline that covers a terminal event's flush of every `DATA`
/// frame still being written and the `END` write together (C3 rule 5), on the
/// injected clock.
pub const TUNNEL_END_WRITE_DEADLINE: Duration = Duration::from_secs(1);

/// Bytes read from either side per pass; below the `DATA` bound so one read is
/// one frame.
const CHUNK: usize = 32 * 1024;

/// Everything a session owns from the moment the `101` is dispatched.
pub struct Session {
    /// Resolves with the upgraded connection once hyper has switched protocols.
    pub(crate) upgrade: OnUpgrade,
    /// The paired guest connection.
    pub(crate) stream: GuestStream,
    /// The session is live until this drops.
    pub(crate) permit: SessionPermit,
    /// The supervisor's cancel.
    pub(crate) cancel: CancellationToken,
    /// The clock the terminal deadline is measured on.
    pub(crate) clock: Arc<dyn Clock>,
}

/// Runs `session` to its end on its own task. The permit is released last,
/// after the terminal flush or deadline and after both guest halves dropped.
pub fn spawn(session: Session) {
    drop(tokio::spawn(run(session)));
}

async fn run(session: Session) {
    let Session { upgrade, stream, permit, cancel, clock } = session;
    // Between the `101` and the upgrade resolving there is no connection to
    // write an `END` to: a cancel or an upgrade error just drops everything.
    let upgraded = tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        upgraded = upgrade => upgraded.ok(),
    };
    match upgraded {
        Some(upgraded) => conduct(UpgradedIo::new(upgraded), stream, &cancel, clock.as_ref()).await,
        None => drop(stream),
    }
    drop(permit);
}

/// Why the upstream pump stopped.
enum UpstreamEnd {
    /// The operator's connection ended before its `HALF_CLOSE`, failed, or
    /// broke the protocol: no `END`.
    ClientGone,
    /// The operator's connection reached EOF after its `HALF_CLOSE`: only the
    /// operator-to-guest direction is over; the guest may still be replying.
    OperatorDirectionDone,
    /// The guest connection ended while the pump relayed to it.
    GuestEnded(TunnelEnd),
}

/// Why the downstream pump stopped; every variant but `ClientGone` hands the
/// operator-facing writer back so the conductor can write `END` on it.
enum DownstreamEnd<W> {
    /// The operator's connection no longer accepts writes: no `END`.
    ClientGone,
    /// The guest's direction ended cleanly; `HALF_CLOSE` was written.
    GuestHalfClosed(W),
    /// The guest connection failed or the owner ended it.
    GuestEnded(TunnelEnd, W),
    /// The conductor asked the pump to stop between frames.
    Stopped(W),
}

async fn conduct<Io>(io: Io, stream: GuestStream, cancel: &CancellationToken, clock: &dyn Clock)
where
    Io: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (client_read, client_write) = tokio::io::split(io);
    let (guest_read, guest_write) = stream.into_split();
    let (client_half_closed_tx, mut client_half_closed_rx) = oneshot::channel();
    let drain = CancellationToken::new();
    let upstream = pump_upstream(client_read, guest_write, client_half_closed_tx);
    let downstream = pump_downstream(guest_read, client_write, &drain);
    tokio::pin!(upstream, downstream);

    let mut client_half_closed = false;
    let mut guest_half_closed = false;
    let mut upstream_done = false;
    // A guest-side failure seen by the upstream pump leaves the downstream
    // pump to read the guest to its own end, so the reply bytes already queued
    // are flushed before `END` (C3 rules 4, 5).
    let mut downstream_runs_to_its_end = false;
    let mut writer = None;
    let end = loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break TunnelEnd::ServeShutdown,
            Ok(()) = &mut client_half_closed_rx, if !client_half_closed => {
                client_half_closed = true;
                if guest_half_closed {
                    break TunnelEnd::Completed;
                }
            }
            ended = &mut upstream, if !upstream_done => match ended {
                UpstreamEnd::ClientGone => return,
                UpstreamEnd::OperatorDirectionDone => upstream_done = true,
                UpstreamEnd::GuestEnded(end) => {
                    downstream_runs_to_its_end = true;
                    break end;
                }
            },
            ended = &mut downstream, if writer.is_none() => match ended {
                DownstreamEnd::ClientGone => return,
                DownstreamEnd::GuestHalfClosed(half) => {
                    guest_half_closed = true;
                    writer = Some(half);
                    if client_half_closed {
                        break TunnelEnd::Completed;
                    }
                }
                DownstreamEnd::GuestEnded(end, half) => {
                    writer = Some(half);
                    break end;
                }
                DownstreamEnd::Stopped(_) => {
                    unreachable!("the downstream pump is only drained after the terminal event")
                }
            },
        }
    };

    if !downstream_runs_to_its_end {
        drain.cancel();
    }
    let deadline = clock.sleep(TUNNEL_END_WRITE_DEADLINE);
    tokio::pin!(deadline);
    tokio::select! {
        biased;
        () = &mut deadline => {}
        () = write_end(end, writer, downstream.as_mut()) => {}
    }
}

/// Writes the terminal `END` after every frame the downstream pump had begun:
/// the pump finishes its in-flight frame, hands the writer back, and `END` is
/// the last frame. A failed write drops the connection with no `END`.
async fn write_end<W, F>(end: TunnelEnd, writer: Option<W>, downstream: Pin<&mut F>)
where
    W: AsyncWrite + Unpin,
    F: Future<Output = DownstreamEnd<W>>,
{
    let mut writer = match writer {
        Some(writer) => writer,
        None => match downstream.await {
            DownstreamEnd::Stopped(writer)
            | DownstreamEnd::GuestHalfClosed(writer)
            | DownstreamEnd::GuestEnded(_, writer) => writer,
            DownstreamEnd::ClientGone => return,
        },
    };
    let mut frame = Vec::with_capacity(2);
    if encode_frame(&TunnelFrame::End(end), &mut frame).is_err() {
        unreachable!("an END frame always encodes");
    }
    if writer.write_all(&frame).await.is_err() || writer.flush().await.is_err() {
        return;
    }
    // The `END` is out; closing the connection politely is best effort.
    if let Err(error) = writer.shutdown().await {
        tracing::debug!(name: "tunnel.session.close_failed", error = %error);
    }
}

async fn pump_upstream<R>(
    mut client: R,
    mut guest: GuestWriteHalf,
    client_half_closed: oneshot::Sender<()>,
) -> UpstreamEnd
where
    R: AsyncRead + Unpin,
{
    let mut decoder = FrameDecoder::new();
    let mut buf = vec![0_u8; CHUNK];
    // `Some` while the operator's direction is still open.
    let mut open = Some(client_half_closed);
    loop {
        let read = match client.read(&mut buf).await {
            Ok(read) if read > 0 => read,
            Ok(_) if open.is_none() => return UpstreamEnd::OperatorDirectionDone,
            Ok(_) | Err(_) => return UpstreamEnd::ClientGone,
        };
        decoder.push(buf.get(..read).unwrap_or_default());
        loop {
            let frame = match decoder.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(_) => return UpstreamEnd::ClientGone,
            };
            match frame {
                TunnelFrame::Data(bytes) => {
                    if open.is_none() {
                        return UpstreamEnd::ClientGone;
                    }
                    if let Err(error) = write_all(&mut guest, &bytes).await {
                        return UpstreamEnd::GuestEnded(end_of(&error));
                    }
                }
                TunnelFrame::HalfClose => {
                    let Some(signal) = open.take() else { return UpstreamEnd::ClientGone };
                    if let Err(error) = guest.shutdown_write().await {
                        return UpstreamEnd::GuestEnded(end_of(&error));
                    }
                    if signal.send(()).is_err() {
                        // The conductor has left its loop; nothing awaits the signal.
                        return UpstreamEnd::ClientGone;
                    }
                }
                TunnelFrame::End(_) => return UpstreamEnd::ClientGone,
            }
        }
    }
}

async fn pump_downstream<W>(
    mut guest: GuestReadHalf,
    mut client: W,
    drain: &CancellationToken,
) -> DownstreamEnd<W>
where
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0_u8; CHUNK];
    let mut frame = Vec::with_capacity(CHUNK + 8);
    loop {
        let read = tokio::select! {
            biased;
            () = drain.cancelled() => return DownstreamEnd::Stopped(client),
            read = guest.read(&mut buf) => read,
        };
        match read {
            Err(error) => return DownstreamEnd::GuestEnded(end_of(&error), client),
            Ok(0) => {
                return match guest.end() {
                    Some(GuestStreamEnd::HalfClose) => {
                        match write_frame(&mut client, &TunnelFrame::HalfClose, &mut frame).await {
                            Ok(()) => DownstreamEnd::GuestHalfClosed(client),
                            Err(_) => DownstreamEnd::ClientGone,
                        }
                    }
                    Some(GuestStreamEnd::Abort) | None => {
                        DownstreamEnd::GuestEnded(TunnelEnd::GuestReset, client)
                    }
                };
            }
            Ok(read) => {
                let payload = Bytes::copy_from_slice(buf.get(..read).unwrap_or_default());
                if write_frame(&mut client, &TunnelFrame::Data(payload), &mut frame).await.is_err()
                {
                    return DownstreamEnd::ClientGone;
                }
            }
        }
    }
}

/// Encodes `frame` into the scratch buffer and writes and flushes it.
async fn write_frame<W>(
    client: &mut W,
    frame: &TunnelFrame,
    scratch: &mut Vec<u8>,
) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    scratch.clear();
    if encode_frame(frame, scratch).is_err() {
        unreachable!("a read is at most CHUNK bytes, within the DATA bound, and non-empty");
    }
    client.write_all(scratch).await?;
    client.flush().await
}

/// Writes every byte of `bytes` to the guest.
async fn write_all(guest: &mut GuestWriteHalf, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        let written = guest.write(bytes).await?;
        if written == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = bytes.get(written..).unwrap_or_default();
    }
    Ok(())
}

/// The terminal cause of a failed guest read or write: the owner ending the
/// stream is `AllocationEnded`; any other failure is the guest's reset.
fn end_of(error: &io::Error) -> TunnelEnd {
    if error.kind() == io::ErrorKind::ConnectionAborted {
        TunnelEnd::AllocationEnded
    } else {
        TunnelEnd::GuestReset
    }
}
