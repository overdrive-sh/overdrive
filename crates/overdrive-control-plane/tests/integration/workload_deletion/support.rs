//! Shared harness for the workload-deletion production-composition tests.
//!
//! One `Node` is one lifetime of the production composition
//! (`run_server_with_obs_and_driver` over the host bundle every `serve` fixture
//! uses, a `SimDriver` (or, for a node with a volume fixture, the production
//! `VmDriver` over a `SimVmm`), the Sim shared guest-network owner, a `SimDataplane` the
//! test keeps a handle to, and an injected `SimClock` the test advances). Every
//! operator action goes through the public HTTPS surface with `reqwest`; the
//! delete, describe and refusal bodies are decoded as `serde_json::Value`, so
//! the helpers pin only the wire field names the feature-delta's operator
//! surface fixes. Reads of stored state go through the ports the node was
//! booted over: the same `IntentStore` and `ObservationStore` objects the
//! server holds, so a read can happen while the node runs.
//!
//! Which slice uses which helper:
//!
//! - delete a volume-less workload (`delete_a_workload`, `delete_stream`,
//!   `deleting_refusals`, `head_transitions`): `Node::boot`, `submit_job`,
//!   `submit_service`, `delete`, `delete_stream`, `open_delete_stream`,
//!   `describe_lifecycle`, `lifecycle_state`, `stop`, `restart`, `tunnel`,
//!   `hold_allocation_stops` / `release_allocation_stops`, `tick_until`,
//!   `universe`, `workload_keys`, `head`, `revisions`.
//! - reuse the id (`reuse_the_id`): the same plus `alloc_rows`,
//!   `allocation_rows_json`, `key_shape`, `restart_budget`.
//! - `submit_vm_with_volume` and the `volumes` flag of `delete` are for the
//!   volume slices; they are provided so every later package shares one harness.
//!
//! Deleted and deleting heads are never seeded by hand: every state is reached
//! through the routes, the injected clock and the driver's own scripting.

#![allow(dead_code, reason = "each scenario file uses the subset of the harness it needs")]

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::Stream;
use hickory_proto::rr::RecordType;
use overdrive_control_plane::api::SubmitWorkloadRequest;
use overdrive_control_plane::dns_responder::frontend_addr_allocator::FrontendAddrAllocator;
use overdrive_control_plane::dns_responder::name_index::NameIndex;
use overdrive_control_plane::dns_responder::{GuestDns, GuestDnsDeps, GuestDnsFactory};
use overdrive_control_plane::error::ControlPlaneError;
use overdrive_control_plane::node_adapters::IntentStoreAdapter;
use overdrive_control_plane::view_store::ViewStore;
use overdrive_control_plane::{
    BootAdapters, ServerConfig, ServerHandle, run_server_with_obs_and_driver,
};
use overdrive_core::aggregate::lineage::{
    WorkloadHead, WorkloadHeadEnvelope, WorkloadRevision, WorkloadRevisionEnvelope,
};
use overdrive_core::aggregate::probe_descriptor::{ProbeDescriptor, ProbeMechanic};
use overdrive_core::aggregate::{
    DriverInput, IntentKey, JobSpecInput, ResourcesInput, VmInput, VmVolumeInput,
};
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::byte_size::ByteSize;
use overdrive_core::codec::VersionedEnvelope;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::guest_transport::dial::GuestDialError;
use overdrive_core::guest_transport::wire::KernelErrno;
use overdrive_core::guest_transport::{GuestCid, LaunchToken, VsockListenPort};
use overdrive_core::id::{AllocationId, ContentHash, MeshServiceName, NameAnswer, WorkloadId};
use overdrive_core::observation::{ProbeIdx, ProbeRole};
use overdrive_core::reconcilers::FrontendAddrView;
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, AllocationState, Driver, DriverError, DriverType,
    EndObservation, ExitEvent, LaunchSupersession, Resources,
};
use overdrive_core::traits::intent_store::{
    IntentStore, IntentStoreError, IntentSubscriptionEvent, PutOutcome, StateSnapshot, TxnOp,
    TxnOutcome,
};
use overdrive_core::traits::observation_store::{AllocState, AllocStatusRow, ObservationStore};
use overdrive_core::traits::stop_intent::{IntendedEnd, IntentState, StopDecider, StopIntentV1};
use overdrive_core::traits::vmm::{
    Result as VmmResult, VmControl, VmProcess, VmTermination, Vmm, VmmError, VmmProbeError,
};
use overdrive_core::traits::volume_backing::{
    ClaimState, VolumeBacking, VolumeBackingError, VolumeFacts, VolumePoolProbe, VolumePresence,
    VolumeProbeError,
};
use overdrive_core::vm::beacon::{BeaconConnKey, BeaconIo};
use overdrive_core::vm::config::{
    Gid, HostArch, KERNEL_MAGIC_WINDOW, VmConfig, VmConfinement, VmmIdentity, VsockPort,
};
use overdrive_core::volume::{VolumeOperation, VolumeSize};
use overdrive_sim::adapters::beacon_io::SimBeaconIo;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::dataplane::SimDataplane;
use overdrive_sim::adapters::driver::SimDriver;
use overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner;
use overdrive_sim::adapters::guest_stream_dial::{SimDialScript, SimGuestStreamDial};
use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
use overdrive_sim::adapters::{SimDataplaneComposer, SimGuestDnsFactory};
use overdrive_sim::{
    SimCgroupAccounting, SimCgroupFs, SimVmHostState, SimVmm, SimVolumeBacking, SimVolumePoolProbe,
};
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::{BeaconIntake, GuestListenerBoard, VmDriver, VmHostLayout};
use serde_json::Value;
use tempfile::TempDir;

use crate::integration::workload_lifecycle::wait::advance_and_settle;

/// The convergence tick cadence the injected clock is advanced by.
pub const TICK: Duration = Duration::from_millis(100);
/// Upper bound on injected ticks any one wait may take (60 s of logical time).
pub const MAX_TICKS: usize = 600;
/// The message every "the delete was accepted" precondition carries.
pub const DELETE_NOT_ACCEPTED: &str = "workload delete route did not accept the request";

fn client_trusting(ca_pem: &str, timeout: Option<Duration>) -> reqwest::Client {
    let cert = reqwest::Certificate::from_pem(ca_pem.as_bytes()).expect("parse CA PEM");
    let builder =
        reqwest::Client::builder().add_root_certificate(cert).https_only(true).use_rustls_tls();
    let builder = match timeout {
        Some(timeout) => builder.timeout(timeout),
        None => builder,
    };
    builder.build().expect("build reqwest client")
}

/// The client for the tunnel route: HTTP/1.1 only, because the route refuses any other version
/// and the default ALPN negotiates h2.
fn http1_client_trusting(ca_pem: &str) -> reqwest::Client {
    let cert = reqwest::Certificate::from_pem(ca_pem.as_bytes()).expect("parse CA PEM");
    reqwest::Client::builder()
        .add_root_certificate(cert)
        .https_only(true)
        .use_rustls_tls()
        .http1_only()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("build reqwest HTTP/1.1 client")
}

fn read_ca_from_trust_triple(operator_config_dir: &std::path::Path) -> String {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;

    let config_path = operator_config_dir.join(".overdrive").join("config");
    let text = std::fs::read_to_string(&config_path)
        .unwrap_or_else(|error| panic!("read trust triple at {}: {error}", config_path.display()));
    let doc: toml::Value = toml::from_str(&text).expect("parse trust triple TOML");
    let ca_b64 = doc
        .get("contexts")
        .and_then(toml::Value::as_array)
        .and_then(|contexts| {
            contexts
                .iter()
                .find(|context| context.get("name").and_then(toml::Value::as_str) == Some("local"))
        })
        .and_then(|context| context.get("ca"))
        .and_then(toml::Value::as_str)
        .expect("[[contexts]] with name=\"local\" must carry a ca field");
    String::from_utf8(BASE64.decode(ca_b64).expect("base64 decode ca")).expect("ca PEM is UTF-8")
}

/// One HTTP answer: the status, the raw text, and the body decoded as JSON
/// (`Null` when the body is empty or not JSON; `raw` always carries the text).
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub raw: String,
    pub body: Value,
}

impl Reply {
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
}

/// The answer of an NDJSON delete: the status, and every line decoded.
#[derive(Debug, Clone)]
pub struct StreamReply {
    pub status: u16,
    pub raw: String,
    pub events: Vec<Value>,
}

impl StreamReply {
    /// The `event` tags in order.
    #[must_use]
    pub fn tags(&self) -> Vec<String> {
        self.events
            .iter()
            .map(|event| event.get("event").and_then(Value::as_str).unwrap_or("?").to_owned())
            .collect()
    }
}

/// The wire strings of `TeardownStage` (feature-delta § "Operator surface": serde
/// `rename_all = "snake_case"`), in declaration order, the order every `remaining` list renders.
pub const ENDING_ALLOCATIONS: &str = "ending_allocations";
pub const PURGING_SERVICE: &str = "purging_service";
pub const RELEASING_ADDRESSES: &str = "releasing_addresses";
pub const ERASING_VOLUME: &str = "erasing_volume";
const STAGES_IN_ORDER: [&str; 4] =
    [ENDING_ALLOCATIONS, PURGING_SERVICE, RELEASING_ADDRESSES, ERASING_VOLUME];

/// The `remaining` stage strings of a `progress` event or a `deleting` lifecycle, exactly as
/// serialized.
///
/// # Panics
///
/// When an entry is not one of the four pinned `TeardownStage` strings or the list is not in
/// declaration order (the pinned wire format is not met).
#[must_use]
pub fn remaining_of(value: &Value) -> Vec<String> {
    let remaining: Vec<String> = value
        .get("remaining")
        .and_then(Value::as_array)
        .map(|stages| stages.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    let indices: Vec<usize> = remaining
        .iter()
        .map(|stage| {
            STAGES_IN_ORDER.iter().position(|pinned| pinned == stage).unwrap_or_else(|| {
                panic!(
                    "`{stage}` is not a pinned TeardownStage string {STAGES_IN_ORDER:?}: {value}"
                )
            })
        })
        .collect();
    assert!(
        indices.windows(2).all(|pair| pair[0] < pair[1]),
        "`remaining` must list stages in declaration order, once each: {remaining:?}"
    );
    remaining
}

/// The pinned 409 `workload_deleting` message for `id` with `remaining` stages (`none` when
/// only completion is left).
#[must_use]
pub fn deleting_message(id: &str, remaining: &[&str]) -> String {
    let stages = if remaining.is_empty() { "none".to_owned() } else { remaining.join(", ") };
    format!("workload {id} is being deleted (remaining: {stages})")
}

/// Asserts `reply` is the pinned 409 `workload_deleting` body for `id`: `error` is
/// `workload_deleting`, `field` is `null`, and `message` is the pinned template. With
/// `remaining` it pins the stage list exactly; without it only the template's shape.
///
/// # Panics
///
/// When the reply is any other answer.
pub fn assert_workload_deleting(reply: &Reply, id: &str, what: &str, remaining: Option<&[&str]>) {
    assert!(
        reply.status == 409 && reply.error_code() == Some("workload_deleting"),
        "{what} on a Deleting workload must be refused 409 workload_deleting: status {} body {}",
        reply.status,
        reply.raw
    );
    assert_eq!(
        reply.body.get("field"),
        Some(&Value::Null),
        "the workload_deleting body carries `field: null`: {}",
        reply.raw
    );
    if let Some(stages) = remaining {
        assert_eq!(
            reply.message(),
            deleting_message(id, stages),
            "{what}: the pinned workload_deleting message: {}",
            reply.raw
        );
    } else {
        let prefix = format!("workload {id} is being deleted (remaining: ");
        let stages = reply
            .message()
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or_else(|| {
                panic!("{what}: message does not follow the pinned template: {}", reply.raw)
            });
        assert!(
            stages == "none" || stages.split(", ").all(|stage| STAGES_IN_ORDER.contains(&stage)),
            "{what}: `remaining` names only pinned stage strings: {stages}"
        );
    }
}

/// The declared-state universe a bounded-change or unbounded-preservation
/// assertion compares: every intent-store entry, and every allocation row the
/// observation store holds, reached through the same ports the node serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Universe {
    /// Intent key (UTF-8) to stored bytes.
    pub intent: BTreeMap<String, Bytes>,
    /// Allocation id to `(workload id, state)`.
    pub allocs: BTreeMap<String, (String, String)>,
}

impl Universe {
    /// The universe with one workload's own entries removed: its body, every
    /// key under `<body>/`, and its allocation rows.
    #[must_use]
    pub fn without_workload(&self, id: &str) -> Self {
        let body = body_key(id);
        let under = format!("{body}/");
        Self {
            intent: self
                .intent
                .iter()
                .filter(|(key, _)| **key != body && !key.starts_with(&under))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            allocs: self
                .allocs
                .iter()
                .filter(|(_, (workload, _))| workload != id)
                .map(|(alloc, value)| (alloc.clone(), value.clone()))
                .collect(),
        }
    }
}

/// The set difference of two key-to-bytes maps.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyDiff {
    pub added: BTreeSet<String>,
    pub removed: BTreeSet<String>,
    pub changed: BTreeSet<String>,
}

impl KeyDiff {
    /// No key was added, removed or changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// `before` to `after`.
#[must_use]
pub fn key_diff(before: &BTreeMap<String, Bytes>, after: &BTreeMap<String, Bytes>) -> KeyDiff {
    let mut diff = KeyDiff::default();
    for (key, value) in after {
        match before.get(key) {
            None => {
                diff.added.insert(key.clone());
            }
            Some(old) if old != value => {
                diff.changed.insert(key.clone());
            }
            Some(_) => {}
        }
    }
    for key in before.keys() {
        if !after.contains_key(key) {
            diff.removed.insert(key.clone());
        }
    }
    diff
}

/// Collapse revision-row names to `revisions/*` so a key set can be compared
/// without knowing the content hashes.
#[must_use]
pub fn key_shape(keys: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    keys.into_iter()
        .map(|key| if key.starts_with("revisions/") { "revisions/*".to_owned() } else { key })
        .collect()
}

/// Assert two universes are identical; `what` names the claim.
///
/// # Panics
///
/// When any intent entry or allocation row differs.
pub fn assert_same_universe(before: &Universe, after: &Universe, what: &str) {
    let intent = key_diff(&before.intent, &after.intent);
    assert!(intent.is_empty(), "{what}: the intent store changed: {intent:?}");
    assert_eq!(before.allocs, after.allocs, "{what}: the allocation rows changed");
}

/// The UTF-8 body key of a workload id (`IntentKey::for_workload`).
///
/// # Panics
///
/// When `id` is not a valid workload id.
#[must_use]
pub fn body_key(id: &str) -> String {
    let workload = WorkloadId::new(id).expect("a valid workload id");
    String::from_utf8(IntentKey::for_workload(&workload).as_bytes().to_vec())
        .expect("workload keys are UTF-8")
}

/// A VM Job spec with one replica that runs until stopped.
#[must_use]
pub fn job_spec(id: &str) -> SubmitSpecInput {
    SubmitSpecInput::Job(JobSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(134_217_728),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/bin/sleep".to_owned(),
            args: vec!["3600".to_owned()],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
    })
}

/// The same Job id with different bytes (two replicas).
#[must_use]
pub fn other_job_spec(id: &str) -> SubmitSpecInput {
    match job_spec(id) {
        SubmitSpecInput::Job(mut job) => {
            job.replicas = 2;
            SubmitSpecInput::Job(job)
        }
        other => other,
    }
}

/// A VM Service spec with one replica and one tcp listener.
#[must_use]
pub fn service_spec(id: &str, port: u16) -> SubmitSpecInput {
    SubmitSpecInput::Service(ServiceSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(134_217_728),
        },
        driver: DriverInput::Vm(VmInput {
            volume: None,
            command: "/bin/sleep".to_owned(),
            args: vec!["3600".to_owned()],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: vec![ListenerInput { port, protocol: "tcp".to_owned() }],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    })
}

/// The probed Service's liveness failure threshold: this many consecutive failed runs kill it.
pub const PROBED_LIVENESS_FAILURE_THRESHOLD: u32 = 3;

/// A VM Service spec with one replica, one tcp listener on `port`, no startup probe (the opt-out:
/// `Stable` at its first look) and one TCP liveness probe on `port` that runs every second and
/// kills after [`PROBED_LIVENESS_FAILURE_THRESHOLD`] consecutive failures.
#[must_use]
pub fn probed_service_spec(id: &str, port: u16) -> SubmitSpecInput {
    match service_spec(id, port) {
        SubmitSpecInput::Service(mut service) => {
            service.liveness_probes = vec![ProbeDescriptor {
                idx: ProbeIdx::new(0),
                role: ProbeRole::Liveness,
                mechanic: ProbeMechanic::Tcp { host: "0.0.0.0".to_owned(), port },
                timeout_seconds: 1,
                interval_seconds: 1,
                max_attempts: 30,
                failure_threshold: Some(PROBED_LIVENESS_FAILURE_THRESHOLD),
                success_threshold: None,
            }];
            SubmitSpecInput::Service(service)
        }
        other => other,
    }
}

/// A VM Service spec with one replica and the given `(port, protocol)` listeners.
#[must_use]
pub fn service_spec_with(id: &str, listeners: &[(u16, &str)]) -> SubmitSpecInput {
    match service_spec(id, 0) {
        SubmitSpecInput::Service(mut service) => {
            service.listeners = listeners
                .iter()
                .map(|(port, protocol)| ListenerInput {
                    port: *port,
                    protocol: (*protocol).to_owned(),
                })
                .collect();
            SubmitSpecInput::Service(service)
        }
        other => other,
    }
}

/// A VM Job spec declaring one node-local volume of `size` (`<n>GiB`).
#[must_use]
pub fn volume_job_spec(id: &str, size: &str) -> SubmitSpecInput {
    match job_spec(id) {
        SubmitSpecInput::Job(mut job) => {
            let DriverInput::Vm(vm) = &mut job.driver;
            vm.volume = Some(VmVolumeInput { size: size.to_owned() });
            SubmitSpecInput::Job(job)
        }
        other => other,
    }
}

/// The guest port a test's tunnel request names.
const TUNNEL_PORT: u16 = 8080;

/// One lifetime of the production composition over a data directory that may
/// outlive it.
pub struct Node {
    handle: ServerHandle,
    /// The injected clock the convergence loop runs on.
    pub clock: Arc<SimClock>,
    /// The dataplane port's simulation, kept so a restart can reuse it.
    pub dataplane: Arc<SimDataplane>,
    /// The driver, for scripting (`hold_allocation_stops`, exits) and its call log.
    pub driver: Arc<SimDriver>,
    intent: Arc<dyn IntentStore>,
    obs: Arc<dyn ObservationStore>,
    /// The runtime's persisted reconciler Views (the port `ReconcilerRuntime` writes through).
    views: Arc<dyn ViewStore>,
    client: reqwest::Client,
    stream_client: reqwest::Client,
    tunnel_client: reqwest::Client,
    base: String,
    /// The allocator-delete fault at the intent-store port.
    pub faults: Arc<AllocatorFaultStore>,
    /// The frontend allocator and observation store the node's DNS owner was
    /// built over (captured at the guest-DNS port).
    pub dns: Arc<CapturingGuestDns>,
    /// The node-local volume pool this lifetime launches against.
    pub volumes: VolumeNode,
    /// The simulated machine the production `VmDriver` launches on (a node with a volume
    /// fixture); `None` for the plain `SimDriver` node.
    machine: Option<Arc<VmMachine>>,
    /// Where the node's staged VM artifacts live, when it launches on the simulated VMM.
    vm_artifacts: Option<std::path::PathBuf>,
    /// The guest-stream dial the node's production probe runner probes through (the driven port
    /// every VM probe dials); `None` for the plain `SimDriver` node, which runs no probe runner.
    probe_dial: Option<Arc<SimGuestStreamDial>>,
    /// The node's simulated OS (`boot.vm_host_state`): `set_scope` plus `hold_scope_while` leave a
    /// VM's cgroup scope standing, which keeps the allocation's guest-network lease held.
    pub host: SimVmHostState,
}

/// A decorator over the node's observation store.
pub type ObservationWrap =
    Box<dyn FnOnce(Arc<dyn ObservationStore>) -> Arc<dyn ObservationStore> + Send>;

/// Driven-port doubles a `Node` can be booted over. Every field defaults to the node's own port.
pub struct BootDoubles {
    /// Wraps the node's observation store (a decorator over the store the boot opened).
    pub observation: Option<ObservationWrap>,
    /// Replaces the workload-identity CA factory.
    pub ca_factory: Option<Arc<dyn overdrive_core::traits::ca::CaFactory>>,
    /// Wraps the driver the composition is handed (a decorator over the node's `SimDriver`); the
    /// node's own `driver` field stays the inner handle, so scripting still reaches it.
    pub driver_wrap: Option<DriverWrap>,
}

/// A decorator over the node's driver port.
pub type DriverWrap = Box<dyn FnOnce(Arc<dyn Driver>) -> Arc<dyn Driver> + Send>;

impl BootDoubles {
    /// No double: the node's own ports.
    #[must_use]
    pub const fn none() -> Self {
        Self { observation: None, ca_factory: None, driver_wrap: None }
    }
}

/// What one observation of a deleting workload shows.
#[derive(Debug, Clone, Copy)]
pub struct DeletionObservation {
    /// The head is `Deleted` (read after describe).
    pub head: bool,
}

impl Node {
    /// Boot over `dir`'s data and operator-config directories with a fresh
    /// `SimDataplane`.
    pub async fn boot(dir: &TempDir) -> Self {
        Self::boot_over(dir, Arc::new(SimDataplane::new())).await
    }

    /// Boot over `dir` with the given dataplane handle (a restart passes the
    /// first lifetime's, standing in for the kernel maps that outlive the
    /// process). A second boot over the same `dir` reads the first lifetime's
    /// intent and observation stores from disk.
    pub async fn boot_over(dir: &TempDir, dataplane: Arc<SimDataplane>) -> Self {
        Self::boot_inner(dir, dataplane, VolumeNode::None).await
    }

    /// Boot over `dir` with a node-local volume pool (or the node without one)
    /// and a fresh `SimDataplane`.
    pub async fn boot_with_volumes(dir: &TempDir, volumes: VolumeNode) -> Self {
        Self::boot_inner(dir, Arc::new(SimDataplane::new()), volumes).await
    }

    async fn boot_inner(dir: &TempDir, dataplane: Arc<SimDataplane>, volumes: VolumeNode) -> Self {
        Self::boot_inner_with(dir, dataplane, volumes, BootDoubles::none()).await
    }

    /// Boot over `dir` with the driven-port doubles `doubles` supplies (a decorated observation
    /// store, a CA factory); every other port is the node's own.
    pub async fn boot_with(dir: &TempDir, doubles: BootDoubles) -> Self {
        Self::boot_inner_with(dir, Arc::new(SimDataplane::new()), VolumeNode::None, doubles).await
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one composition of the production boot over every adapter the node supplies"
    )]
    async fn boot_inner_with(
        dir: &TempDir,
        dataplane: Arc<SimDataplane>,
        volumes: VolumeNode,
        doubles: BootDoubles,
    ) -> Self {
        Self::try_boot_inner_with(dir, dataplane, volumes, doubles).await.expect("production boot")
    }

    /// The production boot over `dir`; the boot's own refusal is returned, not unwrapped.
    #[allow(
        clippy::too_many_lines,
        reason = "one composition of the production boot over every adapter the node supplies"
    )]
    async fn try_boot_inner_with(
        dir: &TempDir,
        dataplane: Arc<SimDataplane>,
        volumes: VolumeNode,
        doubles: BootDoubles,
    ) -> Result<Self, ControlPlaneError> {
        let data_dir = dir.path().join("data");
        let operator_config_dir = dir.path().join("conf");
        std::fs::create_dir_all(&data_dir).expect("create data dir");
        std::fs::create_dir_all(&operator_config_dir).expect("create operator config dir");
        let clock = Arc::new(SimClock::new());
        let clock_port: Arc<dyn Clock> = clock.clone();
        let config = ServerConfig {
            tick_cadence: TICK,
            ..crate::integration::node_adapters::test_config(data_dir, operator_config_dir.clone())
        };
        let mut boot: BootAdapters = crate::integration::node_adapters::boot_adapters(&config);
        boot.dataplane =
            Arc::new(SimDataplaneComposer::new(Arc::clone(&dataplane), Ipv4Addr::LOCALHOST));
        // The node's OS, kept so a test can leave a cgroup scope standing (a held lease).
        let host = SimVmHostState::new();
        boot.vm_host_state = Arc::new(host.clone());
        if let Some(wrap) = doubles.observation {
            boot.observation = wrap(Arc::clone(&boot.observation));
        }
        if let Some(factory) = doubles.ca_factory {
            boot.ca.factory = factory;
        }
        let dns = Arc::new(CapturingGuestDns::default());
        boot.guest_dns = Arc::clone(&dns) as Arc<dyn GuestDnsFactory>;
        boot.clock = Arc::clone(&clock_port);
        let faults = Arc::new(AllocatorFaultStore::over(Arc::clone(boot.stores.intent.store())));
        boot.stores.intent = IntentStoreAdapter::new(
            Arc::clone(&faults) as Arc<dyn IntentStore>,
            boot.stores.intent.path().to_path_buf(),
        );
        let intent = Arc::clone(boot.stores.intent.store());
        let obs = Arc::clone(&boot.observation);
        let views = Arc::clone(&boot.stores.views);
        let driver = Arc::new(SimDriver::with_clock(DriverType::Vm, Arc::clone(&clock_port)));
        // The node's volume pool is delivered through `BootAdapters.volume_pool`, exactly as
        // production supplies `LvmVolumePoolProbe` (feature-delta § "Composition of the volume
        // pool into the deletion path"): the composition root composes it once for the driver,
        // `HydrationContext.volumes` and the `ReclaimWorkloadVolume` executor. The test's
        // `VolumeDriver` below keeps its own recording handle over the same `SimVolumeBacking`,
        // as the pin allows for a driver the test builds by hand.
        boot.volume_pool = match &volumes {
            VolumeNode::Pool(fixture) => fixture.probe(),
            VolumeNode::None | VolumeNode::NoPool => Arc::new(SimVolumePoolProbe::absent()),
        };
        let wiring = GuestNetworkExecWiring::new(Arc::clone(&clock_port));
        let vm_root = dir.path().join("vm");
        let (driver_port, machine, vm_artifacts, probe_dial): (Arc<dyn Driver>, _, _, _) =
            match &volumes {
                VolumeNode::None => (driver.clone(), None, None, None),
                VolumeNode::Pool(fixture) => {
                    stage_vm_artifacts(&vm_root);
                    let (port, machine, dial) = compose_vm_driver(
                        &vm_root,
                        &clock_port,
                        &boot.observation,
                        &wiring,
                        Some(fixture.recording_pool()),
                        fixture.process_alive(),
                    )
                    .await;
                    (port, Some(machine), Some(vm_root), Some(dial))
                }
                VolumeNode::NoPool => {
                    stage_vm_artifacts(&vm_root);
                    let (port, machine, dial) = compose_vm_driver(
                        &vm_root,
                        &clock_port,
                        &boot.observation,
                        &wiring,
                        None,
                        Arc::new(AtomicBool::new(true)),
                    )
                    .await;
                    (port, Some(machine), Some(vm_root), Some(dial))
                }
            };
        let driver_port = match doubles.driver_wrap {
            Some(wrap) => wrap(driver_port),
            None => driver_port,
        };
        let handle = run_server_with_obs_and_driver(
            config,
            boot,
            driver_port,
            Arc::new(SimSharedGuestNetworkOwner::default()),
            wiring,
        )
        .await?;
        let bound = handle.local_addr().await.expect("server bound address");
        let ca = read_ca_from_trust_triple(&operator_config_dir);
        Ok(Self {
            handle,
            clock,
            dataplane,
            driver,
            intent,
            obs,
            views,
            client: client_trusting(&ca, Some(Duration::from_secs(5))),
            stream_client: client_trusting(&ca, None),
            tunnel_client: http1_client_trusting(&ca),
            base: format!("https://localhost:{}", bound.port()),
            faults,
            dns,
            volumes,
            machine,
            vm_artifacts,
            probe_dial,
            host,
        })
    }

    /// Take the node down with the injected clock frozen: no convergence tick
    /// can fire during the shutdown.
    pub async fn shutdown_frozen(self) {
        let Self { handle, volumes, machine, .. } = self;
        volumes.process_ended();
        if let Some(machine) = &machine {
            machine.end();
        }
        if let Err(error) = handle.shutdown(Duration::from_secs(2)).await {
            eprintln!("diagnostic=node_shutdown_error error={error}");
        }
    }

    /// Take the node down with the clock frozen and boot a new lifetime over
    /// the same data directory and the same dataplane handle (the service map
    /// stands in for the kernel maps that outlive the process).
    pub async fn reboot_frozen(self, dir: &TempDir) -> Self {
        let dataplane = Arc::clone(&self.dataplane);
        self.shutdown_frozen().await;
        Self::boot_over(dir, dataplane).await
    }

    /// The `serve` process dies without draining (`SIGKILL`): its tasks and handles are gone
    /// at once, and a launch in flight never finishes. A graceful [`Node::shutdown_frozen`]
    /// waits for in-flight work, which a frozen clock never bounds, so a crash with a parked
    /// launch is modelled by this and never by a shutdown.
    pub async fn crash_frozen(self) {
        let Self { handle, volumes, machine, .. } = self;
        volumes.process_ended();
        if let Some(machine) = &machine {
            machine.end();
        }
        let _residue = handle.kill_for_test().await;
    }

    /// Crash the node ([`Node::crash_frozen`]) and boot a new lifetime over the same data
    /// directory and dataplane handle.
    pub async fn reboot_after_crash(self, dir: &TempDir) -> Self {
        let dataplane = Arc::clone(&self.dataplane);
        self.crash_frozen().await;
        Self::boot_over(dir, dataplane).await
    }

    /// As [`Node::reboot_frozen`], booting the new lifetime over the driven-port doubles `doubles`.
    pub async fn reboot_frozen_with(self, dir: &TempDir, doubles: BootDoubles) -> Self {
        let dataplane = Arc::clone(&self.dataplane);
        self.shutdown_frozen().await;
        Self::boot_inner_with(dir, dataplane, VolumeNode::None, doubles).await
    }

    /// As [`Node::reboot_frozen_with`], for a boot the production composition refuses: the
    /// refusal `run_server` returns.
    ///
    /// # Panics
    ///
    /// When the boot is not refused.
    pub async fn reboot_frozen_refused_with(
        self,
        dir: &TempDir,
        doubles: BootDoubles,
    ) -> ControlPlaneError {
        let dataplane = Arc::clone(&self.dataplane);
        self.shutdown_frozen().await;
        match Self::try_boot_inner_with(dir, dataplane, VolumeNode::None, doubles).await {
            Ok(node) => {
                node.shutdown_frozen().await;
                panic!("the boot was not refused")
            }
            Err(refusal) => refusal,
        }
    }

    /// As [`Node::reboot_after_crash`], booting the new lifetime over the driven-port doubles
    /// `doubles`.
    pub async fn reboot_after_crash_with(self, dir: &TempDir, doubles: BootDoubles) -> Self {
        let dataplane = Arc::clone(&self.dataplane);
        self.crash_frozen().await;
        Self::boot_inner_with(dir, dataplane, VolumeNode::None, doubles).await
    }

    /// As [`Node::reboot_after_crash`], keeping the node's volume pool.
    pub async fn reboot_after_crash_keeping_volumes(self, dir: &TempDir) -> Self {
        let dataplane = Arc::clone(&self.dataplane);
        let volumes = self.volumes.next_process();
        self.crash_frozen().await;
        Self::boot_inner(dir, dataplane, volumes).await
    }

    /// As [`Node::reboot_frozen`], keeping the node's volume pool: the pool and
    /// its event log outlive the process, every volume-holding VMM of the first
    /// lifetime is gone with it.
    pub async fn reboot_frozen_keeping_volumes(self, dir: &TempDir) -> Self {
        let dataplane = Arc::clone(&self.dataplane);
        let volumes = self.volumes.next_process();
        self.shutdown_frozen().await;
        Self::boot_inner(dir, dataplane, volumes).await
    }

    /// Take the node down, advancing the clock while it drains.
    pub async fn shutdown(self) {
        let Self { handle, clock, volumes, machine, .. } = self;
        volumes.process_ended();
        if let Some(machine) = &machine {
            machine.end();
        }
        let mut shutdown = std::pin::pin!(handle.shutdown(Duration::from_secs(2)));
        let result = loop {
            tokio::select! {
                biased;
                result = &mut shutdown => break result,
                () = tokio::time::sleep(Duration::from_millis(5)) => clock.tick(TICK),
            }
        };
        if let Err(error) = result {
            eprintln!("diagnostic=node_shutdown_error error={error}");
        }
    }

    // ---- time -----------------------------------------------------------

    /// One injected tick, then a real pause for the convergence task to run.
    pub async fn tick(&self) {
        advance_and_settle(&self.clock, TICK).await;
    }

    /// `ticks` injected ticks.
    pub async fn settle(&self, ticks: usize) {
        for _ in 0..ticks {
            self.tick().await;
        }
    }

    /// Advance the injected clock tick by tick until `pred` holds.
    ///
    /// # Panics
    ///
    /// When `pred` does not hold within [`MAX_TICKS`] ticks.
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

    async fn reply(request: reqwest::RequestBuilder) -> Reply {
        let response = request.send().await.expect("the request reaches the public API");
        let status = response.status().as_u16();
        let raw = response.text().await.expect("the response body reads");
        let body = serde_json::from_str(&raw).unwrap_or(Value::Null);
        Reply { status, raw, body }
    }

    /// `POST /v1/workloads`.
    pub async fn submit(&self, spec: SubmitSpecInput) -> Reply {
        let spec = match &self.vm_artifacts {
            Some(root) => with_vm_artifacts(spec, root),
            None => spec,
        };
        Self::reply(
            self.client
                .post(format!("{}/v1/workloads", self.base))
                .json(&SubmitWorkloadRequest { spec }),
        )
        .await
    }

    /// Submit [`job_spec`].
    pub async fn submit_job(&self, id: &str) -> Reply {
        self.submit(job_spec(id)).await
    }

    /// Submit [`service_spec`] with one listener on `port`.
    pub async fn submit_service(&self, id: &str, port: u16) -> Reply {
        self.submit(service_spec(id, port)).await
    }

    /// Submit a Service with the given `(port, protocol)` listeners and tick
    /// until its replica is Running; returns the submit response.
    ///
    /// # Panics
    ///
    /// When the submit is refused or the replica does not reach Running.
    pub async fn deploy_running_service_with(&self, id: &str, listeners: &[(u16, &str)]) -> Reply {
        let reply = self.submit(service_spec_with(id, listeners)).await;
        assert!(reply.ok(), "submit {id}: {}", reply.raw);
        self.tick_until(&format!("{id} is Running"), || async {
            self.running_count(id).await == 1
        })
        .await;
        reply
    }

    /// Submit a VM Job declaring a volume of `size`.
    pub async fn submit_vm_with_volume(&self, id: &str, size: &str) -> Reply {
        self.submit(volume_job_spec(id, size)).await
    }

    /// `DELETE /v1/workloads/:id?volumes=<bool>` answered as JSON.
    pub async fn delete(&self, id: &str, volumes: bool) -> Reply {
        Self::reply(
            self.client
                .delete(format!("{}/v1/workloads/{id}?volumes={volumes}", self.base))
                .header("Accept", "application/json"),
        )
        .await
    }

    /// `DELETE` answered as NDJSON, with the injected clock advanced until the
    /// stream ends (the stream's terminal event is the end of the body).
    ///
    /// # Panics
    ///
    /// When the stream does not end within [`MAX_TICKS`] ticks.
    pub async fn delete_stream(&self, id: &str, volumes: bool) -> StreamReply {
        let request = self
            .stream_client
            .delete(format!("{}/v1/workloads/{id}?volumes={volumes}", self.base))
            .header("Accept", "application/x-ndjson");
        let reader = tokio::spawn(async move {
            let response = request.send().await.expect("the stream request reaches the API");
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

    /// Open an NDJSON delete and return the live response; the caller reads
    /// chunks and may drop it to disconnect.
    pub async fn open_delete_stream(&self, id: &str, volumes: bool) -> reqwest::Response {
        self.stream_client
            .delete(format!("{}/v1/workloads/{id}?volumes={volumes}", self.base))
            .header("Accept", "application/x-ndjson")
            .send()
            .await
            .expect("the stream request reaches the API")
    }

    /// `GET /v1/allocs?job=<id>`.
    pub async fn describe_lifecycle(&self, id: &str) -> Reply {
        Self::reply(self.client.get(format!("{}/v1/allocs?job={id}", self.base))).await
    }

    /// `GET /v1/allocs?job=<id>` over HTTP/1.1, where one connection is served by one task for
    /// as long as it lives, so every request after the first on it is served by the task that
    /// served the first. The default client may speak HTTP/2, which serves each request on a
    /// task of its own.
    pub async fn describe_lifecycle_on_one_connection(&self, id: &str) -> Reply {
        Self::reply(self.tunnel_client.get(format!("{}/v1/allocs?job={id}", self.base))).await
    }

    /// The `lifecycle` object of `GET /v1/allocs?job=<id>`, when the call answers
    /// 2xx and carries one.
    pub async fn lifecycle(&self, id: &str) -> Option<Value> {
        let reply = self.describe_lifecycle(id).await;
        if !reply.ok() {
            return None;
        }
        reply.body.get("lifecycle").cloned()
    }

    /// `lifecycle.state` (`declared` | `deleting` | `deleted`).
    pub async fn lifecycle_state(&self, id: &str) -> Option<String> {
        self.lifecycle(id)
            .await
            .and_then(|lifecycle| lifecycle.get("state").and_then(Value::as_str).map(str::to_owned))
    }

    /// `GET /v1/workloads/:id`.
    pub async fn describe_workload(&self, id: &str) -> Reply {
        Self::reply(self.client.get(format!("{}/v1/workloads/{id}", self.base))).await
    }

    /// `POST /v1/workloads/:id/stop`.
    pub async fn stop(&self, id: &str) -> Reply {
        Self::reply(self.client.post(format!("{}/v1/workloads/{id}/stop", self.base))).await
    }

    /// `POST /v1/workloads/:id/restart`.
    pub async fn restart(&self, id: &str) -> Reply {
        Self::reply(self.client.post(format!("{}/v1/workloads/{id}/restart", self.base))).await
    }

    /// `GET /v1/workloads/:id/tunnel?port=<port>` carrying the upgrade request the route
    /// demands. A request without the `port` query or the upgrade headers is a 400 before any
    /// lifecycle check, so it could never show the refusal a test is after. The upgrade is never
    /// completed: a refused request answers with a plain status.
    pub async fn tunnel(&self, id: &str) -> Reply {
        Self::reply(
            self.tunnel_client
                .get(format!("{}/v1/workloads/{id}/tunnel?port={TUNNEL_PORT}", self.base))
                .header("Connection", "Upgrade")
                .header("Upgrade", "overdrive-tunnel/1"),
        )
        .await
    }

    /// Submit [`job_spec`] and tick until its replica is Running.
    ///
    /// # Panics
    ///
    /// When the submit is refused or the replica does not reach Running.
    pub async fn deploy_running_job(&self, id: &str) {
        let reply = self.submit_job(id).await;
        assert!(reply.ok(), "submit {id}: {}", reply.raw);
        self.tick_until(&format!("{id} is Running"), || async {
            self.running_count(id).await == 1
        })
        .await;
    }

    /// Submit [`service_spec`] and tick until its replica is Running.
    ///
    /// # Panics
    ///
    /// When the submit is refused or the replica does not reach Running.
    pub async fn deploy_running_service(&self, id: &str, port: u16) {
        let reply = self.submit_service(id, port).await;
        assert!(reply.ok(), "submit {id}: {}", reply.raw);
        self.tick_until(&format!("{id} is Running"), || async {
            self.running_count(id).await == 1
        })
        .await;
    }

    /// Stop `id` and tick until every one of its rows is Terminated.
    ///
    /// # Panics
    ///
    /// When the stop is refused or the rows do not all end.
    pub async fn stop_until_terminated(&self, id: &str) {
        let reply = self.stop(id).await;
        assert!(reply.ok(), "stop {id}: {}", reply.raw);
        self.tick_until(&format!("{id} is Terminated"), || async {
            let rows = self.alloc_rows(id).await;
            !rows.is_empty() && rows.iter().all(|row| row.state == AllocState::Terminated)
        })
        .await;
    }

    /// Tick until `lifecycle.state` of `id` reads `deleted`.
    ///
    /// # Panics
    ///
    /// With a message naming the missing lifecycle when it never does.
    pub async fn tick_until_deleted(&self, id: &str) {
        self.tick_until("lifecycle must read deleted once teardown completes", || async {
            self.lifecycle_state(id).await.as_deref() == Some("deleted")
        })
        .await;
    }

    // ---- driver scripting -----------------------------------------------

    /// Every `Driver::stop` fails from now on, so an allocation the workload
    /// lifecycle tries to end stays alive and a delete stays in
    /// `EndingAllocations`. The scripted failure is the driven-port fault;
    /// nothing is written to the stores by hand.
    pub fn hold_allocation_stops(&self) {
        match &self.machine {
            Some(machine) => machine.hold_stops(true),
            None => self.driver.script_stop_failure(Some("held by the test")),
        }
    }

    /// Let stops succeed again.
    pub fn release_allocation_stops(&self) {
        match &self.machine {
            Some(machine) => machine.hold_stops(false),
            None => self.driver.script_stop_failure(None),
        }
    }

    /// The simulated machine of a node with a volume fixture.
    ///
    /// # Panics
    ///
    /// When the node launches on the plain `SimDriver`.
    #[must_use]
    pub const fn machine(&self) -> &Arc<VmMachine> {
        self.machine.as_ref().expect("the node launches on the simulated VMM")
    }

    /// Seed the node's OS with `alloc`'s cgroup scope (holding its VMM's pid) and count every
    /// `kill_scope` call the node's composition makes on it. While `busy_while_unreaped` holds and
    /// the VMM is killed and not reaped, the scope answers `ResourceBusy` (a populated cgroup
    /// cannot be removed); otherwise a call proceeds to the scripted failures of
    /// `host.script_kill_scope_failure` and then succeeds.
    ///
    /// # Panics
    ///
    /// When the node launches on the plain `SimDriver`, or the allocation has no VMM.
    #[must_use]
    pub fn count_scope_kills(
        &self,
        alloc: &AllocationId,
        busy_while_unreaped: bool,
    ) -> Arc<AtomicUsize> {
        let calls = Arc::new(AtomicUsize::new(0));
        let machine = Arc::clone(self.machine());
        self.host.set_scope(alloc.clone(), BTreeSet::from([machine.pid_of(alloc)]));
        let counter = Arc::clone(&calls);
        let watched = alloc.clone();
        self.host.hold_scope_while(alloc, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            busy_while_unreaped && machine.is_unreaped(&watched)
        });
        calls
    }

    /// The guest-stream dial the node's probe runner probes through.
    ///
    /// # Panics
    ///
    /// When the node launches on the plain `SimDriver`, which runs no probe runner.
    #[must_use]
    pub const fn probe_dial(&self) -> &Arc<SimGuestStreamDial> {
        self.probe_dial.as_ref().expect("the node runs the production probe runner")
    }

    /// Every probe of the node's workloads dials a guest that answers: TCP and HTTP probes pass
    /// (the guest accepts, and answers an HTTP request `200`). The script enters at the probe
    /// runner's driven port; the probe rows are authored by the production runner.
    pub fn probes_pass(&self) {
        self.probe_dial().script_default(SimDialScript::Accept {
            reply: b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n".to_vec(),
        });
    }

    /// Every probe of the node's workloads dials a guest application that refuses the connection:
    /// a failed probe.
    pub fn probes_fail(&self) {
        self.probe_dial().script_default(SimDialScript::Refuse(GuestDialError::Refused {
            errno: KernelErrno::ECONNREFUSED,
        }));
    }

    // ---- stored state, through the node's own ports ---------------------

    /// The observation store the node's production composition holds (read port for rows the
    /// operator surface does not list: probe rows, occurrences, SVID status).
    #[must_use]
    pub fn obs(&self) -> &Arc<dyn ObservationStore> {
        &self.obs
    }

    /// The persisted reconciler Views, as the runtime wrote them (read with
    /// `ViewStoreExt::bulk_load`; never the return value of `reconcile`).
    #[must_use]
    pub fn views(&self) -> &Arc<dyn ViewStore> {
        &self.views
    }

    /// Every allocation row the observation store holds.
    pub async fn all_alloc_rows(&self) -> Vec<AllocStatusRow> {
        self.obs.alloc_status_rows().await.expect("the observation store reads")
    }

    /// Every allocation row of `id`, in every incarnation.
    pub async fn alloc_rows(&self, id: &str) -> Vec<AllocStatusRow> {
        self.all_alloc_rows()
            .await
            .into_iter()
            .filter(|row| row.workload_id.as_str() == id)
            .collect()
    }

    /// How many rows of `id` are `Running`.
    pub async fn running_count(&self, id: &str) -> usize {
        self.alloc_rows(id).await.iter().filter(|row| row.state == AllocState::Running).count()
    }

    /// The `rows` array of `GET /v1/allocs?job=<id>` (the in-scope rows).
    pub async fn allocation_rows_json(&self, id: &str) -> Vec<Value> {
        self.describe_lifecycle(id)
            .await
            .body
            .get("rows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// The restart budget block of `GET /v1/allocs?job=<id>` as `(used, exhausted)`.
    pub async fn restart_budget(&self, id: &str) -> Option<(u64, bool)> {
        let reply = self.describe_lifecycle(id).await;
        let budget = reply.body.get("restart_budget")?;
        Some((
            budget.get("used").and_then(Value::as_u64)?,
            budget.get("exhausted").and_then(Value::as_bool)?,
        ))
    }

    /// Write `value` at `key` of the node's intent store. Storage corruption
    /// is the only way a stop-intent key comes to hold a value that does not decode (feature-delta
    /// section 3.4d, "An undecodable standing intent"), and this is its injection at the driven
    /// port; no other test writes through it.
    pub async fn write_intent_raw(&self, key: &[u8], value: &[u8]) {
        self.intent.put(key, value).await.expect("the intent store writes");
    }

    /// Every entry of the intent store.
    pub async fn intent_entries(&self) -> BTreeMap<String, Bytes> {
        self.intent
            .scan_prefix(b"")
            .await
            .expect("the intent store scans")
            .into_iter()
            .map(|(key, value)| (String::from_utf8_lossy(&key).into_owned(), value))
            .collect()
    }

    /// The universe a bounded-change or preservation assertion compares.
    pub async fn universe(&self) -> Universe {
        Universe {
            intent: self.intent_entries().await,
            allocs: self
                .all_alloc_rows()
                .await
                .into_iter()
                .map(|row| {
                    (
                        row.alloc_id.to_string(),
                        (row.workload_id.to_string(), format!("{:?}", row.state)),
                    )
                })
                .collect(),
        }
    }

    /// Every key of one workload's family: the body under the name `<body>`,
    /// every sibling by its suffix (`stop`, `kind`, `generation`, `current`,
    /// `revisions/<hex>`).
    pub async fn workload_keys(&self, id: &str) -> BTreeMap<String, Bytes> {
        let body = body_key(id);
        let under = format!("{body}/");
        self.intent_entries()
            .await
            .into_iter()
            .filter_map(|(key, value)| {
                if key == body {
                    Some(("<body>".to_owned(), value))
                } else {
                    key.strip_prefix(&under).map(|suffix| (suffix.to_owned(), value))
                }
            })
            .collect()
    }

    /// The decoded head of `id`, when one is stored.
    ///
    /// # Panics
    ///
    /// When the stored head does not decode through its envelope.
    pub async fn head(&self, id: &str) -> Option<WorkloadHead> {
        let bytes = self.workload_keys(id).await.remove("current")?;
        let envelope = rkyv::from_bytes::<WorkloadHeadEnvelope, rkyv::rancor::Error>(&bytes)
            .expect("the head decodes through its envelope");
        Some(envelope.into_latest().expect("the head envelope projects to its latest payload"))
    }

    /// Whether `id`'s head is `Deleted` and whether describe reads it deleted, at one
    /// observation, asserting that the two agree.
    ///
    /// The head is read before and after describe. A head only moves forward, so a head
    /// that is `Deleted` at the first read must still be `Deleted` when describe is read
    /// (describe must read deleted), and a describe that reads deleted must find the head
    /// `Deleted` at the second read. Neither assertion can fail from completion landing
    /// between the reads. The returned `head` is the second read: every state a deleted
    /// head implies holds from then on.
    ///
    /// # Panics
    ///
    /// When the head is `Deleted` but describe does not read deleted, or describe reads
    /// deleted while the head is not `Deleted`.
    pub async fn observe_deletion(&self, id: &str, context: &str) -> DeletionObservation {
        let head_deleted = || async {
            self.head(id).await.is_some_and(|head| {
                matches!(
                    head.phase,
                    overdrive_core::aggregate::lineage::LifecyclePhase::Deleted { .. }
                )
            })
        };
        let head_first = head_deleted().await;
        let describe = self.lifecycle_state(id).await.as_deref() == Some("deleted");
        let head = head_deleted().await;
        assert!(
            describe || !head_first,
            "the head of {id} is Deleted but describe does not read it deleted ({context})"
        );
        assert!(
            head || !describe,
            "describe reads {id} deleted while its head is not Deleted ({context})"
        );
        DeletionObservation { head }
    }

    /// The decoded revision rows of `id` as `(key hash hex, revision)`, in
    /// generation order.
    ///
    /// # Panics
    ///
    /// When a stored revision does not decode through its envelope.
    pub async fn revisions(&self, id: &str) -> Vec<(String, WorkloadRevision)> {
        let mut rows: Vec<(String, WorkloadRevision)> = self
            .workload_keys(id)
            .await
            .into_iter()
            .filter_map(|(suffix, bytes)| {
                let hash = suffix.strip_prefix("revisions/")?.to_owned();
                let envelope =
                    rkyv::from_bytes::<WorkloadRevisionEnvelope, rkyv::rancor::Error>(&bytes)
                        .expect("the revision decodes through its envelope");
                Some((hash, envelope.into_latest().expect("the revision projects")))
            })
            .collect();
        rows.sort_by_key(|(_, revision)| revision.generation);
        rows
    }
}

/// Assert the delete was accepted (2xx, `outcome` `accepted`).
///
/// # Panics
///
/// With [`DELETE_NOT_ACCEPTED`] naming `test` (the test's own function name, so a
/// pending test's pending-marker `expected` string is its own string and a test
/// that fails for another reason does not match) when the reply is not an
/// accepted delete.
pub fn assert_delete_accepted(reply: &Reply, test: &str) {
    assert!(
        reply.ok() && reply.text("outcome") == Some("accepted"),
        "{DELETE_NOT_ACCEPTED} ({test}): status {} body {}",
        reply.status,
        reply.raw
    );
}

// ---- the allocator fault, at the intent-store port ----------------------

/// The redb-key prefix of the persistent service-VIP allocator's entries.
pub const VIP_ALLOCATOR_PREFIX: &[u8] = b"alloc/v\x01";

/// A delegating `IntentStore`: every call reaches the node's own store, except
/// that while armed a `delete` (or a `txn` holding a `Delete`) of a service-VIP
/// allocator entry fails with `Busy` and is counted, and that guarded commits can be parked
/// and released or failed one by one. The fault enters at the
/// driven port the allocator persists through; nothing is written by hand.
pub struct AllocatorFaultStore {
    inner: Arc<dyn IntentStore>,
    fail_deletes: AtomicBool,
    failed_deletes: AtomicUsize,
    /// How many of the next `txn`s holding a `Require` (guarded lifecycle commits) still park
    /// before they run, each until it is released or failed.
    arm_park: AtomicUsize,
    /// The commits parked now, oldest first: each gate holds [`PARK_WAITING`] until the commit
    /// is released ([`PARK_RUN`]) or failed ([`PARK_FAIL`]).
    parked: std::sync::Mutex<std::collections::VecDeque<Arc<std::sync::atomic::AtomicU8>>>,
    /// How many parked commits were dropped before they were released or failed (the request
    /// that issued them was cancelled while they waited).
    abandoned: AtomicUsize,
    /// Whether the next guarded commit that runs holds its answer back after the store decided it.
    arm_hold_reply: AtomicBool,
    /// Whether a guarded commit has run and is holding its answer back now.
    reply_held: AtomicBool,
    /// Set to let the held answer go.
    reply_released: AtomicBool,
    /// Which task made each read, and the task whose first read parks.
    read_probe: std::sync::Mutex<ReadProbe>,
    /// Whether a read is parked now.
    read_parked: AtomicBool,
    /// Set to let the parked read go.
    read_released: AtomicBool,
    /// Whether a write that would insert, replace or supersede a stop-intent key fails.
    fail_stop_intent_writes: AtomicBool,
    /// How many stop-intent writes the armed fault has failed.
    failed_stop_intent_writes: AtomicUsize,
    /// Whether a delete of a stop-intent key (a clear, a withdrawal) fails.
    fail_stop_intent_clears: AtomicBool,
    /// How many stop-intent deletes the armed fault has failed.
    failed_stop_intent_clears: AtomicUsize,
    /// Whether a write that leaves a probe kill's intent `Committed` fails.
    fail_probe_commits: AtomicBool,
    /// How many probe commits the armed fault has failed.
    failed_probe_commits: AtomicUsize,
    /// A shared ledger every delete of a stop-intent key is appended to (`clear:<alloc>`), so a
    /// test can order it against the other components' entries.
    ledger: std::sync::Mutex<Option<Arc<std::sync::Mutex<Vec<String>>>>>,
    /// Competing writes a second writer lands through the inner store immediately before each of
    /// the next guarded (`Require`-led) transactions runs, oldest first: the second writer the
    /// guard exists for (`put` of the value at the key, so the transaction's `Require` no longer
    /// holds).
    competing: std::sync::Mutex<std::collections::VecDeque<(Vec<u8>, Vec<u8>)>>,
    /// How many competing writes have landed.
    competing_landed: AtomicUsize,
}

/// The tasks that made the reads naming one id since recording began, in order, and the
/// task whose first read parks. A request's reads are all made from the one task that
/// serves it, so the task scopes a fault to one request without naming a key or a read
/// count, while the reconcilers reading the same node never share it.
#[derive(Default)]
struct ReadProbe {
    naming: Option<Vec<u8>>,
    tasks: Vec<Option<tokio::task::Id>>,
    park_after: Option<tokio::task::Id>,
}

/// Counts a parked commit as abandoned when its future is dropped while it still waits.
struct ParkedCommit<'a> {
    abandoned: &'a AtomicUsize,
    waiting: bool,
}

impl Drop for ParkedCommit<'_> {
    fn drop(&mut self) {
        if self.waiting {
            self.abandoned.fetch_add(1, Ordering::SeqCst);
        }
    }
}

const PARK_WAITING: u8 = 0;
const PARK_RUN: u8 = 1;
const PARK_FAIL: u8 = 2;

impl AllocatorFaultStore {
    /// Wrap `inner`, disarmed.
    #[must_use]
    pub fn over(inner: Arc<dyn IntentStore>) -> Self {
        Self {
            inner,
            fail_deletes: AtomicBool::new(false),
            failed_deletes: AtomicUsize::new(0),
            arm_park: AtomicUsize::new(0),
            parked: std::sync::Mutex::new(std::collections::VecDeque::new()),
            abandoned: AtomicUsize::new(0),
            arm_hold_reply: AtomicBool::new(false),
            reply_held: AtomicBool::new(false),
            reply_released: AtomicBool::new(false),
            read_probe: std::sync::Mutex::new(ReadProbe::default()),
            read_parked: AtomicBool::new(false),
            read_released: AtomicBool::new(false),
            fail_stop_intent_writes: AtomicBool::new(false),
            failed_stop_intent_writes: AtomicUsize::new(0),
            fail_stop_intent_clears: AtomicBool::new(false),
            failed_stop_intent_clears: AtomicUsize::new(0),
            fail_probe_commits: AtomicBool::new(false),
            failed_probe_commits: AtomicUsize::new(0),
            ledger: std::sync::Mutex::new(None),
            competing: std::sync::Mutex::new(std::collections::VecDeque::new()),
            competing_landed: AtomicUsize::new(0),
        }
    }

    /// Queue competing writes: each lands through the inner store immediately before the next
    /// guarded transaction, one per transaction, so the guard's `Require` fails as it would with a
    /// real second writer between the caller's read and its commit.
    ///
    /// # Panics
    ///
    /// When the queue's mutex is poisoned.
    pub fn arm_competing_writes(&self, writes: Vec<(Vec<u8>, Vec<u8>)>) {
        self.competing.lock().expect("competing queue").extend(writes);
    }

    /// How many competing writes have landed so far.
    #[must_use]
    pub fn competing_writes_landed(&self) -> usize {
        self.competing_landed.load(Ordering::SeqCst)
    }

    /// Append `clear:<alloc>` to `ledger` for every delete of a stop-intent key this store sees,
    /// accepted or refused.
    ///
    /// # Panics
    ///
    /// When the ledger slot's mutex is poisoned.
    pub fn record_clears_into(&self, ledger: Arc<std::sync::Mutex<Vec<String>>>) {
        *self.ledger.lock().expect("ledger slot") = Some(ledger);
    }

    /// Arm or disarm the stop-intent write failure: while armed every write that inserts or
    /// replaces a `workloads/<id>/stopping/<alloc>` key fails with `Busy` at the intent-store port
    /// and is counted.
    pub fn fail_stop_intent_writes(&self, armed: bool) {
        self.fail_stop_intent_writes.store(armed, Ordering::SeqCst);
    }

    /// How many stop-intent writes the armed fault has failed so far.
    #[must_use]
    pub fn failed_stop_intent_writes(&self) -> usize {
        self.failed_stop_intent_writes.load(Ordering::SeqCst)
    }

    /// Arm or disarm the stop-intent clear failure: while armed every delete of a stop-intent key
    /// (alone or inside a transaction) fails with `Busy` and is counted.
    pub fn fail_stop_intent_clears(&self, armed: bool) {
        self.fail_stop_intent_clears.store(armed, Ordering::SeqCst);
    }

    /// How many stop-intent deletes the armed fault has failed so far.
    #[must_use]
    pub fn failed_stop_intent_clears(&self) -> usize {
        self.failed_stop_intent_clears.load(Ordering::SeqCst)
    }

    /// Arm or disarm the probe-commit failure: while armed every write that leaves a probe kill's
    /// intent (`Stopped` with decider `LivenessProbe` or `StartupProbe`) in the `Committed` state
    /// fails with `Busy` at the intent-store port and is counted. The record of the probe kill
    /// (the `Recorded` state) and every other cause's commit, including the supersession of a
    /// probe intent, are untouched.
    pub fn fail_probe_commits(&self, armed: bool) {
        self.fail_probe_commits.store(armed, Ordering::SeqCst);
    }

    /// How many probe commits the armed fault has failed so far.
    #[must_use]
    pub fn failed_probe_commits(&self) -> usize {
        self.failed_probe_commits.load(Ordering::SeqCst)
    }

    /// Whether `value` is a stop intent whose state is `Committed` and whose end is a probe kill.
    fn is_committed_probe_kill(value: &[u8]) -> bool {
        StopIntentV1::from_store_bytes(value).is_ok_and(|fact| {
            fact.state == IntentState::Committed
                && matches!(
                    fact.end,
                    IntendedEnd::Stopped {
                        decider: StopDecider::LivenessProbe | StopDecider::StartupProbe,
                        ..
                    }
                )
        })
    }

    fn refuses_probe_commit(&self, key: &[u8], value: &[u8]) -> bool {
        if Self::is_stop_intent_key(key)
            && self.fail_probe_commits.load(Ordering::SeqCst)
            && Self::is_committed_probe_kill(value)
        {
            self.failed_probe_commits.fetch_add(1, Ordering::SeqCst);
            return true;
        }
        false
    }

    /// Whether `key` is a stop-intent key (the delta's `workloads/<id>/stopping/<alloc>` format).
    fn is_stop_intent_key(key: &[u8]) -> bool {
        key.starts_with(b"workloads/") && key.windows(10).any(|w| w == b"/stopping/")
    }

    fn refuses_stop_intent_write(&self, key: &[u8]) -> bool {
        if Self::is_stop_intent_key(key) && self.fail_stop_intent_writes.load(Ordering::SeqCst) {
            self.failed_stop_intent_writes.fetch_add(1, Ordering::SeqCst);
            return true;
        }
        false
    }

    fn refuses_stop_intent_clear(&self, key: &[u8]) -> bool {
        if Self::is_stop_intent_key(key)
            && let Some(ledger) = self.ledger.lock().expect("ledger slot").as_ref()
        {
            let text = String::from_utf8_lossy(key);
            let alloc = text.rsplit('/').next().unwrap_or_default().to_owned();
            ledger.lock().expect("ledger").push(format!("clear:{alloc}"));
        }
        if Self::is_stop_intent_key(key) && self.fail_stop_intent_clears.load(Ordering::SeqCst) {
            self.failed_stop_intent_clears.fetch_add(1, Ordering::SeqCst);
            return true;
        }
        false
    }

    /// Record, from now, the task of each read whose key or prefix names `id`. A read about
    /// an id nothing else manages is made only by the request that asks about it.
    ///
    /// # Panics
    ///
    /// When the probe's mutex is poisoned.
    pub fn record_read_tasks_naming(&self, id: &str) {
        let mut probe = self.read_probe.lock().expect("the probe locks");
        probe.tasks.clear();
        probe.park_after = None;
        probe.naming = Some(id.as_bytes().to_vec());
    }

    /// The task of each read recorded since [`Self::record_read_tasks_naming`], in order.
    ///
    /// # Panics
    ///
    /// When the probe's mutex is poisoned.
    #[must_use]
    pub fn recorded_read_tasks(&self) -> Vec<Option<tokio::task::Id>> {
        self.read_probe.lock().expect("the probe locks").tasks.clone()
    }

    /// Park the first read `task` makes from now, after the store has answered it and before
    /// the reader sees the answer: the reader stands there while other requests run. Only
    /// that one read parks, and only a read of that task.
    ///
    /// # Panics
    ///
    /// When the probe's mutex is poisoned.
    pub fn park_after_first_read_of(&self, task: tokio::task::Id) {
        self.read_released.store(false, Ordering::SeqCst);
        self.read_parked.store(false, Ordering::SeqCst);
        let mut probe = self.read_probe.lock().expect("the probe locks");
        probe.naming = None;
        probe.tasks.clear();
        probe.park_after = Some(task);
    }

    /// Whether a read is parked now.
    #[must_use]
    pub fn has_parked_read(&self) -> bool {
        self.read_parked.load(Ordering::SeqCst)
    }

    /// Let the parked read go on to its reader.
    pub fn release_parked_read(&self) {
        self.read_released.store(true, Ordering::SeqCst);
    }

    /// Whether the read the calling task just made is the one to park.
    fn note_read(&self, task: Option<tokio::task::Id>, key: &[u8]) -> bool {
        let mut probe = self.read_probe.lock().expect("the probe locks");
        if probe
            .naming
            .as_ref()
            .is_some_and(|id| key.windows(id.len()).any(|window| window == id.as_slice()))
        {
            probe.tasks.push(task);
        }
        let parks = task.is_some() && probe.park_after == task;
        if parks {
            probe.park_after = None;
        }
        parks
    }

    /// Record the read the calling task just made and, when it is the one to park, hold its
    /// answer back until released.
    async fn after_read(&self, key: &[u8]) {
        if self.note_read(tokio::task::try_id(), key) {
            self.read_parked.store(true, Ordering::SeqCst);
            while !self.read_released.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            self.read_parked.store(false, Ordering::SeqCst);
        }
    }

    /// How many parked guarded commits were dropped while they waited: the request that issued
    /// them was cancelled. A commit that is released or failed is not counted.
    #[must_use]
    pub fn abandoned_commit_count(&self) -> usize {
        self.abandoned.load(Ordering::SeqCst)
    }

    /// Hold back the answer of the next guarded commit that runs: the store decides it (commits
    /// or conflicts) at once, and the caller learns the outcome only when
    /// [`Self::release_held_reply`] is called. The window between the store's decision and the
    /// caller's next read becomes a real interleaving with another request.
    pub fn hold_next_guarded_reply(&self) {
        self.reply_released.store(false, Ordering::SeqCst);
        self.arm_hold_reply.store(true, Ordering::SeqCst);
    }

    /// Whether a guarded commit has run against the store and is holding its answer back.
    #[must_use]
    pub fn has_held_reply(&self) -> bool {
        self.reply_held.load(Ordering::SeqCst)
    }

    /// Let the held answer go to its caller.
    pub fn release_held_reply(&self) {
        self.reply_released.store(true, Ordering::SeqCst);
    }

    /// Park the next guarded lifecycle commit (a `txn` holding a `Require`) before it runs:
    /// the handler's read-then-commit gap becomes a real interleaving with another request.
    /// The park is at the driven port the handler persists through; nothing is written by hand.
    /// Only the first guarded commit parks: the arm is consumed by that commit's `swap`, so every
    /// later guarded commit runs straight through.
    pub fn park_next_guarded_commit(&self) {
        self.park_next_guarded_commits(1);
    }

    /// Park the next `count` guarded lifecycle commits, each at its own gate. They are released
    /// (or failed) oldest first, so two creates in flight together both stand between their
    /// acquisitions and their commit while a third request or a release runs.
    pub fn park_next_guarded_commits(&self, count: usize) {
        self.arm_park.store(count, Ordering::SeqCst);
    }

    /// How many guarded commits are parked now.
    ///
    /// # Panics
    ///
    /// When the park slot's mutex is poisoned.
    #[must_use]
    pub fn parked_commit_count(&self) -> usize {
        self.parked.lock().expect("the park slot locks").len()
    }

    /// Fail the oldest parked guarded commit with a hard store error (an I/O error, not a
    /// retryable `Busy`): the commit never reaches the store. Every other call, parked or not,
    /// proceeds.
    ///
    /// # Panics
    ///
    /// When the park slot's mutex is poisoned.
    pub fn fail_parked_commit(&self) {
        let parked = self.parked.lock().expect("the park slot locks").pop_front();
        if let Some(gate) = parked {
            gate.store(PARK_FAIL, Ordering::SeqCst);
        }
    }

    /// Whether a guarded commit is parked.
    ///
    /// # Panics
    ///
    /// When the park slot's mutex is poisoned.
    #[must_use]
    pub fn has_parked_commit(&self) -> bool {
        !self.parked.lock().expect("the park slot locks").is_empty()
    }

    /// Let the oldest parked guarded commit run.
    ///
    /// # Panics
    ///
    /// When the park slot's mutex is poisoned.
    pub fn release_parked_commit(&self) {
        let parked = self.parked.lock().expect("the park slot locks").pop_front();
        if let Some(gate) = parked {
            gate.store(PARK_RUN, Ordering::SeqCst);
        }
    }

    /// Arm or disarm the allocator-delete failure.
    pub fn fail_allocator_deletes(&self, armed: bool) {
        self.fail_deletes.store(armed, Ordering::SeqCst);
    }

    /// How many allocator deletes the armed fault has failed so far.
    #[must_use]
    pub fn failed_allocator_deletes(&self) -> usize {
        self.failed_deletes.load(Ordering::SeqCst)
    }

    fn refuses(&self, key: &[u8]) -> bool {
        if key.starts_with(VIP_ALLOCATOR_PREFIX) && self.fail_deletes.load(Ordering::SeqCst) {
            self.failed_deletes.fetch_add(1, Ordering::SeqCst);
            return true;
        }
        false
    }
}

#[async_trait]
impl IntentStore for AllocatorFaultStore {
    async fn get(&self, key: &[u8]) -> Result<Option<Bytes>, IntentStoreError> {
        let answer = self.inner.get(key).await;
        self.after_read(key).await;
        answer
    }

    async fn put(&self, key: &[u8], value: &[u8]) -> Result<(), IntentStoreError> {
        if self.refuses_stop_intent_write(key) || self.refuses_probe_commit(key, value) {
            return Err(IntentStoreError::Busy);
        }
        self.inner.put(key, value).await
    }

    async fn put_if_absent(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<PutOutcome, IntentStoreError> {
        if self.refuses_stop_intent_write(key) || self.refuses_probe_commit(key, value) {
            return Err(IntentStoreError::Busy);
        }
        self.inner.put_if_absent(key, value).await
    }

    async fn delete(&self, key: &[u8]) -> Result<(), IntentStoreError> {
        if self.refuses(key) || self.refuses_stop_intent_clear(key) {
            return Err(IntentStoreError::Busy);
        }
        self.inner.delete(key).await
    }

    async fn txn(&self, ops: Vec<TxnOp>) -> Result<TxnOutcome, IntentStoreError> {
        for op in &ops {
            match op {
                TxnOp::Delete { key }
                    if self.refuses(key) || self.refuses_stop_intent_clear(key) =>
                {
                    return Err(IntentStoreError::Busy);
                }
                TxnOp::Put { key, value }
                    if self.refuses_stop_intent_write(key)
                        || self.refuses_probe_commit(key, value) =>
                {
                    return Err(IntentStoreError::Busy);
                }
                _ => {}
            }
        }
        let guarded = ops.iter().any(|op| matches!(op, TxnOp::Require { .. }));
        if guarded {
            let next = self.competing.lock().expect("competing queue").pop_front();
            if let Some((key, value)) = next {
                self.inner.put(&key, &value).await?;
                self.competing_landed.fetch_add(1, Ordering::SeqCst);
            }
        }
        if guarded
            && self
                .arm_park
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1))
                .is_ok()
        {
            let gate = Arc::new(std::sync::atomic::AtomicU8::new(PARK_WAITING));
            self.parked.lock().expect("the park slot locks").push_back(Arc::clone(&gate));
            let mut parked = ParkedCommit { abandoned: &self.abandoned, waiting: true };
            while gate.load(Ordering::SeqCst) == PARK_WAITING {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            parked.waiting = false;
            if gate.load(Ordering::SeqCst) == PARK_FAIL {
                return Err(IntentStoreError::Io(std::io::Error::other(
                    "the parked guarded commit failed with a hard store error",
                )));
            }
        }
        let hold = guarded && self.arm_hold_reply.swap(false, Ordering::SeqCst);
        let outcome = self.inner.txn(ops).await;
        if hold {
            self.reply_held.store(true, Ordering::SeqCst);
            while !self.reply_released.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            self.reply_held.store(false, Ordering::SeqCst);
        }
        outcome
    }

    async fn watch(
        &self,
        prefix: &[u8],
    ) -> Result<Box<dyn Stream<Item = IntentSubscriptionEvent> + Send + Unpin>, IntentStoreError>
    {
        self.inner.watch(prefix).await
    }

    async fn scan_prefix(&self, prefix: &[u8]) -> Result<Vec<(Bytes, Bytes)>, IntentStoreError> {
        let answer = self.inner.scan_prefix(prefix).await;
        self.after_read(prefix).await;
        answer
    }

    async fn export_snapshot(&self) -> Result<StateSnapshot, IntentStoreError> {
        self.inner.export_snapshot().await
    }

    async fn bootstrap_from(&self, snapshot: StateSnapshot) -> Result<(), IntentStoreError> {
        self.inner.bootstrap_from(snapshot).await
    }
}

// ---- the DNS owner's inputs, captured at the guest-DNS port -------------

/// A `GuestDnsFactory` over the Sim factory that keeps the observation store
/// and the shared frontend-address allocator the node handed its DNS owner, so
/// a test reads `F` through the allocator's read port and asks the same name
/// index the production responder builds whether a mesh name resolves.
#[derive(Default)]
pub struct CapturingGuestDns {
    inner: SimGuestDnsFactory,
    captured: Mutex<Option<(Arc<dyn ObservationStore>, FrontendAddrAllocator)>>,
}

impl GuestDnsFactory for CapturingGuestDns {
    fn responder(&self, deps: GuestDnsDeps) -> Arc<dyn GuestDns> {
        *self.captured.lock().expect("capture lock") =
            Some((Arc::clone(&deps.store), deps.frontend.clone()));
        self.inner.responder(deps)
    }
}

impl CapturingGuestDns {
    fn captured(&self) -> (Arc<dyn ObservationStore>, FrontendAddrAllocator) {
        self.captured
            .lock()
            .expect("capture lock")
            .clone()
            .expect("the node built its DNS owner at boot")
    }
}

/// The mesh name `<id>.<suffix>` the frontend allocator and the name index key on.
///
/// # Panics
///
/// When `id` is not a valid single-label mesh name.
#[must_use]
pub fn mesh_name(id: &str) -> MeshServiceName {
    MeshServiceName::new(&format!("{id}.{}", MeshServiceName::SUFFIX)).expect("a mesh name")
}

/// The allocator's persisted key for a spec digest (as the submit response
/// echoes it).
///
/// # Panics
///
/// When `spec_digest` is not a content hash.
#[must_use]
pub fn vip_entry_key(spec_digest: &str) -> Vec<u8> {
    let digest = ContentHash::from_hex(spec_digest).expect("the submit response digest");
    let mut key = VIP_ALLOCATOR_PREFIX.to_vec();
    key.extend_from_slice(digest.as_bytes());
    key
}

impl Node {
    /// `F` the frontend allocator holds for the workload's mesh name.
    #[must_use]
    pub fn frontend_of(&self, id: &str) -> Option<Ipv4Addr> {
        let (_, frontend) = self.dns.captured();
        FrontendAddrView::frontend_of(&frontend, &mesh_name(id))
    }

    /// Every mesh name the frontend allocator holds, with its `F`.
    #[must_use]
    pub fn frontend_snapshot(&self) -> BTreeMap<String, Ipv4Addr> {
        let (_, frontend) = self.dns.captured();
        frontend.snapshot().into_iter().map(|(name, addr)| (name.to_string(), addr)).collect()
    }

    /// The dataplane port's whole content, rendered for set comparison.
    #[must_use]
    pub fn dataplane_snapshot(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for vip in self.dataplane.service_vip_keys() {
            out.insert(
                format!("service/{vip}"),
                format!("{:?}", self.dataplane.service_backends(vip)),
            );
        }
        for (key, vip) in self.dataplane.reverse_nat_entries() {
            out.insert(format!("reverse-nat/{key:?}"), vip.to_string());
        }
        out
    }

    /// Whether the mesh name answers NXDOMAIN, asked of a name index built
    /// over the node's own observation store and frontend allocator.
    ///
    /// # Panics
    ///
    /// When the index cannot be probed.
    pub async fn name_is_nxdomain(&self, id: &str) -> bool {
        let (store, frontend) = self.dns.captured();
        let index = NameIndex::new(store, frontend);
        index.probe().await.expect("the name index probes");
        matches!(
            overdrive_control_plane::dns_responder::answer::answer_for(
                &mesh_name(id),
                RecordType::A,
                &index
            ),
            NameAnswer::NxDomain
        )
    }

    /// Whether the allocator entry for the spec digest (as the submit response
    /// echoes it) is held, read from the allocator's own persisted entries.
    ///
    /// # Panics
    ///
    /// When `spec_digest` is not a content hash.
    pub async fn vip_held(&self, spec_digest: &str) -> bool {
        self.intent
            .get(&vip_entry_key(spec_digest))
            .await
            .expect("the intent store reads")
            .is_some()
    }

    /// Every persisted service-VIP allocator entry.
    pub async fn allocator_entries(&self) -> BTreeMap<String, Bytes> {
        self.intent
            .scan_prefix(VIP_ALLOCATOR_PREFIX)
            .await
            .expect("the intent store scans")
            .into_iter()
            .map(|(key, value)| (hex_of(&key), value))
            .collect()
    }

    /// Every VIP the dataplane port holds a service-map entry for.
    #[must_use]
    pub fn programmed_vips(&self) -> Vec<Ipv4Addr> {
        self.dataplane.service_vip_keys()
    }

    /// Whether the dataplane port still holds anything for `vip`: a service-map
    /// entry (which carries the Maglev table) or a reverse-NAT entry that maps
    /// back to it.
    #[must_use]
    pub fn dataplane_holds(&self, vip: Ipv4Addr) -> bool {
        self.dataplane.service_vip_keys().contains(&vip)
            || self.dataplane.service_backends(vip).is_some()
            || self.dataplane.reverse_nat_entries().iter().any(|(_, mapped)| *mapped == vip)
    }

    /// Every `service_backends` row the observation store holds.
    pub async fn service_backend_rows(
        &self,
    ) -> Vec<overdrive_core::traits::observation_store::ServiceBackendRow> {
        self.obs.all_service_backends_rows().await.expect("the observation store reads")
    }
}

/// Lowercase hex of `bytes`.
#[must_use]
pub fn hex_of(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

// ---- the node-local volume pool ------------------------------------------

/// What the node's volume pool saw, in order, for the oracles that judge the
/// order of a VMM's open and a reclaim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolEvent {
    /// A launch ensured the workload's volume.
    Ensured(String),
    /// A VMM opened the workload's device exclusively (its claim is held while
    /// the VMM lives).
    VmmOpened(String),
    /// `reclaim` was called for the workload.
    ReclaimCalled(String),
    /// `reclaim` returned.
    ReclaimReturned { workload: String, ok: bool },
}

/// The node-local volume pool a test node launches against: the Sim pool (the
/// kernel's claim table and the pool's report) plus the log of what the pool
/// saw. Cheap to clone; clones share the pool and the log. Each process
/// lifetime of a node has its own liveness flag: a VMM's claim ends with the
/// process that launched it (boot reclamation ends the orphan before any tick).
#[derive(Clone)]
pub struct VolumePoolFixture {
    backing: SimVolumeBacking,
    log: Arc<Mutex<Vec<PoolEvent>>>,
    process_alive: Arc<AtomicBool>,
    /// While set, the pool's report fails (the port answers an error, not a presence).
    report_fails: Arc<AtomicBool>,
    /// The workload each ensured volume device belongs to: an allocation id is opaque, so the
    /// VMM learns a launch's workload from the device the pool handed that launch.
    devices: Arc<Mutex<BTreeMap<std::path::PathBuf, WorkloadId>>>,
}

impl VolumePoolFixture {
    /// A composed pool with `capacity_gib` GiB of free extents.
    ///
    /// # Panics
    ///
    /// When the size does not parse (it always does).
    #[must_use]
    pub fn with_capacity_gib(capacity_gib: u64) -> Self {
        let size: VolumeSize =
            format!("{capacity_gib}GiB").parse().expect("a whole number of GiB parses");
        Self {
            backing: SimVolumeBacking::with_capacity(size),
            log: Arc::new(Mutex::new(Vec::new())),
            process_alive: Arc::new(AtomicBool::new(true)),
            report_fails: Arc::new(AtomicBool::new(false)),
            devices: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    /// Fail (or stop failing) every report the node asks of the pool: the volume port answers
    /// an error instead of a presence, as a pool whose listing command fails does.
    pub fn fail_reports(&self, failing: bool) {
        self.report_fails.store(failing, Ordering::SeqCst);
    }

    /// The Sim pool, for its public fault and claim hooks (`hold_claim`,
    /// `drain`, `fail_next_command`) and its inspection (`volumes_created`).
    #[must_use]
    pub const fn sim(&self) -> &SimVolumeBacking {
        &self.backing
    }

    /// The pool as a port: every call is logged.
    #[must_use]
    pub fn recording_pool(&self) -> Arc<RecordingPool> {
        Arc::new(RecordingPool {
            inner: self.backing.clone(),
            log: Arc::clone(&self.log),
            report_fails: Arc::clone(&self.report_fails),
            devices: Arc::clone(&self.devices),
        })
    }

    /// The probe a composition hands the node's pool through.
    #[must_use]
    pub fn probe(&self) -> Arc<dyn VolumePoolProbe> {
        Arc::new(RecordingPoolProbe { pool: self.recording_pool() })
    }

    /// Whether the pool's report lists the workload's volume (`presence`).
    ///
    /// # Panics
    ///
    /// When the pool's report fails.
    pub async fn presence(&self, id: &str) -> VolumePresence {
        let workload = WorkloadId::new(id).expect("a valid workload id");
        self.backing.presence(&workload).await.expect("the pool reports presence")
    }

    /// Whether the volume has a device node (`claim_state` is not `NotFound`):
    /// the part of presence that does not read the pool's report.
    ///
    /// # Panics
    ///
    /// When the claim probe fails with anything but `NotFound`.
    pub async fn has_device_node(&self, id: &str) -> bool {
        let workload = WorkloadId::new(id).expect("a valid workload id");
        match self.backing.claim_state(&workload).await {
            Ok(_) => true,
            Err(VolumeBackingError::NotFound { .. }) => false,
            Err(error) => panic!("claim_state of {id} failed: {error}"),
        }
    }

    /// Every event the pool saw, in order.
    ///
    /// # Panics
    ///
    /// When the log mutex is poisoned.
    #[must_use]
    pub fn events(&self) -> Vec<PoolEvent> {
        self.log.lock().expect("the pool log locks").clone()
    }

    /// How many times `reclaim` was called for `id`.
    #[must_use]
    pub fn reclaim_calls(&self, id: &str) -> usize {
        self.events()
            .iter()
            .filter(|event| matches!(event, PoolEvent::ReclaimCalled(workload) if workload == id))
            .count()
    }

    /// Whether a VMM opened `id`'s device after `reclaim` was first called for
    /// it (a launch overlapping a reclaim).
    #[must_use]
    pub fn vmm_opened_after_reclaim_started(&self, id: &str) -> bool {
        let events = self.events();
        let Some(first_reclaim) = events.iter().position(
            |event| matches!(event, PoolEvent::ReclaimCalled(workload) if workload == id),
        ) else {
            return false;
        };
        events[first_reclaim..]
            .iter()
            .any(|event| matches!(event, PoolEvent::VmmOpened(workload) if workload == id))
    }

    /// The liveness flag of the current process lifetime.
    #[must_use]
    pub fn process_alive(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.process_alive)
    }

    /// The same pool for the next process lifetime.
    #[must_use]
    pub fn next_process(&self) -> Self {
        Self {
            backing: self.backing.clone(),
            log: Arc::clone(&self.log),
            process_alive: Arc::new(AtomicBool::new(true)),
            report_fails: Arc::clone(&self.report_fails),
            devices: Arc::clone(&self.devices),
        }
    }

    fn process_ended(&self) {
        self.process_alive.store(false, Ordering::SeqCst);
    }
}

/// The volume pool a node lifetime is booted with.
#[derive(Clone)]
pub enum VolumeNode {
    /// No volume fixture: the driver is the plain `SimDriver`.
    None,
    /// A composed pool.
    Pool(VolumePoolFixture),
    /// A node with no volume pool: a launch that declares a volume fails
    /// `PoolAbsent`, and presence is `PoolUnavailable`.
    NoPool,
}

impl VolumeNode {
    fn process_ended(&self) {
        if let Self::Pool(fixture) = self {
            fixture.process_ended();
        }
    }

    /// The same node's pool for the next process lifetime.
    #[must_use]
    pub fn next_process(&self) -> Self {
        match self {
            Self::None => Self::None,
            Self::Pool(fixture) => Self::Pool(fixture.next_process()),
            Self::NoPool => Self::NoPool,
        }
    }

    /// The pool fixture of a composed node.
    ///
    /// # Panics
    ///
    /// When the node has no composed pool.
    #[must_use]
    pub fn pool(&self) -> &VolumePoolFixture {
        match self {
            Self::Pool(fixture) => fixture,
            Self::None | Self::NoPool => panic!("the node has no composed volume pool"),
        }
    }
}

/// The Sim pool behind the port, logging what the oracles judge.
#[derive(Clone)]
pub struct RecordingPool {
    inner: SimVolumeBacking,
    log: Arc<Mutex<Vec<PoolEvent>>>,
    report_fails: Arc<AtomicBool>,
    devices: Arc<Mutex<BTreeMap<std::path::PathBuf, WorkloadId>>>,
}

impl RecordingPool {
    /// The workload whose volume `device` is.
    fn workload_of_device(&self, device: &std::path::Path) -> Option<WorkloadId> {
        self.devices.lock().expect("the device map locks").get(device).cloned()
    }

    fn record(&self, event: PoolEvent) {
        self.log.lock().expect("the pool log locks").push(event);
    }
}

#[async_trait]
impl VolumeFacts for RecordingPool {
    async fn presence(&self, workload: &WorkloadId) -> Result<VolumePresence, VolumeBackingError> {
        if self.report_fails.load(Ordering::SeqCst) {
            return Err(VolumeBackingError::PoolCommand {
                operation: VolumeOperation::Report,
                source: std::io::Error::other("the pool's report failed"),
            });
        }
        self.inner.presence(workload).await
    }
}

#[async_trait]
impl VolumeBacking for RecordingPool {
    async fn ensure(
        &self,
        workload: &WorkloadId,
        size: VolumeSize,
    ) -> Result<std::path::PathBuf, VolumeBackingError> {
        let result = self.inner.ensure(workload, size).await;
        if let Ok(device) = &result {
            self.devices
                .lock()
                .expect("the device map locks")
                .insert(device.clone(), workload.clone());
            self.record(PoolEvent::Ensured(workload.to_string()));
        }
        result
    }

    async fn claim_state(&self, workload: &WorkloadId) -> Result<ClaimState, VolumeBackingError> {
        self.inner.claim_state(workload).await
    }

    async fn reclaim(&self, workload: &WorkloadId) -> Result<(), VolumeBackingError> {
        self.record(PoolEvent::ReclaimCalled(workload.to_string()));
        let result = self.inner.reclaim(workload).await;
        self.record(PoolEvent::ReclaimReturned {
            workload: workload.to_string(),
            ok: result.is_ok(),
        });
        result
    }
}

struct RecordingPoolProbe {
    pool: Arc<RecordingPool>,
}

#[async_trait]
impl VolumePoolProbe for RecordingPoolProbe {
    async fn probe(&self) -> Result<Option<Arc<dyn VolumeBacking>>, VolumeProbeError> {
        Ok(Some(Arc::clone(&self.pool) as Arc<dyn VolumeBacking>))
    }
}

// ---- the production VM driver over a simulated VMM -------------------------

/// One lifetime's simulated machine: the `SimVmm` the production `VmDriver` launches on, the
/// pid of each allocation's VMM, and the scripting the tests use (a held `terminate`, a
/// parked `create`, a VMM crash). Nothing here reimplements a driver step: the volume
/// ensure, the claim wait and the supersession are the production `VmDriver`'s.
pub struct VmMachine {
    vmm: SimVmm,
    beacon: Arc<SimBeaconIo>,
    pids: Mutex<BTreeMap<AllocationId, u32>>,
    /// While set, `Vmm::terminate` waits: the worker cannot end the allocation yet.
    stops_held: AtomicBool,
    /// While armed, the next `Vmm::create` parks before the VMM exists.
    park_next_create: AtomicBool,
    parked: Mutex<Option<Arc<LaunchPark>>>,
    /// The machine's process lifetime: false once the `serve` process ended.
    alive: Arc<AtomicBool>,
}

/// A `create` held before the VMM exists.
pub struct LaunchPark {
    entered: AtomicBool,
    released: AtomicBool,
}

impl LaunchPark {
    /// Whether a launch reached the parked `create`.
    #[must_use]
    pub fn has_entered(&self) -> bool {
        self.entered.load(Ordering::SeqCst)
    }
}

impl VmMachine {
    fn new(clock: Arc<dyn Clock>, alive: Arc<AtomicBool>) -> Arc<Self> {
        let vmm = SimVmm::new(clock);
        Arc::new(Self {
            beacon: Arc::new(SimBeaconIo::new(vmm.clone())),
            vmm,
            pids: Mutex::new(BTreeMap::new()),
            stops_held: AtomicBool::new(false),
            park_next_create: AtomicBool::new(false),
            parked: Mutex::new(None),
            alive,
        })
    }

    /// The worker cannot end allocations until [`Self::hold_stops`] is called with `false`.
    pub fn hold_stops(&self, held: bool) {
        self.stops_held.store(held, Ordering::SeqCst);
    }

    /// The next launch parks in `Vmm::create` (after the volume claim check).
    pub fn park_next_launch(&self) -> Arc<LaunchPark> {
        let park = Arc::new(LaunchPark {
            entered: AtomicBool::new(false),
            released: AtomicBool::new(false),
        });
        *self.parked.lock().expect("the park slot locks") = Some(Arc::clone(&park));
        self.park_next_create.store(true, Ordering::SeqCst);
        park
    }

    /// The VMM of `alloc` dies on its own (a crash).
    ///
    /// # Panics
    ///
    /// When the allocation has no live VMM.
    pub fn crash(&self, alloc: &AllocationId) {
        let pid = *self
            .pids
            .lock()
            .expect("the pid map locks")
            .get(alloc)
            .unwrap_or_else(|| panic!("{alloc} has no VMM"));
        assert!(self.vmm.exit_process(pid, None, Some(9)), "{alloc}'s VMM was live");
        self.beacon.observe_vm_exits();
    }

    fn pid_of(&self, alloc: &AllocationId) -> u32 {
        *self
            .pids
            .lock()
            .expect("the pid map locks")
            .get(alloc)
            .unwrap_or_else(|| panic!("{alloc} has no VMM"))
    }

    /// The next `Vmm::terminate` of `alloc`'s VMM kills it and cannot reap it (the process stays
    /// in the kernel, killed and not waited for): `terminate` answers `KilledNotReaped` after the
    /// reap bound.
    ///
    /// # Panics
    ///
    /// When the allocation has no live VMM.
    pub fn make_unreapable(&self, alloc: &AllocationId) {
        assert!(
            self.vmm.make_process_unreapable(self.pid_of(alloc)),
            "{alloc}'s VMM was live and could be made unreapable"
        );
    }

    /// Whether `alloc`'s VMM was killed and is not yet reaped.
    ///
    /// # Panics
    ///
    /// When the allocation never had a VMM.
    #[must_use]
    pub fn is_unreaped(&self, alloc: &AllocationId) -> bool {
        self.vmm.is_unreaped(self.pid_of(alloc))
    }

    /// The kernel finally reaps `alloc`'s killed VMM: the exit watch fires once.
    ///
    /// # Panics
    ///
    /// When the VMM is neither live nor unreaped.
    pub fn reap_late(&self, alloc: &AllocationId) {
        assert!(
            self.vmm.exit_process(self.pid_of(alloc), None, Some(9)),
            "{alloc}'s VMM was unreaped or live"
        );
        self.beacon.observe_vm_exits();
    }

    /// The `serve` process ended: its VMMs die with it (boot reclamation of the next lifetime
    /// finds none), so a VMM's kernel claim lapses.
    fn end(&self) {
        self.alive.store(false, Ordering::SeqCst);
        for pid in self.vmm.live_pids() {
            let _ = self.vmm.kill(pid);
        }
        self.beacon.observe_vm_exits();
    }
}

/// The `Vmm` the node composes: `SimVmm` underneath, taking the kernel's claim on the
/// workload's volume as Cloud Hypervisor's `O_EXCL` open does and logging what the oracles
/// judge.
struct PoolVmm {
    machine: Arc<VmMachine>,
    pool: Option<Arc<RecordingPool>>,
}

#[async_trait]
impl Vmm for PoolVmm {
    fn kind(&self) -> &'static str {
        self.machine.vmm.kind()
    }

    async fn probe(&self) -> Result<(), VmmProbeError> {
        self.machine.vmm.probe().await
    }

    async fn create(&self, config: &VmConfig, cid: GuestCid) -> VmmResult<VmProcess> {
        if self.machine.park_next_create.swap(false, Ordering::SeqCst) {
            let park = self.machine.parked.lock().expect("the park slot locks").clone();
            if let Some(park) = park {
                park.entered.store(true, Ordering::SeqCst);
                while !park.released.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }
        }
        // A launch with a volume carries the device its workload's pool ensured.
        let volume_workload = match (&config.volume, &self.pool) {
            (Some(volume), Some(pool)) => Some(
                pool.workload_of_device(&volume.device)
                    .expect("a launch's volume device was ensured for a workload"),
            ),
            _ => None,
        };
        if let (Some(workload), Some(pool)) = (&volume_workload, &self.pool) {
            match pool.claim_state(workload).await {
                Ok(ClaimState::Free) => {}
                Ok(ClaimState::Held) => {
                    return Err(VmmError::Create {
                        detail: "the volume's exclusive claim is held (EBUSY)".to_owned(),
                    });
                }
                Err(error) => {
                    return Err(VmmError::Create { detail: format!("no device node: {error}") });
                }
            }
        }
        let process = self.machine.vmm.create(config, cid).await?;
        let pid = process.control.pid;
        self.machine.pids.lock().expect("the pid map locks").insert(config.alloc.clone(), pid);
        if let (Some(workload), Some(pool)) = (&volume_workload, &self.pool) {
            let alive = Arc::clone(&self.machine.alive);
            let vmm = self.machine.vmm.clone();
            pool.inner.hold_claim_while_live(workload, move || {
                alive.load(Ordering::SeqCst) && vmm.is_live(pid)
            });
            pool.record(PoolEvent::VmmOpened(workload.to_string()));
        }
        Ok(process)
    }

    async fn terminate(&self, control: &VmControl, grace: Duration) -> VmmResult<VmTermination> {
        while self.machine.stops_held.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        self.machine.vmm.terminate(control, grace).await
    }
}

/// `Driver` decorator over the production `VmDriver`: records the transport handoff (guest CID
/// and launch token) of each `start`, which is what the guest's READY must carry.
struct RecordingDriver {
    inner: VmDriver,
    launches: Arc<Mutex<BTreeMap<AllocationId, (GuestCid, LaunchToken)>>>,
}

#[async_trait]
impl Driver for RecordingDriver {
    async fn await_end_observed(&self, handle: &AllocationHandle) -> EndObservation {
        self.inner.await_end_observed(handle).await
    }

    fn r#type(&self) -> DriverType {
        self.inner.r#type()
    }

    async fn start(
        &self,
        spec: &AllocationSpec,
        supersession: &dyn LaunchSupersession,
    ) -> Result<AllocationHandle, DriverError> {
        if let Some(transport) = spec.transport.as_ref() {
            self.launches
                .lock()
                .expect("the launch book locks")
                .insert(spec.alloc.clone(), (transport.cid(), transport.launch()));
        }
        self.inner.start(spec, supersession).await
    }

    async fn release_for_exit_emission(&self, handle: &AllocationHandle) {
        self.inner.release_for_exit_emission(handle).await;
    }

    async fn stop(&self, handle: &AllocationHandle) -> Result<(), DriverError> {
        self.inner.stop(handle).await
    }

    async fn status(&self, handle: &AllocationHandle) -> Result<AllocationState, DriverError> {
        self.inner.status(handle).await
    }

    async fn resize(
        &self,
        handle: &AllocationHandle,
        resources: Resources,
    ) -> Result<(), DriverError> {
        self.inner.resize(handle, resources).await
    }

    fn take_exit_receiver(&self) -> Option<tokio::sync::mpsc::Receiver<ExitEvent>> {
        self.inner.take_exit_receiver()
    }

    fn on_alloc_running(&self, spec: &AllocationSpec) {
        self.inner.on_alloc_running(spec);
    }

    fn on_alloc_terminal(&self, alloc_id: &AllocationId) {
        self.inner.on_alloc_terminal(alloc_id);
    }

    fn on_alloc_stable(&self, alloc_id: &AllocationId) {
        self.inner.on_alloc_stable(alloc_id);
    }

    fn live_allocations(&self) -> Option<Vec<AllocationId>> {
        self.inner.live_allocations()
    }

    fn try_begin_reclamation(&self, alloc: &AllocationId) -> bool {
        self.inner.try_begin_reclamation(alloc)
    }

    fn release_supervision(&self, alloc: &AllocationId) {
        self.inner.release_supervision(alloc);
    }
}

/// The artifacts a launch on the simulated VMM stages: the kernel image header and the
/// master rootfs the clone copies.
fn stage_vm_artifacts(root: &std::path::Path) {
    std::fs::create_dir_all(root).expect("the VM artifact directory");
    std::fs::write(root.join("master.img"), b"deterministic-fixture-rootfs-bytes")
        .expect("write the synthetic master rootfs");
    let mut header = vec![0_u8; KERNEL_MAGIC_WINDOW];
    header[..4].copy_from_slice(b"\x7fELF");
    std::fs::write(root.join("vmlinuz"), &header).expect("stage the synthetic kernel image");
}

/// The spec with its kernel and rootfs pointed at the staged artifacts.
fn with_vm_artifacts(spec: SubmitSpecInput, root: &std::path::Path) -> SubmitSpecInput {
    let kernel = root.join("vmlinuz").display().to_string();
    let rootfs = root.join("master.img").display().to_string();
    match spec {
        SubmitSpecInput::Job(mut job) => {
            let DriverInput::Vm(vm) = &mut job.driver;
            vm.kernel = kernel;
            vm.rootfs = rootfs;
            SubmitSpecInput::Job(job)
        }
        SubmitSpecInput::Service(mut service) => {
            let DriverInput::Vm(vm) = &mut service.driver;
            vm.kernel = kernel;
            vm.rootfs = rootfs;
            SubmitSpecInput::Service(service)
        }
        other @ SubmitSpecInput::Schedule(_) => other,
    }
}

/// The guest side of every launch of one lifetime: when the production driver has started a
/// VMM, the guest writes its READY line over the simulated beacon (the conformance driver
/// steps the same exchange by hand). Stops with the `serve` process.
async fn answer_guests(
    machine: Arc<VmMachine>,
    beacon: Arc<SimBeaconIo>,
    beacon_port: VsockPort,
    launches: Arc<Mutex<BTreeMap<AllocationId, (GuestCid, LaunchToken)>>>,
) {
    let mut answered = BTreeSet::new();
    let mut next_port = 49_152_u32;
    while machine.alive.load(Ordering::SeqCst) {
        let book: Vec<_> = launches
            .lock()
            .expect("the launch book locks")
            .iter()
            .map(|(alloc, (cid, token))| (alloc.clone(), *cid, *token))
            .collect();
        for (alloc, cid, token) in book {
            if answered.contains(&alloc) {
                continue;
            }
            let pid = machine.pids.lock().expect("the pid map locks").get(&alloc).copied();
            let Some(pid) = pid.filter(|pid| machine.vmm.is_live(*pid)) else { continue };
            next_port += 1;
            let key = BeaconConnKey { peer_cid: cid, peer_port: VsockPort::new(next_port) };
            let ready = format!("READY pid=1 port={beacon_port} launch={token}");
            if beacon.queue_connection(key, pid, &[ready.as_str()]).is_ok() {
                answered.insert(alloc);
            }
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// The production `VmDriver` over a `SimVmm`, composed as the conformance driver composes it
/// (the volume pool as the node's `VolumeBacking`, or none for a node without a pool).
async fn compose_vm_driver(
    root: &std::path::Path,
    clock: &Arc<dyn Clock>,
    observation: &Arc<dyn ObservationStore>,
    wiring: &GuestNetworkExecWiring,
    pool: Option<Arc<RecordingPool>>,
    alive: Arc<AtomicBool>,
) -> (Arc<dyn Driver>, Arc<VmMachine>, Arc<SimGuestStreamDial>) {
    let machine = VmMachine::new(Arc::clone(clock), alive);
    let beacon = Arc::clone(&machine.beacon);
    let intake = BeaconIntake::bind(
        Arc::clone(&beacon) as Arc<dyn BeaconIo>,
        VsockListenPort::KernelAssigned,
    )
    .await
    .expect("the sim beacon listener binds");
    let beacon_port = intake.bound_port();
    let board = Arc::new(GuestListenerBoard::new());
    let probe_dial = Arc::new(SimGuestStreamDial::new());
    let probe_runner = Arc::new(ProbeRunner::new(
        Arc::new(SimTcpProber::new()),
        Arc::new(SimHttpProber::new()),
        Arc::clone(clock),
        Arc::clone(observation),
        Arc::clone(&probe_dial) as Arc<dyn overdrive_core::guest_transport::dial::GuestStreamDial>,
        Arc::clone(&board) as Arc<dyn overdrive_core::traits::GuestListenerReports>,
    ));
    let vmm = Arc::new(PoolVmm { machine: Arc::clone(&machine), pool: pool.clone() });
    let vm_driver = VmDriver::new(
        vmm as Arc<dyn Vmm>,
        Arc::clone(clock),
        Arc::new(SimCgroupFs::new()),
        Arc::new(SimCgroupAccounting::new()),
        probe_runner,
        wiring.gate(),
        VmHostLayout {
            cgroup_root: root.join("cgroup"),
            run_dir_root: root.join("run"),
            clone_index_dir: root.join("clone-index"),
            clone_staging_dir: root.join("clone-staging"),
            arch: HostArch::X86_64,
            confinement: VmConfinement::confined(
                VmmIdentity { uid: 1000, gid: Gid::new(994), supplementary: vec![] },
                1024,
            ),
        },
        intake,
        board,
        pool.map(|pool| pool as Arc<dyn VolumeBacking>),
        Arc::new(SimVmHostState::new()),
        false,
    );
    let launches = Arc::new(Mutex::new(BTreeMap::new()));
    tokio::spawn(answer_guests(Arc::clone(&machine), beacon, beacon_port, Arc::clone(&launches)));
    (Arc::new(RecordingDriver { inner: vm_driver, launches }), machine, probe_dial)
}
