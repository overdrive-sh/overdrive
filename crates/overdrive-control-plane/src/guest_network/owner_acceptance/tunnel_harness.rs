//! Test support for the operator tunnel: the real `GET /v1/workloads/{id}/tunnel`
//! route served over an in-memory HTTP/1.1 connection, and an operator-side wire
//! client that speaks the pub `tunnel::wire` codec (feature
//! `operator-tcp-tunnel`, C2, C3, C7).
//!
//! The connection is real HTTP/1.1 with the `Upgrade: overdrive-tunnel/1`
//! handshake against the production handler composed by the caller; only the
//! transport is an in-memory duplex pipe (no socket), so the default lane
//! keeps its no-real-I/O envelope. The client plays the operator: it is the
//! environment of the owner under test, not the owner.
//!
//! Environment seams written here (test code, never production):
//!
//! - [`Stall`]: the operator stops reading, so the server's writes to the
//!   connection never complete (the pipe of a stalled TCP peer is full).
//! - [`GatedDial`]: a `GuestAllocationDial` that holds a dial at the port
//!   boundary until the test opens its [`Gate`], then delegates to the real
//!   dial. It lets a test change the world between the handler's admission
//!   and its dial, the window a production request crosses in one poll.

use std::pin::Pin;
use std::sync::Arc;
#[cfg(feature = "integration-tests")]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Waker};

use bytes::Bytes;
#[cfg(feature = "integration-tests")]
use overdrive_core::guest_transport::dial::{
    AllocationLeaseWatch, GuestAllocationDial, GuestDialError, GuestStream,
};
#[cfg(feature = "integration-tests")]
use overdrive_core::id::AllocationId;
#[cfg(feature = "integration-tests")]
use overdrive_core::net::ListenPort;
use parking_lot::Mutex;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
#[cfg(feature = "integration-tests")]
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::AppState;
use crate::api::ErrorBody;
use crate::handlers::tunnel_workload;
use crate::tunnel::wire::{FrameDecoder, TunnelFrame, encode_frame};

/// The operator's connection no longer accepts the server's writes.
#[derive(Debug, Default)]
pub(crate) struct Stall {
    stalled: AtomicBool,
    waker: Mutex<Option<Waker>>,
    /// The first bytes the server tried to write while the stall held (the
    /// response head of a client that stopped reading): what the server sent
    /// that the client has not yet been able to read.
    held: Mutex<Vec<u8>>,
    /// One write may pass the stall (the held response head), after which
    /// the stall applies again with no window for a later write.
    pass_one: AtomicBool,
}

impl Stall {
    /// Keeps the first bytes the server tried to write under the stall.
    fn hold_head(&self, buf: &[u8]) {
        let mut held = self.held.lock();
        if held.is_empty() {
            held.extend_from_slice(&buf[..buf.len().min(64)]);
        }
    }

    /// Lets exactly the next write through the stall and keeps the stall
    /// otherwise: the held response head reaches a stalled client, and
    /// nothing the server writes after it does.
    #[cfg(feature = "integration-tests")]
    fn pass_one_write(&self) {
        self.pass_one.store(true, Ordering::SeqCst);
        let waker = self.waker.lock().take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Starts or ends the stall.
    #[cfg(feature = "integration-tests")]
    pub(crate) fn set(&self, on: bool) {
        self.stalled.store(on, Ordering::SeqCst);
        if !on {
            let waker = self.waker.lock().take();
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }
}

/// The server end of the duplex pipe, with writes held while stalled.
struct Stallable {
    inner: DuplexStream,
    stall: Arc<Stall>,
}

impl AsyncRead for Stallable {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for Stallable {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if self.stall.stalled.load(Ordering::SeqCst)
            && !self.stall.pass_one.swap(false, Ordering::SeqCst)
        {
            *self.stall.waker.lock() = Some(cx.waker().clone());
            if self.stall.stalled.load(Ordering::SeqCst) {
                self.stall.hold_head(buf);
                return Poll::Pending;
            }
        }
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Serves `state`'s tunnel route on one in-memory HTTP/1.1 connection (with
/// upgrades); the client end, the stall handle and the connection task.
fn serve_connection(state: AppState) -> (DuplexStream, Arc<Stall>, JoinHandle<()>) {
    let (client, server) = tokio::io::duplex(1 << 20);
    let stall = Arc::new(Stall::default());
    let io = hyper_util::rt::TokioIo::new(Stallable { inner: server, stall: Arc::clone(&stall) });
    let router = axum::Router::new()
        .route("/v1/workloads/:id/tunnel", axum::routing::get(tunnel_workload))
        .with_state(state);
    let service = hyper_util::service::TowerToHyperService::new(router);
    let task = tokio::spawn(async move {
        let _ended = hyper::server::conn::http1::Builder::new()
            .serve_connection(io, service)
            .with_upgrades()
            .await;
    });
    (client, stall, task)
}

/// What one non-blocking read of the connection found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Seen {
    /// One decoded frame.
    Frame(TunnelFrame),
    /// The server closed the connection.
    Eof,
    /// Nothing is ready yet.
    Nothing,
}

/// The operator's end of one tunnel connection.
pub(crate) struct WireClient {
    io: DuplexStream,
    #[cfg(feature = "integration-tests")]
    stall: Arc<Stall>,
    task: Option<JoinHandle<()>>,
    decoder: FrameDecoder,
    head: Vec<u8>,
    body: Vec<u8>,
    status: Option<u16>,
    eof: bool,
}

impl WireClient {
    /// Opens a connection to `state`'s route and writes the upgrade request;
    /// the response is read with [`Self::status`].
    pub(crate) async fn request(
        state: &AppState,
        workload: &str,
        port: u16,
        alloc: Option<&str>,
    ) -> Self {
        #[cfg(feature = "integration-tests")]
        let (mut io, stall, task) = serve_connection(state.clone());
        #[cfg(not(feature = "integration-tests"))]
        let (mut io, _stall, task) = serve_connection(state.clone());
        let mut target = format!("/v1/workloads/{workload}/tunnel?port={port}");
        if let Some(alloc) = alloc {
            target.push_str("&alloc=");
            target.push_str(alloc);
        }
        let request = format!(
            "GET {target} HTTP/1.1\r\nHost: serve\r\nConnection: Upgrade\r\n\
             Upgrade: overdrive-tunnel/1\r\n\r\n"
        );
        io.write_all(request.as_bytes()).await.expect("the request fits the pipe");
        Self {
            io,
            #[cfg(feature = "integration-tests")]
            stall,
            task: Some(task),
            decoder: FrameDecoder::new(),
            head: Vec::new(),
            body: Vec::new(),
            status: None,
            eof: false,
        }
    }

    /// The server stops being able to write to this client (it stopped reading).
    #[cfg(feature = "integration-tests")]
    pub(crate) fn stall(&self, on: bool) {
        self.stall.set(on);
    }

    /// A stalled client receives the one write the server holds (its response
    /// head); the stall applies again to every write after it.
    #[cfg(feature = "integration-tests")]
    pub(crate) fn pass_one_write(&self) {
        self.stall.pass_one_write();
    }

    /// The status of a response head the server wrote that a stalled client
    /// has not read: the server's decision, held on the wire.
    #[cfg(feature = "integration-tests")]
    pub(crate) fn held_status(&self) -> Option<u16> {
        let prefix = String::from_utf8_lossy(&self.stall.held.lock()).into_owned();
        let mut words = prefix.split_whitespace();
        (words.next()?.starts_with("HTTP/")).then_some(())?;
        words.next()?.parse::<u16>().ok()
    }

    /// One non-blocking read of the connection into the head, body or decoder.
    fn pump(&mut self) -> bool {
        let mut buf = [0_u8; 4096];
        let mut read = ReadBuf::new(&mut buf);
        let mut cx = Context::from_waker(Waker::noop());
        match Pin::new(&mut self.io).poll_read(&mut cx, &mut read) {
            Poll::Ready(Ok(())) if !read.filled().is_empty() => {
                let bytes = read.filled().to_vec();
                self.inbound(&bytes);
                true
            }
            Poll::Ready(_) => {
                self.eof = true;
                false
            }
            Poll::Pending => false,
        }
    }

    fn inbound(&mut self, bytes: &[u8]) {
        if self.status.is_some() {
            self.take_after_head(bytes);
            return;
        }
        self.head.extend_from_slice(bytes);
        let Some(end) = self.head.windows(4).position(|w| w == b"\r\n\r\n") else { return };
        let text = String::from_utf8_lossy(&self.head[..end]).into_owned();
        let status = text
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("a malformed response head: {text:?}"));
        let rest = self.head[end + 4..].to_vec();
        self.status = Some(status);
        self.take_after_head(&rest);
    }

    fn take_after_head(&mut self, bytes: &[u8]) {
        if self.status == Some(101) {
            self.decoder.push(bytes);
        } else {
            self.body.extend_from_slice(bytes);
        }
    }

    /// The response status once the server wrote its head.
    pub(crate) fn status(&mut self) -> Option<u16> {
        while self.status.is_none() && self.pump() {}
        self.status
    }

    /// The typed refusal body of a non-101 response, once complete.
    pub(crate) fn refusal(&mut self) -> Option<ErrorBody> {
        while self.pump() {}
        serde_json::from_slice(&self.body).ok()
    }

    /// The next frame the server sent, if one is ready.
    pub(crate) fn try_frame(&mut self) -> Seen {
        loop {
            if self.status == Some(101)
                && let Some(frame) =
                    self.decoder.next_frame().expect("the server sends well-formed frames")
            {
                return Seen::Frame(frame);
            }
            if !self.pump() {
                break;
            }
        }
        if self.eof { Seen::Eof } else { Seen::Nothing }
    }

    /// Writes one frame as the operator.
    pub(crate) async fn send(&mut self, frame: &TunnelFrame) {
        let mut out = Vec::new();
        encode_frame(frame, &mut out).expect("a frame within the bound");
        self.io.write_all(&out).await.expect("the frame fits the pipe");
    }

    /// Writes `bytes` as one `DATA` frame.
    pub(crate) async fn send_data(&mut self, bytes: &[u8]) {
        self.send(&TunnelFrame::Data(Bytes::copy_from_slice(bytes))).await;
    }

    /// Re-raises a panic of the server's connection task (one the
    /// request reached), so a test fails for the reason it asserts.
    pub(crate) async fn raise_server_panic(&mut self) {
        if !self.task.as_ref().is_some_and(JoinHandle::is_finished) {
            return;
        }
        let Some(task) = self.task.take() else { return };
        if let Err(error) = task.await
            && error.is_panic()
        {
            std::panic::resume_unwind(error.into_panic());
        }
    }

    /// The operator stops sending (EOF on its write direction) and keeps reading.
    pub(crate) async fn finish_sending(&mut self) {
        self.io.shutdown().await.expect("the pipe accepts a write shutdown");
    }

    /// The operator's connection closes (the process was killed, the network
    /// dropped). The server's connection task ends on its own.
    pub(crate) fn vanish(self) {
        drop(self.io);
    }
}

#[cfg(feature = "integration-tests")]
/// A closed-by-default gate in front of a dial.
#[derive(Debug, Default)]
pub(crate) struct Gate {
    open: AtomicBool,
    changed: Notify,
    waiting: AtomicUsize,
}

#[cfg(feature = "integration-tests")]
impl Gate {
    /// Lets the held dials (and every later one) through.
    pub(crate) fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
        self.changed.notify_waiters();
    }

    /// Dials currently held at the gate.
    pub(crate) fn waiting(&self) -> usize {
        self.waiting.load(Ordering::SeqCst)
    }
}

#[cfg(feature = "integration-tests")]
struct Waiting<'a>(&'a AtomicUsize);

#[cfg(feature = "integration-tests")]
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(feature = "integration-tests")]
/// A [`GuestAllocationDial`] held at a [`Gate`] before it delegates.
pub(crate) struct GatedDial {
    inner: Arc<dyn GuestAllocationDial>,
    gate: Arc<Gate>,
}

#[cfg(feature = "integration-tests")]
impl GatedDial {
    pub(crate) fn new(inner: Arc<dyn GuestAllocationDial>, gate: Arc<Gate>) -> Self {
        Self { inner, gate }
    }
}

#[cfg(feature = "integration-tests")]
#[async_trait::async_trait]
impl GuestAllocationDial for GatedDial {
    async fn dial_allocation(
        &self,
        alloc: &AllocationId,
        port: ListenPort,
    ) -> Result<GuestStream, GuestDialError> {
        self.gate.waiting.fetch_add(1, Ordering::SeqCst);
        let _held = Waiting(&self.gate.waiting);
        loop {
            let changed = self.gate.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.gate.open.load(Ordering::SeqCst) {
                break;
            }
            changed.await;
        }
        self.inner.dial_allocation(alloc, port).await
    }

    fn watch_lease(&self, alloc: &AllocationId) -> AllocationLeaseWatch {
        self.inner.watch_lease(alloc)
    }
}
