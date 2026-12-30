//! Family `vsock-density`: the wall time of 64 VM Jobs on one node, each completing its own TCP
//! and UDP round trip through its own vsock attachment with a remote peer.
//!
//! One replicate boots one in-process `serve` over the production host adapters (the real
//! dataplane, VMM and beacon), starts one remote peer in its own network namespace, deploys 64
//! VM Jobs through the operator driving port (`deploy`), and stamps two instants on the host's
//! `CLOCK_MONOTONIC_RAW`: the start of the first deploy call, and the remote peer's observation
//! of the last round trip (the first instant at which the peer's log holds every one of the 64
//! tags over both TCP and UDP, polled every millisecond). The metric is the interval between
//! them, so the window covers the whole cohort: VMs boot while the sequential deploy loop is
//! still running. A non-positive interval is a recorded failure, never a zero sample. The peer's
//! log must hold exactly the tags `density-00` to `density-63`, as a set, over both TCP and UDP,
//! and every Job must end `Terminated` within the replicate bound; otherwise the replicate is a
//! recorded failure. The 3-VM correctness case of the same flow is the conformance test
//! `vsock_density`; this family measures only the 64-VM point that left the test lane.
//!
//! Cold start: the guest image and the guest kernel are built once per process and read
//! through before every replicate, so each replicate (the first included) runs with a
//! warm page cache. The deploys are sequential; the booting VMs run concurrently.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use futures::StreamExt;
use overdrive_bench::{HostClock, Replicate, ReplicateFailure};
use overdrive_cli::commands::deploy::{DeployArgs, deploy};
use overdrive_cli::commands::serve::{ServeHandle, run_with_adapters};
use overdrive_control_plane::{NodeAdapters, VmCapability};
use overdrive_core::traits::observation_store::{
    AllocState, ObservationRow, ObservationStore, SubscriptionEvent,
};
use overdrive_host::RealCgroupFs;
use overdrive_sim::adapters::SimKek;
use overdrive_testing::forwarder_module::require_forwarder_module;
use overdrive_testing::guest_app::{GUEST_PEER_GUEST_PATH, RemotePeer, subcommand};
use overdrive_testing_macros::overdrive_bench;

use super::vm_support::{Fixture, NodeBase, UmaskGuard, fail, image, wait_until, warm_page_cache};

/// Attachments (VM Jobs) per replicate: the 64-VM density point.
const ATTACHMENTS: usize = 64;
const VM_MEMORY: &str = "128MiB";
const VM_CPU: &str = "500m";
const METRIC: &str = "first_deploy_to_last_round_trip_ns";
/// The per-replicate bound: the whole deploy loop, the peer's last observation and every
/// Job's terminal row must complete within it, counted from the first deploy.
const REPLICATE_BOUND: Duration = Duration::from_secs(600);
/// How often the peer's log is read while waiting for the last round trip.
const PEER_POLL: Duration = Duration::from_millis(1);
/// The peer's index among the namespaced peers one process runs (its network names derive from it).
const PEER_INDEX: u8 = 6;

#[overdrive_bench(
    family = "vsock-density",
    substrate = native,
    arms = ["attachments"],
    replicates = 12,
    profile(name = "attachments-64", preparation = "64 VM Jobs are deployed on one node, each completing a TCP and a UDP round trip through its own vsock attachment with a remote peer"),
    metric(name = "first_deploy_to_last_round_trip_ns", unit = ns, table = "density"),
    smoke(guest = "cgroup-default", profile = "nested-cohort"),
)]
fn vsock_density_attachments(rep: &mut Replicate) -> Result<(), ReplicateFailure> {
    let _umask = UmaskGuard::set(0o022);
    require_forwarder_module().map_err(|error| fail(&error.to_string()))?;
    let fixture = image()?;
    rep.note("attachments", &ATTACHMENTS.to_string());
    rep.note("vm_resources", &format!("cpu={VM_CPU} memory={VM_MEMORY}"));
    rep.note("cache_state", "warm: guest image and guest kernel read through before the run");
    rep.note(
        "concurrency",
        "64 sequential deploy calls; booting VMs and their round trips run concurrently",
    );
    let version =
        rep.exec(&fixture.kit.cloud_hypervisor_bin.display().to_string(), &["--version"])?;
    rep.note("cloud_hypervisor_version", version.lines().next().unwrap_or_default().trim());
    let kernel = rep.exec("uname", &["-r"])?;
    rep.note("host_kernel", kernel.trim());

    let peer = RemotePeer::start("vsock-density-bench", PEER_INDEX)
        .map_err(|error| fail(&format!("the remote peer could not start: {error}")))?;
    let node = Node::prepare(fixture, &peer)?;
    // Last before the run: the image and kernel are warm when the clock starts.
    warm_page_cache(fixture)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| fail(&format!("the benchmark runtime could not start: {error}")))?;
    let Driven { measured, teardown } = runtime.block_on(drive(&node, &peer));
    let nanoseconds = match (measured, teardown) {
        (Ok(nanoseconds), Ok(())) => nanoseconds,
        (Err(failure), Ok(())) | (Ok(_), Err(failure)) => return Err(failure),
        (Err(failure), Err(teardown)) => return Err(fail(&format!("{failure}; {teardown}"))),
    };
    rep.record(METRIC, nanoseconds)
}

fn tag(index: usize) -> String {
    format!("density-{index:02}")
}

fn workload_id(index: usize) -> String {
    format!("nbp-vd-{index:02}")
}

/// The node's directories and the 64 Job specs of one replicate, written before the runtime
/// starts so no blocking file call runs inside an async context.
struct Node {
    base: NodeBase,
    specs: Vec<(String, PathBuf)>,
}

impl Node {
    fn prepare(fixture: &Fixture, peer: &RemotePeer) -> Result<Self, ReplicateFailure> {
        let base = NodeBase::prepare("nbp-vsock-density-")?;
        let (tcp, udp) = (peer.tcp_addr().to_string(), peer.udp_addr().to_string());
        let mut specs = Vec::with_capacity(ATTACHMENTS);
        for index in 0..ATTACHMENTS {
            let id = workload_id(index);
            let path = base.directory.path().join(format!("{id}.toml"));
            let body = job_toml(&id, fixture, &[subcommand::ROUND_TRIP, &tcp, &udp, &tag(index)]);
            std::fs::write(&path, body)
                .map_err(|error| fail(&format!("writing {}: {error}", path.display())))?;
            specs.push((id, path));
        }
        Ok(Self { base, specs })
    }
}

fn job_toml(id: &str, fixture: &Fixture, args: &[&str]) -> String {
    let args = args.iter().map(|arg| format!("\"{arg}\"")).collect::<Vec<_>>().join(", ");
    format!(
        "[job]\nid = \"{id}\"\n\n[vm]\ncommand = \"{GUEST_PEER_GUEST_PATH}\"\nargs = [{args}]\n\
         kernel = \"{}\"\nrootfs = \"{}\"\n\n[resources]\ncpu = \"{VM_CPU}\"\nmemory = \"{VM_MEMORY}\"\n",
        fixture.kit.kernel_path.display(),
        fixture.image.rootfs.display(),
    )
}

/// The first terminal state observed for each workload.
#[derive(Default)]
struct Terminals(Mutex<BTreeMap<String, AllocState>>);

impl Terminals {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, AllocState>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What one replicate's serve produced and how its shutdown went; both are reported, so a failed
/// shutdown never discards what was measured and a failed measurement never hides a failed
/// shutdown.
struct Driven {
    measured: Result<f64, ReplicateFailure>,
    teardown: Result<(), ReplicateFailure>,
}

async fn drive(node: &Node, peer: &RemotePeer) -> Driven {
    let observation: Arc<OnceLock<Arc<dyn ObservationStore>>> = Arc::new(OnceLock::new());
    let server = match boot(node, &observation).await {
        Ok(server) => server,
        Err(failure) => return Driven { measured: Err(failure), teardown: Ok(()) },
    };
    let measured = measure(node, peer, &observation).await;
    let teardown =
        server.shutdown().await.map_err(|error| fail(&format!("serve did not shut down: {error}")));
    Driven { measured, teardown }
}

/// Boots `serve` over the production host adapters, as `overdrive serve` composes them; only the
/// key-encryption key is hermetic and the VM driver is required.
async fn boot(
    node: &Node,
    observation: &Arc<OnceLock<Arc<dyn ObservationStore>>>,
) -> Result<ServeHandle, ReplicateFailure> {
    let shared = Arc::clone(observation);
    #[allow(
        clippy::result_large_err,
        reason = "the composition callback's error type is fixed by `run_with_adapters`"
    )]
    run_with_adapters(
        node.base.serve_args(),
        Arc::new(RealCgroupFs::new()),
        move |config, filesystem| {
            let mut adapters =
                NodeAdapters::host(config, filesystem, Arc::new(SimKek::for_boot()), 1_048_576)?;
            adapters.vm.capability = VmCapability::Required;
            shared.get_or_init(|| Arc::clone(&adapters.boot.observation));
            Ok(adapters)
        },
    )
    .await
    .map_err(|error| fail(&format!("serve did not boot: {error}")))
}

/// Deploys the Jobs while a watcher records their terminal rows; the watcher stops cooperatively
/// (dropping its stop sender ends its loop) and is joined.
async fn measure(
    node: &Node,
    peer: &RemotePeer,
    observation: &OnceLock<Arc<dyn ObservationStore>>,
) -> Result<f64, ReplicateFailure> {
    let store =
        observation.get().cloned().ok_or_else(|| fail("serve built no observation store"))?;
    let mut subscription = store
        .subscribe_all_events()
        .await
        .map_err(|error| fail(&format!("the observation subscription failed: {error}")))?;
    let terminals = Arc::new(Terminals::default());
    let watching = Arc::clone(&terminals);
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let watcher = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = &mut stopped => return,
                event = subscription.next() => {
                    match event {
                        Some(SubscriptionEvent::Row(ObservationRow::AllocStatus(row)))
                            if matches!(row.state, AllocState::Terminated | AllocState::Failed) =>
                        {
                            watching
                                .lock()
                                .entry(row.workload_id.to_string())
                                .or_insert(row.state);
                        }
                        Some(SubscriptionEvent::Lagged { .. }) => {
                            watching.lock().insert(String::new(), AllocState::Failed);
                        }
                        Some(SubscriptionEvent::Row(_)) => {}
                        None => return,
                    }
                }
            }
        }
    });

    let outcome = run_cohort(node, peer, &terminals).await;
    drop(stop);
    let joined = watcher
        .await
        .map_err(|error| fail(&format!("the observation watcher did not finish: {error}")));
    match (outcome, joined) {
        (Ok(nanoseconds), Ok(())) => Ok(nanoseconds),
        (Err(failure), Ok(())) | (Ok(_), Err(failure)) => Err(failure),
        (Err(failure), Err(watcher)) => Err(fail(&format!("{failure}; {watcher}"))),
    }
}

async fn run_cohort(
    node: &Node,
    peer: &RemotePeer,
    terminals: &Terminals,
) -> Result<f64, ReplicateFailure> {
    let config_path = node.base.config_path();
    let deadline = tokio::time::Instant::now() + REPLICATE_BOUND;
    let first_deploy_at = HostClock.now();
    // One bound covers the whole deploy loop: no `deploy` call can hang a replicate.
    tokio::time::timeout_at(deadline, async {
        for (id, spec) in &node.specs {
            deploy(DeployArgs { spec: spec.clone(), config_path: config_path.clone() })
                .await
                .map_err(|error| fail(&format!("deploying {id} failed: {error}")))?;
        }
        Ok::<(), ReplicateFailure>(())
    })
    .await
    .map_err(|_| fail(&format!("the deploy loop did not finish within {REPLICATE_BOUND:?}")))??;

    // The peer's observation of the last round trip: the first instant its log holds the full
    // tag set over both TCP and UDP.
    let expected: BTreeSet<String> = (0..ATTACHMENTS).map(tag).collect();
    let last_round_trip_at = loop {
        if served_tags(peer).iter().all(|served| served.is_superset(&expected)) {
            break HostClock.now();
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(fail(&format!(
                "the peer did not observe every round trip within {REPLICATE_BOUND:?}"
            )));
        }
        tokio::time::sleep(PEER_POLL).await;
    };

    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    wait_until(remaining, || terminals.lock().len() >= ATTACHMENTS).await;
    let observed = terminals.lock().clone();
    if observed.contains_key("") {
        return Err(fail("the observation subscription lagged: terminal rows may be missing"));
    }
    for index in 0..ATTACHMENTS {
        let id = workload_id(index);
        match observed.get(&id) {
            Some(AllocState::Terminated) => {}
            Some(state) => return Err(fail(&format!("{id} ended {state:?}, not Terminated"))),
            None => {
                return Err(fail(&format!(
                    "{id} reached no terminal row within {REPLICATE_BOUND:?}"
                )));
            }
        }
    }

    // The attachments are exactly the 64 tags, as a set, over both transports.
    for (transport, served) in ["TCP", "UDP"].into_iter().zip(served_tags(peer)) {
        if served != expected {
            return Err(fail(&format!(
                "the peer served {} distinct {transport} tags that differ from the expected \
                 {ATTACHMENTS} (`{}` to `{}`)",
                served.len(),
                tag(0),
                tag(ATTACHMENTS - 1)
            )));
        }
    }

    let interval = last_round_trip_at.duration_since(first_deploy_at);
    if interval.is_zero() {
        return Err(fail("the first-deploy-to-last-round-trip interval is not positive"));
    }
    #[allow(clippy::cast_precision_loss, reason = "a wall time in ns is far below 2^52")]
    Ok(interval.as_nanos() as f64)
}

/// The tags the peer has served so far: `[TCP, UDP]`.
fn served_tags(peer: &RemotePeer) -> [BTreeSet<String>; 2] {
    let log = peer.snapshot();
    [
        log.requests.iter().map(|request| request.tag.clone()).collect(),
        log.datagrams.iter().map(|datagram| datagram.tag.clone()).collect(),
    ]
}
