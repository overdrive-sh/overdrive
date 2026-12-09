use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::BTreeMap;
use std::io::Read as _;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::Duration;

use overdrive_core::SpiffeId;
use overdrive_core::UnixInstant;
use overdrive_core::aggregate::{
    DriverInput, IntentKey, ResourcesInput, Service, VmInput, WorkloadIntent, WorkloadKind,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput};
use overdrive_core::ca::kek::KEK_LEN;
use overdrive_core::ca::root_key_envelope::KekId;
use overdrive_core::dataplane::{Proto, ServiceFrontend};
use overdrive_core::eval_broker::{Evaluation, EvaluationBroker};
use overdrive_core::gateway_identity::{GatewayIdentityDesired, GatewayIdentityEpoch};
use overdrive_core::id::{ContentHash, NodeId, ServiceVip, WorkloadId};
use overdrive_core::public_ingress::{
    GatewayApplicationStatusRowV1, GatewayListenerStatus, PublicCertifiedKeyId, PublicHostname,
    PublicRouteInput, Route, RouteGeneration, RouteId, ServiceListenerReferenceInput,
};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::traits::ca::{Ca, SvidRequest};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::dataplane::{Backend, Dataplane};
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_gateway::application::{
    GatewayHandle, GatewayRouteCommands, GatewayRuntimeDependencies, GatewayShutdownReport,
    GatewayStatusReads, UnboundGatewayBuilder,
};
use overdrive_gateway::ports::{
    GatewayConnectCleanup, GatewayConnectDataplane, GatewayIdentityActionTarget,
};
use overdrive_gateway::runtime::GatewayLimits;
use overdrive_gateway::{GatewayConfig, ManualCertifiedKeyConfig};
use overdrive_host::ca::PublicCertifiedKeyAeadCodec;
use overdrive_store_local::LocalIntentStore;
use rand::SeedableRng;
use rand::rngs::StdRng;
use tempfile::TempDir;

use overdrive_sim::adapters::ca::SimCa;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::entropy::SimEntropy;
use overdrive_sim::adapters::gateway::{
    LegScript, PublicLegScript, SimConnectHold, SimGatewayClientMtls, SimGatewayConnectDataplane,
    SimGatewayIdentityActionTarget, SimGatewayIdentityLifecycleControl, SimGatewayRelay,
};
use overdrive_sim::adapters::kek::SimKek;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::read_ports::SimServiceVipView;

const GENERATION_LIFECYCLE_NAME: &str = "gateway-application-generation-lifecycle-is-safe";
const SHUTDOWN_CONVERGES_NAME: &str = "gateway-application-shutdown-converges";
const HOST: &str = "gateway-node";
const HOSTNAME: &str = "api.example.com";
const SERVICE_PORT: u16 = 8080;
/// Loopback address slots per case kind: 250 x 250.
const SLOTS: u64 = 62_500;
const PUBLIC_PORT: u16 = 443;
const ROUTE_ID: &str = "api-route";
/// Real-time bound of every wait on an owner task.
const WAIT_STEPS: u32 = 600;
const WAIT_STEP: Duration = Duration::from_millis(5);
/// The retained connection's keep-alive idle span on the injected clock: the
/// script delivers the peer's close_notify this long after the first response.
const RETAIN_SPAN: Duration = Duration::from_secs(2);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
const CLOCK_STEP: Duration = Duration::from_millis(100);

/// A throwaway self-signed leaf for `api.example.com` valid 2020..2100, minted
/// once with rcgen; it protects nothing.
const FIXTURE_CHAIN_PEM: &str = "-----BEGIN CERTIFICATE-----\n\
MIIBZDCCAQqgAwIBAgIUM2Y6Hz6d6yaNpC4bACIgCj/dXlYwCgYIKoZIzj0EAwIw\n\
ITEfMB0GA1UEAwwWcmNnZW4gc2VsZiBzaWduZWQgY2VydDAgFw0yMDAxMDEwMDAw\n\
MDBaGA8yMTAwMDEwMTAwMDAwMFowITEfMB0GA1UEAwwWcmNnZW4gc2VsZiBzaWdu\n\
ZWQgY2VydDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABJBFy+iaVB84WRanC8Fn\n\
RG+C7qi5xuBj8eyys0YZMVdKHPZx8EGLKXaRvkDnIbjiGLdVWdboh9vB3sGgEM+0\n\
TnmjHjAcMBoGA1UdEQQTMBGCD2FwaS5leGFtcGxlLmNvbTAKBggqhkjOPQQDAgNI\n\
ADBFAiBXmZx6J0SBkDFvX7jVKfsPvpQoashfJZHt5/f2K5nx1wIhAJJwZfwqWdm8\n\
1z6qjMKo2GRLMfWBBmQDPAqYiFId9E1M\n\
-----END CERTIFICATE-----\n";
const FIXTURE_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgY83Ae6Wzj7SwGAWV\n\
EszPknPMHiPHQiG3seFUvfPklcGhRANCAASQRcvomlQfOFkWpwvBZ0Rvgu6oucbg\n\
Y/HssrNGGTFXShz2cfBBiyl2kb5A5yG44hi3VVnW6Ifbwd7BoBDPtE55\n\
-----END PRIVATE KEY-----\n";

// Route and Service builders
// ---------------------------------------------------------------------------

fn route_id() -> RouteId {
    RouteId::new(ROUTE_ID).unwrap_or_else(|_| unreachable!("fixed Route ID is valid"))
}

fn route(path: &str) -> Route {
    Route::from_submit(PublicRouteInput {
        id: ROUTE_ID.to_owned(),
        hostname: HOSTNAME.to_owned(),
        path: path.to_owned(),
        path_match: "segment_prefix".to_owned(),
        certified_key: "api-origin".to_owned(),
        target: ServiceListenerReferenceInput {
            service: "api".to_owned(),
            port: SERVICE_PORT,
            protocol: "tcp".to_owned(),
        },
    })
    .unwrap_or_else(|error| unreachable!("fixed Route input is valid: {error}"))
}

// ---------------------------------------------------------------------------
// The rig: one production composition over Sim ports
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Addresses {
    bind: Ipv4Addr,
    vip: Ipv4Addr,
}

impl Addresses {
    /// The address pair of `slot` for a case of `kind`.
    fn at(kind: u8, slot: u64) -> Self {
        let third = u8::try_from(slot / 250).unwrap_or(0);
        let fourth = u8::try_from(slot % 250).unwrap_or(0) + 1;
        Self {
            bind: Ipv4Addr::new(127, kind, third, fourth),
            vip: Ipv4Addr::new(127, kind + 2, third, fourth),
        }
    }
}

/// Claim a distinct address pair for one case of `kind` by binding the Service
/// frontend listener at the first free slot.
///
/// The addresses are process-private state: nothing in the trace renders them
/// (the status shows only `bound`). The search starts from a slot mixed from
/// the seed and the process id, so concurrent processes that run the same or
/// neighbouring seeds land apart without touching the seed-determined trace.
/// The bind is the claim: `AddrInUse` moves to the next slot, any other error
/// is returned.
fn claim_addresses(kind: u8, seed: u64) -> Result<(Addresses, std::net::TcpListener), String> {
    let mixed = (seed ^ (u64::from(std::process::id()) << 32)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let start = (mixed >> 16) % SLOTS;
    for step in 0..SLOTS {
        let addresses = Addresses::at(kind, (start + step) % SLOTS);
        match std::net::TcpListener::bind((addresses.vip, SERVICE_PORT)) {
            Ok(listener) => return Ok((addresses, listener)),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {}
            Err(error) => {
                return Err(format!(
                    "Service frontend listener {}:{SERVICE_PORT}: {error}",
                    addresses.vip
                ));
            }
        }
    }
    Err("no free loopback address pair for the case".to_owned())
}

/// The durable stores and Sim ports one composition is built from; they
/// outlive a restart.
struct Ports {
    chain_path: std::path::PathBuf,
    key_path: std::path::PathBuf,
    addresses: Addresses,
    clock: Arc<SimClock>,
    intent: Arc<LocalIntentStore>,
    observations: Arc<SimObservationStore>,
    vip_view: Arc<SimServiceVipView>,
    connect: Arc<SimGatewayConnectDataplane>,
    tconnect: Arc<TracedConnect>,
    tclock: Arc<TraceClock>,
    hold: SimConnectHold,
    relay: Arc<SimGatewayRelay>,
    identity: Arc<SimGatewayIdentityActionTarget>,
    backend_identity: SpiffeId,
    seed: u64,
}

struct Rig {
    _dir: TempDir,
    ports: Ports,
    _frontend_listener: std::net::TcpListener,
    routes: GatewayRouteCommands,
    status: GatewayStatusReads,
    handle: Option<GatewayHandle>,
    retained: Option<TcpStream>,
    shutdown: Option<tokio::task::JoinHandle<GatewayShutdownReport>>,
    /// V-6 probe: the path prefix of the Route that is Current, so the retained request matches it.
    cur_path: String,
}

/// Poll `ready` every `WAIT_STEP` of real time, at most `WAIT_STEPS` times.
async fn poll_until(mut ready: impl FnMut() -> bool) -> bool {
    for _ in 0..WAIT_STEPS {
        if ready() {
            return true;
        }
        tokio::time::sleep(WAIT_STEP).await;
    }
    false
}

fn node_id() -> Result<NodeId, String> {
    NodeId::new(HOST).map_err(|error| format!("node ID: {error}"))
}

impl Rig {
    async fn start(seed: u64, kind: u8) -> Result<Self, String> {
        let (addresses, listener) = claim_addresses(kind, seed)?;
        let dir = tempfile::tempdir().map_err(|error| format!("tempdir: {error}"))?;
        let chain_path = dir.path().join("api-origin-chain.pem");
        let key_path = dir.path().join("api-origin-key.pem");
        write_private(&chain_path, FIXTURE_CHAIN_PEM, 0o644)?;
        write_private(&key_path, FIXTURE_KEY_PEM, 0o600)?;
        let clock = Arc::new(SimClock::new());
        let intent = Arc::new(
            LocalIntentStore::open(dir.path().join("intent.redb"))
                .map_err(|error| format!("intent store: {error}"))?,
        );
        let node = node_id()?;
        let observations = Arc::new(SimObservationStore::single_peer(node.clone(), seed));
        spawn_status_subscriber(observations.clone()).await;
        let vip_view = persist_api_service(&intent, addresses.vip).await?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("nonblocking frontend listener: {error}"))?;
        let frontend = ServiceFrontend::new(
            ServiceVip::new(addresses.vip.into()).map_err(|error| format!("VIP: {error}"))?,
            NonZeroU16::new(SERVICE_PORT).ok_or("service port is nonzero")?,
            Proto::Tcp,
        )
        .map_err(|error| format!("frontend: {error}"))?;

        let workload = WorkloadId::new("api").map_err(|error| format!("workload ID: {error}"))?;
        let backend_identity = SpiffeId::for_workload(&workload);
        let dataplane = Arc::new(SimDataplane::new());
        dataplane
            .update_service(
                frontend,
                vec![Backend {
                    workload_identity: backend_identity.clone(),
                    addr: std::net::SocketAddr::from((addresses.vip, SERVICE_PORT)),
                    weight: 1,
                    healthy: true,
                }],
            )
            .await
            .map_err(|error| format!("program the Service: {error}"))?;
        let connect = Arc::new(SimGatewayConnectDataplane::new(dataplane));
        let tconnect = Arc::new(TracedConnect(connect.clone()));
        let tclock = Arc::new(TraceClock::new(clock.clone()));
        let hold = connect.connect_hold();
        let relay = Arc::new(SimGatewayRelay::new(tclock.clone()));

        let identity = fresh_identity(&clock, seed)?;
        let ports = Ports {
            chain_path,
            key_path,
            addresses,
            clock,
            intent,
            observations,
            vip_view,
            connect,
            tconnect,
            tclock,
            hold,
            relay,
            identity,
            backend_identity,
            seed,
        };
        let (handle, routes, status) = compose(&ports).await?;
        Ok(Self {
            _dir: dir,
            ports,
            _frontend_listener: listener,
            routes,
            status,
            handle: Some(handle),
            retained: None,
            shutdown: None,
            cur_path: "/v1".to_owned(),
        })
    }

    async fn status(&self) -> Result<Option<GatewayApplicationStatusRowV1>, String> {
        self.status
            .application_status()
            .await
            .map_err(|error| format!("application status read: {error}"))
    }

    async fn wait_status(
        &self,
        what: &str,
        predicate: impl Fn(&GatewayApplicationStatusRowV1) -> bool,
    ) -> Result<GatewayApplicationStatusRowV1, String> {
        let mut last = None;
        for _ in 0..WAIT_STEPS {
            if let Some(row) = self.status().await? {
                if predicate(&row) {
                    return Ok(row);
                }
                last = Some(row);
            }
            tokio::time::sleep(WAIT_STEP).await;
        }
        Err(format!("timed out waiting for {what}; last status {}", render_row(last.as_ref())))
    }

    /// Wait until the connect path holds no intent and no receipt: every probe
    /// has completed and its cleanup has run.
    async fn wait_connect_idle(&self) -> Result<(), String> {
        if poll_until(|| self.live_counts() == (Some(0), Some(0))).await {
            return Ok(());
        }
        Err(format!("the connect path never went idle; counts {:?}", self.live_counts()))
    }

    /// Wait until exactly `gates` staged gates are parked at the identity wait
    /// and the connect path holds no intent and no receipt: a parked gate has
    /// not reached the connector probe, so it has opened nothing. Both reads
    /// are of settled state: each parked gate's task is blocked on the hold
    /// until released, so nothing further moves until the next action.
    async fn wait_gates_parked(&self, gates: u32) -> Result<(), String> {
        let hold = &self.ports.hold;
        let settled = (Some(0), Some(0));
        let parked = usize::try_from(gates).unwrap_or(usize::MAX);
        if poll_until(|| hold.held_entries() == parked && self.live_counts() == settled).await {
            return Ok(());
        }
        Err(format!(
            "the gate hold did not settle: expected {gates} parked with counts \
             {settled:?}, found {} parked with counts {:?}",
            hold.held_entries(),
            self.live_counts()
        ))
    }

    fn live_counts(&self) -> (Option<u32>, Option<u32>) {
        (
            self.ports.connect.live_intent_count().ok(),
            self.ports
                .connect
                .live_receipts()
                .ok()
                .and_then(|receipts| u32::try_from(receipts.len()).ok()),
        )
    }

    /// Open one real client connection to the public listener, scripted as a
    /// keep-alive connection that serves one response and idles until
    /// `RETAIN_SPAN` of injected time passes.
    async fn retain_connection(&mut self) -> Result<(), String> {
        let first = self.ports.relay.leg_transcripts().len();
        self.ports.relay.script_public_connection(PublicLegScript {
            sni: PublicHostname::new(HOSTNAME).map_err(|error| format!("SNI: {error}"))?,
            inbound: LegScript::new()
                .octets(format!("GET {}/retained HTTP/1.1\r\nHost: api.example.com\r\n\r\n", self.cur_path).into_bytes())
                .quiet(RETAIN_SPAN)
                .close_notify(),
        });
        self.ports.relay.script_upstream_leg(
            LegScript::new().octets(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\none".to_vec()),
        );
        let client = TcpStream::connect(SocketAddrV4::new(self.ports.addresses.bind, PUBLIC_PORT))
            .map_err(|error| format!("connect to the public listener: {error}"))?;
        self.retained = Some(client);
        let relay = &self.ports.relay;
        let served = poll_until(|| {
            relay
                .leg_transcripts()
                .iter()
                .skip(first)
                .any(|leg| leg.written.windows(12).any(|window| window == b"HTTP/1.1 200"))
        })
        .await;
        if served {
            return Ok(());
        }
        Err("the retained connection never served its first response".to_owned())
    }

    /// Release the retained connection: its idle span elapses on the injected
    /// clock, the peer's close_notify arrives and the connection closes.
    async fn release_retained(&mut self) -> Result<(), String> {
        tr("tick 2s");
        self.ports.clock.tick(RETAIN_SPAN);
        settle().await;
        if poll_until(|| self.ports.relay.live_leg_count() == 0).await {
            self.retained = None;
            return Ok(());
        }
        Err("the retained connection never closed after its idle span".to_owned())
    }

    fn begin_shutdown(&mut self) -> Result<(), String> {
        let handle = self.handle.take().ok_or("the gateway is not running")?;
        self.shutdown = Some(tokio::spawn(handle.shutdown(SHUTDOWN_GRACE)));
        Ok(())
    }

    async fn finish_shutdown(&mut self) -> Result<GatewayShutdownReport, String> {
        let task = self.shutdown.take().ok_or("shutdown was never begun")?;
        for _ in 0..(WAIT_STEPS * 4) {
            if task.is_finished() {
                return task.await.map_err(|error| format!("shutdown task: {error}"));
            }
            tr("tick 100ms");
            self.ports.clock.tick(CLOCK_STEP);
            settle().await;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        task.abort();
        Err("shutdown did not finish within the grace".to_owned())
    }

    /// Restart: stop the running owner cleanly, then compose again over the
    /// unchanged durable stores.
    async fn restart(&mut self) -> Result<(), String> {
        self.begin_shutdown()?;
        let report = self.finish_shutdown().await?;
        if !report.is_clean() {
            return Err(format!("restart's shutdown was not clean: {report:?}"));
        }
        // The gateway identity is volatile: the clean stop cleared it, and the
        // node's SVID issuance supplies a fresh one for the restarted owner.
        self.ports.identity = fresh_identity(&self.ports.clock, self.ports.seed)?;
        let (handle, routes, status) = compose(&self.ports).await?;
        self.routes = routes;
        self.status = status;
        self.handle = Some(handle);
        Ok(())
    }
}

/// A gateway identity slot holding a freshly issued, audited SVID at the first
/// epoch.
fn fresh_identity(
    clock: &Arc<SimClock>,
    seed: u64,
) -> Result<Arc<SimGatewayIdentityActionTarget>, String> {
    let node = node_id()?;
    let identity = Arc::new(SimGatewayIdentityActionTarget::new(GatewayIdentityDesired {
        epoch: GatewayIdentityEpoch::first(),
        spiffe_id: Some(SpiffeId::for_gateway(&node)),
    }));
    let ca = SimCa::new(Arc::new(SimEntropy::new(seed)));
    let now = clock.unix_now();
    let material = ca
        .issue_svid(&SvidRequest::new(
            SpiffeId::for_gateway(&node),
            UnixInstant::from_unix_duration(now),
            UnixInstant::from_unix_duration(now + Duration::from_secs(86_400)),
        ))
        .map_err(|error| format!("gateway SVID: {error}"))?;
    identity.hold_audited(GatewayIdentityEpoch::first(), material);
    Ok(identity)
}

/// Compose the production owner over the durable stores and Sim ports.
async fn compose(
    ports: &Ports,
) -> Result<(GatewayHandle, GatewayRouteCommands, GatewayStatusReads), String> {
    let config = GatewayConfig::new(
        ports.addresses.bind,
        ManualCertifiedKeyConfig::new(
            PublicCertifiedKeyId::new("api-origin")
                .map_err(|error| format!("certified-key ID: {error}"))?,
            ports.chain_path.clone(),
            ports.key_path.clone(),
        ),
    );
    let kek_id = KekId::new("overdrive-public-certified-key")
        .map_err(|error| format!("custody KEK ID: {error}"))?;
    let kek = Arc::new(SimKek::new().with(&kek_id, [0x5a; KEK_LEN]));
    let intent_port: Arc<dyn IntentStore> = ports.intent.clone();
    let observation_port: Arc<dyn ObservationStore> = ports.observations.clone();
    let clock_port: Arc<dyn Clock> = ports.tclock.clone();
    let node = node_id()?;
    let builder = UnboundGatewayBuilder::new(
        node.clone(),
        config,
        intent_port,
        observation_port,
        ports.vip_view.clone(),
        Arc::new(PublicCertifiedKeyAeadCodec::new(kek)),
        clock_port.clone(),
    )
    .await
    .map_err(|error| format!("gateway builder: {error}"))?;
    let routes = builder.route_commands();
    let status = builder.status_reads();
    let (builder, seal) = builder.into_builder();
    let client = SimGatewayClientMtls::new(seal, ports.relay.clone(), clock_port.clone());
    client.set_peer(ports.backend_identity.clone());
    let evaluation = Evaluation {
        reconciler: ReconcilerName::new("gateway-svid-lifecycle")
            .map_err(|error| format!("reconciler name: {error}"))?,
        target: TargetResource::new(&format!("node/{}", node.as_str()))
            .map_err(|error| format!("target: {error}"))?,
    };
    let lifecycle = SimGatewayIdentityLifecycleControl::new(
        ports.identity.clone(),
        Arc::new(parking_lot::Mutex::new(EvaluationBroker::new())),
        evaluation,
        clock_port,
    )
    .with_hold(ports.hold.clone());
    let connect: Arc<dyn GatewayConnectDataplane> = ports.tconnect.clone();
    let dependencies = GatewayRuntimeDependencies::new(
        GatewayLimits::first_slice(),
        connect,
        Arc::new(client),
        Arc::new(lifecycle),
        ports.relay.clone(),
    );
    Ok((builder.start(dependencies).await.into_parts(), routes, status))
}

fn write_private(path: &std::path::Path, contents: &str, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::write(path, contents).map_err(|error| format!("write {}: {error}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| format!("chmod {}: {error}", path.display()))
}

async fn persist_api_service(
    intent: &LocalIntentStore,
    vip: Ipv4Addr,
) -> Result<Arc<SimServiceVipView>, String> {
    let service = Service::from_submit(ServiceSpecInput {
        id: "api".to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(10),
            memory: ByteSize::new(16 * 1024 * 1024),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/bin/true".to_owned(),
            args: Vec::new(),
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: vec![ListenerInput { port: SERVICE_PORT, protocol: "tcp".to_owned() }],
        startup_probes: Vec::new(),
        readiness_probes: Vec::new(),
        liveness_probes: Vec::new(),
    })
    .map_err(|error| format!("api Service input: {error}"))?;
    let workload_id = service.id.clone();
    let service_intent = WorkloadIntent::Service(service);
    let digest = service_intent.spec_digest().map_err(|error| format!("digest: {error}"))?;
    let archived =
        service_intent.archive_for_store().map_err(|error| format!("archive: {error}"))?;
    intent
        .put(IntentKey::for_workload(&workload_id).as_bytes(), archived.as_ref())
        .await
        .map_err(|error| format!("persist api Service: {error}"))?;
    intent
        .put(
            IntentKey::for_workload_kind(&workload_id).as_bytes(),
            &[WorkloadKind::Service.discriminator_byte()],
        )
        .await
        .map_err(|error| format!("persist api Service kind: {error}"))?;
    Ok(Arc::new(SimServiceVipView::new(BTreeMap::<ContentHash, ServiceVip>::from([(
        digest,
        ServiceVip::new(vip.into()).map_err(|error| format!("VIP: {error}"))?,
    )]))))
}

fn short(generation: &dyn std::fmt::Debug) -> String {
    let rendered = format!("{generation:?}");
    rendered.chars().filter(char::is_ascii_hexdigit).take(8).collect()
}

fn render_row(row: Option<&GatewayApplicationStatusRowV1>) -> String {
    let Some(row) = row else {
        return "no-row".to_owned();
    };
    let one = |generation: &overdrive_core::public_ingress::GatewayApplicationGenerationStatus| {
        format!(
            "{}:{}",
            short(&generation.application_generation),
            short(&generation.route_generation)
        )
    };
    let listener = match row.listener {
        GatewayListenerStatus::Unbound => "unbound".to_owned(),
        GatewayListenerStatus::Bound { .. } => "bound".to_owned(),
    };
    format!(
        "listener={listener} staged={} current={} draining=[{}] unavailable={:?} connect={:?}",
        row.staged.as_ref().map_or_else(|| "-".to_owned(), one),
        row.current.as_ref().map_or_else(|| "-".to_owned(), one),
        row.draining.iter().map(one).collect::<Vec<_>>().join(","),
        row.unavailable,
        row.connect_path,
    )
}

fn frontend_for(addresses: Addresses) -> Result<ServiceFrontend, String> {
    ServiceFrontend::new(
        ServiceVip::new(addresses.vip.into()).map_err(|error| format!("VIP: {error}"))?,
        NonZeroU16::new(SERVICE_PORT).ok_or("service port is nonzero")?,
        Proto::Tcp,
    )
    .map_err(|error| format!("frontend: {error}"))
}

// ======================================================================================================
// V-6 probe additions: a seeded op interpreter over the composed rig, a status-diff mapper to spec actions,
// and the projection (current / draining generation ids numbered by first appearance).
// ======================================================================================================

use crate::{Step as QStep, Trace};
use crate::{settle, settle_all, tr, TraceClock, TracedConnect};
use overdrive_core::public_ingress::GatewayApplicationGenerationStatus;
use rand::Rng;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Hold,
    Apply(u8),
    ReleaseProbe,
    Retain,
    ReleaseRetained,
    Withdraw,
    Restart,
}

/// The planner's own model, used only to keep the schedule within the spec's guards (route generations <= 3).
pub fn plan(seed: u64) -> Vec<Op> {
    let mut rng = StdRng::seed_from_u64(seed ^ 0x6a7e);
    let len = rng.gen_range(4..=11);
    let (mut held, mut cur, mut route_on, mut retained, mut declares, mut restarts) =
        (false, false, false, false, 0u32, 0u32);
    let mut staged_live = false;
    let mut out = Vec::new();
    for _ in 0..len {
        let mut c: Vec<(Op, u32)> = Vec::new();
        if !held {
            c.push((Op::Hold, 2));
        }
        if declares < 3 {
            c.push((Op::Apply(u8::try_from(declares).unwrap_or(0)), 5));
        }
        if held {
            c.push((Op::ReleaseProbe, 4));
        }
        if cur && !retained {
            c.push((Op::Retain, 3));
        }
        if retained {
            c.push((Op::ReleaseRetained, 3));
        }
        if route_on && !held {
            c.push((Op::Withdraw, 2));
        }
        if !retained && !held && restarts < 1 && (!route_on || declares < 3) {
            c.push((Op::Restart, 1));
        }
        let total: u32 = c.iter().map(|x| x.1).sum();
        let mut pick = rng.gen_range(0..total);
        let mut op = c[0].0;
        for (o, w) in &c {
            if pick < *w {
                op = *o;
                break;
            }
            pick -= w;
        }
        match op {
            Op::Hold => held = true,
            Op::Apply(_) => {
                declares += 1;
                route_on = true;
                if held {
                    staged_live = true;
                } else {
                    cur = true;
                }
            }
            Op::ReleaseProbe => {
                held = false;
                if staged_live && route_on {
                    cur = true;
                }
                staged_live = false;
            }
            Op::Retain => retained = true,
            Op::ReleaseRetained => retained = false,
            Op::Withdraw => {
                route_on = false;
                cur = false;
            }
            Op::Restart => {
                restarts += 1;
                if route_on {
                    declares += 1;
                }
            }
        }
        out.push(op);
    }
    if held {
        out.push(Op::ReleaseProbe);
    }
    if retained {
        out.push(Op::ReleaseRetained);
    }
    out
}

fn key(g: &GatewayApplicationGenerationStatus) -> String {
    format!("{:?}", g.application_generation)
}

#[derive(Default)]
struct Mapper {
    gids: BTreeMap<String, i32>,
    /// token -> kind ("connect": parked inside the connect probe, completes late; "identity": cancelled when superseded)
    inflight: BTreeMap<i32, &'static str>,
    boot_first: bool,
    leased: Option<i32>,
    held_kinds: Vec<(i32, &'static str)>,
}

impl Mapper {
    fn gid(&mut self, g: &GatewayApplicationGenerationStatus) -> i32 {
        let n = i32::try_from(self.gids.len()).unwrap_or(0) + 1;
        *self.gids.entry(key(g)).or_insert(n)
    }
    fn expect(&mut self, row: &Option<GatewayApplicationStatusRowV1>) -> String {
        let (cur, dr): (Vec<i32>, Vec<i32>) = match row {
            None => (vec![], vec![]),
            Some(r) => {
                let c = r.current.iter().map(|g| self.gid(g)).collect();
                let d = r.draining.iter().map(|g| self.gid(g)).collect();
                (c, d)
            }
        };
        let set = |v: &[i32]| format!("Set({})", v.iter().map(i32::to_string).collect::<Vec<_>>().join(", "));
        format!("st.current.map(o => o.gid) == {} and st.draining.map(o => o.gid) == {} and Safety", set(&cur), set(&dr))
    }
}

pub struct Recorded {
    pub trace: Trace,
    pub restart_same_gen: Vec<bool>,
}

/// Waits until the number of parked gates and the live connect counts have not changed for 20 consecutive polls.
async fn wait_parked_stable(rig: &Rig) -> Result<usize, String> {
    let mut last = (rig.ports.hold.held_entries(), rig.live_counts());
    let mut quiet = 0;
    for _ in 0..(WAIT_STEPS * 2) {
        tokio::time::sleep(WAIT_STEP).await;
        let now = (rig.ports.hold.held_entries(), rig.live_counts());
        if now == last {
            quiet += 1;
            if quiet >= 20 {
                return Ok(last.0);
            }
        } else {
            quiet = 0;
            last = now;
        }
    }
    Err("the gate hold never settled".to_owned())
}

pub async fn record(seed: u64) -> Result<Recorded, String> {
    let ops = plan(seed);
    run(seed, ops).await
}

/// The ops of the existing `generation_lifecycle` case: 4 applies, hold/release slots, the seeded tail.
pub fn existing_ops(seed: u64) -> Vec<Op> {
    use rand::Rng as _;
    let mut v = vec![Op::Hold, Op::Apply(0), Op::Apply(1), Op::ReleaseProbe, Op::Retain, Op::Hold, Op::Apply(2), Op::Apply(3), Op::ReleaseProbe];
    match StdRng::seed_from_u64(seed).gen_range(0..3_u8) {
        0 => v.extend([Op::Withdraw, Op::ReleaseRetained, Op::Restart]),
        1 => v.extend([Op::ReleaseRetained, Op::Withdraw, Op::Restart]),
        _ => v.extend([Op::ReleaseRetained, Op::Restart, Op::Withdraw]),
    }
    v
}

pub async fn record_existing(seed: u64) -> Result<Recorded, String> {
    run(seed, existing_ops(seed)).await
}

async fn run(seed: u64, ops: Vec<Op>) -> Result<Recorded, String> {
    let mut rig = Rig::start(seed, 120 + u8::try_from(seed % 3).unwrap_or(0) * 0).await?;
    let frontend = frontend_for(rig.ports.addresses)?;
    let mut m = Mapper { boot_first: true, ..Mapper::default() };
    let mut steps: Vec<QStep> = Vec::new();
    let mut held = false;
    let mut applies = 0u8;
    let mut route_on = false;
    let mut prev_row = rig.status().await?;
    let init_expect = m.expect(&prev_row);
    steps.push(QStep { label: "composed".into(), actions: vec![], expect: init_expect });
    let mut guard = 0;
    let mut same_gen: Vec<bool> = Vec::new();
    let mut latest_path = String::new();
    let mut staged_path: Option<String> = None;
    for op in ops {
        guard += 1;
        let mut acts: Vec<String> = Vec::new();
        let label = format!("{op:?}");
        match op {
            Op::Hold => {
                rig.wait_gates_parked(0).await?;
                tr("hold");
                rig.ports.hold.hold(frontend);
                settle_all().await;
                held = true;
                m.held_kinds.clear();
                continue;
            }
            Op::Apply(p) => {
                applies += 1;
                let before_staged = prev_row.as_ref().and_then(|r| r.staged.as_ref()).map(key);
                let before_cur = prev_row.as_ref().and_then(|r| r.current.as_ref()).map(key);
                tr(format!("apply /v{p}"));
                rig.routes.routes().apply(route(&format!("/v{p}"))).await.map_err(|e| format!("apply: {e}"))?;
                settle().await;
                latest_path = format!("/v{p}");
                acts.push("route_declare".into());
                route_on = true;
                if held {
                    let row = rig
                        .wait_status("a new staged generation", |r| {
                            r.staged.as_ref().is_some_and(|s| Some(key(s)) != before_staged)
                        })
                        .await?;
                    let g = m.gid(row.staged.as_ref().unwrap());
                    staged_path = Some(latest_path.clone());
                    acts.push("stage".into());
                    let kind = if m.boot_first { "connect" } else { "identity" };
                    m.boot_first = false;
                    // a superseded identity-kind token is cancelled by its successor
                    m.inflight.retain(|_, k| *k == "connect");
                    m.inflight.insert(g, kind);
                    m.held_kinds.push((g, kind));
                    wait_parked_stable(&rig).await?;
                } else {
                    let row = rig
                        .wait_status("the applied generation to become Current", |r| {
                            r.staged.is_none()
                                && r.current.as_ref().is_some_and(|c| Some(key(c)) != before_cur)
                                && r.unavailable.is_none()
                        })
                        .await?;
                    let g = m.gid(row.current.as_ref().unwrap());
                    rig.cur_path = latest_path.clone();
                    m.boot_first = false;
                    acts.push("stage".into());
                    acts.push(format!("probe_result({g}, true)"));
                }
            }
            Op::ReleaseProbe => {
                wait_parked_stable(&rig).await?;
                tr("release");
                rig.ports.hold.release(frontend);
                settle_all().await;
                rig.wait_connect_idle().await?;
                held = false;
                rig.wait_gates_parked(0).await?;
                let live_staged = prev_row.as_ref().and_then(|r| r.staged.as_ref()).map(key);
                if let Some(ls) = live_staged.clone() {
                    if route_on {
                        let row = rig
                            .wait_status("the live staged generation to be promoted", |r| {
                                r.staged.is_none() && r.current.as_ref().is_some_and(|c| key(c) == ls)
                            })
                            .await?;
                        let _ = row;
                        if let Some(p) = staged_path.take() {
                            rig.cur_path = p;
                        }
                    }
                }
                staged_path = None;
                let live_gid = live_staged.as_ref().and_then(|k| m.gids.get(k).copied());
                let mut tokens: Vec<(i32, &'static str)> = m.inflight.iter().map(|(a, b)| (*a, *b)).collect();
                tokens.sort_by_key(|t| t.0);
                for (t, kind) in tokens {
                    if kind == "connect" || Some(t) == live_gid {
                        acts.push(format!("probe_result({t}, true)"));
                    }
                }
                m.inflight.clear();
                m.held_kinds.clear();
            }
            Op::Retain => {
                rig.wait_status("the public listener to be bound", |r| matches!(r.listener, GatewayListenerStatus::Bound { .. })).await?;
                rig.retain_connection().await?;
                let cur = prev_row.as_ref().and_then(|r| r.current.as_ref()).ok_or("retain with no Current")?;
                let g = m.gid(cur);
                m.leased = Some(g);
                acts.push("open_connection".into());
            }
            Op::ReleaseRetained => {
                let g = m.leased.take().ok_or("release with no retained connection")?;
                let was_draining = prev_row.as_ref().is_some_and(|r| r.draining.iter().any(|d| m.gids.get(&key(d)) == Some(&g)));
                rig.release_retained().await?;
                if was_draining {
                    rig.wait_status("the displaced generation to retire", |r| r.draining.is_empty()).await?;
                }
                acts.push(format!("close_connection({g})"));
                if was_draining {
                    acts.push(format!("retire({g})"));
                }
            }
            Op::Withdraw => {
                tr("withdraw");
                rig.routes.routes().withdraw(route_id()).await.map_err(|e| format!("withdraw: {e}"))?;
                settle().await;
                rig.wait_status("withdrawal to clear Staged and Current", |r| r.staged.is_none() && r.current.is_none()).await?;
                route_on = false;
                acts.push("route_withdraw".into());
            }
            Op::Restart => {
                let before_cur = prev_row.as_ref().and_then(|r| r.current.as_ref()).map(key);
                rig.restart().await?;
                m.boot_first = true;
                m.inflight.clear();
                if route_on {
                    let row = rig
                        .wait_status("the restart to relist the durable Route", |r| {
                            r.current.is_some() && r.staged.is_none() && matches!(r.listener, GatewayListenerStatus::Bound { .. })
                        })
                        .await?;
                    rig.cur_path = latest_path.clone();
                    let same = row.current.as_ref().map(key) == before_cur;
                    same_gen.push(same);
                    if !same {
                        // the relisted generation is a new application generation: the owner observed the Route again
                        let g = m.gid(row.current.as_ref().unwrap());
                        acts.push("route_declare".into());
                        acts.push("stage".into());
                        acts.push(format!("probe_result({g}, true)"));
                    }
                }
            }
        }
        let row = rig.status().await?;
        let expect = m.expect(&row);
        tr(format!("step {label} {acts:?} {expect}"));
        steps.push(QStep { label, actions: acts, expect });
        prev_row = row;
        if guard > 40 {
            break;
        }
    }
    let _ = (held, applies);
    tr(format!("legs written: {:?}", rig.ports.relay.leg_transcripts().iter().map(|l| l.written.len()).collect::<Vec<_>>()));
    tr(format!("live counts {:?}", rig.live_counts()));
    // clean stop
    if let Some(handle) = rig.handle.take() {
        rig.shutdown = Some(tokio::spawn(handle.shutdown(SHUTDOWN_GRACE)));
        let _ = rig.finish_shutdown().await;
    }
    if let Some(mut client) = rig.retained.take() {
        let _ = client.set_nonblocking(true);
        let mut sink = [0_u8; 16];
        let _ = client.read(&mut sink);
    }
    // the first step is the composed observation: init has no expect of its own (state-only)
    Ok(Recorded { trace: Trace { seed, scenario: "gateway-application-generation-lifecycle-is-safe".into(), steps, na: 0, fb: 0 }, restart_same_gen: same_gen })
}

pub const GW_SPEC_REL: &str = "../../../../specs/quint/public-ingress-gateway/gateway_application";
pub fn gw_import(_na: usize, _fb: usize) -> String {
    format!("import gateway_application(OFF = Set(), REC = true).* from \"{GW_SPEC_REL}\"")
}
pub const GW_PRELUDE: &str = "init";

/// The existing `generation_lifecycle` case of the scenario, as written (4 applies, hold/release slots, seeded tail).
pub fn existing_case(seed: u64) -> Vec<(Option<bool>, Op)> {
    let _ = seed;
    Vec::new()
}


// ---- V-8 probe additions ----------------------------------------------------------------------------
use futures::StreamExt;
use overdrive_core::traits::observation_store::{ObservationRow, SubscriptionEvent};

/// Renders a status row with generation keys numbered by first appearance (the keys themselves are opaque).
fn render_numbered(ids: &mut BTreeMap<String, usize>, row: &GatewayApplicationStatusRowV1) -> String {
    let mut n = |g: &GatewayApplicationGenerationStatus| {
        let k = format!("{:?}", g.application_generation);
        let next = ids.len() + 1;
        *ids.entry(k).or_insert(next)
    };
    let listener = match row.listener {
        GatewayListenerStatus::Unbound => "unbound",
        GatewayListenerStatus::Bound { .. } => "bound",
    };
    format!(
        "status listener={listener} staged={:?} current={:?} draining={:?} unavailable={:?} connect={:?}",
        row.staged.as_ref().map(&mut n),
        row.current.as_ref().map(&mut n),
        row.draining.iter().map(&mut n).collect::<Vec<_>>(),
        row.unavailable,
        row.connect_path,
    )
}

async fn spawn_status_subscriber(obs: Arc<SimObservationStore>) {
    let mut sub = obs.subscribe_all_events().await.expect("subscribe");
    tokio::spawn(async move {
        let mut ids = BTreeMap::new();
        while let Some(ev) = sub.next().await {
            match ev {
                SubscriptionEvent::Row(ObservationRow::GatewayApplicationStatus(row)) => {
                    let line = render_numbered(&mut ids, &row);
                    tr(line);
                }
                SubscriptionEvent::Row(_) => {}
                other => tr(format!("sub.event {other:?}")),
            }
        }
    });
}
