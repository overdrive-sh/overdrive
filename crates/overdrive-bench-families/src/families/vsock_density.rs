//! Family `vsock-density` (OQ-5): the wall time of 64 VM Jobs on one node, each completing its
//! own TCP and UDP round trip through its own vsock attachment with a remote peer.
//!
//! One replicate boots one in-process `serve` over the production host adapters (the real
//! dataplane, VMM and beacon), starts one remote peer in its own network namespace, deploys 64
//! VM Jobs through the operator driving port (`deploy`), and stamps two instants on the host's
//! `CLOCK_MONOTONIC_RAW`: the return of the last deploy call, and the observation row that
//! shows the last allocation `Terminated` (its guest application finished both round trips).
//! The metric is the interval between them. The count of distinct attachments is not a metric:
//! the peer's log must show exactly 64 distinct tags served over both TCP and UDP, otherwise
//! the replicate is a recorded failure, never a zero-filled value. The 3-VM correctness case
//! of the same flow is the conformance test `vsock_density`; this family measures only the
//! 64-VM point that left the test lane.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use futures::StreamExt;
use overdrive_bench::{HostClock, HostInstant, Replicate, ReplicateFailure};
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

use super::vm_support::{Fixture, NodeBase, UmaskGuard, fail, image, wait_until};

/// Attachments (VM Jobs) per replicate: the 64-VM density point.
const ATTACHMENTS: usize = 64;
const VM_MEMORY: &str = "128MiB";
const VM_CPU: &str = "500m";
const METRIC: &str = "last_deploy_to_last_round_trip_ns";
/// The per-replicate bound: every Job must reach a terminal row within it.
const REPLICATE_BOUND: Duration = Duration::from_secs(600);
/// The peer's index among the namespaced peers one process runs (its network names derive from it).
const PEER_INDEX: u8 = 6;

#[overdrive_bench(
    family = "vsock-density",
    substrate = native,
    arms = ["attachments"],
    replicates = 12,
    profile(name = "attachments-64", preparation = "64 VM Jobs are deployed on one node, each completing a TCP and a UDP round trip through its own vsock attachment with a remote peer"),
    metric(name = "last_deploy_to_last_round_trip_ns", unit = ns, table = "density"),
    smoke(guest = "cgroup-default", profile = "nested"),
)]
fn vsock_density_attachments(rep: &mut Replicate) -> Result<(), ReplicateFailure> {
    let _umask = UmaskGuard::set(0o022);
    require_forwarder_module().map_err(|error| fail(&error.to_string()))?;
    let fixture = image()?;
    rep.note("attachments", &ATTACHMENTS.to_string());
    rep.note("vm_resources", &format!("cpu={VM_CPU} memory={VM_MEMORY}"));
    let version =
        rep.exec(&fixture.kit.cloud_hypervisor_bin.display().to_string(), &["--version"])?;
    rep.note("cloud_hypervisor_version", version.lines().next().unwrap_or_default().trim());
    let kernel = rep.exec("uname", &["-r"])?;
    rep.note("host_kernel", kernel.trim());

    let peer = RemotePeer::start("vsock-density-bench", PEER_INDEX)
        .map_err(|error| fail(&format!("the remote peer could not start: {error}")))?;
    let node = Node::prepare(fixture, &peer)?;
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

/// The first terminal observation of each workload.
#[derive(Default)]
struct Terminals(Mutex<BTreeMap<String, (AllocState, HostInstant)>>);

impl Terminals {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, (AllocState, HostInstant)>> {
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

/// Deploys the Jobs while a watcher stamps their terminal rows; the watcher stops cooperatively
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
                    let at = HostClock.now();
                    match event {
                        Some(SubscriptionEvent::Row(ObservationRow::AllocStatus(row)))
                            if matches!(row.state, AllocState::Terminated | AllocState::Failed) =>
                        {
                            watching
                                .lock()
                                .entry(row.workload_id.to_string())
                                .or_insert((row.state, at));
                        }
                        Some(SubscriptionEvent::Lagged { .. }) => {
                            watching.lock().insert(String::new(), (AllocState::Failed, at));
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
    let mut last_deployed_at = None;
    for (id, spec) in &node.specs {
        deploy(DeployArgs { spec: spec.clone(), config_path: config_path.clone() })
            .await
            .map_err(|error| fail(&format!("deploying {id} failed: {error}")))?;
        last_deployed_at = Some(HostClock.now());
    }
    let last_deployed_at = last_deployed_at.ok_or_else(|| fail("no workload was deployed"))?;

    wait_until(REPLICATE_BOUND, || terminals.lock().len() >= ATTACHMENTS).await;
    let observed = terminals.lock().clone();
    if observed.contains_key("") {
        return Err(fail("the observation subscription lagged: terminal rows may be missing"));
    }
    let mut last_round_trip_at: Option<HostInstant> = None;
    for (id, _) in &node.specs {
        match observed.get(id) {
            Some((AllocState::Terminated, at)) => {
                let later =
                    last_round_trip_at.is_none_or(|held| at.duration_since(held) > Duration::ZERO);
                if later {
                    last_round_trip_at = Some(*at);
                }
            }
            Some((state, _)) => {
                return Err(fail(&format!("{id} ended {state:?}, not Terminated")));
            }
            None => {
                return Err(fail(&format!(
                    "{id} reached no terminal row within {REPLICATE_BOUND:?}"
                )));
            }
        }
    }
    let last_round_trip_at =
        last_round_trip_at.ok_or_else(|| fail("no workload reached a terminal row"))?;

    let log = peer.snapshot();
    let served_tcp: BTreeSet<_> = log.requests.iter().map(|request| request.tag.clone()).collect();
    let served_udp: BTreeSet<_> =
        log.datagrams.iter().map(|datagram| datagram.tag.clone()).collect();
    let distinct = served_tcp.intersection(&served_udp).count();
    if distinct != ATTACHMENTS {
        return Err(fail(&format!(
            "the peer served {distinct} distinct attachments over both TCP and UDP, not {ATTACHMENTS}"
        )));
    }

    #[allow(clippy::cast_precision_loss, reason = "a wall time in ns is far below 2^52")]
    Ok(last_round_trip_at.duration_since(last_deployed_at).as_nanos() as f64)
}
