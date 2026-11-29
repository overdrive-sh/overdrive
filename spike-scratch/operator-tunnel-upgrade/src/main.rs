//! V2/V3 probe. `probe server <dir>` / `probe client <dir> <scenario> [args]`.
//! Server shape copied from overdrive-control-plane lib.rs (ShutdownAbortingAcceptor,
//! TrackedMakeService/TrackedConnection, shutdown stage order) and tls_bootstrap.rs
//! (ServerConfig: no client auth, ALPN h2 + http/1.1). Client copied from
//! overdrive-cli http_client.rs (rustls, https_only, connect 10 s, total 30 s) + http1_only.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, Request, Response, StatusCode};
use axum::routing::get;
use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use axum_server::Handle as AxumHandle;
use hyper_util::rt::TokioIo;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SanType,
};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

fn now() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let s = d.as_secs() % 86400;
    format!("{:02}:{:02}:{:02}.{:03}", s / 3600, (s / 60) % 60, s % 60, d.subsec_millis())
}
macro_rules! log { ($role:expr, $($a:tt)*) => { println!("{} {}: {}", now(), $role, format!($($a)*)) } }

// ---------------------------------------------------------------- server shape (copied)

#[derive(Clone)]
struct ShutdownAbortingAcceptor<A> {
    inner: A,
    abort: CancellationToken,
}

impl<A, S> axum_server::accept::Accept<tokio::net::TcpStream, S> for ShutdownAbortingAcceptor<A>
where
    A: axum_server::accept::Accept<tokio::net::TcpStream, S>,
    A::Stream: Send + 'static,
    A::Service: Send + 'static,
    A::Future: Send + 'static,
{
    type Stream = A::Stream;
    type Service = A::Service;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = std::io::Result<(A::Stream, A::Service)>> + Send>,
    >;

    fn accept(&self, stream: tokio::net::TcpStream, service: S) -> Self::Future {
        let handshake = self.inner.accept(stream, service);
        let abort = self.abort.clone();
        Box::pin(async move {
            tokio::select! {
                biased;
                () = abort.cancelled() => Err(std::io::Error::from(std::io::ErrorKind::Interrupted)),
                accepted = handshake => accepted,
            }
        })
    }
}

/// Probe-only: wraps the tracker token so its drop time is logged.
struct LoggedToken {
    _token: tokio_util::task::task_tracker::TaskTrackerToken,
    id: u64,
}
impl Drop for LoggedToken {
    fn drop(&mut self) {
        log!("server", "TRACKER TOKEN DROPPED conn#{}", self.id);
    }
}

struct TrackedMakeService {
    router: Router,
    tracker: tokio_util::task::TaskTracker,
    next: u64,
}

impl<Target> tower_service::Service<Target> for TrackedMakeService {
    type Response = TrackedConnection;
    type Error = std::convert::Infallible;
    type Future = std::future::Ready<Result<TrackedConnection, std::convert::Infallible>>;
    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }
    fn call(&mut self, _target: Target) -> Self::Future {
        self.next += 1;
        log!("server", "TCP accepted -> make_service conn#{} (token taken)", self.next);
        std::future::ready(Ok(TrackedConnection {
            router: self.router.clone(),
            _token: Arc::new(LoggedToken { _token: self.tracker.token(), id: self.next }),
        }))
    }
}

#[derive(Clone)]
struct TrackedConnection {
    router: Router,
    _token: Arc<LoggedToken>,
}

impl<Body> tower_service::Service<axum::http::Request<Body>> for TrackedConnection
where
    Router: tower_service::Service<axum::http::Request<Body>>,
{
    type Response = <Router as tower_service::Service<axum::http::Request<Body>>>::Response;
    type Error = <Router as tower_service::Service<axum::http::Request<Body>>>::Error;
    type Future = <Router as tower_service::Service<axum::http::Request<Body>>>::Future;
    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        tower_service::Service::poll_ready(&mut self.router, cx)
    }
    fn call(&mut self, request: axum::http::Request<Body>) -> Self::Future {
        tower_service::Service::call(&mut self.router, request)
    }
}

// ---------------------------------------------------------------- pki

fn mint(dir: &PathBuf) {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.distinguished_name = {
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "spike-ca");
        dn
    };
    ca_params.key_usages =
        vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let issuer: Issuer<'_, &KeyPair> = Issuer::from_params(&ca_params, &ca_key);

    let skey = KeyPair::generate().unwrap();
    let mut sp = CertificateParams::new(Vec::<String>::new()).unwrap();
    sp.subject_alt_names = vec![
        SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        SanType::IpAddress(IpAddr::V6(Ipv6Addr::LOCALHOST)),
        SanType::DnsName("localhost".try_into().unwrap()),
    ];
    sp.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyEncipherment];
    sp.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let scert = sp.signed_by(&skey, &issuer).unwrap();

    let ckey = KeyPair::generate().unwrap();
    let mut cp = CertificateParams::new(Vec::<String>::new()).unwrap();
    cp.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyEncipherment];
    cp.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let ccert = cp.signed_by(&ckey, &issuer).unwrap();

    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("ca.pem"), ca_cert.pem()).unwrap();
    std::fs::write(dir.join("server.pem"), scert.pem()).unwrap();
    std::fs::write(dir.join("server.key"), skey.serialize_pem()).unwrap();
    std::fs::write(dir.join("client.pem"), format!("{}{}", ccert.pem(), ckey.serialize_pem())).unwrap();
}

fn server_config(dir: &PathBuf) -> rustls::ServerConfig {
    let cert = std::fs::read(dir.join("server.pem")).unwrap();
    let key = std::fs::read(dir.join("server.key")).unwrap();
    let chain = rustls_pemfile::certs(&mut &cert[..]).collect::<Result<Vec<_>, _>>().unwrap();
    let key = rustls_pemfile::private_key(&mut &key[..]).unwrap().unwrap();
    let mut config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    config
}

// ---------------------------------------------------------------- server

#[derive(Clone)]
struct St {
    shutdown: Arc<Notify>,
    handle: AxumHandle,
}

#[derive(Deserialize)]
struct Q {
    mode: String,
}

async fn tunnel(State(st): State<St>, Query(q): Query<Q>, mut req: Request<Body>) -> Response<Body> {
    log!("server", "GET /tunnel mode={} conn_count={}", q.mode, st.handle.connection_count());
    let on_upgrade = hyper::upgrade::on(&mut req);
    let mode = q.mode.clone();
    let handle = st.handle.clone();
    tokio::spawn(async move {
        match on_upgrade.await {
            Ok(up) => {
                log!("server", "UPGRADE COMPLETE mode={mode} conn_count={}", handle.connection_count());
                let mut io = TokioIo::new(up);
                run_mode(&mode, &mut io, &handle).await;
                log!("server", "TUNNEL TASK END mode={mode} (stream dropped now)");
            }
            Err(e) => log!("server", "upgrade error {e}"),
        }
    });
    Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "overdrive-tunnel/1")
        .body(Body::empty())
        .unwrap()
}

async fn run_mode<I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mode: &str,
    io: &mut I,
    handle: &AxumHandle,
) {
    let mut buf = [0u8; 4096];
    match mode {
        "echo" => loop {
            match io.read(&mut buf).await {
                Ok(0) => {
                    log!("server", "echo: read EOF");
                    return;
                }
                Ok(n) => {
                    log!("server", "echo: read {n} bytes, echoing");
                    let _ = io.write_all(&buf[..n]).await;
                    let _ = io.flush().await;
                }
                Err(e) => {
                    log!("server", "echo: read err kind={:?} {e}", e.kind());
                    return;
                }
            }
        },
        "drop" => {
            let _ = io.write_all(b"hello").await;
            let _ = io.flush().await;
            log!("server", "drop: wrote hello, sleeping 1s then dropping stream WITHOUT shutdown");
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        "shutdown" => {
            let _ = io.write_all(b"hello").await;
            let _ = io.flush().await;
            log!("server", "shutdown: wrote hello, calling AsyncWriteExt::shutdown (graceful close_notify)");
            let r = io.shutdown().await;
            log!("server", "shutdown: shutdown() -> {r:?}; now reading until peer end");
            loop {
                match io.read(&mut buf).await {
                    Ok(0) => {
                        log!("server", "shutdown: read EOF");
                        return;
                    }
                    Ok(n) => log!("server", "shutdown: read {n} bytes"),
                    Err(e) => {
                        log!("server", "shutdown: read err kind={:?} {e}", e.kind());
                        return;
                    }
                }
            }
        }
        "halfclose" => {
            let _ = io.write_all(b"hello").await;
            let _ = io.flush().await;
            loop {
                match io.read(&mut buf).await {
                    Ok(0) => {
                        log!("server", "halfclose: read EOF (client write-shutdown seen); will keep WRITING 3 frames then shutdown");
                        break;
                    }
                    Ok(n) => log!("server", "halfclose: read {n} bytes"),
                    Err(e) => {
                        log!("server", "halfclose: read err kind={:?} {e}", e.kind());
                        return;
                    }
                }
            }
            for i in 1..=3 {
                let r = io.write_all(format!("after-eof-{i}").as_bytes()).await;
                let f = io.flush().await;
                log!("server", "halfclose: write after-eof-{i} -> {r:?} flush {f:?}");
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            let r = io.shutdown().await;
            log!("server", "halfclose: shutdown -> {r:?}");
        }
        // hold: write hello, then read until the peer ends or errors; used for kill and graceful
        _ => {
            let _ = io.write_all(b"hello").await;
            let _ = io.flush().await;
            loop {
                match io.read(&mut buf).await {
                    Ok(0) => {
                        log!("server", "hold: read EOF");
                        return;
                    }
                    Ok(n) => {
                        log!("server", "hold: read {n} bytes, echo");
                        let _ = io.write_all(&buf[..n]).await;
                        let _ = io.flush().await;
                    }
                    Err(e) => {
                        log!("server", "hold: read err kind={:?} {e}", e.kind());
                        return;
                    }
                }
                let _ = handle;
            }
        }
    }
}

async fn admin_shutdown(State(st): State<St>) -> &'static str {
    log!("server", "GET /admin/shutdown -> starting production-shaped shutdown");
    st.shutdown.notify_one();
    "ok"
}

async fn server(dir: PathBuf) {
    mint(&dir);
    let rustls_config = server_config(&dir);
    let axum_rustls = RustlsConfig::from_config(Arc::new(rustls_config));
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = std_listener.local_addr().unwrap().port();

    let handle = AxumHandle::new();
    let st = St { shutdown: Arc::new(Notify::new()), handle: handle.clone() };
    let router = Router::new()
        .route("/tunnel", get(tunnel))
        .route("/admin/shutdown", get(admin_shutdown))
        .with_state(st.clone());

    let handshake_abort = CancellationToken::new();
    let abort_for_acceptor = handshake_abort.clone();
    let server = axum_server::from_tcp_rustls(std_listener, axum_rustls)
        .map(move |inner| ShutdownAbortingAcceptor { inner, abort: abort_for_acceptor })
        .handle(handle.clone());
    let connections = tokio_util::task::TaskTracker::new();
    let make_service = TrackedMakeService { router, tracker: connections.clone(), next: 0 };
    let server_task = tokio::spawn(async move { server.serve(make_service).await });

    std::fs::write(dir.join("port"), port.to_string()).unwrap();
    log!("server", "READY port={port} pid={}", std::process::id());

    st.shutdown.notified().await;

    // production ServerHandle::shutdown stages (lib.rs ~3105-3140)
    log!("server", "STAGE axum_graceful begin: handshake_abort.cancel + graceful_shutdown(Some(5s)); conn_count={}", handle.connection_count());
    handshake_abort.cancel();
    handle.graceful_shutdown(Some(Duration::from_secs(5)));
    log!("server", "STAGE server_task begin");
    let r = server_task.await;
    log!("server", "STAGE server_task complete ({r:?}); conn_count={}", handle.connection_count());
    log!("server", "STAGE connections begin: tracker.close + tracker.wait");
    connections.close();
    connections.wait().await;
    log!("server", "STAGE connections complete (tracker.wait returned); conn_count={}", handle.connection_count());
    log!("server", "process stays alive 25 s more to see whether the tunnel survives graceful shutdown + deadline");
    tokio::time::sleep(Duration::from_secs(25)).await;
    log!("server", "EXIT");
}

// ---------------------------------------------------------------- client

fn build_client(dir: &PathBuf, total_timeout: bool, http1_only: bool) -> reqwest::Client {
    let ca = reqwest::Certificate::from_pem(&std::fs::read(dir.join("ca.pem")).unwrap()).unwrap();
    let identity = reqwest::Identity::from_pem(&std::fs::read(dir.join("client.pem")).unwrap()).unwrap();
    let mut b = reqwest::Client::builder()
        .add_root_certificate(ca)
        .identity(identity)
        .https_only(true)
        .use_rustls_tls()
        .connect_timeout(Duration::from_secs(10));
    if total_timeout {
        b = b.timeout(Duration::from_secs(30));
    }
    if http1_only {
        b = b.http1_only();
    }
    b.build().unwrap()
}

fn read_port(dir: &PathBuf) -> u16 {
    std::fs::read_to_string(dir.join("port")).unwrap().trim().parse().unwrap()
}

async fn upgrade(
    c: &reqwest::Client,
    dir: &PathBuf,
    mode: &str,
    who: &str,
) -> Option<reqwest::Upgraded> {
    let url = format!("https://localhost:{}/tunnel?mode={mode}", read_port(dir));
    let resp = c
        .get(&url)
        .header("connection", "upgrade")
        .header("upgrade", "overdrive-tunnel/1")
        .send()
        .await;
    match resp {
        Err(e) => {
            log!(who, "send error: {e:?}");
            None
        }
        Ok(resp) => {
            log!(who, "response status={} version={:?}", resp.status(), resp.version());
            if resp.status() != StatusCode::SWITCHING_PROTOCOLS {
                return None;
            }
            match resp.upgrade().await {
                Ok(u) => {
                    log!(who, "upgraded");
                    Some(u)
                }
                Err(e) => {
                    log!(who, "upgrade() error: {e:?}");
                    None
                }
            }
        }
    }
}

fn describe(r: &std::io::Result<usize>) -> String {
    match r {
        Ok(0) => "Ok(0) = clean EOF (TLS close_notify then FIN)".into(),
        Ok(n) => format!("Ok({n}) bytes"),
        Err(e) => format!("Err kind={:?} os={:?} msg=\"{e}\"", e.kind(), e.raw_os_error()),
    }
}

/// Read until terminal result; then probe one more read and one write.
async fn read_to_end_report<I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(io: &mut I, who: &str) {
    let t0 = std::time::Instant::now();
    let mut buf = [0u8; 4096];
    loop {
        let r = io.read(&mut buf).await;
        let text = r.as_ref().ok().map(|n| String::from_utf8_lossy(&buf[..*n]).to_string());
        log!(who, "read +{}ms -> {} {:?}", t0.elapsed().as_millis(), describe(&r), text);
        match r {
            Ok(n) if n > 0 => continue,
            _ => break,
        }
    }
    let r2 = io.read(&mut buf).await;
    log!(who, "second read after terminal -> {}", describe(&r2));
    let w = io.write_all(b"late").await;
    let f = io.flush().await;
    log!(who, "write after terminal -> {w:?}; flush {f:?}");
}

async fn client(dir: PathBuf, scenario: String, args: Vec<String>) {
    let who = format!("client[{scenario}]");
    let who = who.as_str();
    match scenario.as_str() {
        // idle <with|without> <secs>: pending read in a task; write after idle; expect echo.
        "idle" => {
            let with_timeout = args[0] == "with";
            let secs: u64 = args[1].parse().unwrap();
            let c = build_client(&dir, with_timeout, true);
            log!(who, "total-timeout(30s)={with_timeout} idle={secs}s");
            let Some(up) = upgrade(&c, &dir, "echo", who).await else { return };
            let (mut rd, mut wr) = tokio::io::split(up);
            let t0 = std::time::Instant::now();
            let reader = tokio::spawn(async move {
                let mut buf = [0u8; 64];
                let r = rd.read(&mut buf).await;
                (r.map(|n| buf[..n].to_vec()), t0.elapsed())
            });
            tokio::time::sleep(Duration::from_secs(secs)).await;
            if reader.is_finished() {
                log!(who, "reader ALREADY ENDED during idle: {:?}", reader.await.unwrap());
                return;
            }
            let w = wr.write_all(b"ping-after-idle").await;
            let _ = wr.flush().await;
            log!(who, "wrote after {}s idle -> {w:?}", t0.elapsed().as_secs());
            let (r, el) = reader.await.unwrap();
            log!(who, "echo read +{}ms -> {:?}", el.as_millis(), r.map(|v| String::from_utf8_lossy(&v).to_string()));
        }
        // ev <mode> [unread]: connect, read hello, optionally send data the server never reads, read to end.
        "ev" => {
            let mode = args[0].clone();
            let unread = args.get(1).map(String::as_str) == Some("unread");
            let c = build_client(&dir, false, true);
            let Some(mut up) = upgrade(&c, &dir, &mode, who).await else { return };
            let mut buf = [0u8; 64];
            let r = up.read(&mut buf).await;
            log!(who, "first read -> {} {:?}", describe(&r), r.as_ref().ok().map(|n| String::from_utf8_lossy(&buf[..*n]).to_string()));
            if unread {
                let w = up.write_all(b"unread-data").await;
                let _ = up.flush().await;
                log!(who, "sent data the server never reads -> {w:?}");
            }
            read_to_end_report(&mut up, who).await;
        }
        // halfclose: write-shutdown then keep reading
        "halfclose" => {
            let c = build_client(&dir, false, true);
            let Some(mut up) = upgrade(&c, &dir, "halfclose", who).await else { return };
            let mut buf = [0u8; 64];
            let r = up.read(&mut buf).await;
            log!(who, "first read -> {}", describe(&r));
            let w = up.shutdown().await;
            log!(who, "client write-shutdown (half-close) -> {w:?}");
            read_to_end_report(&mut up, who).await;
        }
        // hold: connect, announce, read until end; used with kill -9 and graceful. Also writes a probe every 5s.
        "hold" => {
            let c = build_client(&dir, false, true);
            let Some(up) = upgrade(&c, &dir, "hold", who).await else { return };
            let (mut rd, mut wr) = tokio::io::split(up);
            let mut buf = [0u8; 64];
            let r = rd.read(&mut buf).await;
            log!(who, "first read -> {}", describe(&r));
            let t0 = std::time::Instant::now();
            let quiet = args.first().map(String::as_str) == Some("quiet");
            let writer = tokio::spawn(async move {
                if quiet {
                    std::future::pending::<()>().await;
                }
                let mut i = 0;
                loop {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    i += 1;
                    let w = wr.write_all(format!("beat{i}").as_bytes()).await;
                    let f = wr.flush().await;
                    log!("client[hold]", "heartbeat {i} write -> {w:?} flush {f:?}");
                    if w.is_err() { return; }
                }
            });
            loop {
                let r = rd.read(&mut buf).await;
                log!(who, "read +{}ms -> {} {:?}", t0.elapsed().as_millis(), describe(&r), r.as_ref().ok().map(|n| String::from_utf8_lossy(&buf[..*n]).to_string()));
                match r { Ok(n) if n > 0 => continue, _ => break }
            }
            writer.abort();
        }
        // h2default: client without http1_only; what does an upgrade request get?
        "h2default" => {
            let c = build_client(&dir, false, false);
            let _ = upgrade(&c, &dir, "echo", who).await;
        }
        other => log!(who, "unknown scenario {other}"),
    }
    log!(who, "DONE");
}

#[tokio::main]
async fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let a: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&a[2]);
    match a[1].as_str() {
        "server" => server(dir).await,
        "client" => client(dir, a[3].clone(), a[4..].to_vec()).await,
        _ => panic!("usage"),
    }
}
