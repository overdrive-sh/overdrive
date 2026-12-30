//! A scripted control plane for the CLI's own tests.
//!
//! The CLI's tests cover the CLI's surface: how it maps what a control plane
//! answers (and fails to answer) to typed results and text. They therefore
//! script the answers and never start the server (`crates/overdrive-cli/CLAUDE.md`,
//! `.claude/rules/testing.md` § "Classify external execution before writing
//! it"). This file is the one recipe: a loopback TLS listener whose certificate
//! comes from `load_server_tls_config`, a trust triple the CLI reads through its
//! operator config, an answer per `(method, path)`, and a log of every request
//! served.
//!
//! `#[path]`-included by `acceptance.rs` and `integration.rs`; each includes the
//! whole file, so what one binary does not use is allowed to be dead.
//!
//! CONTRACT_SHAPE: pure-function (a scripted answer in, the request log out).
//! Universe: the answers the plane sends and the requests it recorded.

#![allow(dead_code, reason = "each including binary uses a subset of this recipe")]
#![allow(
    clippy::doc_markdown,
    reason = "the required per-test CONTRACT_SHAPE declaration is a literal protocol marker"
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::State;
use axum::http::{Request, Response, StatusCode, header};
use futures::StreamExt as _;
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use overdrive_control_plane::api::{IdempotencyOutcome, SubmitWorkloadResponse};
use overdrive_control_plane::tls_bootstrap::{
    load_server_tls_config, mint_ephemeral_ca, write_trust_triple,
};
use overdrive_control_plane::tunnel::wire::{
    FrameDecoder, TUNNEL_MAX_DATA, TUNNEL_UPGRADE_TOKEN, TunnelEnd, TunnelFrame, encode_frame,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::task::JoinHandle;

/// Which certificate authority the trust triple the CLI reads pins.
pub enum TrustCa {
    /// The authority that signed the certificate the plane serves: a handshake completes.
    Matching,
    /// A second authority, minted separately: the handshake is refused.
    Mismatched,
}

/// What the plane answers for one `(method, path)`.
#[derive(Clone)]
pub enum Answer {
    /// `status` with `body`, `content-type: application/json`.
    Json { status: u16, body: String },
    /// 200, `content-type: application/x-ndjson`, one line per element, then a clean end.
    Ndjson { lines: Vec<String> },
    /// The same stream, but the connection fails shortly after the lines instead of ending.
    NdjsonThenBreak { lines: Vec<String> },
    /// An HTTP/1 upgrade answered `101`, then the scripted tunnel conversation.
    Upgrade(UpgradeScript),
}

/// What the plane does on an upgraded connection, after the `101`.
#[derive(Clone)]
pub enum UpgradeScript {
    /// Writes `frames`, then `END(end)`.
    SendThenEnd { frames: Vec<TunnelFrame>, end: TunnelEnd },
    /// Reads the client's frames; on `HALF_CLOSE` writes `END(end)`.
    EndAfterHalfClose { end: TunnelEnd },
    /// Closes the connection with no `END`.
    DropAfter101,
}

/// How long `NdjsonThenBreak` waits after its lines before the connection fails.
const BREAK_AFTER_FLUSH: std::time::Duration = std::time::Duration::from_millis(100);

/// A request the plane served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
}

struct Route {
    method: &'static str,
    path: &'static str,
    answer: Answer,
}

#[derive(Default)]
struct Script {
    routes: Mutex<Vec<Route>>,
    requests: Mutex<Vec<RecordedRequest>>,
    client_frames: Mutex<Vec<TunnelFrame>>,
}

/// A TLS listener on loopback that answers as scripted and records what it served.
pub struct ScriptedControlPlane {
    script: Arc<Script>,
    config_dir: TempDir,
    listener: JoinHandle<()>,
}

impl ScriptedControlPlane {
    /// Starts the plane and writes the trust triple the CLI reads.
    #[allow(clippy::unused_async, reason = "the pinned shape is async")]
    pub async fn start(ca: TrustCa) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let serving = mint_ephemeral_ca().expect("an ephemeral CA");
        let tls = load_server_tls_config(&serving).expect("the server TLS config");
        let pinned = match ca {
            TrustCa::Matching => None,
            TrustCa::Mismatched => Some(mint_ephemeral_ca().expect("a second ephemeral CA")),
        };

        let script = Arc::new(Script::default());
        let app = Router::new().fallback(serve_request).with_state(Arc::clone(&script));
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        tcp.set_nonblocking(true).expect("non-blocking");
        let port = tcp.local_addr().expect("addr").port();
        let rustls = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(tls));
        let listener = tokio::spawn(async move {
            let _ = axum_server::from_tcp_rustls(tcp, rustls).serve(app.into_make_service()).await;
        });

        let config_dir = TempDir::new().expect("tempdir");
        write_trust_triple(
            config_dir.path(),
            &format!("https://127.0.0.1:{port}"),
            pinned.as_ref().unwrap_or(&serving),
        )
        .expect("trust triple");
        Self { script, config_dir, listener }
    }

    /// Registers (or replaces) the answer for `method` + `path`; a `:name` segment matches any one segment.
    pub fn on(&self, method: &'static str, path: &'static str, answer: Answer) -> &Self {
        let mut routes = self.script.routes.lock().expect("the routes lock");
        match routes.iter_mut().find(|route| route.method == method && route.path == path) {
            Some(route) => route.answer = answer,
            None => routes.push(Route { method, path, answer }),
        }
        self
    }

    /// The operator config the CLI reads: `<tempdir>/.overdrive/config`.
    pub fn config_path(&self) -> PathBuf {
        self.config_dir.path().join(".overdrive").join("config")
    }

    /// Every request served, in order.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.script.requests.lock().expect("the request log lock").clone()
    }

    /// The frames the upgrade route decoded from the client, in order.
    pub fn client_tunnel_frames(&self) -> Vec<TunnelFrame> {
        self.script.client_frames.lock().expect("the client frame log lock").clone()
    }
}

impl Drop for ScriptedControlPlane {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

/// The 200 acknowledgement of `POST /v1/workloads` for `workload_id`, as the
/// response type serialises it, so the wire shape is the type's own.
pub fn submit_acknowledgement(workload_id: &str, spec_digest: &str) -> Answer {
    let body = SubmitWorkloadResponse {
        workload_id: workload_id.to_owned(),
        spec_digest: spec_digest.to_owned(),
        outcome: IdempotencyOutcome::Inserted,
        vip: None,
    };
    Answer::Json {
        status: 200,
        body: serde_json::to_string(&body).expect("the acknowledgement serialises"),
    }
}

/// Points the operator config at `new_endpoint`, so the next handler call
/// exercises the transport layer against an address nobody listens on.
pub fn point_config_at(config_path: &Path, new_endpoint: &str) {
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

fn path_matches(pattern: &str, path: &str) -> bool {
    let mut pattern_segments = pattern.split('/');
    let mut path_segments = path.split('/');
    loop {
        match (pattern_segments.next(), path_segments.next()) {
            (None, None) => return true,
            (Some(want), Some(got)) if want.starts_with(':') || want == got => {}
            _ => return false,
        }
    }
}

async fn serve_request(
    State(script): State<Arc<Script>>,
    mut request: Request<Body>,
) -> Response<Body> {
    let upgrade = hyper::upgrade::on(&mut request);
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, usize::MAX).await.expect("the request body is readable").to_vec();
    let method = parts.method.as_str().to_owned();
    let path = parts.uri.path().to_owned();
    script.requests.lock().expect("the request log lock").push(RecordedRequest {
        method: method.clone(),
        path: path.clone(),
        body,
    });
    let answer = script
        .routes
        .lock()
        .expect("the routes lock")
        .iter()
        .find(|route| route.method == method && path_matches(route.path, &path))
        .map(|route| route.answer.clone());
    let builder = Response::builder();
    let response = match answer {
        Some(Answer::Json { status, body }) => builder
            .status(StatusCode::from_u16(status).expect("a status"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body)),
        Some(Answer::Ndjson { lines }) => builder
            .header(header::CONTENT_TYPE, "application/x-ndjson")
            .body(Body::from_stream(futures::stream::iter(ndjson_chunks(lines)))),
        Some(Answer::NdjsonThenBreak { lines }) => {
            let broken = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset");
            builder.header(header::CONTENT_TYPE, "application/x-ndjson").body(Body::from_stream(
                futures::stream::iter(ndjson_chunks(lines))
                    .chain(futures::stream::once(async move {
                        // The lines are flushed to the client as their own chunks before the
                        // connection fails; an error queued straight behind them can drop them.
                        tokio::time::sleep(BREAK_AFTER_FLUSH).await;
                        Err(broken)
                    })),
            ))
        }
        Some(Answer::Upgrade(upgrade_script)) => {
            tokio::spawn(drive_upgrade(upgrade, upgrade_script, Arc::clone(&script)));
            builder
                .status(StatusCode::SWITCHING_PROTOCOLS)
                .header(header::CONNECTION, "Upgrade")
                .header(header::UPGRADE, TUNNEL_UPGRADE_TOKEN)
                .body(Body::empty())
        }
        None => builder
            .status(StatusCode::NOT_FOUND)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"error":"not_scripted","message":"no answer is scripted for this request","field":null}"#,
            )),
    };
    response.expect("a response")
}

fn ndjson_chunks(lines: Vec<String>) -> impl Iterator<Item = Result<Bytes, std::io::Error>> {
    lines.into_iter().map(|line| Ok(Bytes::from(format!("{line}\n"))))
}

/// The scripted conversation on an upgraded connection.
async fn drive_upgrade(upgrade: OnUpgrade, script: UpgradeScript, log: Arc<Script>) {
    let Ok(upgraded) = upgrade.await else { return };
    let mut io = TokioIo::new(upgraded);
    match script {
        UpgradeScript::DropAfter101 => {}
        UpgradeScript::SendThenEnd { frames, end } => {
            let mut encoded = Vec::new();
            for frame in frames.iter().chain(std::iter::once(&TunnelFrame::End(end))) {
                encode_frame(frame, &mut encoded).expect("a scripted frame is in bounds");
            }
            if io.write_all(&encoded).await.is_ok() && io.flush().await.is_ok() {
                let _ = io.shutdown().await;
            }
        }
        UpgradeScript::EndAfterHalfClose { end } => {
            let mut decoder = FrameDecoder::new();
            let mut chunk = vec![0_u8; TUNNEL_MAX_DATA];
            loop {
                let read = match io.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(read) => read,
                };
                decoder.push(&chunk[..read]);
                while let Some(frame) =
                    decoder.next_frame().expect("the CLI sends well-formed frames")
                {
                    let half_close = frame == TunnelFrame::HalfClose;
                    log.client_frames.lock().expect("the client frame log lock").push(frame);
                    if half_close {
                        let mut encoded = Vec::new();
                        encode_frame(&TunnelFrame::End(end), &mut encoded)
                            .expect("END always encodes");
                        if io.write_all(&encoded).await.is_ok() && io.flush().await.is_ok() {
                            let _ = io.shutdown().await;
                        }
                        return;
                    }
                }
            }
        }
    }
}
