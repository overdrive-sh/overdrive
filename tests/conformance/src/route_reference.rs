//! Route-to-Service reference integrity harness (feature
//! `refuse-delete-of-a-routed-service`).
//!
//! One production composition (`run_server_with_obs_and_driver` over the host
//! bundle, the public HTTPS API, the injected clock) with the public-ingress
//! gateway enabled or disabled, simulated edges only at external ports
//! (`SimDriver`, `SimDataplaneComposer`, `SimGatewayAdapters`, `SimClock`,
//! `SimKek`). Every state is reached through `POST /v1/workloads`,
//! `POST /v1/routes`, `DELETE /v1/workloads/{id}`, `DELETE /v1/routes/{id}`,
//! the injected clock and the driver's own scripting; nothing is written by
//! hand.
//!
//! The one injected helper is [`GatedIntentStore`], a delegating `IntentStore`
//! at the driven port both the delete handler and the Route-set owner persist
//! through. It holds one side's `txn` before the store decides it, and it
//! discriminates the two sides by the keys the `txn` puts: the delete's commit
//! puts a `/revisions/` row, the owner's apply commit puts the Route-set row.
//! It reaches the node through `BootAdapters.stores.intent`, the same bundle
//! seam every production boot is built from.

#![allow(clippy::panic, clippy::missing_panics_doc, clippy::missing_errors_doc)]

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::Stream;
use overdrive_control_plane::api::SubmitWorkloadRequest;
use overdrive_control_plane::node_adapters::IntentStoreAdapter;
use overdrive_control_plane::{
    GatewayAdapters, NodeAdapters, ServerConfig, ServerHandle, run_server_with_obs_and_driver,
};
use overdrive_core::aggregate::{
    DriverInput, IntentKey, JobSpecInput, ResourcesInput, VmInput, VmVolumeInput,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::ca::kek::KEK_LEN;
use overdrive_core::ca::root_key_envelope::KekId;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::guest_transport::NodeVsockPortConfig;
use overdrive_core::id::{PublicCertifiedKeyId, WorkloadId};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{Driver, DriverType};
use overdrive_core::traits::intent_store::{
    IntentStore, IntentStoreError, IntentSubscriptionEvent, PutOutcome, StateSnapshot, TxnOp,
    TxnOutcome,
};
use overdrive_gateway::{GatewayConfig, ManualCertifiedKeyConfig};
use overdrive_host::ca::PublicCertifiedKeyAeadCodec;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::gateway::SimGatewayAdapters;
use overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner;
use overdrive_sim::adapters::{SimDataplaneComposer, SimGuestDnsFactory, SimKek, SimMtlsIntercept};
use overdrive_sim::{SimCgroupFs, SimVmHostState, SimVolumePoolProbe};
use serde_json::Value;

use crate::PublicApi;
use crate::gateway::{CERTIFIED_KEY_ID, PUBLIC_HOSTNAME};

/// One injected tick of the convergence loop.
pub const TICK: Duration = Duration::from_millis(100);
/// How many ticks a scenario waits for a convergence outcome.
pub const MAX_TICKS: usize = 600;
/// Real time the convergence tasks get after each tick.
const SETTLE_AFTER_TICK: Duration = Duration::from_millis(20);
/// The Route id every scenario declares.
pub const ROUTE_ID: &str = "public-api";

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

/// One HTTP answer: the status, the raw text, and the body decoded as JSON
/// (`Null` when empty or not JSON).
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub raw: String,
    pub body: Value,
}

impl Reply {
    async fn of(response: reqwest::Response) -> Self {
        let status = response.status().as_u16();
        let raw = response.text().await.expect("the response body reads");
        let body = serde_json::from_str(&raw).unwrap_or(Value::Null);
        Self { status, raw, body }
    }

    /// A 2xx answer.
    #[must_use]
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// A top-level string field of the body.
    #[must_use]
    pub fn text(&self, field: &str) -> Option<&str> {
        self.body.get(field).and_then(Value::as_str)
    }

    /// The `ErrorBody.error` code.
    #[must_use]
    pub fn error_code(&self) -> Option<&str> {
        self.text("error")
    }

    /// The `ErrorBody.message`.
    #[must_use]
    pub fn message(&self) -> &str {
        self.text("message").unwrap_or("")
    }

    /// Whether the answer is a refusal `code` with `status`.
    #[must_use]
    pub fn is_refusal(&self, status: u16, code: &str) -> bool {
        self.status == status && self.error_code() == Some(code)
    }
}

/// The answer of an NDJSON delete: the status, and every line decoded.
#[derive(Debug, Clone)]
pub struct StreamReply {
    pub status: u16,
    pub raw: String,
    pub events: Vec<Value>,
}

/// The operator-visible 409 message of a delete refused because `route` names
/// `workload`.
#[must_use]
pub fn named_by_route(workload: &str, route: &str) -> String {
    format!(
        "workload '{workload}' is named by Route '{route}'. Withdraw it first: overdrive route withdraw {route}"
    )
}

/// What a refusal must leave as it was.
///
/// Every intent-store entry (read at the driven port the handlers persist
/// through) and, for the workloads the scenario names, the lifecycle state and
/// the running replica count the public API reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Universe {
    pub intent: BTreeMap<String, Bytes>,
    pub workloads: BTreeMap<String, (Option<String>, u64)>,
}

// ---------------------------------------------------------------------------
// The held commit, at the intent-store port
// ---------------------------------------------------------------------------

const PARK_WAITING: u8 = 0;
const PARK_RUN: u8 = 1;

/// A delegating `IntentStore` that can hold a commit.
///
/// Every call reaches the node's own store, except that the next `count`
/// `txn`s that `Put` a key containing the armed fragment wait at their own
/// gate before the store decides them, until released. The hold is at the
/// driven port; nothing is written by hand.
pub struct GatedIntentStore {
    inner: Arc<dyn IntentStore>,
    arm: AtomicUsize,
    fragment: std::sync::Mutex<Vec<u8>>,
    parked: std::sync::Mutex<VecDeque<Arc<AtomicU8>>>,
}

impl GatedIntentStore {
    fn over(inner: Arc<dyn IntentStore>) -> Self {
        Self {
            inner,
            arm: AtomicUsize::new(0),
            fragment: std::sync::Mutex::new(Vec::new()),
            parked: std::sync::Mutex::new(VecDeque::new()),
        }
    }

    /// Hold the next `count` `txn`s that `Put` a key containing `key_fragment`.
    pub fn hold_next_commits_putting(&self, key_fragment: &str, count: usize) {
        *self.fragment.lock().expect("the filter locks") = key_fragment.as_bytes().to_vec();
        self.arm.store(count, Ordering::SeqCst);
    }

    /// Whether a commit is held now.
    #[must_use]
    pub fn has_held_commit(&self) -> bool {
        !self.parked.lock().expect("the park slot locks").is_empty()
    }

    /// Let the oldest held commit run.
    pub fn release_held_commit(&self) {
        let gate = self.parked.lock().expect("the park slot locks").pop_front();
        if let Some(gate) = gate {
            gate.store(PARK_RUN, Ordering::SeqCst);
        }
    }

    fn holds(&self, ops: &[TxnOp]) -> bool {
        let fragment = self.fragment.lock().expect("the filter locks").clone();
        if fragment.is_empty() {
            return false;
        }
        let puts_it = ops.iter().any(|op| {
            matches!(op, TxnOp::Put { key, .. }
                if key.windows(fragment.len()).any(|window| window == fragment.as_slice()))
        });
        puts_it
            && self
                .arm
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1))
                .is_ok()
    }
}

#[async_trait]
impl IntentStore for GatedIntentStore {
    async fn get(&self, key: &[u8]) -> Result<Option<Bytes>, IntentStoreError> {
        self.inner.get(key).await
    }

    async fn put(&self, key: &[u8], value: &[u8]) -> Result<(), IntentStoreError> {
        self.inner.put(key, value).await
    }

    async fn put_if_absent(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<PutOutcome, IntentStoreError> {
        self.inner.put_if_absent(key, value).await
    }

    async fn delete(&self, key: &[u8]) -> Result<(), IntentStoreError> {
        self.inner.delete(key).await
    }

    async fn txn(&self, ops: Vec<TxnOp>) -> Result<TxnOutcome, IntentStoreError> {
        if self.holds(&ops) {
            let gate = Arc::new(AtomicU8::new(PARK_WAITING));
            self.parked.lock().expect("the park slot locks").push_back(Arc::clone(&gate));
            while gate.load(Ordering::SeqCst) == PARK_WAITING {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        self.inner.txn(ops).await
    }

    async fn watch(
        &self,
        prefix: &[u8],
    ) -> Result<Box<dyn Stream<Item = IntentSubscriptionEvent> + Send + Unpin>, IntentStoreError>
    {
        self.inner.watch(prefix).await
    }

    async fn scan_prefix(&self, prefix: &[u8]) -> Result<Vec<(Bytes, Bytes)>, IntentStoreError> {
        self.inner.scan_prefix(prefix).await
    }

    async fn export_snapshot(&self) -> Result<StateSnapshot, IntentStoreError> {
        self.inner.export_snapshot().await
    }

    async fn bootstrap_from(&self, snapshot: StateSnapshot) -> Result<(), IntentStoreError> {
        self.inner.bootstrap_from(snapshot).await
    }
}

// ---------------------------------------------------------------------------
// Wire specs
// ---------------------------------------------------------------------------

fn vm() -> VmInput {
    VmInput {
        volume: None,
        command: "/bin/sleep".to_owned(),
        args: vec!["3600".to_owned()],
        kernel: "/kernel".to_owned(),
        rootfs: "/rootfs".to_owned(),
        nested_virtualization: false,
    }
}

const fn resources() -> ResourcesInput {
    ResourcesInput { cpu: CpuQuantity::from_millis(100), memory: ByteSize::new(134_217_728) }
}

fn job_spec(id: &str) -> SubmitSpecInput {
    SubmitSpecInput::Job(JobSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: resources(),
        driver: DriverInput::Vm(vm()),
    })
}

fn service_spec(id: &str, listeners: &[(u16, &str)], volume: Option<&str>) -> SubmitSpecInput {
    let mut machine = vm();
    machine.volume = volume.map(|size| VmVolumeInput { size: size.to_owned() });
    SubmitSpecInput::Service(ServiceSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: resources(),
        driver: DriverInput::Vm(machine),
        listeners: listeners
            .iter()
            .map(|(port, protocol)| ListenerInput { port: *port, protocol: (*protocol).to_owned() })
            .collect(),
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    })
}

fn route_body(route_id: &str, path: &str, service: &str, port: u16, protocol: &str) -> Value {
    serde_json::json!({
        "id": route_id,
        "hostname": PUBLIC_HOSTNAME,
        "path": path,
        "path_match": "segment_prefix",
        "certified_key": CERTIFIED_KEY_ID,
        "target": { "service": service, "port": port, "protocol": protocol },
    })
}

/// The operator's manual certified-key files: a self-signed leaf for
/// [`PUBLIC_HOSTNAME`] valid across the injected clock's fixed wall-clock epoch
/// (2023-11-14), which the minted conformance PKI of the real-clock gateway
/// tests (valid from 2025) is not.
fn write_public_key_files(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;
    let chain_path = dir.join("api-origin-chain.pem");
    let key_path = dir.join("api-origin-key.pem");
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("test key");
    let mut params = rcgen::CertificateParams::new(vec![PUBLIC_HOSTNAME.to_owned()])
        .expect("certificate params");
    params.is_ca = rcgen::IsCa::NoCa;
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(2100, 1, 1);
    let cert = params.self_signed(&key).expect("test certificate");
    std::fs::write(&chain_path, cert.pem()).expect("write the certificate");
    std::fs::write(&key_path, key.serialize_pem()).expect("write the private key");
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600))
        .expect("private-key mode");
    (chain_path, key_path)
}

// ---------------------------------------------------------------------------
// The node
// ---------------------------------------------------------------------------

/// One lifetime of the production composition.
pub struct RouteNode {
    handle: ServerHandle,
    /// The injected clock the convergence loop runs on.
    pub clock: Arc<SimClock>,
    /// The driver, for scripting (`hold_allocation_stops`).
    pub driver: Arc<SimDriver>,
    /// The held-commit port both sides persist through.
    pub commits: Arc<GatedIntentStore>,
    api: PublicApi,
    patient: PublicApi,
    _root: tempfile::TempDir,
}

impl RouteNode {
    /// Boot with the gateway enabled on `127.<octet>.0.1`.
    pub async fn boot_with_gateway(octet: u8) -> Self {
        Self::boot(Some(octet)).await
    }

    /// Boot with the gateway disabled (no Route-set row is ever written).
    pub async fn boot_without_gateway() -> Self {
        Self::boot(None).await
    }

    async fn boot(gateway_octet: Option<u8>) -> Self {
        let root = tempfile::tempdir().expect("conformance tempdir");
        let data_dir = root.path().join("data");
        let config_dir = root.path().join("conf");
        tokio::fs::create_dir_all(&data_dir).await.expect("create the data dir");
        tokio::fs::create_dir_all(&config_dir).await.expect("create the operator config dir");
        let clock = Arc::new(SimClock::new());
        let clock_port: Arc<dyn Clock> = clock.clone();
        let gateway = gateway_octet.map(|octet| {
            let (chain_path, key_path) = write_public_key_files(root.path());
            GatewayConfig::new(
                Ipv4Addr::new(127, octet, 0, 1),
                ManualCertifiedKeyConfig::new(
                    PublicCertifiedKeyId::new(CERTIFIED_KEY_ID).expect("certified-key id"),
                    chain_path,
                    key_path,
                ),
            )
        });
        let config = ServerConfig {
            bind: "127.0.0.1:0".parse().expect("loopback bind"),
            data_dir,
            operator_config_dir: config_dir.clone(),
            dataplane: Some(overdrive_control_plane::dataplane_config::DataplaneConfig {
                client_iface: "lo".to_owned(),
                backend_iface: "lo".to_owned(),
            }),
            vsock_ports: NodeVsockPortConfig::kernel_assigned(),
            tick_cadence: TICK,
            gateway,
            ..ServerConfig::new()
        };
        let host = NodeAdapters::host(
            &config,
            Arc::new(SimCgroupFs::new()),
            Arc::new(SimKek::for_boot()),
            1_048_576,
        )
        .expect("the host bundle opens the node's stores");
        let mut boot = host.boot;
        boot.clock = Arc::clone(&clock_port);
        boot.vm_host_state = Arc::new(SimVmHostState::new());
        boot.dataplane =
            Arc::new(SimDataplaneComposer::new(Arc::new(SimDataplane::new()), Ipv4Addr::LOCALHOST));
        boot.mtls.intercept = Arc::new(SimMtlsIntercept::new());
        boot.guest_dns = Arc::new(SimGuestDnsFactory::default());
        boot.volume_pool = Arc::new(SimVolumePoolProbe::absent());
        if gateway_octet.is_some() {
            let sim = SimGatewayAdapters::new(Arc::clone(&clock_port));
            boot.gateway = GatewayAdapters {
                certified_key_codec: Arc::new(PublicCertifiedKeyAeadCodec::new(Arc::new(
                    SimKek::new().with(
                        &KekId::new("overdrive-public-certified-key").expect("custody KEK id"),
                        [0x5a; KEK_LEN],
                    ),
                ))),
                client_mtls: sim.client_mtls(),
                relay: sim.relay(),
            };
        }
        let commits = Arc::new(GatedIntentStore::over(Arc::clone(boot.stores.intent.store())));
        boot.stores.intent = IntentStoreAdapter::new(
            Arc::clone(&commits) as Arc<dyn IntentStore>,
            boot.stores.intent.path().to_path_buf(),
        );
        let driver = Arc::new(SimDriver::with_clock(DriverType::Vm, Arc::clone(&clock_port)));
        let driver_port: Arc<dyn Driver> = driver.clone();
        let wiring = GuestNetworkExecWiring::new(clock_port);
        let handle = run_server_with_obs_and_driver(
            config,
            boot,
            driver_port,
            Arc::new(SimSharedGuestNetworkOwner::default()),
            wiring,
        )
        .await
        .expect("start the production server handler");
        let trust = config_dir.join(".overdrive/config");
        let api = PublicApi::from_trust_config(&trust).expect("load the server trust triple");
        let patient =
            PublicApi::from_trust_config_without_timeout(&trust).expect("load the trust triple");
        Self { handle, clock, driver, commits, api, patient, _root: root }
    }

    /// Take the node down, advancing the clock while it drains.
    pub async fn shutdown(self) {
        let Self { handle, clock, .. } = self;
        let mut shutdown = std::pin::pin!(handle.shutdown(Duration::from_secs(2)));
        let result = loop {
            tokio::select! {
                biased;
                result = &mut shutdown => break result,
                () = tokio::time::sleep(Duration::from_millis(5)) => clock.tick(TICK),
            }
        };
        result.expect("the server handler shuts down");
    }

    // ---- time -----------------------------------------------------------

    /// One injected tick, then a real pause for the convergence tasks to run.
    pub async fn tick(&self) {
        self.clock.tick(TICK);
        tokio::time::sleep(SETTLE_AFTER_TICK).await;
    }

    /// `ticks` injected ticks.
    pub async fn settle(&self, ticks: usize) {
        for _ in 0..ticks {
            self.tick().await;
        }
    }

    /// Advance the injected clock tick by tick until `pred` holds.
    pub async fn tick_until<F, Fut>(&self, label: &str, mut pred: F)
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = bool>,
    {
        for _ in 0..MAX_TICKS {
            if pred().await {
                return;
            }
            self.tick().await;
        }
        panic!("{label}: not reached within {MAX_TICKS} ticks");
    }

    // ---- operator surface -----------------------------------------------

    async fn submit_spec(&self, spec: SubmitSpecInput) -> Reply {
        let body = serde_json::to_value(SubmitWorkloadRequest { spec }).expect("encode the spec");
        Reply::of(self.api.post_json("/v1/workloads", &body).await.expect("the submit is sent"))
            .await
    }

    /// Submit a Service with the given `(port, protocol)` listeners.
    pub async fn submit_service(&self, id: &str, listeners: &[(u16, &str)]) -> Reply {
        self.submit_spec(service_spec(id, listeners, None)).await
    }

    /// Submit a Service that declares a volume of `size` (`<n>GiB`).
    pub async fn submit_volume_service(&self, id: &str, port: u16, size: &str) -> Reply {
        self.submit_spec(service_spec(id, &[(port, "tcp")], Some(size))).await
    }

    /// Submit a Service and tick until its replica is Running.
    pub async fn deploy_running_service(&self, id: &str, listeners: &[(u16, &str)]) {
        let reply = self.submit_service(id, listeners).await;
        assert!(reply.ok(), "submit {id}: {}", reply.raw);
        self.tick_until(&format!("{id} is Running"), || async {
            self.running_count(id).await == 1
        })
        .await;
    }

    /// Submit a Job and tick until its replica is Running.
    pub async fn deploy_running_job(&self, id: &str) {
        let reply = self.submit_spec(job_spec(id)).await;
        assert!(reply.ok(), "submit {id}: {}", reply.raw);
        self.tick_until(&format!("{id} is Running"), || async {
            self.running_count(id).await == 1
        })
        .await;
    }

    /// `DELETE /v1/workloads/{id}?volumes=<bool>` answered as JSON.
    pub async fn delete(&self, id: &str, volumes: bool) -> Reply {
        let path = format!("/v1/workloads/{id}?volumes={volumes}");
        Reply::of(
            self.api.delete_accepting(&path, "application/json").await.expect("the delete is sent"),
        )
        .await
    }

    /// [`Self::delete`] on the client with no total timeout: a request the
    /// scenario holds at the store port for longer than the default.
    pub async fn delete_patiently(&self, id: &str, volumes: bool) -> Reply {
        let path = format!("/v1/workloads/{id}?volumes={volumes}");
        Reply::of(
            self.patient
                .delete_accepting(&path, "application/json")
                .await
                .expect("the delete is sent"),
        )
        .await
    }

    /// `DELETE` answered as NDJSON, with the injected clock advanced until the
    /// stream ends.
    pub async fn delete_stream(&self, id: &str, volumes: bool) -> StreamReply {
        let api = self.patient.clone();
        let path = format!("/v1/workloads/{id}?volumes={volumes}");
        let reader = tokio::spawn(async move {
            let response = api
                .delete_accepting(&path, "application/x-ndjson")
                .await
                .expect("the stream request reaches the API");
            let status = response.status().as_u16();
            let raw = response.text().await.expect("the stream body reads");
            (status, raw)
        });
        for _ in 0..MAX_TICKS {
            if reader.is_finished() {
                break;
            }
            self.tick().await;
        }
        assert!(reader.is_finished(), "the delete stream did not end within {MAX_TICKS} ticks");
        let (status, raw) = reader.await.expect("the stream reader joins");
        let events = raw
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        StreamReply { status, raw, events }
    }

    /// A delete opened on the NDJSON lane whose first answer is read at once:
    /// a refusal is a plain status and body before any event.
    pub async fn open_delete_stream(&self, id: &str, volumes: bool) -> Reply {
        let path = format!("/v1/workloads/{id}?volumes={volumes}");
        Reply::of(
            self.patient
                .delete_accepting(&path, "application/x-ndjson")
                .await
                .expect("the stream request reaches the API"),
        )
        .await
    }

    /// `POST /v1/workloads/{id}/stop`.
    pub async fn stop(&self, id: &str) -> Reply {
        Reply::of(
            self.api
                .post_json(&format!("/v1/workloads/{id}/stop"), &serde_json::json!({}))
                .await
                .expect("the stop is sent"),
        )
        .await
    }

    /// `POST /v1/workloads/{id}/restart`.
    pub async fn restart(&self, id: &str) -> Reply {
        Reply::of(
            self.api
                .post_json(&format!("/v1/workloads/{id}/restart"), &serde_json::json!({}))
                .await
                .expect("the restart is sent"),
        )
        .await
    }

    /// Stop `id` and tick until no replica runs.
    pub async fn stop_until_terminated(&self, id: &str) {
        let reply = self.stop(id).await;
        assert!(reply.ok(), "stop {id}: {}", reply.raw);
        self.tick_until(&format!("{id} is stopped"), || async {
            self.running_count(id).await == 0
        })
        .await;
    }

    /// Every `Driver::stop` fails from now on, so a delete stays in
    /// `EndingAllocations` and the workload stays `Deleting`.
    pub fn hold_allocation_stops(&self) {
        self.driver.script_stop_failure(Some("held by the scenario"));
    }

    /// `POST /v1/routes` for a Route `route_id` at `/` naming `service`:`port`.
    pub async fn submit_route(&self, route_id: &str, service: &str, port: u16) -> Reply {
        self.submit_route_with(route_id, "/", service, port, "tcp").await
    }

    /// `POST /v1/routes` for a Route at `path` naming `service`:`port` over `protocol`.
    pub async fn submit_route_with(
        &self,
        route_id: &str,
        path: &str,
        service: &str,
        port: u16,
        protocol: &str,
    ) -> Reply {
        let body = route_body(route_id, path, service, port, protocol);
        Reply::of(self.api.post_json("/v1/routes", &body).await.expect("the Route is sent")).await
    }

    /// [`Self::submit_route`] on the client with no total timeout.
    pub async fn submit_route_patiently(&self, route_id: &str, service: &str, port: u16) -> Reply {
        let body = route_body(route_id, "/", service, port, "tcp");
        Reply::of(self.patient.post_json("/v1/routes", &body).await.expect("the Route is sent"))
            .await
    }

    /// `DELETE /v1/routes/{id}`.
    pub async fn withdraw_route(&self, route_id: &str) -> Reply {
        Reply::of(
            self.api.delete(&format!("/v1/routes/{route_id}")).await.expect("the withdraw is sent"),
        )
        .await
    }

    // ---- what the public API and the driven port show --------------------

    async fn allocs(&self, id: &str) -> Option<Value> {
        let response = self.api.get(&format!("/v1/allocs?job={id}")).await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.json::<Value>().await.ok()
    }

    /// How many replicas of `id` the API reports Running.
    pub async fn running_count(&self, id: &str) -> u64 {
        self.allocs(id)
            .await
            .and_then(|body| body.get("replicas_running").and_then(Value::as_u64))
            .unwrap_or(0)
    }

    /// `lifecycle.state` of `id` (`declared` | `deleting` | `deleted`).
    pub async fn lifecycle_state(&self, id: &str) -> Option<String> {
        self.allocs(id)
            .await?
            .get("lifecycle")?
            .get("state")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    /// Tick until `lifecycle.state` of `id` reads `deleted`.
    pub async fn tick_until_deleted(&self, id: &str) {
        self.tick_until("lifecycle must read deleted once teardown completes", || async {
            self.lifecycle_state(id).await.as_deref() == Some("deleted")
        })
        .await;
    }

    /// Every intent-store entry, read at the driven port.
    pub async fn intent_entries(&self) -> BTreeMap<String, Bytes> {
        self.commits
            .scan_prefix(b"")
            .await
            .expect("the intent store scans")
            .into_iter()
            .map(|(key, value)| (String::from_utf8_lossy(&key).into_owned(), value))
            .collect()
    }

    /// The universe a refusal must leave as it was, for the named workloads.
    pub async fn universe(&self, ids: &[&str]) -> Universe {
        let mut workloads = BTreeMap::new();
        for id in ids {
            workloads.insert(
                (*id).to_owned(),
                (self.lifecycle_state(id).await, self.running_count(id).await),
            );
        }
        Universe { intent: self.intent_entries().await, workloads }
    }

    /// The `public-ingress/route-set` entry, when any.
    pub async fn route_set_bytes(&self) -> Option<Bytes> {
        self.intent_entries()
            .await
            .into_iter()
            .find(|(key, _)| key.contains("route-set"))
            .map(|(_, value)| value)
    }

    /// The stored lifecycle head bytes of `id` (`<workload key>/current`): a
    /// new incarnation of the id never repeats an earlier head's bytes.
    pub async fn head_bytes(&self, id: &str) -> Option<Bytes> {
        let workload = WorkloadId::new(id).expect("a valid workload id");
        let key = format!(
            "{}/current",
            String::from_utf8(IntentKey::for_workload(&workload).as_bytes().to_vec())
                .expect("workload keys are UTF-8")
        );
        self.intent_entries().await.remove(&key)
    }
}

/// Wait until `what` holds, polling the real clock.
pub async fn wait_until(label: &str, mut what: impl FnMut() -> bool) {
    for _ in 0..2_000 {
        if what() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("{label}");
}

/// The marker every "the delete was not accepted" assertion carries, so a
/// pending scenario's `expected` substring names its own scenario.
pub const DELETE_NOT_ACCEPTED: &str = "workload delete route did not accept the request";

/// Assert the delete was accepted (2xx, `outcome` `accepted`).
///
/// # Panics
///
/// With [`DELETE_NOT_ACCEPTED`] naming `scenario` when the reply is not an
/// accepted delete.
pub fn assert_delete_accepted(reply: &Reply, scenario: &str) {
    assert!(
        reply.ok() && reply.text("outcome") == Some("accepted"),
        "{DELETE_NOT_ACCEPTED} ({scenario}): status {} body {}",
        reply.status,
        reply.raw
    );
}
