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

use std::io;
use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use overdrive_control_plane::api::ErrorBody;
use overdrive_control_plane::tls_bootstrap::load_trust_triple;
use overdrive_control_plane::tunnel::wire::{
    FrameDecoder, TUNNEL_MAX_DATA, TUNNEL_UPGRADE_TOKEN, TunnelFrame, encode_frame,
};
use overdrive_core::id::AllocationId;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, ReadHalf, WriteHalf};

/// How long the client waits to connect; the session itself has no total timeout.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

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
        let upgraded = response
            .upgrade()
            .await
            .unwrap_or_else(|error| panic!("the 101 upgrade completes: {error}"));
        let (reader, writer) = tokio::io::split(upgraded);
        Ok(TunnelSession {
            writer: TunnelWriter { writer },
            reader: TunnelReader { reader, decoder: FrameDecoder::new(), ended: false },
        })
    }
}

/// One open tunnel. Dropping it (or both halves) is the operator vanishing.
#[derive(Debug)]
pub struct TunnelSession {
    writer: TunnelWriter,
    reader: TunnelReader,
}

impl TunnelSession {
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
}

impl TunnelReader {
    /// The next frame. `None` is the end of the stream with no `END` frame; an `END` is
    /// `Some(TunnelFrame::End(..))`, so the two are distinct. A TLS stream closed without a
    /// close-notify is the same end of stream.
    ///
    /// # Panics
    ///
    /// On any other transport failure or an undecodable frame, naming it, so the calling
    /// test fails.
    pub async fn next_frame(&mut self) -> Option<TunnelFrame> {
        let mut chunk = vec![0_u8; TUNNEL_MAX_DATA];
        loop {
            match self.decoder.next_frame() {
                Ok(Some(frame)) => return Some(frame),
                Ok(None) => {}
                Err(error) => panic!("the server sent an undecodable frame: {error}"),
            }
            if self.ended {
                return None;
            }
            match self.reader.read(&mut chunk).await {
                Ok(0) => self.ended = true,
                Ok(read) => self.decoder.push(&chunk[..read]),
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => self.ended = true,
                Err(error) => panic!("reading the tunnel failed: {error}"),
            }
        }
    }
}
