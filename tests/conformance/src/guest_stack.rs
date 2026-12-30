//! Test support for the guest-stack and vsock conformance cases.
//!
//! It holds the exact lifecycle delta of an allocation row and the guards (remote identity,
//! ephemeral-port range, route-disjoint uplink, packet capture) the cases build on.
//!
//! The lifecycle delta helpers are shared by the cases that stop a VM workload and compare its
//! `Running` row with its terminal row.

#![allow(
    clippy::doc_markdown,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    reason = "the helpers fail fast like an integration test"
)]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use overdrive_control_plane::api::{AllocStateWire, AllocStatusRowBody};
use overdrive_control_plane::ca_boot;
use overdrive_control_plane::node_adapters::{CaAdapters, IntentStoreAdapter};
use overdrive_core::TransitionReason;
use overdrive_core::id::NodeId;
use overdrive_core::traits::ca::{SvidMaterial, SvidRequest, TrustBundle};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::transition_reason::{StoppedBy, TerminalCondition};
use overdrive_core::{SpiffeId, wall_clock::UnixInstant};
use overdrive_netlink::{Client as NetlinkClient, NetlinkError, block_on_host_netlink};
use overdrive_sim::adapters::SimKek;
use overdrive_testing::cidr_lease::TestCidrLease;
use overdrive_testing::guest_app::V6_POPULATION_BASE_PORT;
use overdrive_testing::netns::NetNs;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::verify_server_cert_signed_by_trust_anchor;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::CertificateDer;
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, DigitallySignedStruct, Error as RustlsError, SignatureScheme};
use x509_parser::prelude::FromDer as _;

// The V6 walking-skeleton guards and the remote identity (moved unmodified from the CLI lane).
#[derive(Clone)]
pub struct RemoteIdentity {
    root: String,
    intermediate: String,
    leaf: String,
    key: String,
}

pub struct V6ClientSpec<'a> {
    pub id: &'a str,
    pub peer_name: &'a str,
    pub peer_vip: Ipv4Addr,
    pub off_tcp: SocketAddrV4,
    pub off_udp: SocketAddrV4,
    pub population: u16,
    pub tag: &'a str,
}

pub async fn prepare_remote_identity(data_dir: &Path) -> RemoteIdentity {
    let store = IntentStoreAdapter::open(data_dir).expect("open V-6 intent store for CA seed");
    let intent: Arc<dyn IntentStore> = Arc::clone(store.store()) as Arc<dyn IntentStore>;
    let CaAdapters { factory, root_key_codec } = CaAdapters::host();
    let ca = factory.build(Arc::new(overdrive_host::OsEntropy));
    let kek = SimKek::for_boot();
    let kek_id = ca_boot::root_kek_id();
    let node = NodeId::new("local").expect("production local node id");
    ca_boot::boot_ca(ca.as_ref(), &kek, &kek_id, root_key_codec.as_ref(), &intent, store.path())
        .await
        .expect("seed the production workload root CA");
    ca_boot::bootstrap_node_intermediate(
        ca.as_ref(),
        &node,
        &intent,
        &kek,
        &kek_id,
        root_key_codec.as_ref(),
        store.path(),
    )
    .await
    .expect("seed the production workload intermediate");
    let now =
        SystemTime::now().duration_since(UNIX_EPOCH).expect("wall clock after epoch").as_secs();
    let request = SvidRequest::new(
        SpiffeId::new("spiffe://overdrive.local/workload/v6-remote")
            .expect("valid external V-6 SPIFFE id"),
        UnixInstant::from_unix_duration(Duration::from_secs(now.saturating_sub(60))),
        UnixInstant::from_unix_duration(Duration::from_secs(now + 3_600)),
    );
    let svid = ca.issue_svid(&request).expect("issue the remote V-6 fixture SVID");
    let bundle = ca.trust_bundle().expect("compose the workload trust bundle");
    let identity = RemoteIdentity::from_material(&svid, &bundle);
    drop((intent, store, ca));
    identity
}

impl RemoteIdentity {
    pub fn mtls_round_trip(&self, namespace: &str, target: SocketAddrV4) {
        let identity = self.clone();
        let namespace = namespace.to_owned();
        std::thread::spawn(move || {
            let ns = std::fs::File::open(format!("/var/run/netns/{namespace}"))
                .expect("open the route-disjoint peer namespace");
            // SAFETY: `ns` is a live network-namespace descriptor and setns
            // changes only this fixture thread.
            assert_eq!(unsafe { libc::setns(ns.as_raw_fd(), libc::CLONE_NEWNET) }, 0);
            let mut roots = rustls::RootCertStore::empty();
            let mut root = std::io::Cursor::new(identity.root.as_bytes());
            for cert in rustls_pemfile::certs(&mut root) {
                roots.add(cert.expect("parse workload root")).expect("add workload root");
            }
            let mut certs = Vec::new();
            for pem in [&identity.leaf, &identity.intermediate] {
                certs.extend(
                    rustls_pemfile::certs(&mut std::io::Cursor::new(pem.as_bytes()))
                        .map(|cert| cert.expect("parse remote certificate")),
                );
            }
            let key =
                rustls_pemfile::private_key(&mut std::io::Cursor::new(identity.key.as_bytes()))
                    .expect("parse remote key PEM")
                    .expect("remote key exists");
            let verifier = Arc::new(V6SpiffeVerifier::new(roots));
            let config = Arc::new(
                rustls::ClientConfig::builder()
                    .dangerous()
                    .with_custom_certificate_verifier(verifier)
                    .with_client_auth_cert(certs, key)
                    .expect("remote client identity"),
            );
            let mut tcp = TcpStream::connect_timeout(&target.into(), Duration::from_secs(10))
                .expect("route-disjoint remote client reaches production leg C");
            tcp.set_read_timeout(Some(Duration::from_secs(10))).expect("remote read bound");
            let name = rustls::pki_types::ServerName::try_from("peer.overdrive.local")
                .expect("valid production SNI");
            let mut tls = rustls::ClientConnection::new(config, name).expect("TLS client");
            while tls.is_handshaking() {
                tls.complete_io(&mut tcp).expect("remote mTLS handshake");
            }
            let mut stream = rustls::Stream::new(&mut tls, &mut tcp);
            stream
                .write_all(overdrive_testing::guest_app::V6_REMOTE_REQUEST)
                .expect("remote inbound request");
            let mut response = vec![0u8; overdrive_testing::guest_app::V6_REMOTE_RESPONSE.len()];
            stream.read_exact(&mut response).expect("remote inbound response");
            assert_eq!(response, overdrive_testing::guest_app::V6_REMOTE_RESPONSE);
        })
        .join()
        .expect("remote mTLS fixture thread");
    }
    pub fn from_material(svid: &SvidMaterial, bundle: &TrustBundle) -> Self {
        Self {
            root: bundle.root_anchor().as_pem().to_owned(),
            intermediate: bundle
                .intermediate_chain()
                .expect("the production node intermediate exists")
                .as_pem()
                .to_owned(),
            leaf: svid.cert_pem().as_pem().to_owned(),
            key: svid.leaf_key().as_pem().to_owned(),
        }
    }
}

#[derive(Debug)]
struct V6SpiffeVerifier {
    roots: rustls::RootCertStore,
    provider: Arc<CryptoProvider>,
}

impl V6SpiffeVerifier {
    fn new(roots: rustls::RootCertStore) -> Self {
        Self { roots, provider: Arc::new(rustls::crypto::ring::default_provider()) }
    }
}

impl ServerCertVerifier for V6SpiffeVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let parsed = ParsedCertificate::try_from(end_entity)?;
        verify_server_cert_signed_by_trust_anchor(
            &parsed,
            &self.roots,
            intermediates,
            now,
            self.provider.signature_verification_algorithms.all,
        )?;
        let (_, cert) = x509_parser::certificate::X509Certificate::from_der(end_entity.as_ref())
            .map_err(|_| RustlsError::InvalidCertificate(CertificateError::BadEncoding))?;
        let san = cert
            .subject_alternative_name()
            .map_err(|_| RustlsError::InvalidCertificate(CertificateError::BadEncoding))?
            .ok_or(RustlsError::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))?;
        let uris = san
            .value
            .general_names
            .iter()
            .filter_map(|name| match name {
                x509_parser::extensions::GeneralName::URI(uri) => Some(*uri),
                _ => None,
            })
            .collect::<Vec<_>>();
        let [uri] = uris.as_slice() else {
            return Err(RustlsError::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ));
        };
        SpiffeId::new(uri).map_err(|_| {
            RustlsError::InvalidCertificate(CertificateError::ApplicationVerificationFailure)
        })?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

pub struct EphemeralRangeGuard {
    original: String,
    low: u16,
    high: u16,
}

#[derive(Debug, Clone, Copy)]
pub struct PopulationPlan {
    pub count: u16,
    capacity: u16,
}

impl EphemeralRangeGuard {
    pub fn narrow() -> Self {
        let path = "/proc/sys/net/ipv4/ip_local_port_range";
        let original = std::fs::read_to_string(path).expect("read original ephemeral range");
        let values = original
            .split_whitespace()
            .map(|value| value.parse::<u16>().expect("decimal ephemeral boundary"))
            .collect::<Vec<_>>();
        assert_eq!(values.len(), 2);
        let high = values[1];
        let low = high.checked_sub(63).expect("the actual range holds 64 ports");
        assert!(low >= values[0], "64-port window lies inside the actual range");
        let occupied = socket_rows();
        assert!(
            occupied.iter().all(|row| !(low..=high).contains(&row.local.port())),
            "selected ephemeral window starts conflict-free: {occupied:?}"
        );
        std::fs::write(path, format!("{low} {high}\n")).expect("narrow disposable guest range");
        assert_eq!(
            std::fs::read_to_string(path).expect("read narrowed range").trim(),
            format!("{low}\t{high}")
        );
        Self { original, low, high }
    }

    fn free_capacity(&self) -> u16 {
        let occupied = occupied_loopback_ports(self.low, self.high);
        64_u16
            .checked_sub(u16::try_from(occupied.len()).expect("occupied count fits u16"))
            .expect("occupied ports do not exceed the selected range")
    }

    fn population_for_capacity(capacity: u16) -> PopulationPlan {
        let count = capacity / 2 + 1;
        assert!((2..=65).contains(&count), "bounded production population: C={capacity} N={count}");
        assert!(count < capacity, "production D sockets fit the measured capacity");
        assert!(2 * count > capacity, "the two-socket unset cohort cannot fit");
        PopulationPlan { count, capacity }
    }

    pub fn run_unset_control(&self) -> PopulationPlan {
        let capacity = self.free_capacity();
        let plan = Self::population_for_capacity(capacity);
        let mut reservations = Vec::with_capacity(usize::from(plan.count));
        let mut reservation_ports = std::collections::BTreeSet::new();
        for _ in 0..plan.count {
            let socket = bind_loopback_without_no_port().expect("bind unset-control D reservation");
            let local = socket_local_v4(socket.as_raw_fd()).expect("read D reservation tuple");
            assert!((self.low..=self.high).contains(&local.port()));
            assert!(reservation_ports.insert(local.port()), "D reservations use distinct ports");
            reservations.push(socket);
        }
        assert_eq!(reservations.len(), usize::from(plan.count));

        let mut listeners = Vec::with_capacity(usize::from(plan.count));
        for index in 0..plan.count {
            listeners.push(
                TcpListener::bind((Ipv4Addr::new(127, 0, 0, 2), 20_000 + index))
                    .expect("bind distinct unset-control destination"),
            );
        }
        let expected_successes = capacity - plan.count;
        let mut clients = Vec::with_capacity(usize::from(expected_successes));
        let mut accepted = Vec::with_capacity(usize::from(expected_successes));
        let mut failure = None;
        for (index, listener) in listeners.iter().enumerate() {
            let destination = listener.local_addr().expect("control destination");
            match connect_bound_without_no_port(destination) {
                Ok(client) => {
                    assert!(failure.is_none(), "no success after exhaustion");
                    let (server, _) = listener.accept().expect("accept unset control");
                    clients.push(client);
                    accepted.push(server);
                }
                Err(error) => {
                    failure = Some((index, error));
                    break;
                }
            }
        }
        let (failed_at, error) = failure.expect("the first leg-B socket beyond C-N exhausts");
        assert_eq!(failed_at, clients.len());
        assert_eq!(clients.len(), usize::from(expected_successes));
        assert!(
            matches!(error.raw_os_error(), Some(libc::EADDRINUSE | libc::EADDRNOTAVAIL)),
            "unset exhaustion errno: {error}"
        );
        let source_ports = clients
            .iter()
            .map(|stream| stream.local_addr().expect("unset source").port())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(source_ports.len(), clients.len());
        assert!(source_ports.iter().all(|port| (self.low..=self.high).contains(port)));
        let SocketAddr::V4(failed_destination) =
            listeners[failed_at].local_addr().expect("failed destination")
        else {
            unreachable!("the unset control binds IPv4")
        };
        assert_no_live_tcp_rows(
            &std::collections::BTreeSet::from([failed_destination]),
            "connection N leaves no live socket row",
        );
        let control_destinations = listeners
            .iter()
            .map(|listener| match listener.local_addr().expect("control destination") {
                SocketAddr::V4(destination) => destination,
                SocketAddr::V6(_) => unreachable!("the unset control binds IPv4"),
            })
            .collect::<std::collections::BTreeSet<_>>();
        for stream in clients.iter().chain(&accepted) {
            reset_on_drop(stream);
        }
        drop((clients, accepted, listeners, reservations));
        assert_no_live_tcp_rows(
            &control_destinations,
            "the closed unset-control cohort leaves no live socket row",
        );
        assert_loopback_ports_absent(
            self.low,
            self.high,
            &reservation_ports,
            "the closed D-reservation cohort leaves no bound port",
        );
        assert_eq!(
            self.free_capacity(),
            capacity,
            "both reset-closed control socket classes restore the measured free capacity"
        );
        plan
    }

    pub fn finish(mut self) {
        let original = std::mem::take(&mut self.original);
        std::fs::write("/proc/sys/net/ipv4/ip_local_port_range", &original)
            .expect("restore original ephemeral range");
        assert_eq!(
            std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
                .expect("read restored ephemeral range"),
            original
        );
    }
}

fn occupied_loopback_ports(low: u16, high: u16) -> std::collections::BTreeSet<u16> {
    std::fs::read_to_string("/proc/net/tcp")
        .expect("read complete TCP socket table")
        .lines()
        .skip(1)
        .filter_map(|line| {
            let local = line.split_whitespace().nth(1)?;
            let (address, port) = local.split_once(':')?;
            (address == "0100007F").then(|| u16::from_str_radix(port, 16).ok()).flatten()
        })
        .filter(|port| (low..=high).contains(port))
        .collect()
}

fn assert_loopback_ports_absent(
    low: u16,
    high: u16,
    ports: &std::collections::BTreeSet<u16>,
    context: &str,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let occupied = occupied_loopback_ports(low, high)
            .intersection(ports)
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        if occupied.is_empty() {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "{context}: {occupied:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Drop for EphemeralRangeGuard {
    fn drop(&mut self) {
        let _ = std::fs::write("/proc/sys/net/ipv4/ip_local_port_range", &self.original);
    }
}

fn socklen_of<T>(value: &T) -> libc::socklen_t {
    libc::socklen_t::try_from(std::mem::size_of_val(value)).expect("socket structure size fits")
}

fn reset_on_drop(stream: &TcpStream) {
    let linger = libc::linger { l_onoff: 1, l_linger: 0 };
    assert_eq!(
        unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_LINGER,
                std::ptr::from_ref(&linger).cast(),
                socklen_of(&linger),
            )
        },
        0,
        "arm reset-close for the disposable unset cohort: {}",
        std::io::Error::last_os_error()
    );
}

fn bind_loopback_without_no_port() -> std::io::Result<OwnedFd> {
    // SAFETY: the returned OwnedFd takes sole ownership after a successful
    // IPv4 socket creation; every error path closes through OwnedFd::drop.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    let option = socket_no_port(socket.as_raw_fd())?;
    assert_eq!(option, 0, "unset control reads back option 0");
    let local = libc::sockaddr_in {
        sin_family: u16::try_from(libc::AF_INET).expect("AF_INET fits sa_family_t"),
        sin_port: 0,
        sin_addr: libc::in_addr { s_addr: u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets()) },
        sin_zero: [0; 8],
    };
    if unsafe {
        libc::bind(socket.as_raw_fd(), std::ptr::from_ref(&local).cast(), socklen_of(&local))
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(socket)
}

fn socket_local_v4(fd: RawFd) -> std::io::Result<SocketAddrV4> {
    let mut local = libc::sockaddr_in {
        sin_family: 0,
        sin_port: 0,
        sin_addr: libc::in_addr { s_addr: 0 },
        sin_zero: [0; 8],
    };
    let mut len = socklen_of(&local);
    if unsafe {
        libc::getsockname(fd, std::ptr::from_mut(&mut local).cast(), std::ptr::from_mut(&mut len))
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(SocketAddrV4::new(
        Ipv4Addr::from(local.sin_addr.s_addr.to_ne_bytes()),
        u16::from_be(local.sin_port),
    ))
}

fn connect_bound_without_no_port(destination: std::net::SocketAddr) -> std::io::Result<TcpStream> {
    let socket = bind_loopback_without_no_port()?;
    let std::net::SocketAddr::V4(destination) = destination else { unreachable!() };
    let remote = libc::sockaddr_in {
        sin_family: u16::try_from(libc::AF_INET).expect("AF_INET fits sa_family_t"),
        sin_port: destination.port().to_be(),
        sin_addr: libc::in_addr { s_addr: u32::from_ne_bytes(destination.ip().octets()) },
        sin_zero: [0; 8],
    };
    if unsafe {
        libc::connect(socket.as_raw_fd(), std::ptr::from_ref(&remote).cast(), socklen_of(&remote))
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { TcpStream::from_raw_fd(socket.into_raw_fd()) })
}

fn socket_no_port(fd: RawFd) -> std::io::Result<i32> {
    let mut value: libc::c_int = -1;
    let mut len = socklen_of(&value);
    if unsafe {
        libc::getsockopt(
            fd,
            libc::IPPROTO_IP,
            libc::IP_BIND_ADDRESS_NO_PORT,
            std::ptr::from_mut(&mut value).cast(),
            std::ptr::from_mut(&mut len),
        )
    } == 0
    {
        Ok(value)
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[derive(Debug, Clone)]
pub struct SocketRow {
    pub local: SocketAddrV4,
    pub peer: SocketAddrV4,
    pub inode: u64,
    pub record: String,
}

pub fn socket_rows() -> Vec<SocketRow> {
    let out = Command::new("ss")
        .args(["-H", "-4", "-t", "-n", "-e", "-i", "state", "established"])
        .output()
        .expect("run ss for V-6 socket evidence");
    assert!(out.status.success(), "ss: {}", String::from_utf8_lossy(&out.stderr));
    let output = String::from_utf8_lossy(&out.stdout);
    let mut rows: Vec<SocketRow> = Vec::new();
    for line in output.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let header = fields
            .get(2)
            .and_then(|local| local.parse().ok())
            .zip(fields.get(3).and_then(|peer| peer.parse().ok()))
            .zip(
                fields
                    .iter()
                    .find_map(|field| field.strip_prefix("ino:").and_then(|v| v.parse().ok())),
            );
        if let Some(((local, peer), inode)) = header {
            rows.push(SocketRow { local, peer, inode, record: line.to_owned() });
        } else if let Some(row) = rows.last_mut() {
            row.record.push(' ');
            row.record.push_str(line.trim());
        }
    }
    rows
}

#[derive(Debug)]
struct TcpTableRow {
    local: SocketAddrV4,
    peer: SocketAddrV4,
    state: u8,
}

fn tcp_table_rows() -> Vec<TcpTableRow> {
    std::fs::read_to_string("/proc/net/tcp")
        .expect("read complete TCP socket table")
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            Some(TcpTableRow {
                local: proc_tcp_endpoint(fields.get(1)?)?,
                peer: proc_tcp_endpoint(fields.get(2)?)?,
                state: u8::from_str_radix(fields.get(3)?, 16).ok()?,
            })
        })
        .collect()
}

fn proc_tcp_endpoint(field: &str) -> Option<SocketAddrV4> {
    let (address, port) = field.split_once(':')?;
    let address = u32::from_str_radix(address, 16).ok()?;
    let port = u16::from_str_radix(port, 16).ok()?;
    Some(SocketAddrV4::new(Ipv4Addr::from(address.to_le_bytes()), port))
}

fn assert_no_live_tcp_rows(endpoints: &std::collections::BTreeSet<SocketAddrV4>, context: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let rows = tcp_table_rows()
            .into_iter()
            .filter(|row| {
                !matches!(row.state, 0x06 | 0x07 | 0x0a)
                    && (endpoints.contains(&row.local) || endpoints.contains(&row.peer))
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "{context}: {rows:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn inode_fds(inode: u64) -> Vec<RawFd> {
    let needle = format!("socket:[{inode}]");
    std::fs::read_dir("/proc/self/fd")
        .expect("read self fd table")
        .flatten()
        .filter_map(|entry| {
            (std::fs::read_link(entry.path()).ok()?.to_string_lossy() == needle)
                .then(|| entry.file_name().to_string_lossy().parse().ok())
                .flatten()
        })
        .collect()
}

fn population_backends(
    peer_addr: Ipv4Addr,
    population: u16,
) -> std::collections::BTreeSet<SocketAddrV4> {
    (0..population)
        .map(|index| SocketAddrV4::new(peer_addr, V6_POPULATION_BASE_PORT + index))
        .collect()
}

pub fn assert_population_option_set(
    range: &EphemeralRangeGuard,
    peer_addr: Ipv4Addr,
    plan: PopulationPlan,
) {
    let population = plan.count;
    let expected = population_backends(peer_addr, population);
    let rows =
        socket_rows().into_iter().filter(|row| expected.contains(&row.peer)).collect::<Vec<_>>();
    assert_eq!(rows.len(), usize::from(population), "all production population tuples held");
    let mut sources = std::collections::BTreeSet::new();
    let mut destinations = std::collections::BTreeSet::new();
    for row in &rows {
        destinations.insert(row.peer);
        sources.insert(row.local.port());
        assert!(
            (range.low..=range.high).contains(&row.local.port()),
            "production source port lies inside the narrowed range: {row:?}"
        );
        let fds = inode_fds(row.inode);
        assert_eq!(fds.len(), 1, "one live fd owns production leg-B inode {}", row.inode);
        assert_eq!(socket_no_port(fds[0]).expect("read production no-port option"), 1);
    }
    assert_eq!(destinations, expected, "the exact registered backend set is held");
    assert!(sources.len() < usize::from(population), "set cohort shares source ports");
    assert!(
        usize::from(population) + sources.len() <= usize::from(plan.capacity),
        "production D plus shared leg-B sources fit measured C: N={} S={} C={}",
        population,
        sources.len(),
        plan.capacity
    );
    assert!(2 * population > plan.capacity, "the same unset two-socket cohort cannot fit");
}

pub fn assert_population_absent(peer_addr: Ipv4Addr, population: u16) {
    let expected = population_backends(peer_addr, population);
    assert_no_live_tcp_rows(&expected, "the closed production population leaves no live row");
}

/// A route-disjoint uplink for the packet capture.
///
/// A veth pair whose far end sits in a namespace of its own, addressed
/// from a [`TestCidrLease`] (the `10.250.0.0/16` fixture pool, disjoint from the production
/// workload subnet), with a low-priority default route through it so the packet capture on the
/// host end observes anything the guest-flow owner routes off the mesh. Built on the
/// `overdrive-testing` fixtures and the typed rtnetlink surface; no `ip` process is spawned.
pub struct UplinkGuard {
    pub iface: String,
    gateway: Ipv4Addr,
    workload: Ipv4Addr,
    _namespace: NetNs,
    _lease: TestCidrLease,
}

/// The default route's metric: far above any host default route, so the uplink never displaces
/// the host's own egress.
const UPLINK_DEFAULT_ROUTE_METRIC: u32 = 42_662;

impl UplinkGuard {
    pub fn create() -> Self {
        let lease = TestCidrLease::acquire("guest-stack-uplink").expect("lease the uplink CIDR");
        let iface = "ovdv6up0".to_owned();
        let peer_iface = "ovdv6up1".to_owned();
        let gateway = lease.host_gateway();
        let workload = lease.workload_addr();
        let prefix = lease.prefix_len();
        let namespace = NetNs::create("ovd-v6-sink").expect("create the uplink sink namespace");
        let (host, peer, ns_name) = (iface.clone(), peer_iface.clone(), namespace.name.clone());
        block_on_host_netlink(|| async move {
            let client = NetlinkClient::new()?;
            // A veth end left by an aborted run would collide on the name.
            client.del_link(&host).await?;
            client.add_veth_pair(&host, &peer).await?;
            client.move_link_to_netns(&peer, &ns_name).await?;
            client.add_addr(&host, gateway, prefix).await?;
            client.set_link_up(&host).await?;
            add_default_route_with_metric(workload, &host).await?;
            Ok(())
        })
        .expect("build the uplink");
        namespace
            .assign_ip_and_up(&peer_iface, &format!("{workload}/{prefix}"))
            .expect("address the uplink sink end");
        let guard = Self { iface, gateway, workload, _namespace: namespace, _lease: lease };
        let (host, gateway) = (guard.iface.clone(), guard.workload);
        let (up, routed) = block_on_host_netlink(|| async move {
            let client = NetlinkClient::new()?;
            Ok((client.observe_link(&host).await?, client.observe_default_route(gateway).await?))
        })
        .expect("read the uplink back");
        assert_eq!(up, Some(true), "the uplink is present and up");
        assert!(routed, "the uplink carries the default route through its sink end");
        guard
    }

    pub fn positive_control(&self) {
        let socket =
            std::net::UdpSocket::bind((self.gateway, 0)).expect("bind uplink positive control");
        socket
            .send_to(b"V6-UPLINK-POSITIVE", (self.workload, 9))
            .expect("send uplink positive control");
    }

    pub fn finish(self) {
        self.remove_link();
        let (iface, workload) = (self.iface.clone(), self.workload);
        let (link, routed) = block_on_host_netlink(|| async move {
            let client = NetlinkClient::new()?;
            Ok((client.observe_link(&iface).await?, client.observe_default_route(workload).await?))
        })
        .expect("read the removed uplink back");
        assert_eq!(link, None, "the uplink link is gone");
        assert!(!routed, "the uplink default route left with its link");
    }

    /// Deleting the host end reaps the veth pair and the default route through it.
    fn remove_link(&self) {
        let iface = self.iface.clone();
        let _ =
            block_on_host_netlink(|| async move { NetlinkClient::new()?.del_link(&iface).await });
    }
}

impl Drop for UplinkGuard {
    fn drop(&mut self) {
        // Idempotent after `finish`: an absent link is a no-op. The namespace and the lease are
        // released by their own `Drop`s after this one.
        self.remove_link();
    }
}

/// `ip route add default via <via> dev <iface> metric <UPLINK_DEFAULT_ROUTE_METRIC>`. The shared
/// netlink client has no metric-carrying default route, and an unmetered default would displace
/// the host's own.
async fn add_default_route_with_metric(via: Ipv4Addr, iface: &str) -> Result<(), NetlinkError> {
    let (connection, handle, _) = rtnetlink::new_connection().map_err(NetlinkError::connect)?;
    let driver = tokio::spawn(connection);
    let index = {
        use futures::TryStreamExt as _;
        handle
            .link()
            .get()
            .match_name(iface.to_owned())
            .execute()
            .try_next()
            .await
            .map_err(|err| NetlinkError::link("get", err))?
            .ok_or_else(|| NetlinkError::link_absent(iface))?
            .header
            .index
    };
    let route = rtnetlink::RouteMessageBuilder::<Ipv4Addr>::new()
        .gateway(via)
        .output_interface(index)
        .priority(UPLINK_DEFAULT_ROUTE_METRIC)
        .build();
    let result = handle
        .route()
        .add(route)
        .execute()
        .await
        .map_err(|err| NetlinkError::route("add-default-metric", err));
    driver.abort();
    result
}

#[derive(Debug)]
pub struct PacketEvidence {
    packets: Vec<CapturedPacket>,
    drops: u32,
}

#[derive(Debug)]
struct CapturedPacket {
    bytes: Vec<u8>,
    wire_len: usize,
    truncated: bool,
    control_truncated: bool,
}

pub struct PacketCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<PacketEvidence>>,
}

impl PacketCapture {
    pub fn start(iface: &str) -> Self {
        let fd = open_packet_socket(iface);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::spawn(move || capture_packets(fd, &thread_stop));
        Self { stop, thread: Some(thread) }
    }

    pub fn finish(mut self) -> PacketEvidence {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().expect("capture thread").join().expect("capture thread joins")
    }
}

impl Drop for PacketCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn open_packet_socket(iface: &str) -> RawFd {
    let iface = std::ffi::CString::new(iface).expect("interface has no NUL");
    // SAFETY: libc retains no pointer.
    let ifindex = unsafe { libc::if_nametoindex(iface.as_ptr()) };
    assert_ne!(ifindex, 0, "capture interface exists");
    // SAFETY: create one packet socket, configured and closed by this helper.
    let fd = unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    assert!(fd >= 0, "open AF_PACKET: {}", std::io::Error::last_os_error());
    let mut addr: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    addr.sll_family = u16::try_from(libc::AF_PACKET).expect("AF_PACKET fits sa_family_t");
    addr.sll_protocol = 0x0003_u16.to_be();
    addr.sll_ifindex = i32::try_from(ifindex).expect("ifindex fits i32");
    assert_eq!(
        unsafe { libc::bind(fd, std::ptr::from_ref(&addr).cast(), socklen_of(&addr),) },
        0,
        "bind AF_PACKET: {}",
        std::io::Error::last_os_error()
    );
    // SAFETY: fcntl operates on the live capture fd.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    assert!(flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == 0);
    fd
}

fn capture_packets(fd: RawFd, stop: &AtomicBool) -> PacketEvidence {
    let mut packets = Vec::new();
    let mut buffer = vec![0u8; 65_535];
    while !stop.load(Ordering::SeqCst) {
        match receive_packet(fd, &mut buffer) {
            Ok(Some(packet)) => packets.push(packet),
            Ok(None) => std::thread::sleep(Duration::from_micros(200)),
            Err(error) => panic!("AF_PACKET receive: {error}"),
        }
    }
    std::thread::sleep(Duration::from_millis(50));
    while let Some(packet) = receive_packet(fd, &mut buffer).expect("final capture drain") {
        packets.push(packet);
    }
    let mut statistics = [0u32; 2];
    let mut length = socklen_of(&statistics);
    assert_eq!(
        unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_PACKET,
                6,
                statistics.as_mut_ptr().cast(),
                std::ptr::from_mut(&mut length),
            )
        },
        0,
        "read PACKET_STATISTICS"
    );
    unsafe { libc::close(fd) };
    PacketEvidence { packets, drops: statistics[1] }
}

fn receive_packet(fd: RawFd, buffer: &mut [u8]) -> std::io::Result<Option<CapturedPacket>> {
    let mut addr: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    let mut iov = libc::iovec { iov_base: buffer.as_mut_ptr().cast(), iov_len: buffer.len() };
    let mut control: [libc::cmsghdr; 4] = unsafe { std::mem::zeroed() };
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_name = std::ptr::from_mut(&mut addr).cast();
    message.msg_namelen = socklen_of(&addr);
    message.msg_iov = std::ptr::from_mut(&mut iov);
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = std::mem::size_of_val(&control);
    let n = unsafe { libc::recvmsg(fd, &raw mut message, libc::MSG_TRUNC) };
    if n < 0 {
        let error = std::io::Error::last_os_error();
        return if error.kind() == std::io::ErrorKind::WouldBlock { Ok(None) } else { Err(error) };
    }
    let wire_len = usize::try_from(n).expect("packet length nonnegative");
    let copied = wire_len.min(buffer.len());
    Ok(Some(CapturedPacket {
        bytes: buffer[..copied].to_vec(),
        wire_len,
        truncated: wire_len > copied || message.msg_flags & libc::MSG_TRUNC != 0,
        control_truncated: message.msg_flags & libc::MSG_CTRUNC != 0,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TcpTuple {
    source: SocketAddrV4,
    destination: SocketAddrV4,
}

type TcpPayload<'a> = (TcpTuple, u32, &'a [u8]);

fn tcp_payload(packet: &CapturedPacket) -> Result<Option<TcpPayload<'_>>, String> {
    if packet.truncated || packet.control_truncated || packet.bytes.len() != packet.wire_len {
        return Err("truncated packet capture".to_owned());
    }
    let bytes = &packet.bytes;
    if bytes.len() < 40 || bytes[0] >> 4 != 4 {
        return Ok(None);
    }
    let ip_len = usize::from(bytes[0] & 0x0f) * 4;
    if ip_len < 20 || bytes.len() < ip_len + 20 || bytes[9] != 6 {
        return Ok(None);
    }
    let total = usize::from(u16::from_be_bytes([bytes[2], bytes[3]]));
    if total > bytes.len() || total < ip_len + 20 {
        return Err("ambiguous IPv4 total length".to_owned());
    }
    let tcp = &bytes[ip_len..total];
    let tcp_len = usize::from(tcp[12] >> 4) * 4;
    if tcp_len < 20 || tcp_len > tcp.len() {
        return Err("ambiguous TCP header length".to_owned());
    }
    let source = SocketAddrV4::new(
        Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]),
        u16::from_be_bytes([tcp[0], tcp[1]]),
    );
    let destination = SocketAddrV4::new(
        Ipv4Addr::new(bytes[16], bytes[17], bytes[18], bytes[19]),
        u16::from_be_bytes([tcp[2], tcp[3]]),
    );
    let sequence = u32::from_be_bytes([tcp[4], tcp[5], tcp[6], tcp[7]]);
    Ok(Some((TcpTuple { source, destination }, sequence, &tcp[tcp_len..])))
}

impl PacketEvidence {
    fn assert_lossless(&self) {
        assert_eq!(self.drops, 0, "AF_PACKET reports no drops");
        for packet in &self.packets {
            assert!(!packet.truncated && !packet.control_truncated);
            assert_eq!(packet.bytes.len(), packet.wire_len);
        }
    }

    pub fn assert_positive_control_and_no_tuple(&self, backend: SocketAddrV4) {
        self.assert_lossless();
        assert!(
            self.packets.iter().any(|packet| packet
                .bytes
                .windows(b"V6-UPLINK-POSITIVE".len())
                .any(|window| window == b"V6-UPLINK-POSITIVE")),
            "uplink capture observed its positive control"
        );
        let matching = self
            .packets
            .iter()
            .filter_map(|packet| tcp_payload(packet).transpose())
            .collect::<Result<Vec<_>, _>>()
            .expect("uplink packet parsing is unambiguous")
            .into_iter()
            .filter(|(tuple, _, _)| tuple.destination == backend || tuple.source == backend)
            .count();
        assert_eq!(matching, 0, "same-node backend tuple emitted no uplink frame");
    }

    pub fn assert_tls13_no_cleartext(&self, backend: SocketAddrV4) {
        self.assert_lossless();
        let backend_rows =
            socket_rows().into_iter().filter(|row| row.peer == backend).collect::<Vec<_>>();
        let candidates = backend_rows
            .iter()
            .filter(|row| {
                row.record.contains("tcp-ulp-tls")
                    && (row.record.contains("version:1.3") || row.record.contains("version: 1.3"))
                    && (row.record.contains("txconf:sw") || row.record.contains("txconf: sw"))
                    && (row.record.contains("rxconf:sw") || row.record.contains("rxconf: sw"))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            candidates.len(),
            1,
            "one exact bidirectional TLS 1.3 leg-F socket; backend rows: {backend_rows:#?}"
        );
        assert_eq!(inode_fds(candidates[0].inode).len(), 1, "one fd owner of the kTLS inode");
        let tuple = TcpTuple { source: candidates[0].local, destination: candidates[0].peer };
        let mut directions = std::collections::BTreeSet::new();
        let mut streams: std::collections::BTreeMap<
            TcpTuple,
            std::collections::BTreeMap<u32, Vec<u8>>,
        > = std::collections::BTreeMap::new();
        for packet in &self.packets {
            if let Some((observed, sequence, payload)) =
                tcp_payload(packet).expect("loopback packet parsing is unambiguous")
                && (observed == tuple
                    || observed
                        == TcpTuple { source: tuple.destination, destination: tuple.source })
                && !payload.is_empty()
            {
                streams
                    .entry(observed)
                    .or_default()
                    .entry(sequence)
                    .or_insert_with(|| payload.to_vec());
            }
        }
        for (observed, chunks) in streams {
            let bytes = chunks.into_values().flatten().collect::<Vec<_>>();
            assert!(
                !bytes
                    .windows(overdrive_testing::guest_app::V6_VIP_REQUEST.len())
                    .any(|window| window == overdrive_testing::guest_app::V6_VIP_REQUEST)
            );
            assert!(
                !bytes
                    .windows(overdrive_testing::guest_app::V6_VIP_RESPONSE.len())
                    .any(|window| window == overdrive_testing::guest_app::V6_VIP_RESPONSE)
            );
            assert!(
                bytes.windows(5).any(|window| {
                    window[0] == 0x17
                        && window[1] == 0x03
                        && window[2] == 0x03
                        && usize::from(u16::from_be_bytes([window[3], window[4]])) > 0
                }),
                "TLS application-data record appears on {observed:?}"
            );
            directions.insert(observed);
        }
        assert_eq!(directions.len(), 2, "TLS application data appears in both directions");
    }
}

pub fn without_permitted_lifecycle_delta(row: &AllocStatusRowBody) -> AllocStatusRowBody {
    // Start from the COMPLETE observable row universe and normalize only the
    // seven explicitly-permitted lifecycle/ephemeral fields. Every other field
    // remains in the value compared by `assert_exact_lifecycle_delta`.
    let mut complement = row.clone();
    complement.state = AllocStateWire::Pending;
    complement.reason = None;
    complement.workload_addr = None;
    complement.started_at = None;
    complement.exit_code = None;
    complement.last_transition = None;
    complement.terminal = None;
    complement
}

pub fn assert_exact_lifecycle_delta(running: &AllocStatusRowBody, terminal: &AllocStatusRowBody) {
    assert_exact_lifecycle_complement(running, terminal);
    assert_eq!(terminal.exit_code, Some(0), "a naturally completed VM Job exposes exit code zero");
}

pub fn assert_exact_operator_stopped_service_lifecycle_delta(
    running: &AllocStatusRowBody,
    terminal: &AllocStatusRowBody,
) {
    assert_exact_lifecycle_complement(running, terminal);
    let settled_reason = TransitionReason::Stopped { by: StoppedBy::Reconciler };
    assert_eq!(
        terminal.reason.as_ref(),
        Some(&settled_reason),
        "the settled operator-stopped Service row keeps its compatibility Reconciler reason"
    );
    assert_eq!(
        terminal.last_transition.as_ref().map(|transition| &transition.reason),
        Some(&settled_reason),
        "the terminal transition copies the settled row's compatibility Reconciler reason"
    );
    assert_eq!(
        terminal.terminal,
        Some(TerminalCondition::Stopped { by: StoppedBy::Operator }),
        "an operator-stopped Service publishes the approved Stopped terminal condition"
    );
    assert_eq!(
        terminal.exit_code, None,
        "stopping a Service does not misreport the reaped VMM status as an application exit"
    );
}

pub fn assert_exact_lifecycle_complement(
    running: &AllocStatusRowBody,
    terminal: &AllocStatusRowBody,
) {
    // Exact permitted delta over the complete row:
    // state Running -> Terminated; terminal writers may either forward the
    // canonical guest address (the exit-observer path) or clear it (the
    // terminal action-shim path); reason/last_transition/current terminal are
    // replaced; the logical observation timestamp is restamped. No other row
    // field may change.
    assert_eq!(running.state, AllocStateWire::Running);
    assert_eq!(terminal.state, AllocStateWire::Terminated);
    assert_ne!(
        running.reason, terminal.reason,
        "the Running transition reason is replaced by the terminal stop reason"
    );
    assert!(running.workload_addr.is_some(), "Running VM carries its live guest address");
    assert!(
        terminal.workload_addr.is_none() || terminal.workload_addr == running.workload_addr,
        "terminal rows may clear or forward only the canonical guest address"
    );
    assert!(running.started_at.is_some(), "Running row is timestamped");
    assert!(terminal.started_at.is_some(), "terminal row is timestamped");
    assert_ne!(running.started_at, terminal.started_at, "the lifecycle observation is restamped");
    assert_eq!(running.exit_code, None, "a running allocation has no exit result");
    assert_ne!(
        running.last_transition, terminal.last_transition,
        "the Running transition record is replaced by the terminal transition"
    );
    assert_eq!(
        without_permitted_lifecycle_delta(terminal),
        without_permitted_lifecycle_delta(running),
        "every observable row field outside the seven permitted lifecycle deltas must be equal"
    );
}
