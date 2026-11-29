//! V1 host harness. Real production-init guest (kit), real vhost-vsock, guest program connects to
//! the host over AF_VSOCK; the host-side accepted socket is driven exactly as `HostGuestStream`
//! drives V_h (AsyncFd + recv/send MSG_DONTWAIT). Candidate A = leg-S shape (one task, biased
//! select, inline write_all). Candidate B = two independent pumps over the same fd.
#[path = "../stream.rs"]
mod stream;
use overdrive_core::guest_transport::GuestCid;
use overdrive_testing::guest_kit::cid_bands::GUEST_BENCHMARK;
use overdrive_testing::guest_kit::{GuestFile, GuestImageSpec, GuestKit, WorkDir};
use overdrive_testing::guest_lane::run_in_guest_program;
use overdrive_testing::vm_fixture::default_staging_root;
use overdrive_testing::vsock::{VMADDR_CID_ANY, VMADDR_PORT_ANY, VsockListener};
use sha2::{Digest, Sha256};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use stream::*;
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const GUEST_BIN: &str = "/opt/duplex/guestside";
const CHUNK: usize = 16 * 1024; // leg-S relay buffer size (inbound.rs)

/// Probe-local copy of the HostGuestStream read/write/shutdown_write core (host.rs:1044+),
/// minus the forwarder watch. `&self` so candidate B can share it between two tasks.
struct GuestIo {
    fd: AsyncFd<OwnedFd>,
}
impl GuestIo {
    fn new(fd: OwnedFd) -> io::Result<Self> {
        unsafe {
            let fl = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, fl | libc::O_NONBLOCK);
        }
        Ok(Self { fd: AsyncFd::new(fd)? })
    }
    async fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let mut g = self.fd.readable().await?;
            if let Ok(r) = g.try_io(|f| {
                let r = unsafe {
                    libc::recv(f.get_ref().as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT)
                };
                if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r as usize) }
            }) {
                return r;
            }
        }
    }
    async fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        let mut w = 0;
        while w < bytes.len() {
            let mut g = self.fd.writable().await?;
            match g.try_io(|f| {
                let r = unsafe {
                    libc::send(
                        f.get_ref().as_raw_fd(),
                        bytes[w..].as_ptr().cast(),
                        bytes.len() - w,
                        libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                    )
                };
                if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r as usize) }
            }) {
                Ok(Ok(0)) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(Ok(n)) => w += n,
                Ok(Err(e)) => return Err(e),
                Err(_) => {}
            }
        }
        Ok(())
    }
    fn shutdown_write(&self) {
        unsafe { libc::shutdown(self.fd.get_ref().as_raw_fd(), libc::SHUT_WR) };
    }
}

/// Candidate A: the leg-S relay shape, one task (mtls/inbound.rs `relay_guest_stream`):
/// biased select over client-read and guest-read, each write awaited inline.
async fn relay_serial(mut client: TcpStream, guest: Arc<GuestIo>, biased: bool) {
    let (mut cb, mut gb) = (vec![0u8; CHUNK], vec![0u8; CHUNK]);
    let (mut c_open, mut g_open) = (true, true);
    enum Ev {
        C(io::Result<usize>),
        G(io::Result<usize>),
    }
    while c_open || g_open {
        let ev = if biased {
            tokio::select! {
                biased;
                r = client.read(&mut cb), if c_open => Ev::C(r),
                r = guest.read(&mut gb), if g_open => Ev::G(r),
            }
        } else {
            // A2: same relay, fair (random-order) select instead of leg-S's `biased;`.
            tokio::select! {
                r = client.read(&mut cb), if c_open => Ev::C(r),
                r = guest.read(&mut gb), if g_open => Ev::G(r),
            }
        };
        match ev {
            Ev::C(Ok(0)) => {
                c_open = false;
                guest.shutdown_write();
            }
            Ev::C(Ok(n)) => {
                if guest.write_all(&cb[..n]).await.is_err() {
                    return;
                }
            }
            Ev::G(Ok(0)) => {
                g_open = false;
                let _ = client.shutdown().await;
            }
            Ev::G(Ok(n)) => {
                if client.write_all(&gb[..n]).await.is_err() {
                    return;
                }
            }
            Ev::C(Err(_)) | Ev::G(Err(_)) => return,
        }
    }
}

/// Candidate B: two independent pumps over the same guest fd (probe-local split).
fn relay_split(client: TcpStream, guest: Arc<GuestIo>) -> Vec<tokio::task::JoinHandle<()>> {
    let (mut cr, mut cw) = client.into_split();
    let g1 = guest.clone();
    let up = tokio::spawn(async move {
        let mut b = vec![0u8; CHUNK];
        loop {
            match cr.read(&mut b).await {
                Ok(0) => {
                    g1.shutdown_write();
                    return;
                }
                Ok(n) => {
                    if g1.write_all(&b[..n]).await.is_err() {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    });
    let down = tokio::spawn(async move {
        let mut b = vec![0u8; CHUNK];
        loop {
            match guest.read(&mut b).await {
                Ok(0) => {
                    let _ = cw.shutdown().await;
                    return;
                }
                Ok(n) => {
                    if cw.write_all(&b[..n]).await.is_err() {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    });
    vec![up, down]
}

#[derive(Clone, Copy, PartialEq)]
enum Cand {
    A,
    A2,
    B,
}
impl Cand {
    fn name(self) -> &'static str {
        match self { Cand::A => "A-serial-leg-S-biased", Cand::A2 => "A2-serial-fair-select", Cand::B => "B-two-pumps" }
    }
}

fn rusage() -> (f64, f64) {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
    (t(u.ru_utime), t(u.ru_stime))
}

async fn loopback_pair() -> (TcpStream, TcpStream) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    let (c, s) = tokio::join!(TcpStream::connect(a), l.accept());
    let (c, s) = (c.unwrap(), s.unwrap().0);
    c.set_nodelay(true).unwrap();
    s.set_nodelay(true).unwrap();
    (c, s)
}

fn start_relay(c: Cand, srv: TcpStream, guest: Arc<GuestIo>) -> Vec<tokio::task::JoinHandle<()>> {
    match c {
        Cand::A => vec![tokio::spawn(relay_serial(srv, guest, true))],
        Cand::A2 => vec![tokio::spawn(relay_serial(srv, guest, false))],
        Cand::B => relay_split(srv, guest),
    }
}

/// Runs one guest scenario: spawns the guest on a thread, accepts its vsock connection, hands the
/// accepted fd to `drive`, then collects the guest console.
fn with_guest<F, Fut>(
    kit: &GuestKit,
    spec: &GuestImageSpec,
    cid_idx: u32,
    program: impl FnOnce(u32) -> Vec<String>,
    rt: &tokio::runtime::Runtime,
    drive: F,
) -> String
where
    F: FnOnce(OwnedFd) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let listener = VsockListener::bind(VMADDR_CID_ANY, VMADDR_PORT_ANY).expect("vsock bind");
    let port = listener.port();
    let argv = program(port);
    let work = WorkDir::create(&default_staging_root(), "operator-tunnel-duplex").expect("workdir");
    let cid: GuestCid = GUEST_BENCHMARK.cid(cid_idx);
    let kit2 = kit.clone();
    let spec2 = spec.clone();
    let wp = work.path().to_path_buf();
    let h = std::thread::spawn(move || run_in_guest_program(&kit2, &spec2, &argv, cid, &wp, Duration::from_secs(400)));
    let t = Instant::now();
    let acc = listener.accept_within(Duration::from_secs(150)).expect("accept");
    let Some((stream, peer)) = acc else { panic!("guest never connected (150s)") };
    println!("  guest connected after {:?} peer_cid={}", t.elapsed(), peer.cid);
    let fd: OwnedFd = unsafe { OwnedFd::from_raw_fd(libc::dup(std::os::fd::AsRawFd::as_raw_fd(&std::os::fd::AsFd::as_fd(&stream)))) };
    drop(stream);
    rt.block_on(drive(fd));
    match h.join().expect("guest thread") {
        Ok(run) => {
            println!("  guest exit={:?}", run.exit.as_ref().map_err(|e| e.to_string()));
            run.console
        }
        Err(e) => panic!("run_in_guest_program: {e}"),
    }
}

fn console_lines(console: &str, prefix: &str) {
    for l in console.lines().filter(|l| l.contains(prefix)) {
        println!("  console| {}", l.trim());
    }
}

fn early(kit: &GuestKit, spec: &GuestImageSpec, cand: Cand, idx: u32, rt: &tokio::runtime::Runtime) {
    const HEAD: usize = 64 * 1024;
    const REPLY: u64 = 64 * 1024 * 1024;
    const WINDOW: u64 = 20;
    println!("=== EARLY-RESPONDER candidate={} head={HEAD}B reply={}MiB window={WINDOW}s", cand.name(), REPLY >> 20);
    let console = with_guest(
        kit,
        spec,
        idx,
        |p| {
            vec![
                GUEST_BIN.into(),
                "early".into(),
                p.to_string(),
                HEAD.to_string(),
                REPLY.to_string(),
                (WINDOW + 8).to_string(),
            ]
        },
        rt,
        |fd| async move {
            let guest = Arc::new(GuestIo::new(fd).unwrap());
            let (cli, srv) = loopback_pair().await;
            let tasks = start_relay(cand, srv, guest);
            let (mut cr, mut cw) = cli.into_split();
            let sent = Arc::new(AtomicU64::new(0));
            let recv = Arc::new(AtomicU64::new(0));
            let (s2, r2) = (sent.clone(), recv.clone());
            let wt = tokio::spawn(async move {
                let mut g = Gen::new(SEED_CLIENT_TO_GUEST);
                let mut b = vec![0u8; 64 * 1024];
                loop {
                    g.fill(&mut b);
                    if cw.write_all(&b).await.is_err() {
                        return;
                    }
                    s2.fetch_add(b.len() as u64, Ordering::Relaxed);
                }
            });
            let rt_ = tokio::spawn(async move {
                let mut b = vec![0u8; 64 * 1024];
                loop {
                    match cr.read(&mut b).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            r2.fetch_add(n as u64, Ordering::Relaxed);
                        }
                    }
                }
            });
            let t = Instant::now();
            let mut first: Option<f64> = None;
            let mut full: Option<f64> = None;
            for s in 1..=WINDOW {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let (sn, rv) = (sent.load(Ordering::Relaxed), recv.load(Ordering::Relaxed));
                if first.is_none() && rv > 0 {
                    first = Some(t.elapsed().as_secs_f64());
                }
                if full.is_none() && rv >= REPLY {
                    full = Some(t.elapsed().as_secs_f64());
                }
                println!("  t={s:>2}s client_bytes_accepted_by_relay={sn:>11} reply_bytes_delivered={rv:>10}");
            }
            let rv = recv.load(Ordering::Relaxed);
            println!(
                "  RESULT cand={} reply_delivered={rv}/{REPLY} first_reply_byte_at={first:?} full_reply_at={full:?} client_still_sending={}",
                cand.name(),
                !wt.is_finished()
            );
            wt.abort();
            for t in tasks {
                t.abort();
            }
            rt_.abort();
        },
    );
    console_lines(&console, "GUEST");
}

fn bulk(kit: &GuestKit, spec: &GuestImageSpec, cand: Cand, idx: u32, rt: &tokio::runtime::Runtime, mib: u64) {
    let n = mib << 20;
    println!("=== BULK-BOTH-WAYS candidate={} {mib}MiB each way concurrently", cand.name());
    let mut host_res: Option<(f64, f64, f64, String, String, u64)> = None;
    let hr = &mut host_res;
    let console = with_guest(
        kit,
        spec,
        idx,
        |p| vec![GUEST_BIN.into(), "bulk".into(), p.to_string(), n.to_string()],
        rt,
        |fd| async move {
            let guest = Arc::new(GuestIo::new(fd).unwrap());
            let (cli, srv) = loopback_pair().await;
            let tasks = start_relay(cand, srv, guest);
            let (mut cr, mut cw) = cli.into_split();
            let (u0, s0) = rusage();
            let t = Instant::now();
            let wt = tokio::spawn(async move {
                let mut g = Gen::new(SEED_CLIENT_TO_GUEST);
                let mut h = Sha256::new();
                let mut b = vec![0u8; 64 * 1024];
                let mut left = n;
                while left > 0 {
                    let k = left.min(b.len() as u64) as usize;
                    g.fill(&mut b[..k]);
                    h.update(&b[..k]);
                    cw.write_all(&b[..k]).await.unwrap();
                    left -= k as u64;
                }
                let _ = cw.shutdown().await;
                (hex(&h.finalize()), Instant::now())
            });
            let rt_ = tokio::spawn(async move {
                let mut b = vec![0u8; 64 * 1024];
                let mut h = Sha256::new();
                let mut got = 0u64;
                while got < n {
                    match tokio::time::timeout(Duration::from_secs(120), cr.read(&mut b)).await {
                        Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                        Ok(Ok(k)) => {
                            h.update(&b[..k]);
                            got += k as u64;
                        }
                    }
                }
                (hex(&h.finalize()), got, Instant::now())
            });
            let (txh, tx_done) = wt.await.unwrap();
            let (rxh, got, rx_done) = rt_.await.unwrap();
            let (u1, s1) = rusage();
            *hr = Some((
                tx_done.duration_since(t).as_secs_f64(),
                rx_done.duration_since(t).as_secs_f64(),
                (u1 - u0) + (s1 - s0),
                txh,
                rxh,
                got,
            ));
            for t in tasks {
                t.abort();
            }
        },
    );
    let (txs, rxs, cpu, txh, rxh, got) = host_res.expect("host result");
    println!("  HOST cand={} client_tx_done={txs:.2}s client_rx_done={rxs:.2}s rx_bytes={got}/{n} process_cpu={cpu:.2}s (user+sys incl. client gen+sha256, identical work across candidates)", cand.name());
    println!("  HOST client_tx_sha256={txh}");
    println!("  HOST client_rx_sha256={rxh}");
    console_lines(&console, "GUEST_RESULT");
    let g = console.lines().find(|l| l.contains("GUEST_RESULT")).unwrap_or("");
    let field = |k: &str| g.split_whitespace().find_map(|w| w.strip_prefix(k)).unwrap_or("?").to_string();
    println!("  VERIFY guest_rx_sha256==client_tx_sha256: {}", field("rx_sha256=") == txh);
    println!("  VERIFY client_rx_sha256==guest_tx_sha256: {}", field("tx_sha256=") == rxh);
    println!("  VERIFY rx_bytes complete both ways: host={} guest={}", got == n, field("rx_bytes=") == n.to_string());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let guest_bin = PathBuf::from(args.get(1).expect("guestside binary path"));
    let which = args.get(2).map(String::as_str).unwrap_or("all");
    let mib: u64 = std::env::var("BULK_MIB").ok().and_then(|v| v.parse().ok()).unwrap_or(512);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
    let kit = GuestKit::provision(&default_staging_root())
        .expect("GuestKit::provision (run `cargo xtask guest-kit-prepare` first)");
    println!("kernel_release={}", kit.kernel_release);
    let mut spec = GuestImageSpec::benchmark();
    spec.extra.push(GuestFile { host: guest_bin, guest: GUEST_BIN.into(), with_shared_libraries: true });
    let mut idx = 0;
    let mut next = || {
        idx += 1;
        idx
    };
    if which == "all" || which == "early" {
        early(&kit, &spec, Cand::A, next(), &rt);
        early(&kit, &spec, Cand::A2, next(), &rt);
        early(&kit, &spec, Cand::B, next(), &rt);
    }
    if which == "all" || which == "bulk" {
        bulk(&kit, &spec, Cand::A, next(), &rt, mib);
        bulk(&kit, &spec, Cand::A2, next(), &rt, mib);
        bulk(&kit, &spec, Cand::B, next(), &rt, mib);
    }
}
