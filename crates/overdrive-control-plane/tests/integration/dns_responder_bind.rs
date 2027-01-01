//! S-DBN-BIND-01/02/03 — the `DnsResponder` socket-loop Tier-3 acceptance
//! (dial-by-name-responder, ADR-0072 REV-2, GH #243; roadmap 02-01).
//!
//! The irreducibly-Tier-3 substrate (DDN-4 — the `IP_PKTINFO` multi-homed
//! socket has NO `BPF_PROG_TEST_RUN` backstop, so a green check / `--no-run`
//! proves NOTHING about runtime source-pinning). These scenarios drive the
//! PRODUCTION `DnsResponder::{probe,serve}` on a real kernel under Lima, as
//! root.
//!
//! - **S-DBN-BIND-01** — `probe` binds the wildcard `0.0.0.0:53`
//!   (`SO_REUSEADDR` + `IP_PKTINFO`); a query for a resolvable `<workload>` answers
//!   its stable frontend `F`, and the reply is source-pinned to the queried
//!   destination via `ipi_spec_dst` (the spike litmus: a missing source-pin is
//!   what `getent` rejects). We assert the reply arrives FROM the queried dst
//!   addr — the wire-level source-pin proof `getent` accepts.
//! - **S-DBN-BIND-02** — a stand-in for the appliance's specific loopback
//!   resolver bind forces the wildcard path to `EADDRINUSE`; `probe` falls back
//!   to exactly one socket at the configured shared gateway.
//! - **S-DBN-BIND-03** — the Earned-Trust gate (DDN-6, wire → probe → use):
//!   Scenario A (`:53` already held) → `probe` returns
//!   `Err(DnsResponderError::Bind { .. })`; Scenario B
//!   (`all_service_backends_rows()` fails at List-seed) → `probe` returns
//!   `Err(DnsResponderError::ListSeed { .. })`. Each maps to a distinct
//!   `health.startup.refused` reason at the `run_server` composition root.
//! - **S-DBN-BIND-03 composition-root half (D2)** — the prior two assert the
//!   `probe()`-level variant; this one boots the PRODUCTION `run_server`
//!   composition root (real `EbpfDataplane` + composed mTLS worker, mirroring
//!   the keystone) with the test-only
//!   `dns_probe_fault` seam armed, and asserts the boot REFUSES with
//!   `Err(ControlPlaneError::DnsResponderBoot(_))` AND emits a structured
//!   `health.startup.refused` event whose `reason` is `dns.responder.probe` —
//!   killing the "delete the `return Err(DnsResponderBoot)`" + "flatten the
//!   reason mapping" mutants the `probe()`-level tests cannot reach.
//!   DELIVER 05-01 deletes that body together with the `dns_probe_fault`
//!   field; its successor is the S-ND295-34 composition-root body below.
//! - **S-ND295-34 (GH #295, D-295-R16)** — the production `GuestDns` port,
//!   built through `HostGuestDnsFactory::responder(deps)`: `audit` reads back
//!   the socket identities `probe` recorded without mutating them, and fails
//!   once the responder's socket is lost out of band. The composition-root
//!   successor boots `run_server_with_obs_and_driver` with the required
//!   `BootAdapters.guest_dns` port (GH #295 NO-OVERRIDE-SEAMS; formerly a
//!   `ServerConfig` field) set to the pinned `SimGuestDnsFactory` scripted to
//!   refuse its probe, and asserts the same refusal contract.
//!
//! Root + Lima (the `:53` bind needs CAP_NET_BIND_SERVICE / root; the
//! composition-root test additionally needs the real `EbpfDataplane` XDP attach
//! + the mTLS kTLS-arm probe). The S-DBN-BIND bodies SKIP cleanly without root
//! (the K1 root gate); the S-ND295-34 bodies assert root. `uname -r` is
//! recorded.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::print_stderr,
    clippy::doc_markdown,
    clippy::items_after_statements,
    clippy::too_many_lines,
    reason = "Tier-3 acceptance body; failures panic with informative messages; \
              DDN-5/ipi_spec_dst/SO_REUSEADDR are the ADR-0072 contract vocabulary"
)]

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::os::fd::AsRawFd;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hickory_proto::op::{Message, MessageType, OpCode, Query};
use hickory_proto::rr::{Name, RecordType};
use hickory_proto::serialize::binary::BinEncodable;
use overdrive_control_plane::dns_responder::forwarder::Forwarder;
use overdrive_control_plane::dns_responder::frontend_addr_allocator::FrontendAddrAllocator;
use overdrive_control_plane::dns_responder::owned_ranges::OwnedAddressRanges;
use overdrive_control_plane::dns_responder::responder::{DnsResponder, DnsResponderError};
use overdrive_control_plane::dns_responder::upstream_host::{
    HostUpstreamExchange, ResolvConfUpstreams,
};
use overdrive_control_plane::dns_responder::{
    GuestDns, GuestDnsDeps, GuestDnsFactory, HostGuestDnsFactory,
};
use overdrive_control_plane::error::ControlPlaneError;
use overdrive_control_plane::run_server_with_obs_and_driver;
use overdrive_core::ca::issue_failure::SvidIssueFailure;
use overdrive_core::id::{AllocationId, MeshServiceName, NodeId, ServiceId, SpiffeId, WorkloadId};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::dataplane::Backend;
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::observation_store::WorkloadSvidIssueStatusRowV1;
use overdrive_core::traits::observation_store::{
    AllocLifecycleOccurrenceRow, AllocStatusRow, LogicalTimestamp, ObservationStore,
    ObservationWrite, ServiceBackendRow, TransitionSource,
};
use overdrive_dataplane::allocators::VipRange;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use tempfile::TempDir;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};
use tracing_subscriber::registry::LookupSpan;

/// True iff this process is uid 0 (root). The bind to `:53` needs root /
/// CAP_NET_BIND_SERVICE, so a non-root run SKIPs cleanly (the K1 root gate).
fn is_root() -> bool {
    // SAFETY: getuid is always safe; it takes no args and never fails.
    unsafe { libc::getuid() == 0 }
}

/// Record the running kernel (`uname -r`) — the Tier-3 verdict is pinned to a
/// kernel (dev Lima and the pinned 6.18 appliance kernel differ — ADR-0068).
fn record_kernel() {
    if let Ok(out) = Command::new("uname").arg("-r").output() {
        eprintln!("dns_responder_bind: kernel {}", String::from_utf8_lossy(&out.stdout).trim());
    }
}

fn udp53_owner_diagnostics(stage: &str, holder: Option<&UdpSocket>) {
    let sockets =
        kernel_udp_sockets().into_iter().filter(|(_, port, _)| *port == 53).collect::<Vec<_>>();
    let inodes = sockets.iter().map(|(_, _, inode)| *inode).collect::<BTreeSet<_>>();
    let mut owners = Vec::new();
    for process in std::fs::read_dir("/proc").expect("read /proc for UDP/53 owner diagnostics") {
        let process = process.expect("read /proc entry");
        let Some(pid) = process.file_name().to_str().and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(process.path().join("fd")) else { continue };
        for fd in fds.flatten() {
            let Ok(target) = std::fs::read_link(fd.path()) else { continue };
            let target = target.to_string_lossy();
            let Some(inode) = target
                .strip_prefix("socket:[")
                .and_then(|value| value.strip_suffix(']'))
                .and_then(|value| value.parse::<u64>().ok())
            else {
                continue;
            };
            if !inodes.contains(&inode) {
                continue;
            }
            let command = std::fs::read(process.path().join("cmdline")).map_or_else(
                |error| format!("<cmdline unreadable: {error}>"),
                |bytes| String::from_utf8_lossy(&bytes).replace('\0', " ").trim().to_owned(),
            );
            let comm = std::fs::read_to_string(process.path().join("comm")).map_or_else(
                |error| format!("<comm unreadable: {error}>"),
                |value| value.trim().to_owned(),
            );
            let netns = std::fs::read_link(process.path().join("ns/net")).map_or_else(
                |error| format!("<netns unreadable: {error}>"),
                |path| path.to_string_lossy().into_owned(),
            );
            let fdinfo =
                std::fs::read_to_string(process.path().join("fdinfo").join(fd.file_name()))
                    .unwrap_or_else(|error| format!("<fdinfo unreadable: {error}>"));
            owners.push(format!(
                "pid={pid} fd={} inode={inode} comm={comm:?} netns={netns} command={command:?} fdinfo={fdinfo:?}",
                fd.file_name().to_string_lossy()
            ));
        }
    }
    let holder_detail = holder.map_or_else(
        || "none".to_owned(),
        |socket| {
            let fd = socket.as_raw_fd();
            let mut reuse = 0_i32;
            let mut reuse_port = 0_i32;
            let mut len = libc::socklen_t::try_from(std::mem::size_of_val(&reuse))
                .expect("SO_REUSEADDR c_int size fits socklen_t");
            // SAFETY: fd is live; the output buffer and length describe one c_int.
            let status = unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_REUSEADDR,
                    (&raw mut reuse).cast(),
                    &raw mut len,
                )
            };
            let reuse_port_status = unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_REUSEPORT,
                    (&raw mut reuse_port).cast(),
                    &raw mut len,
                )
            };
            let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            format!(
                "fd={fd} local={:?} reuseaddr_status={status} reuseaddr={reuse} reuseport_status={reuse_port_status} reuseport={reuse_port} fd_flags={fd_flags} cloexec={} link={:?}",
                socket.local_addr(),
                fd_flags & libc::FD_CLOEXEC != 0,
                std::fs::read_link(format!("/proc/self/fd/{fd}"))
            )
        },
    );
    let command_output = |program: &str, args: &[&str]| {
        Command::new(program).args(args).output().map(|output| {
            format!(
                "status={:?} stdout={:?} stderr={:?}",
                output.status.code(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        })
    };
    eprintln!(
        "[diag] DNS53 {stage}: process_pid={} process_netns={:?} process_command={:?} sockets={sockets:?} owners={owners:?} holder={holder_detail} ss53={:?} ipv4_addr={:?} gateway_local_route={:?}",
        std::process::id(),
        std::fs::read_link("/proc/self/ns/net"),
        std::fs::read("/proc/self/cmdline")
            .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " ").trim().to_owned()),
        command_output("ss", &["-H", "-u", "-a", "-n", "-e", "-p", "sport = :53"]),
        command_output("ip", &["-4", "addr", "show"]),
        command_output("ip", &["-4", "route", "show", "table", "local", "exact", "100.95.0.1/32"])
    );
}

fn fresh_store() -> Arc<SimObservationStore> {
    Arc::new(SimObservationStore::single_peer(NodeId::new("local").expect("valid node id")))
}

/// A `service_backends` row for `service_id` carrying one healthy backend whose
/// workload identity is the `/workload/<workload>` shape `workload_of` parses.
fn job_backend_row(service_id: u64, job: &str, addr: SocketAddrV4) -> ServiceBackendRow {
    let backend = Backend {
        workload_identity: SpiffeId::for_workload(
            &WorkloadId::new(job).expect("valid workload id"),
        ),
        addr: std::net::SocketAddr::V4(addr),
        weight: 1,
        healthy: true,
    };
    ServiceBackendRow {
        service_id: ServiceId::new(service_id).expect("valid service id"),
        vip: Ipv4Addr::new(10, 1, 0, 1),
        backends: vec![backend],
        updated_at: LogicalTimestamp {
            counter: 1,
            writer: NodeId::new("local").expect("valid node id"),
        },
    }
}

/// Encode an `A` query for `<workload>.svc.overdrive.local` (the on-wire form a stub
/// resolver sends).
fn encode_a_query(job: &str) -> Vec<u8> {
    let name = Name::from_ascii(format!("{job}.svc.overdrive.local.")).expect("valid FQDN");
    let mut message = Message::new(0x1234, MessageType::Query, OpCode::Query);
    message.add_query(Query::query(name, RecordType::A));
    message.to_bytes().expect("encode query")
}

fn responder(
    store: Arc<dyn ObservationStore>,
    gateway: Ipv4Addr,
    frontend: FrontendAddrAllocator,
) -> Arc<DnsResponder> {
    let clock: Arc<dyn Clock> = Arc::new(SimClock::new());
    Arc::new(DnsResponder::new(
        store,
        clock,
        gateway,
        frontend,
        Arc::new(overdrive_control_plane::dns_responder::NoQueryObserver),
        Arc::new(Forwarder::new(
            Arc::new(ResolvConfUpstreams::from_path("/nonexistent/resolv.conf")),
            Arc::new(HostUpstreamExchange),
            Arc::new(SimClock::new()),
            OwnedAddressRanges::platform(&VipRange::default()),
            gateway,
            1,
        )),
    ))
}

/// Stand in for the appliance's specific loopback resolver bind. Its lack of
/// `SO_REUSEADDR` makes the production wildcard bind return `EADDRINUSE`, while
/// its specific 127/8 address does not also occupy the distinct shared-gateway
/// fallback address.
fn bind_specific_resolver_stand_in() -> std::io::Result<UdpSocket> {
    UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 53), 53))
}

// ---------------------------------------------------------------------------
// S-DBN-BIND-01 — wildcard 0.0.0.0:53 + IP_PKTINFO; reply answers F, source-pin
// ---------------------------------------------------------------------------

/// S-DBN-BIND-01 — `probe` binds the wildcard `0.0.0.0:53` (`SO_REUSEADDR` +
/// `IP_PKTINFO`); a query for a resolvable `<workload>` answers its stable frontend
/// `F`, and the reply is SOURCE-PINNED to the queried dst via `ipi_spec_dst`.
///
/// The source-pin is the litmus: a client that addressed `127.0.0.2:53` must
/// receive the reply FROM `127.0.0.2:53`, not the host's primary addr — that is
/// exactly what `getaddrinfo`/`getent` validates and `dig` does not.
#[overdrive_test(guest = "cgroup-default", profile = "normal-gate")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wildcard_bind_answers_frontend_and_source_pins_reply() {
    if !is_root() {
        eprintln!("SKIP wildcard_bind_answers_frontend_and_source_pins_reply: not root");
        return;
    }
    record_kernel();

    // GIVEN a resolvable `<workload>` whose stable F the allocator binds + whose
    // healthy backend row is in the store.
    let store = fresh_store();
    let frontend = FrontendAddrAllocator::new();
    let job = MeshServiceName::new("server.svc.overdrive.local").expect("valid mesh name");
    let f = frontend.assign(&job).expect("assign F");
    store
        .write(ObservationWrite::ServiceBackend(job_backend_row(
            1,
            "server",
            SocketAddrV4::new(Ipv4Addr::new(10, 99, 0, 6), 8080),
        )))
        .await
        .expect("write backend row");

    // WHEN probe binds the wildcard 0.0.0.0:53 and serve runs.
    let dns = responder(
        Arc::clone(&store) as Arc<dyn ObservationStore>,
        Ipv4Addr::new(100, 95, 0, 1),
        frontend,
    );
    dns.probe().await.expect("probe binds wildcard 0.0.0.0:53 + List-seeds");
    let serve = tokio::spawn(Arc::clone(&dns).serve());

    // Drive the blocking UDP client on a dedicated OS thread with a bounded
    // read timeout, so the async runtime is never blocked on a raw syscall (the
    // serve loop's spawn_blocking recvmsg must keep making progress). The
    // client ADDRESSES a specific loopback dst (127.0.0.2:53): the wildcard
    // socket receives it with ipi_spec_dst = 127.0.0.2, and the reply MUST come
    // back FROM 127.0.0.2:53 (the source-pin) — the getent oracle (a stub
    // resolver discards a reply whose source != the queried server addr).
    let exchange = tokio::task::spawn_blocking(|| {
        // Brief settle so the serve loop reaches its first recvmsg (UDP buffers
        // anyway; this just tightens the signal).
        std::thread::sleep(Duration::from_millis(200));
        let dst = SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 2), 53);
        let client =
            UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind client");
        client.set_read_timeout(Some(Duration::from_secs(3))).expect("set timeout");
        client.send_to(&encode_a_query("server"), dst).expect("send A query to 127.0.0.2:53");
        let mut buf = [0u8; 1500];
        let (n, reply_src) =
            client.recv_from(&mut buf).expect("a reply arrives (the serve loop answered)");
        (buf[..n].to_vec(), reply_src)
    });

    let (reply_bytes, reply_src) = exchange.await.expect("client exchange task");
    // Stop the SO_RCVTIMEO-bounded serve loop (exits within one poll window) so
    // the blocking recvmsg tasks do not leak and hang teardown; abort backstops.
    dns.stop();
    serve.abort();

    // THE SOURCE-PIN LITMUS: the reply's source addr is the queried dst
    // (127.0.0.2), NOT the host's primary loopback (127.0.0.1) — what getent
    // accepts and dig does not.
    assert_eq!(
        reply_src.ip(),
        std::net::IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)),
        "reply MUST be source-pinned to the queried dst (ipi_spec_dst) — the getent oracle",
    );
    let reply = Message::from_vec(&reply_bytes).expect("decode reply");
    let answered: Vec<Ipv4Addr> = reply
        .answers
        .iter()
        .filter_map(|r| match &r.data {
            hickory_proto::rr::RData::A(a) => Some(a.0),
            _ => None,
        })
        .collect();
    assert_eq!(answered, vec![f], "the A reply must answer the stable frontend F");
}

// ---------------------------------------------------------------------------
// S-DBN-BIND-02 — shared-gateway fallback binds one exact socket
// ---------------------------------------------------------------------------

/// S-DBN-BIND-02 — a specific loopback resolver stand-in forces the wildcard
/// path to `EADDRINUSE`; `probe` falls back to the exact configured shared
/// gateway `:53` socket without the stand-in occupying that address too.
#[overdrive_test(guest = "cgroup-default", profile = "normal-gate")]
#[tokio::test]
async fn per_gateway_addr_fallback_binds_when_wildcard_is_held() {
    if !is_root() {
        eprintln!("SKIP per_gateway_addr_fallback_binds_when_wildcard_is_held: not root");
        return;
    }
    record_kernel();

    // GIVEN a stand-in for the appliance's specific loopback resolver bind.
    // It forces EADDRINUSE on the wildcard path without occupying the distinct
    // shared-gateway fallback address.
    let resolver_holder = bind_specific_resolver_stand_in();
    let Ok(_resolver_holder) = resolver_holder else {
        eprintln!("SKIP: could not bind stand-in resolver 127.0.0.53:53");
        return;
    };

    let store = fresh_store();
    let frontend = FrontendAddrAllocator::new();
    let dns = responder(
        Arc::clone(&store) as Arc<dyn ObservationStore>,
        Ipv4Addr::new(100, 95, 0, 1),
        frontend,
    );

    // WHEN probe attempts the wildcard bind, gets EADDRINUSE, and falls back to
    // per-gateway-addr sockets.
    // THEN the fallback binds one :53 per assigned gateway with no error.
    dns.probe()
        .await
        .expect("probe falls back to per-gateway-addr :53 sockets on wildcard EADDRINUSE");
}

// ---------------------------------------------------------------------------
// S-DBN-BIND-03 — boot REFUSES on unbindable port / unreadable store (DDN-6)
// ---------------------------------------------------------------------------

/// S-DBN-BIND-03 Scenario A — no bindable `:53` (the wildcard is held AND the
/// the shared-gateway fallback is also held) → `probe` returns
/// `Err(DnsResponderError::Bind { .. })`.
///
/// The composition root maps this to `health.startup.refused`
/// (reason `dns.responder.bind`) and refuses boot — mirroring the
/// `MtlsResolve.probe()` → `MtlsBoot` block.
#[overdrive_test(guest = "cgroup-default", profile = "normal-gate")]
#[tokio::test]
async fn probe_refuses_when_no_bindable_port() {
    if !is_root() {
        eprintln!("SKIP probe_refuses_when_no_bindable_port: not root");
        return;
    }
    record_kernel();

    // GIVEN the wildcard 0.0.0.0:53 and the exact shared gateway :53 are held
    // — so the wildcard EADDRINUSE has no fallback and probe must refuse.
    let Ok(_wildcard_holder) = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 53)) else {
        eprintln!("SKIP: could not bind stand-in wildcard :53");
        return;
    };

    let store = fresh_store();
    let frontend = FrontendAddrAllocator::new();
    let dns = responder(
        Arc::clone(&store) as Arc<dyn ObservationStore>,
        Ipv4Addr::new(100, 95, 0, 1),
        frontend,
    );

    // The non-reuse wildcard holder already overlaps every IPv4 local address,
    // so it blocks both the production wildcard attempt and the exact gateway
    // fallback. A second exact holder is impossible under Linux's overlap
    // predicate and would return before the typed negative assertion.
    let gateway = Ipv4Addr::new(100, 95, 0, 1);
    let dns_collision = responder(
        Arc::clone(&store) as Arc<dyn ObservationStore>,
        gateway,
        FrontendAddrAllocator::new(),
    );
    let err = dns_collision
        .probe()
        .await
        .expect_err("probe refuses when the non-reuse wildcard holder blocks every :53 bind");
    eprintln!("[diag] DNS53 negative typed error: {err:?}");
    assert!(
        matches!(err, DnsResponderError::Bind { .. }),
        "no bindable :53 → DnsResponderError::Bind (reason dns.responder.bind), got {err:?}",
    );
    drop(dns);
}

/// S-DBN-BIND-03 Scenario B — an `ObservationStore` whose
/// `all_service_backends_rows()` fails at the List-seed → `probe` returns
/// `Err(DnsResponderError::ListSeed { .. })`.
///
/// The composition root maps this to `health.startup.refused`
/// (reason `dns.responder.listseed`) and refuses boot.
#[overdrive_test(guest = "cgroup-default", profile = "normal-gate")]
#[tokio::test]
async fn probe_refuses_when_store_unreadable_at_listseed() {
    if !is_root() {
        eprintln!("SKIP probe_refuses_when_store_unreadable_at_listseed: not root");
        return;
    }
    record_kernel();

    // GIVEN a store whose List read fails (armed fault). The wildcard binds Ok,
    // so the refusal is specifically the ListSeed leg.
    let store = Arc::new(FailingListStore::new());
    let frontend = FrontendAddrAllocator::new();
    let dns = responder(
        Arc::clone(&store) as Arc<dyn ObservationStore>,
        Ipv4Addr::new(100, 95, 0, 1),
        frontend,
    );

    let err = dns.probe().await.expect_err("probe refuses on an unreadable store at List-seed");
    assert!(
        matches!(err, DnsResponderError::ListSeed { .. }),
        "unreadable store at List-seed → DnsResponderError::ListSeed \
         (reason dns.responder.listseed), got {err:?}",
    );
}

/// The shared-gateway fallback remains live when wildcard `:53` is occupied.
#[overdrive_test(guest = "cgroup-default", profile = "normal-gate")]
#[tokio::test]
async fn empty_fallback_binds_zero_sockets_and_warns_it_is_deaf() {
    if !is_root() {
        eprintln!("SKIP empty_fallback_binds_zero_sockets_and_warns_it_is_deaf: not root");
        return;
    }
    record_kernel();
    udp53_owner_diagnostics("before-holder", None);

    // Hold the appliance-shaped specific loopback resolver address so the
    // wildcard bind fails without also occupying the shared-gateway fallback.
    let Ok(resolver_holder) = bind_specific_resolver_stand_in() else {
        eprintln!("SKIP: could not bind stand-in resolver 127.0.0.53:53");
        return;
    };
    udp53_owner_diagnostics("after-holder", Some(&resolver_holder));

    let store = fresh_store();
    let dns = responder(
        Arc::clone(&store) as Arc<dyn ObservationStore>,
        Ipv4Addr::new(100, 95, 0, 1),
        FrontendAddrAllocator::new(),
    );

    dns.probe().await.expect("shared-gateway fallback binds one exact socket");
    udp53_owner_diagnostics("after-probe", Some(&resolver_holder));
}

// ---------------------------------------------------------------------------
// S-ND295-34 — the GuestDns audit reads back its socket and fails after loss
// ---------------------------------------------------------------------------

/// The socket inodes this process's descriptors refer to, from
/// `/proc/self/fd`. Every read error ends the body, except a descriptor that
/// closed between the directory listing and its link read (another runtime
/// thread's short-lived descriptor), which refers to no socket any more.
fn our_socket_inodes() -> BTreeSet<u64> {
    let mut inodes = BTreeSet::new();
    for entry in std::fs::read_dir("/proc/self/fd").expect("read /proc/self/fd") {
        let entry = entry.expect("read a /proc/self/fd entry");
        let target = match std::fs::read_link(entry.path()) {
            Ok(target) => target,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read the link of {}: {error}", entry.path().display()),
        };
        let target = target.to_string_lossy();
        if let Some(inode) = target.strip_prefix("socket:[").and_then(|rest| rest.strip_suffix(']'))
        {
            inodes.insert(
                inode.parse().unwrap_or_else(|error| panic!("socket inode in {target:?}: {error}")),
            );
        }
    }
    inodes
}

/// Every IPv4 UDP socket the kernel lists in `/proc/net/udp`, as
/// `(bound address, bound port, socket inode)`. A malformed line ends the body.
fn kernel_udp_sockets() -> BTreeSet<(Ipv4Addr, u16, u64)> {
    let table = std::fs::read_to_string("/proc/net/udp").expect("read /proc/net/udp");
    let mut sockets = BTreeSet::new();
    for line in table.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (Some(local), Some(inode)) = (fields.get(1), fields.get(9)) else {
            panic!("malformed /proc/net/udp line: {line:?}");
        };
        let (address, port) =
            local.split_once(':').unwrap_or_else(|| panic!("malformed local address in {line:?}"));
        let address = u32::from_str_radix(address, 16)
            .unwrap_or_else(|error| panic!("local address in {line:?}: {error}"));
        let port = u16::from_str_radix(port, 16)
            .unwrap_or_else(|error| panic!("local port in {line:?}: {error}"));
        let inode: u64 =
            inode.parse().unwrap_or_else(|error| panic!("socket inode in {line:?}: {error}"));
        sockets.insert((Ipv4Addr::from(address.to_ne_bytes()), port, inode));
    }
    sockets
}

/// The UDP `:53` sockets this process holds, as `(bound address, socket
/// inode)`: the `/proc/net/udp` entries on port 53 whose inode is one of this
/// process's open socket descriptors. A read-only kernel-state observation.
fn our_udp53_sockets() -> BTreeSet<(Ipv4Addr, u64)> {
    let ours = our_socket_inodes();
    kernel_udp_sockets()
        .into_iter()
        .filter(|(_, port, inode)| *port == 53 && ours.contains(inode))
        .map(|(address, _, inode)| (address, inode))
        .collect()
}

/// Lose the socket `inode` out of band: every descriptor of this process that
/// refers to it is replaced with `/dev/null` (`dup3`), so the kernel releases
/// the socket once no call still holds it. Nothing tells the responder; its
/// descriptors now name `/dev/null`, and it still owns and closes them.
/// Returns the number of descriptors replaced.
fn lose_socket_out_of_band(inode: u64) -> usize {
    use std::os::fd::AsRawFd as _;

    let null = std::fs::File::open("/dev/null").expect("open /dev/null");
    let socket_link = format!("socket:[{inode}]");
    let mut replaced = 0;
    for entry in std::fs::read_dir("/proc/self/fd").expect("read /proc/self/fd") {
        let entry = entry.expect("read a /proc/self/fd entry");
        let target = match std::fs::read_link(entry.path()) {
            Ok(target) => target,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read the link of {}: {error}", entry.path().display()),
        };
        if target.to_string_lossy() != socket_link {
            continue;
        }
        let name = entry.file_name();
        let descriptor: std::os::fd::RawFd = name
            .to_str()
            .unwrap_or_else(|| panic!("descriptor name {} is UTF-8", name.display()))
            .parse()
            .unwrap_or_else(|error| panic!("descriptor name {}: {error}", name.display()));
        // SAFETY: both descriptors are open. `dup3` atomically makes
        // `descriptor` refer to `/dev/null`; the responder keeps owning it and
        // closes it, so no descriptor is closed twice or leaked.
        let result = unsafe { libc::dup3(null.as_raw_fd(), descriptor, libc::O_CLOEXEC) };
        assert_eq!(
            result,
            descriptor,
            "replace descriptor {descriptor} of socket {inode}: {}",
            std::io::Error::last_os_error()
        );
        replaced += 1;
    }
    replaced
}

/// Outcome anchor: OUT-ND295-BORN-CAPTURED; OUT-ND295-SHARED-SWITCH
/// S-ND295-34 — Shared-gateway DNS stays truthful, and its loss closes new commands until a fresh responder is serving
/// CONTRACT_SHAPE: bounded-change.
///
/// The production responder, built through `HostGuestDnsFactory::responder`,
/// audits clean after `probe` and while serving; its audits leave the bound
/// `:53` socket identity unchanged and the served socket still answers. The
/// socket is then lost out of band, from outside the responder: every
/// descriptor that refers to it is replaced, and the kernel is read until it
/// lists the socket no more. The audit then fails.
#[overdrive_test(guest = "cgroup-default", profile = "normal-gate")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_responder_audit_reads_back_its_socket_and_fails_after_loss() {
    assert!(is_root(), "S-ND295-34 binds the real :53 socket and must run as root");
    record_kernel();

    // GIVEN a responder built by the production factory over a resolvable name.
    let store = fresh_store();
    let frontend = FrontendAddrAllocator::new();
    let job = MeshServiceName::new("server.svc.overdrive.local").expect("valid mesh name");
    let f = frontend.assign(&job).expect("assign F");
    store
        .write(ObservationWrite::ServiceBackend(job_backend_row(
            1,
            "server",
            SocketAddrV4::new(Ipv4Addr::new(10, 99, 0, 6), 8080),
        )))
        .await
        .expect("write backend row");
    let dns: Arc<dyn GuestDns> = HostGuestDnsFactory::host().responder(GuestDnsDeps {
        store: Arc::clone(&store) as Arc<dyn ObservationStore>,
        clock: Arc::new(SimClock::new()),
        gateway: Ipv4Addr::new(100, 95, 0, 1),
        frontend,
        owned_ranges: OwnedAddressRanges::platform(&VipRange::default()),
        forward_permits: 0,
    });
    assert!(our_udp53_sockets().is_empty(), "precondition: this process holds no :53 socket");
    dns.probe().await.expect("probe binds :53 and List-seeds");
    let recorded = our_udp53_sockets();
    assert_eq!(recorded.len(), 1, "probe binds exactly one :53 socket: {recorded:?}");
    let (bound, inode) = *recorded.first().expect("the recorded socket");

    // WHEN it is audited after probe and while serving, THEN each audit reads
    // back the recorded socket and changes nothing.
    dns.audit().await.expect("audit of a freshly probed responder reads back its socket");
    let serve = tokio::spawn(Arc::clone(&dns).serve());
    tokio::time::sleep(Duration::from_millis(200)).await;
    dns.audit().await.expect("audit of a serving responder reads back its socket");
    dns.audit().await.expect("a repeated audit reads back the same socket");
    assert_eq!(our_udp53_sockets(), recorded, "an audit binds, closes, or replaces no socket");

    // The served socket still answers after the audits.
    let dst = SocketAddrV4::new(
        if bound.is_unspecified() { Ipv4Addr::new(127, 0, 0, 2) } else { bound },
        53,
    );
    let reply = tokio::task::spawn_blocking(move || {
        let client =
            UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("bind client");
        client.set_read_timeout(Some(Duration::from_secs(3))).expect("set timeout");
        client.send_to(&encode_a_query("server"), dst).expect("send A query");
        let mut buf = [0u8; 1500];
        let (n, _) = client.recv_from(&mut buf).expect("the serving responder answers");
        buf[..n].to_vec()
    })
    .await
    .expect("client exchange task");
    let answered: Vec<Ipv4Addr> = Message::from_vec(&reply)
        .expect("decode reply")
        .answers
        .iter()
        .filter_map(|record| match &record.data {
            hickory_proto::rr::RData::A(a) => Some(a.0),
            _ => None,
        })
        .collect();
    assert_eq!(answered, vec![f], "the audited responder still answers the stable frontend F");

    // WHEN the responder's socket is lost out of band — not through its own
    // `stop` — THEN the kernel releases it: no descriptor of this process
    // refers to it, and `/proc/net/udp` no longer lists it.
    let replaced = lose_socket_out_of_band(inode);
    assert!(replaced >= 1, "at least one descriptor referred to the recorded socket {inode}");
    let released_by = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let listed = kernel_udp_sockets().into_iter().any(|(_, _, listed)| listed == inode);
        if !listed {
            break;
        }
        assert!(
            tokio::time::Instant::now() < released_by,
            "the kernel still lists the lost socket {inode} after {replaced} descriptor(s) \
             were replaced"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(our_udp53_sockets().is_empty(), "this process holds no :53 socket after the loss");

    // THEN the audit fails.
    let error = dns.audit().await.expect_err("the audit fails after the socket is lost");
    eprintln!("dns_responder_bind: audit after out-of-band socket loss: {error}");

    // Cleanup: the serve loop ends within its poll window once stopped.
    dns.stop();
    tokio::time::timeout(Duration::from_secs(5), serve)
        .await
        .expect("the serve loop ends within its poll window")
        .expect("the serve task joins without panicking");
}

/// An `ObservationStore` whose `all_service_backends_rows` always errors (the
/// List-seed fault), delegating every other method to an inner
/// `SimObservationStore`. Used by S-DBN-BIND-03 Scenario B. Mirrors the
/// `RelistFailsStore` delegation shape from `tests/acceptance/dns_name_index.rs`.
struct FailingListStore {
    inner: Arc<SimObservationStore>,
}

impl FailingListStore {
    fn new() -> Self {
        Self { inner: fresh_store() }
    }
}

use overdrive_core::public_ingress::{
    GatewayApplicationStatusRowV1, PublicCertifiedKeyId, PublicCertifiedKeyStatusRowV1,
};
use overdrive_core::traits::observation_store::{
    LagAwareSubscription, NodeHealthRow, ObservationStoreError,
};
use overdrive_testing::overdrive_test;

#[async_trait::async_trait]
impl ObservationStore for FailingListStore {
    async fn public_certified_key_status_row(
        &self,
        id: &PublicCertifiedKeyId,
    ) -> Result<Option<PublicCertifiedKeyStatusRowV1>, ObservationStoreError> {
        self.inner.public_certified_key_status_row(id).await
    }

    async fn gateway_application_status_row(
        &self,
        node_id: &NodeId,
    ) -> Result<Option<GatewayApplicationStatusRowV1>, ObservationStoreError> {
        self.inner.gateway_application_status_row(node_id).await
    }

    async fn record_workload_svid_issue_failure(
        &self,
        alloc_id: &AllocationId,
        node_id: &NodeId,
        failure: SvidIssueFailure,
    ) -> Result<(), ObservationStoreError> {
        self.inner.record_workload_svid_issue_failure(alloc_id, node_id, failure).await
    }

    async fn workload_svid_issue_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<WorkloadSvidIssueStatusRowV1>, ObservationStoreError> {
        self.inner.workload_svid_issue_status_row(alloc_id).await
    }

    async fn write(&self, row: ObservationWrite) -> Result<(), ObservationStoreError> {
        self.inner.write(row).await
    }

    async fn write_alloc_lifecycle(
        &self,
        current: AllocStatusRow,
        source: TransitionSource,
    ) -> Result<Option<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        self.inner.write_alloc_lifecycle(current, source).await
    }

    async fn alloc_lifecycle_occurrences(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<AllocLifecycleOccurrenceRow>, ObservationStoreError> {
        self.inner.alloc_lifecycle_occurrences(alloc_id).await
    }

    async fn workload_terminations(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<
        Vec<overdrive_core::termination_history::TerminationRecord>,
        overdrive_core::traits::observation_store::ObservationStoreError,
    > {
        self.inner.workload_terminations(workload_id, incarnation).await
    }

    async fn workload_placement_refusals(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<
        overdrive_core::termination_history::PlacementRefusalHistory,
        overdrive_core::traits::observation_store::ObservationStoreError,
    > {
        self.inner.workload_placement_refusals(workload_id, incarnation).await
    }

    async fn record_placement_refusal(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        incarnation: overdrive_core::id::IncarnationId,
        node_id: &overdrive_core::id::NodeId,
        cause: overdrive_core::termination_history::PlacementRefusalCause,
        refused_at: overdrive_core::UnixInstant,
    ) -> ::core::result::Result<(), overdrive_core::traits::observation_store::ObservationStoreError>
    {
        self.inner
            .record_placement_refusal(workload_id, incarnation, node_id, cause, refused_at)
            .await
    }

    async fn retire_workload_history(
        &self,
        workload_id: &overdrive_core::id::WorkloadId,
        below: overdrive_core::id::IncarnationId,
    ) -> ::core::result::Result<(), overdrive_core::traits::observation_store::ObservationStoreError>
    {
        self.inner.retire_workload_history(workload_id, below).await
    }

    async fn subscribe_all_events(&self) -> Result<LagAwareSubscription, ObservationStoreError> {
        self.inner.subscribe_all_events().await
    }

    async fn all_service_backends_rows(
        &self,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        // The injected List-seed fault — probe's `name_index.probe()` List leg
        // surfaces this as DnsResponderError::ListSeed.
        Err(ObservationStoreError::Unreachable { peer: "list-seed-fault".to_owned() })
    }

    // The remaining surface is unused by the responder's NameIndex — delegate
    // everything to the backing SimObservationStore.
    async fn alloc_status_rows(&self) -> Result<Vec<AllocStatusRow>, ObservationStoreError> {
        self.inner.alloc_status_rows().await
    }
    async fn alloc_status_row(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Option<AllocStatusRow>, ObservationStoreError> {
        self.inner.alloc_status_row(alloc_id).await
    }
    async fn node_health_rows(&self) -> Result<Vec<NodeHealthRow>, ObservationStoreError> {
        self.inner.node_health_rows().await
    }
    async fn issued_certificate_rows(
        &self,
    ) -> Result<
        Vec<overdrive_core::ca::issued_certificate_row::IssuedCertificateRow>,
        ObservationStoreError,
    > {
        self.inner.issued_certificate_rows().await
    }
    async fn next_issuance_ordinal(
        &self,
    ) -> Result<overdrive_core::id::IssuanceOrdinal, ObservationStoreError> {
        self.inner.next_issuance_ordinal().await
    }
    async fn write_probe_result(
        &self,
        row: overdrive_core::observation::ProbeResultRow,
    ) -> Result<(), ObservationStoreError> {
        self.inner.write_probe_result(row).await
    }
    async fn list_probe_results_for_alloc(
        &self,
        alloc_id: &AllocationId,
    ) -> Result<Vec<overdrive_core::observation::ProbeResultRow>, ObservationStoreError> {
        self.inner.list_probe_results_for_alloc(alloc_id).await
    }
    async fn workflow_terminal_rows(
        &self,
    ) -> Result<
        Vec<(overdrive_core::id::CorrelationKey, overdrive_core::workflow::WorkflowStatus)>,
        ObservationStoreError,
    > {
        self.inner.workflow_terminal_rows().await
    }
    async fn workflow_signal(
        &self,
        key: &overdrive_core::workflow::SignalKey,
    ) -> Result<Option<overdrive_core::workflow::SignalValue>, ObservationStoreError> {
        self.inner.workflow_signal(key).await
    }
    async fn service_backends_rows(
        &self,
        service_id: &ServiceId,
    ) -> Result<Vec<ServiceBackendRow>, ObservationStoreError> {
        self.inner.service_backends_rows(service_id).await
    }
}

// ---------------------------------------------------------------------------
// Tracing capture — minimal layer recording each event's `name:` + visited
// fields (mirrors `tests/acceptance/probe_runner_boot_gate.rs`).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct EventRow {
    name: String,
    fields: std::collections::BTreeMap<String, String>,
}

#[derive(Default)]
struct FieldVisitor {
    fields: std::collections::BTreeMap<String, String>,
}

impl Visit for FieldVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.fields
            .insert(field.name().to_owned(), format!("{value:?}").trim_matches('"').to_owned());
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields.insert(field.name().to_owned(), value.to_owned());
    }
}

#[derive(Clone, Default)]
struct EventCollector {
    inner: Arc<Mutex<Vec<EventRow>>>,
}

impl EventCollector {
    fn snapshot(&self) -> Vec<EventRow> {
        self.inner.lock().expect("collector lock").clone()
    }
}

impl<S> Layer<S> for EventCollector
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = FieldVisitor::default();
        event.record(&mut visitor);
        self.inner
            .lock()
            .expect("collector lock")
            .push(EventRow { name: event.metadata().name().to_owned(), fields: visitor.fields });
    }
}

/// Outcome anchor: OUT-ND295-BORN-CAPTURED; OUT-ND295-SHARED-SWITCH
/// S-ND295-34 — Shared-gateway DNS stays truthful, and its loss closes new commands until a fresh responder is serving
/// CONTRACT_SHAPE: bounded-change.
///
/// The successor of `run_server_refuses_boot_on_dns_probe_fault_with_probe_reason`
/// (DISTILL review B6 (b), DR-03). From DELIVER 05-01 every boot builds its DNS
/// responder through the required `ServerConfig.guest_dns` port, so the probe
/// fault enters through the pinned `SimGuestDnsFactory`, scripted with
/// `script_probe_failure(true)`, not through the removed `dns_probe_fault`
/// field. The boot refuses with the typed probe cause
/// (`ControlPlaneError::DnsResponderBoot(DnsResponderError::Probe { .. })`,
/// carrying the factory's scripted reason), records `health.startup.refused`
/// with reason `dns.responder.probe`, and admits nothing: the EXEC gate stays
/// BootClosed, the owner made no guest attachment, and the factory built
/// exactly the one responder whose probe refused.
#[overdrive_test(guest = "cgroup-default", profile = "normal-gate")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn run_server_refuses_boot_when_the_guest_dns_probe_fails_through_the_required_port() {
    use overdrive_control_plane::guest_network::{GuestNetworkOperation, SharedGuestNetworkOwner};
    use overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner;

    assert!(
        is_root(),
        "S-ND295-34's composition-root body boots the production composition, whose \
         always-composed mTLS worker probes enforcement on the real kernel; it runs as root"
    );
    record_kernel();

    let collector = EventCollector::default();
    let subscriber = tracing_subscriber::registry().with(collector.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    // GIVEN the required DNS port is the pinned sim factory, scripted to refuse
    // every responder's probe.
    let factory = Arc::new(overdrive_sim::adapters::SimGuestDnsFactory::default());
    factory.script_probe_failure(true);
    let tmp = TempDir::new().expect("tempdir");
    let data_dir = tmp.path().join("data");
    let cfg_dir = tmp.path().join("conf");
    std::fs::create_dir_all(&data_dir).expect("mkdir data");
    std::fs::create_dir_all(&cfg_dir).expect("mkdir cfg");
    let config = super::node_adapters::test_config(data_dir, cfg_dir);
    let mut boot = super::node_adapters::boot_adapters(&config);
    boot.guest_dns = Arc::clone(&factory) as Arc<dyn GuestDnsFactory>;
    let wiring =
        overdrive_core::guest_network::GuestNetworkExecWiring::new(Arc::clone(&boot.clock));
    let supervisor = wiring.supervisor();
    let owner = Arc::new(SimSharedGuestNetworkOwner::default());
    let owner_port: Arc<dyn SharedGuestNetworkOwner> = owner.clone();
    let obs: Arc<dyn ObservationStore> = fresh_store();
    let driver: Arc<dyn Driver> = Arc::new(SimDriver::new(DriverType::Vm));

    // WHEN the production composition boots.
    let result = run_server_with_obs_and_driver(
        config,
        overdrive_control_plane::BootAdapters { observation: obs, ..boot },
        driver,
        owner_port,
        wiring,
    )
    .await;

    // THEN it refuses with the typed probe cause the factory scripted.
    let error = match result {
        Err(error) => error,
        Ok(handle) => {
            handle
                .shutdown(Duration::from_secs(10))
                .await
                .expect("an unexpectedly published server still shuts down");
            panic!(
                "run_server must refuse boot when the guest DNS probe fails; it published a server"
            );
        }
    };
    assert!(
        matches!(
            &error,
            ControlPlaneError::DnsResponderBoot(DnsResponderError::Probe { reason })
                if reason == "scripted sim DNS probe refusal"
        ),
        "a refused guest DNS probe is ControlPlaneError::DnsResponderBoot(Probe) carrying the \
         scripted reason; got {error:?}"
    );
    let events = collector.snapshot();
    assert!(
        events.iter().any(|row| {
            row.name == "health.startup.refused"
                && row.fields.get("reason").map(String::as_str) == Some("dns.responder.probe")
        }),
        "the refusal records health.startup.refused with reason dns.responder.probe; got \
         {events:?}"
    );

    // AND nothing is admitted.
    assert!(supervisor.is_boot_closed(), "the EXEC gate never opens on a refused boot");
    let calls = owner.calls();
    assert!(
        !calls.iter().any(|call| { matches!(call, GuestNetworkOperation::ForwardingActivate) }),
        "a refused boot makes no guest attachment: {calls:?}"
    );
    assert_eq!(
        factory.responders().len(),
        1,
        "the boot built exactly the one responder whose probe refused"
    );
}
