//! A raw HTTP/1 upgrade client for the operator tunnel route.
//!
//! The conformance tunnel scenarios drive the control plane's public tunnel route
//! (`GET /v1/workloads/{id}/tunnel`, `Upgrade: overdrive-tunnel/1`) without the CLI: the
//! scenarios own what the server does, and the CLI's own stdin-to-frame translation is
//! covered in `overdrive-cli`'s tests. Frames are the production wire types, never
//! hand-spelled bytes.
//!
//! Contract shape: bounded-change. One mTLS connection per session; dropping the session is
//! the vanished operator.

use std::collections::BTreeSet;
use std::future::Future;
use std::io;
use std::path::Path;
use std::time::Duration;

use crate::guest_lane::{GuestLane, console_of};
use bytes::Bytes;
use hyper_util::client::legacy::connect::HttpInfo;
use overdrive_control_plane::api::ErrorBody;
use overdrive_control_plane::tls_bootstrap::load_trust_triple;
use overdrive_control_plane::tunnel::wire::{
    FrameDecoder, TUNNEL_MAX_DATA, TUNNEL_UPGRADE_TOKEN, TunnelEnd, TunnelFrame, encode_frame,
};
use overdrive_core::id::AllocationId;
use overdrive_testing::guest_app::tunnel_peer;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, ReadHalf, WriteHalf};

/// How long the client waits to connect; the session itself has no total timeout.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// One stream operation of a session completes within this.
pub const IO_BOUND: Duration = Duration::from_secs(60);

/// A Service reaches Running and its guest listener binds within this.
pub const RUNNING_BOUND: Duration = Duration::from_secs(120);

/// The operator-observable bound on a teardown: an open tunnel ends within ten seconds of the
/// Service stop reaching Terminated.
pub const END_BOUND: Duration = Duration::from_secs(10);

/// The one declared TCP listener the tunnel Services of the conformance scenarios carry.
pub const TUNNEL_PORT: u16 = 2222;

/// Runs `fut` within `bound`, or panics with `what` and the bound, so the calling test fails
/// naming the fact it was waiting for.
pub async fn within<T>(bound: Duration, what: &str, fut: impl Future<Output = T>) -> T {
    tokio::time::timeout(bound, fut)
        .await
        .unwrap_or_else(|_| panic!("{what} did not complete within {bound:?}"))
}

/// How a session ended, as its reader saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// The server's terminal `END` frame, with its cause.
    Ended(TunnelEnd),
    /// The stream closed with no `END` frame.
    Dropped,
}

/// A server answer other than `101`: the refusal before any tunnel exists.
#[derive(Debug, Clone)]
pub struct Refusal {
    /// The HTTP status of the answer.
    pub status: u16,
    /// The typed error body.
    pub body: ErrorBody,
}

/// An HTTP/1-only mTLS client pinned to the trust triple an operator config names.
#[derive(Debug, Clone)]
pub struct UpgradeClient {
    client: reqwest::Client,
    endpoint: String,
}

impl UpgradeClient {
    /// Builds the client from the operator config at `path`.
    ///
    /// # Errors
    ///
    /// A message naming what could not be read or parsed.
    pub fn from_trust_config(path: &Path) -> Result<Self, String> {
        let triple = load_trust_triple(path)
            .map_err(|error| format!("load trust config {}: {error}", path.display()))?;
        let root = reqwest::Certificate::from_pem(triple.ca_cert_pem())
            .map_err(|error| format!("parse CA certificate: {error}"))?;
        let mut identity_pem = triple.client_cert_pem().to_vec();
        if !identity_pem.ends_with(b"\n") {
            identity_pem.push(b'\n');
        }
        identity_pem.extend_from_slice(triple.client_key_pem());
        let identity = reqwest::Identity::from_pem(&identity_pem)
            .map_err(|error| format!("parse client identity: {error}"))?;
        let client = reqwest::Client::builder()
            .tls_built_in_root_certs(false)
            .add_root_certificate(root)
            .identity(identity)
            .https_only(true)
            .use_rustls_tls()
            .http1_only()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| format!("build upgrade client: {error}"))?;
        Ok(Self { client, endpoint: triple.endpoint().trim_end_matches('/').to_owned() })
    }

    /// The port the server listens on, from the trust triple's endpoint.
    ///
    /// # Panics
    ///
    /// When the endpoint is not a URL naming a port.
    #[must_use]
    pub fn serve_port(&self) -> u16 {
        reqwest::Url::parse(&self.endpoint)
            .ok()
            .and_then(|url| url.port_or_known_default())
            .unwrap_or_else(|| panic!("the endpoint {} names a port", self.endpoint))
    }

    /// [`Self::open`] for a tunnel the server must accept.
    ///
    /// # Panics
    ///
    /// On a refusal, naming its status and message.
    pub async fn connect(
        &self,
        workload: &str,
        port: u16,
        alloc: Option<&AllocationId>,
    ) -> TunnelSession {
        self.open(workload, port, alloc).await.unwrap_or_else(|refusal| {
            panic!(
                "the tunnel to {workload}:{port} was refused: {} {} {}",
                refusal.status, refusal.body.error, refusal.body.message
            )
        })
    }

    /// Opens a tunnel to `port` of `workload`, pinned to `alloc` when given.
    ///
    /// # Errors
    ///
    /// [`Refusal`] for any answer other than `101`.
    ///
    /// # Panics
    ///
    /// On a transport failure or a refusal whose body is not an `ErrorBody`, naming it, so
    /// the calling test fails.
    pub async fn open(
        &self,
        workload: &str,
        port: u16,
        alloc: Option<&AllocationId>,
    ) -> Result<TunnelSession, Refusal> {
        let alloc = alloc.map(|alloc| format!("&alloc={alloc}")).unwrap_or_default();
        let url = format!("{}/v1/workloads/{workload}/tunnel?port={port}{alloc}", self.endpoint);
        let response = self
            .client
            .get(&url)
            .header(reqwest::header::CONNECTION, "Upgrade")
            .header(reqwest::header::UPGRADE, TUNNEL_UPGRADE_TOKEN)
            .send()
            .await
            .unwrap_or_else(|error| panic!("tunnel request to {url} failed: {error}"));
        if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            let status = response.status().as_u16();
            let body = response
                .json::<ErrorBody>()
                .await
                .unwrap_or_else(|error| panic!("a {status} refusal carries an ErrorBody: {error}"));
            return Err(Refusal { status, body });
        }
        let Some(info) = response.extensions().get::<HttpInfo>() else {
            panic!("the 101 response records its connection's local address");
        };
        let local_port = info.local_addr().port();
        let upgraded = response
            .upgrade()
            .await
            .unwrap_or_else(|error| panic!("the 101 upgrade completes: {error}"));
        let (reader, writer) = tokio::io::split(upgraded);
        Ok(TunnelSession {
            local_port,
            writer: TunnelWriter { writer },
            reader: TunnelReader {
                reader,
                decoder: FrameDecoder::new(),
                ended: false,
                undecoded: 0,
                spill: Vec::new(),
            },
        })
    }
}

/// One open tunnel. Dropping it (or both halves) is the operator vanishing.
#[derive(Debug)]
pub struct TunnelSession {
    local_port: u16,
    writer: TunnelWriter,
    reader: TunnelReader,
}

impl TunnelSession {
    /// The local port of the session's own connection to the server.
    #[must_use]
    pub const fn local_port(&self) -> u16 {
        self.local_port
    }

    /// Splits into the writing and the reading half, so the two directions can run
    /// concurrently.
    pub fn split(self) -> (TunnelWriter, TunnelReader) {
        (self.writer, self.reader)
    }

    /// See [`TunnelWriter::send_data`].
    ///
    /// # Errors
    ///
    /// The write failed.
    pub async fn send_data(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.send_data(bytes).await
    }

    /// See [`TunnelWriter::half_close`].
    ///
    /// # Errors
    ///
    /// The write failed.
    pub async fn half_close(&mut self) -> io::Result<()> {
        self.writer.half_close().await
    }

    /// See [`TunnelReader::next_frame`].
    pub async fn next_frame(&mut self) -> Option<TunnelFrame> {
        self.reader.next_frame().await
    }

    /// See [`TunnelReader::read_exactly`].
    pub async fn read_exactly(&mut self, n: usize) -> Vec<u8> {
        self.reader.read_exactly(n).await
    }

    /// See [`TunnelReader::read_line`].
    pub async fn read_line(&mut self) -> String {
        self.reader.read_line().await
    }

    /// See [`TunnelReader::stays_quiet`].
    pub async fn stays_quiet(&mut self, quiet: Duration) -> bool {
        self.reader.stays_quiet(quiet).await
    }

    /// See [`TunnelReader::read_until_end`].
    pub async fn read_until_end(&mut self, bound: Duration, what: &str) -> (Vec<u8>, Ending) {
        self.reader.read_until_end(bound, what).await
    }
}

/// The client-to-server half of a session.
#[derive(Debug)]
pub struct TunnelWriter {
    writer: WriteHalf<reqwest::Upgraded>,
}

impl TunnelWriter {
    /// Sends `bytes` as `DATA` frames of at most 64 KiB each.
    ///
    /// # Errors
    ///
    /// The write failed (the server ended the connection).
    pub async fn send_data(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut encoded = Vec::with_capacity(TUNNEL_MAX_DATA + 8);
        for chunk in bytes.chunks(TUNNEL_MAX_DATA) {
            encoded.clear();
            encode_frame(&TunnelFrame::Data(Bytes::copy_from_slice(chunk)), &mut encoded)
                .unwrap_or_else(|_| unreachable!("a chunk of at most TUNNEL_MAX_DATA is in bound"));
            self.writer.write_all(&encoded).await?;
        }
        self.writer.flush().await
    }

    /// Sends one `HALF_CLOSE`: this direction has ended cleanly.
    ///
    /// # Errors
    ///
    /// The write failed (the server ended the connection).
    pub async fn half_close(&mut self) -> io::Result<()> {
        let mut encoded = Vec::new();
        encode_frame(&TunnelFrame::HalfClose, &mut encoded)
            .unwrap_or_else(|_| unreachable!("HALF_CLOSE always encodes"));
        self.writer.write_all(&encoded).await?;
        self.writer.flush().await
    }
}

/// The server-to-client half of a session.
#[derive(Debug)]
pub struct TunnelReader {
    reader: ReadHalf<reqwest::Upgraded>,
    decoder: FrameDecoder,
    ended: bool,
    /// Bytes pushed to the decoder that no returned frame has accounted for: a partial frame
    /// when the stream ends.
    undecoded: usize,
    /// `DATA` bytes received beyond what the byte-oriented readers have handed out.
    spill: Vec<u8>,
}

impl TunnelReader {
    /// The next frame. `None` is the end of the stream at a frame boundary with no `END` frame; an `END` is
    /// `Some(TunnelFrame::End(..))`, so the two are distinct. A TLS stream closed without a
    /// close-notify is the same end of stream.
    ///
    /// # Panics
    ///
    /// On any other transport failure, an undecodable frame, or a stream that ends in the
    /// middle of a frame, naming it, so the calling test fails.
    pub async fn next_frame(&mut self) -> Option<TunnelFrame> {
        let mut chunk = vec![0_u8; TUNNEL_MAX_DATA];
        loop {
            match self.decoder.next_frame() {
                Ok(Some(frame)) => {
                    let mut encoded = Vec::new();
                    encode_frame(&frame, &mut encoded)
                        .unwrap_or_else(|_| unreachable!("a decoded frame re-encodes"));
                    self.undecoded -= encoded.len();
                    return Some(frame);
                }
                Ok(None) => {}
                Err(error) => panic!("the server sent an undecodable frame: {error}"),
            }
            if self.ended {
                assert!(
                    self.undecoded == 0,
                    "the stream ended in the middle of a frame ({} undecoded bytes), which is not a \
                     clean drop",
                    self.undecoded
                );
                return None;
            }
            match self.reader.read(&mut chunk).await {
                Ok(0) => self.ended = true,
                Ok(read) => {
                    self.undecoded += read;
                    self.decoder.push(&chunk[..read]);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::BrokenPipe
                    ) =>
                {
                    self.ended = true;
                }
                Err(error) => panic!("reading the tunnel failed: {error}"),
            }
        }
    }

    /// Takes one more `DATA` frame into the byte buffer.
    ///
    /// # Panics
    ///
    /// When the stream ends or half-closes first, naming what was awaited.
    async fn fill(&mut self, awaiting: &str) {
        match self.next_frame().await {
            Some(TunnelFrame::Data(bytes)) => self.spill.extend_from_slice(&bytes),
            other => panic!("the tunnel ended before {awaiting}: {other:?}"),
        }
    }

    /// Exactly `n` payload bytes, in order; bytes beyond them stay buffered for the next read.
    ///
    /// # Panics
    ///
    /// When the stream ends or half-closes first, or `n` bytes do not arrive within
    /// [`IO_BOUND`].
    pub async fn read_exactly(&mut self, n: usize) -> Vec<u8> {
        within(IO_BOUND, &format!("reading {n} bytes of the tunnel"), async {
            while self.spill.len() < n {
                self.fill(&format!("{n} bytes arrived")).await;
            }
            self.spill.drain(..n).collect()
        })
        .await
    }

    /// One `\n`-terminated line of the payload, without the `\n`.
    ///
    /// # Panics
    ///
    /// When the stream ends or half-closes first, or no line arrives within [`IO_BOUND`].
    pub async fn read_line(&mut self) -> String {
        within(IO_BOUND, "reading a line of the tunnel", async {
            loop {
                if let Some(at) = self.spill.iter().position(|byte| *byte == b'\n') {
                    let mut line: Vec<u8> = self.spill.drain(..=at).collect();
                    line.pop();
                    return String::from_utf8_lossy(&line).into_owned();
                }
                self.fill("a line ended").await;
            }
        })
        .await
    }

    /// Whether the server sends nothing at all within `quiet`. A `DATA` frame that arrives is
    /// kept for the next read.
    pub async fn stays_quiet(&mut self, quiet: Duration) -> bool {
        match tokio::time::timeout(quiet, self.next_frame()).await {
            Err(_) => true,
            Ok(Some(TunnelFrame::Data(bytes))) => {
                self.spill.extend_from_slice(&bytes);
                false
            }
            Ok(_) => false,
        }
    }

    /// Every remaining payload byte up to the end of the session, and how it ended. A server
    /// `HALF_CLOSE` is not the end: the session ends with `END` or with the stream.
    ///
    /// # Panics
    ///
    /// When the session does not end within `bound`, naming `what`.
    pub async fn read_until_end(&mut self, bound: Duration, what: &str) -> (Vec<u8>, Ending) {
        within(bound, what, async {
            let mut payload = std::mem::take(&mut self.spill);
            loop {
                match self.next_frame().await {
                    Some(TunnelFrame::Data(bytes)) => payload.extend_from_slice(&bytes),
                    Some(TunnelFrame::HalfClose) => {}
                    Some(TunnelFrame::End(cause)) => return (payload, Ending::Ended(cause)),
                    None => return (payload, Ending::Dropped),
                }
            }
        })
        .await
    }
}

/// Deploys a one-instance Service whose guest is the `tunnel-peer` listener on [`TUNNEL_PORT`]
/// (tag = `id`), and waits until its allocation is Running and the guest has bound the port.
pub async fn deploy_peer(lane: &GuestLane, id: &str) -> AllocationId {
    lane.deploy_service(id, &[TUNNEL_PORT], &["tunnel-peer", &TUNNEL_PORT.to_string(), id]).await;
    let alloc = lane.running_alloc(id, RUNNING_BOUND).await;
    wait_listening(lane, &alloc, TUNNEL_PORT).await;
    alloc
}

/// Waits until the guest of `alloc` printed that it bound `port`.
pub async fn wait_listening(lane: &GuestLane, alloc: &AllocationId, port: u16) {
    let needle = format!("{}{port}", tunnel_peer::LISTENING_PREFIX);
    lane.wait_console(alloc, RUNNING_BOUND, |console| console.contains(&needle))
        .await
        .unwrap_or_else(|console| panic!("the guest listener did not bind {port}:\n{console}"));
}

/// The per-connection lines the guest of `alloc` has printed.
#[must_use]
pub fn conn_lines(alloc: &AllocationId) -> Vec<String> {
    console_of(alloc)
        .lines()
        .filter_map(|line| {
            line.find(tunnel_peer::CONN_PREFIX).map(|at| line[at..].trim().to_owned())
        })
        .collect()
}

/// Every listening TCP socket the node has (IPv4 and IPv6), as `file:local`.
#[must_use]
pub fn listening_sockets() -> BTreeSet<String> {
    tcp_table(|state, _local, _remote| state == "0A")
}

/// Whether the established TCP connection between local port `client_port` and the server's
/// `serve_port` exists, seen from either end.
#[must_use]
pub fn connection_established(client_port: u16, serve_port: u16) -> bool {
    let client = format!(":{client_port:04X}");
    let serve = format!(":{serve_port:04X}");
    !tcp_table(|state, local, remote| {
        state == "01"
            && ((local.ends_with(&client) && remote.ends_with(&serve))
                || (local.ends_with(&serve) && remote.ends_with(&client)))
    })
    .is_empty()
}

/// Waits until the connection of `client_port` to `serve_port` is gone from both ends, within
/// `bound`; whether it is gone.
pub async fn wait_connection_gone(client_port: u16, serve_port: u16, bound: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        let present = connection_established(client_port, serve_port);
        if !present || tokio::time::Instant::now() >= deadline {
            return !present;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn tcp_table(keep: impl Fn(&str, &str, &str) -> bool) -> BTreeSet<String> {
    let mut rows = BTreeSet::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let text = std::fs::read_to_string(file)
            .unwrap_or_else(|error| panic!("precondition: read {file}: {error}"));
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if let (Some(local), Some(remote), Some(state)) =
                (fields.get(1), fields.get(2), fields.get(3))
                && keep(state, local, remote)
            {
                rows.insert(format!("{file} {local} {remote}"));
            }
        }
    }
    rows
}
