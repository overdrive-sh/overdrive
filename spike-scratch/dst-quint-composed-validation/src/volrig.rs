use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use overdrive_core::SpiffeId;
use overdrive_core::guest_transport::{
    GUEST_CID_BASE, GuestCid, GuestFlowPorts, GuestTransportAssignment, LaunchToken,
    VsockListenPort,
};
use overdrive_core::id::{AllocationId, NodeId, WorkloadId};
use overdrive_core::testing::volume::volume_size_gib;
use overdrive_core::traits::driver::{
    AllocationSpec, Driver as _, DriverError, DriverPayload, Resources, VmPayload, VolumePayload,
};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::traits::vmm::{
    Result as VmmResult, VmControl, VmProcess, VmTermination, Vmm, VmmError, VmmProbeError,
};
use overdrive_core::traits::volume_backing::{ClaimState, VolumeBacking, VolumePoolProbe, VolumeBackingError};
use overdrive_core::volume::VolumeSize;
use overdrive_core::vm::beacon::{BeaconConnKey, BeaconIo};
use overdrive_core::vm::config::{
    Gid, HostArch, KERNEL_MAGIC_WINDOW, VmConfig, VmConfinement, VmmIdentity, VolumeAttachment,
    VsockPort,
};
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::vm_driver::VmHostLayout;
use overdrive_worker::{BeaconIntake, GuestListenerBoard, VmDriver};
use parking_lot::Mutex;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use tempfile::TempDir;
use tokio::sync::Mutex as LaneMutex;

use overdrive_sim::adapters::beacon_io::SimBeaconIo;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
use overdrive_sim::adapters::vmm::SimVmm;
use overdrive_sim::adapters::volume_backing::{SimVolumeBacking, SimVolumePoolProbe};
use overdrive_sim::adapters::{SimCgroupAccounting, SimCgroupFs};

const HOST: &str = "host-0";
const WORKLOAD: &str = "dev-box";
/// The claim bound and `ensure` deadline of the launch path (ADR-0317, ADR-0318), in seconds.
const BOUND_SECS: u64 = 30;
const GUEST_SOURCE_PORT: u32 = 49_152;
/// Consecutive settle steps without an observable change that count as quiescent. The rig runs
/// on its own current-thread runtime with one blocking thread (see [`isolated`]), so simulated time
/// moves only through `SimClock::tick` and a seed fixes the whole trajectory. A launch's chain of
/// file operations advances by at least one operation per step and shows nothing observable until
/// it reaches the VMM, so the quiet run must outlast the longest chain.
const QUIET_STEPS: usize = 64;
/// The most settle steps before the rig gives up: a node that never goes quiet is a rig defect,
/// reported as a panic naming the bound, not a silent return.
const MAX_STEPS: usize = 4096;

fn workload() -> WorkloadId {
    WorkloadId::new(WORKLOAD).expect("a valid workload id")
}

/// The `Vmm` the node composes in simulation: `SimVmm` underneath, recording the volume each
/// `create` was asked to attach, and playing the kernel's verdict on the claim (Cloud Hypervisor's
/// `O_EXCL` open: refused while the claim is held, taken otherwise).
struct RecordingVmm {
    inner: SimVmm,
    pool: SimVolumeBacking,
    creates: Mutex<Vec<Option<VolumeAttachment>>>,
    refused_while_held: AtomicUsize,
    log: Log,
    cur: Arc<AtomicI64>,
}

#[async_trait]
impl Vmm for RecordingVmm {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }

    async fn probe(&self) -> Result<(), VmmProbeError> {
        self.inner.probe().await
    }

    async fn create(&self, config: &VmConfig, cid: GuestCid) -> VmmResult<VmProcess> {
        self.creates.lock().push(config.volume.clone());
        if config.volume.is_some() {
            match self.pool.claim_state(&workload()).await {
                Ok(ClaimState::Free) => self.pool.hold_claim(&workload()),
                Ok(ClaimState::Held) => {
                    self.refused_while_held.fetch_add(1, Ordering::SeqCst);
                    self.log.lock().push(Ev::Create(self.cur.load(Ordering::SeqCst), false));
                    return Err(VmmError::Create {
                        detail: "the volume's exclusive claim is held (EBUSY)".to_owned(),
                    });
                }
                Err(error) => {
                    return Err(VmmError::Create { detail: format!("no device node: {error}") });
                }
            }
        }
        let r = self.inner.create(config, cid).await;
        self.log.lock().push(Ev::Create(self.cur.load(Ordering::SeqCst), r.is_ok()));
        r
    }

    async fn terminate(&self, control: &VmControl, grace: Duration) -> VmmResult<VmTermination> {
        self.inner.terminate(control, grace).await
    }
}

/// One spawned `VmDriver::start`. It holds its workload's launch lane for the whole start, so the
/// workload's launches run one at a time, as one convergence lane runs them in production
/// (ADR-0102): a launch queued behind another starts only when that one has returned or was ended.
struct Launch {
    index: u32,
    token: LaunchToken,
    start: tokio::task::JoinHandle<Result<(), DriverError>>,
}

/// One node: a `VmDriver` over the recording `Vmm`, a stepped beacon and the volume pool.
struct Rig {
    _tmp: TempDir,
    root: PathBuf,
    vmm: SimVmm,
    recorder: Arc<RecordingVmm>,
    io: Arc<SimBeaconIo>,
    clock: SimClock,
    pool: SimVolumeBacking,
    driver: VmDriver,
    next: u32,
    /// The workload's launch lane: one `start` at a time, in arrival order.
    lane: Arc<LaneMutex<()>>,
    /// Launches the control plane has begun and not ended; a control-plane restart ends them all.
    pending: Vec<Launch>,
    /// Launches whose guest READY has been played.
    readied: BTreeSet<u32>,
    log: Log,
    cur: Arc<AtomicI64>,
}

impl Rig {
    async fn new() -> Result<Self, String> {
        let tmp = TempDir::new().map_err(|e| format!("tempdir: {e}"))?;
        let root = tmp.path().to_path_buf();
        std::fs::write(root.join("master.img"), b"deterministic-fixture-rootfs-bytes")
            .map_err(|e| format!("stage rootfs: {e}"))?;
        let mut header = vec![0_u8; KERNEL_MAGIC_WINDOW];
        header[..4].copy_from_slice(b"\x7fELF");
        std::fs::write(root.join("vmlinuz"), &header).map_err(|e| format!("stage kernel: {e}"))?;
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let cur = Arc::new(AtomicI64::new(0));
        let clock = SimClock::new();
        let vmm = SimVmm::new(Arc::new(clock.clone()));
        let pool = SimVolumeBacking::with_capacity(volume_size_gib(1024));
        let recorder = Arc::new(RecordingVmm {
            inner: vmm.clone(),
            pool: pool.clone(),
            creates: Mutex::new(Vec::new()),
            refused_while_held: AtomicUsize::new(0),
            log: log.clone(),
            cur: cur.clone(),
        });
        let io = Arc::new(SimBeaconIo::stepped(vmm.clone()));
        let driver = Self::build_driver(&root, &recorder, &io, &clock, &pool, &log, &cur, &vmm).await?;
        Ok(Self {
            _tmp: tmp,
            root,
            vmm,
            recorder,
            io,
            clock,
            pool,
            driver,
            next: 0,
            lane: Arc::new(LaneMutex::new(())),
            pending: Vec::new(),
            readied: BTreeSet::new(),
            log,
            cur,
        })
    }

    async fn build_driver(
        root: &std::path::Path,
        recorder: &Arc<RecordingVmm>,
        io: &Arc<SimBeaconIo>,
        clock: &SimClock,
        pool: &SimVolumeBacking,
        log: &Log,
        cur: &Arc<AtomicI64>,
        vmm: &SimVmm,
    ) -> Result<VmDriver, String> {
        // The pinned seam: the pool reaches the driver as a probe result.
        let volumes = SimVolumePoolProbe::composed(pool.clone())
            .probe()
            .await
            .map_err(|e| format!("the sim pool probe composes: {e}"))?
            .map(|inner| {
                Arc::new(RecVol { inner, log: log.clone(), cur: cur.clone(), vmm: vmm.clone() })
                    as Arc<dyn VolumeBacking>
            });
        let intake = BeaconIntake::bind(
            Arc::clone(io) as Arc<dyn BeaconIo>,
            VsockListenPort::KernelAssigned,
        )
        .await
        .map_err(|e| format!("the sim beacon listener binds: {e}"))?;
        let wiring =
            overdrive_core::guest_network::GuestNetworkExecWiring::new(Arc::new(clock.clone()));
        if !wiring.supervisor().open_after_boot() {
            return Err("the EXEC gate did not open".to_owned());
        }
        let board = Arc::new(GuestListenerBoard::new());
        let probe_runner = Arc::new(ProbeRunner::new(
            Arc::new(SimTcpProber::new()),
            Arc::new(SimHttpProber::new()),
            Arc::new(SimClock::new()),
            Arc::new(SimObservationStore::single_peer(
                NodeId::new("node-volume-launch").expect("valid node ID"),
                0,
            )) as Arc<dyn ObservationStore>,
            Arc::new(SimGuestStreamDial::new()),
            Arc::clone(&board) as Arc<dyn overdrive_core::traits::GuestListenerReports>,
        ));
        Ok(VmDriver::new(
            Arc::clone(recorder) as Arc<dyn Vmm>,
            Arc::new(clock.clone()),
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
            volumes,
            std::sync::Arc::new(overdrive_sim::adapters::SimVmHostState::new()),
            false,
        ))
    }

    /// A control-plane restart: every in-flight launch is gone (the process that ran them is), and
    /// the driver is rebuilt over the same node (the same VMM processes, the same pool) and probes
    /// the pool again.
    async fn control_plane_restart(&mut self) -> Result<(), String> {
        for launch in self.pending.drain(..) {
            launch.start.abort();
        }
        self.lane = Arc::new(LaneMutex::new(()));
        self.cur.store(0, Ordering::SeqCst);
        // Let the aborted tasks drop before the successor driver exists.
        self.settle().await;
        self.driver =
            Self::build_driver(&self.root, &self.recorder, &self.io, &self.clock, &self.pool, &self.log, &self.cur, &self.vmm)
                .await?;
        Ok(())
    }

    fn cid(index: u32) -> GuestCid {
        GuestCid::new(GUEST_CID_BASE + 2 + index).expect("an in-range guest CID")
    }

    fn spec(&self, index: u32, token: LaunchToken) -> AllocationSpec {
        AllocationSpec {
            declared_listeners: Vec::new(),
            alloc: AllocationId::new(&format!("vol-alloc-{index}")).expect("valid alloc id"),
            identity: SpiffeId::new("spiffe://overdrive.local/workload/dev-box")
                .expect("valid spiffe id"),
            driver: DriverPayload::Vm(VmPayload {
                volume: Some(VolumePayload { workload: workload(), size: volume_size_gib(40) }),
                command: "/sbin/init".to_owned(),
                args: vec![],
                kernel: self.root.join("vmlinuz"),
                rootfs: self.root.join("master.img"),
                nested_virtualization: false,
            }),
            resources: Resources {
                cpu: CpuQuantity::from_millis(100),
                memory: ByteSize::new(128 * 1024 * 1024),
            },
            probe_descriptors: Vec::new(),
            transport: Some(GuestTransportAssignment::new(
                Ipv4Addr::new(100, 95, 0, 2 + (index % 200) as u8),
                Ipv4Addr::new(100, 95, 0, 1),
                Self::cid(index),
                token,
                GuestFlowPorts::new(VsockPort::new(50_240), VsockPort::new(50_243))
                    .expect("two distinct ports above the reserved range"),
            )),
        }
    }

    /// Spawns `VmDriver::start` of the next allocation, declaring the workload's volume. The task
    /// takes the workload's launch lane first, so it starts only once every earlier launch of the
    /// workload has returned or been ended.
    fn begin(&mut self) -> Launch {
        let index = self.next;
        self.next += 1;
        let token = LaunchToken::from_bytes([0x5a + index as u8; 16]).expect("a non-zero token");
        let spec = self.spec(index, token);
        let driver = self.driver.clone();
        let lane = Arc::clone(&self.lane);
        let alloc = i64::from(index) + 1;
        let cur = Arc::clone(&self.cur);
        let log = Arc::clone(&self.log);
        log.lock().push(Ev::Begin(alloc));
        let start = tokio::spawn(async move {
            let _lane = lane.lock_owned().await;
            cur.store(alloc, Ordering::SeqCst);
            let r = driver.start(&spec, &overdrive_sim::adapters::SimLaunchSupersession::new()).await.map(|_| ());
            log.lock().push(Ev::StartEnd(alloc, r.as_ref().map(|()| ()).map_err(|e| format!("{e:?}"))));
            cur.store(0, Ordering::SeqCst);
            r
        });
        Launch { index, token, start }
    }

    /// Begins a launch and keeps it among the control plane's in-flight launches.
    fn begin_tracked(&mut self) {
        let launch = self.begin();
        self.pending.push(launch);
    }

    /// What the rig can observe of the node: a change in it means the launches are still moving.
    fn fingerprint(&self) -> Vec<usize> {
        let finished = self.pending.iter().filter(|launch| launch.start.is_finished()).count();
        vec![
            self.recorder.creates.lock().len(),
            self.recorder.refused_while_held.load(Ordering::SeqCst),
            self.vmm.live_pids().len(),
            self.vmm.vsock_device_holders().len(),
            usize::from(self.io.parked()),
            self.pool.volumes_created(),
            usize::from(self.pool.ensure_parked(&workload())),
            self.pending.len(),
            finished,
            self.readied.len(),
        ]
    }

    /// Runs the launches to quiescence without real time. A step yields so every runnable task
    /// reaches its next wait, then drains the rig runtime's single blocking thread (the launch's
    /// `tokio::fs` calls run there, in order): the drain returns only after every earlier blocking
    /// job completed, so a step ends in a state the schedule alone determines. The node is quiet
    /// when the observable state held still for `QUIET_STEPS` consecutive steps; no wall-clock
    /// time is read.
    ///
    /// # Panics
    ///
    /// When the observable state is still changing after `MAX_STEPS` steps.
    async fn settle(&self) {
        let mut last = self.fingerprint();
        let mut quiet = 0;
        for _ in 0..MAX_STEPS {
            tokio::task::yield_now().await;
            drop(tokio::task::spawn_blocking(|| ()).await);
            let now = self.fingerprint();
            if now == last {
                quiet += 1;
                if quiet >= QUIET_STEPS {
                    return;
                }
            } else {
                quiet = 0;
                last = now;
            }
        }
        panic!("the volume launch rig did not go quiet within {MAX_STEPS} settle steps: {last:?}");
    }

    /// The VMM process holding `cid`'s vsock device, once the launch reached `Vmm::create`.
    fn holder(&self, index: u32) -> Option<u32> {
        self.vmm.vsock_device_holders().get(&Self::cid(index)).copied()
    }

    /// Plays the guest's READY for a launch whose VMM exists, so its start completes.
    async fn play_ready(&self, index: u32, token: LaunchToken, pid: u32) -> Option<u32> {
        let cid = Self::cid(index);
        let key =
            BeaconConnKey { peer_cid: cid, peer_port: VsockPort::new(GUEST_SOURCE_PORT + index) };
        let ready = format!("READY pid=1 port=1234 launch={token}");
        self.io.queue_connection(key, pid, &[ready.as_str()]).ok()?;
        self.settle().await;
        self.io.release_accept();
        self.settle().await;
        if !self.io.release_read(key) {
            return None;
        }
        self.settle().await;
        Some(pid)
    }

    /// Settles, then plays READY if the launch's VMM opened its device. `None` if no VMM appears.
    async fn complete_ready(&mut self, launch: &Launch) -> Option<u32> {
        self.settle().await;
        let pid = self.holder(launch.index)?;
        self.readied.insert(launch.index);
        self.play_ready(launch.index, launch.token, pid).await
    }

    /// Plays READY for every in-flight launch whose VMM has appeared since: a launch that waited
    /// behind its lane or the claim reaches its VMM later, and the guest answers it then.
    async fn ready_attached_launches(&mut self) {
        let attached: Vec<(u32, LaunchToken, u32)> = self
            .pending
            .iter()
            .filter(|launch| !self.readied.contains(&launch.index))
            .filter_map(|launch| Some((launch.index, launch.token, self.holder(launch.index)?)))
            .collect();
        for (index, token, pid) in attached {
            self.readied.insert(index);
            self.play_ready(index, token, pid).await;
        }
    }

    /// Advances simulated time by `secs` in one-second steps, letting the launches run to their
    /// next wait after each.
    async fn pass(&self, secs: u64) {
        for _ in 0..secs {
            self.clock.tick(Duration::from_secs(1));
            self.settle().await;
        }
    }

    fn attachments(&self) -> Vec<Option<VolumeAttachment>> {
        self.recorder.creates.lock().clone()
    }

    fn live(&self) -> usize {
        self.vmm.live_pids().len()
    }
}


// ======================================================================================================
// V-6 probe additions: event log, recording volume decorator, mapper (events -> spec actions), planners,
// Quint rendering and verdicts.
// ======================================================================================================

use crate::{Step as QStep, Trace};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub enum Ev {
    Begin(i64),
    EnsureBegin(i64),
    EnsureEnd(i64, bool),
    /// alloc, "Held"|"Free"|"NotFound"|"Err", a live VMM exists at the read
    Claim(i64, String, bool),
    Create(i64, bool),
    StartEnd(i64, Result<(), String>),
}
pub type Log = Arc<Mutex<Vec<Ev>>>;

/// Records the port calls of a launch; the recorder is a decorator at the `VolumeBacking` port.
struct RecVol {
    inner: Arc<dyn VolumeBacking>,
    log: Log,
    cur: Arc<AtomicI64>,
    vmm: SimVmm,
}

#[async_trait]
impl VolumeBacking for RecVol {
    async fn ensure(&self, w: &WorkloadId, size: VolumeSize) -> Result<PathBuf, VolumeBackingError> {
        let a = self.cur.load(Ordering::SeqCst);
        self.log.lock().push(Ev::EnsureBegin(a));
        let r = self.inner.ensure(w, size).await;
        self.log.lock().push(Ev::EnsureEnd(a, r.is_ok()));
        r
    }
    async fn claim_state(&self, w: &WorkloadId) -> Result<ClaimState, VolumeBackingError> {
        let a = self.cur.load(Ordering::SeqCst);
        let r = self.inner.claim_state(w).await;
        let s = match &r {
            Ok(ClaimState::Held) => "Held",
            Ok(ClaimState::Free) => "Free",
            Err(VolumeBackingError::NotFound { .. }) => "NotFound",
            Err(_) => "Err",
        };
        self.log.lock().push(Ev::Claim(a, s.to_owned(), !self.vmm.live_pids().is_empty()));
        r
    }
}

const NA_BASE: usize = 6;
const AS_UNMINTED: i32 = 0;
const AS_PENDING: i32 = 1;
const AS_RUNNING: i32 = 2;
const AS_FAILED: i32 = 3;
const AS_TERMINATED: i32 = 4;

#[derive(Default)]
pub struct Mapper {
    cursor: usize,
    pub st: BTreeMap<i64, i32>,
    /// alloc -> (held reads, any read with a live VMM, any read with no live VMM)
    held: BTreeMap<i64, (u32, bool, bool)>,
    pub faults: usize,
    pub unmapped: Vec<String>,
    pub launched: usize,
    /// The guest's READY is played as soon as a VMM exists, also while time passes (no boot-deadline expiry inside a Pass).
    pub ready_in_pass: bool,
    /// WlStart emitted while an allocation was PENDING or RUNNING (spec guard `not(nonTerminal)` violated by the planner).
    pub wl_over_nonterminal: usize,
}

impl Mapper {
    fn act(v: &mut Vec<String>, s: String) {
        v.push(s);
    }

    /// Consume log events since the last call, returning the spec actions they correspond to.
    pub fn consume(&mut self, log: &Log) -> Vec<String> {
        let events: Vec<Ev> = log.lock()[self.cursor..].to_vec();
        self.cursor += events.len();
        let mut out = Vec::new();
        for ev in events {
            match ev {
                Ev::Begin(a) => {
                    if self.st.values().any(|v| *v == AS_PENDING || *v == AS_RUNNING) {
                        self.wl_over_nonterminal += 1;
                    }
                    self.st.insert(a, AS_PENDING);
                    self.held.remove(&a);
                    self.launched += 1;
                    Self::act(&mut out, format!("WlStart({a})"));
                }
                Ev::EnsureBegin(_) => {}
                Ev::EnsureEnd(a, true) => {
                    Self::act(&mut out, format!("LaunchEnsureCreate({a})"));
                    Self::act(&mut out, format!("LaunchEnsureActivate({a})"));
                }
                Ev::EnsureEnd(a, false) => {
                    self.faults += 1;
                    Self::act(&mut out, format!("LaunchCmdFail({a})"));
                }
                Ev::Claim(a, state, live) => match state.as_str() {
                    "Held" => {
                        let e = self.held.entry(a).or_insert((0, false, false));
                        e.0 += 1;
                        if live { e.1 = true } else { e.2 = true }
                    }
                    "Free" => {
                        let (reads, alive_seen, _dead) = self.held.remove(&a).unwrap_or((0, false, false));
                        // A dead holder's claim drains before any poll is enabled (canPoll: slow or not deadHolder).
                        let polls = if alive_seen { reads.min(2) } else { 0 };
                        for _ in 0..polls {
                            Self::act(&mut out, format!("LaunchPoll({a})"));
                        }
                        Self::act(&mut out, format!("LaunchCheck({a})"));
                    }
                    other => self.unmapped.push(format!("claim_state read for alloc {a} returned {other}")),
                },
                Ev::Create(a, true) => Self::act(&mut out, format!("VmmSpawn({a})")),
                Ev::Create(a, false) => Self::act(&mut out, format!("VmmSpawnFail({a})")),
                Ev::StartEnd(a, Ok(())) => {
                    self.st.insert(a, AS_RUNNING);
                    Self::act(&mut out, format!("GuestReady({a})"));
                }
                Ev::StartEnd(a, Err(e)) => {
                    self.st.insert(a, AS_FAILED);
                    if e.contains("Held") {
                        let (_reads, alive_seen, dead_seen) = self.held.remove(&a).unwrap_or((0, false, false));
                        if dead_seen && !alive_seen {
                            self.faults += 1;
                            Self::act(&mut out, "DeviceSlow".to_owned());
                        }
                        Self::act(&mut out, format!("LaunchPoll({a})"));
                        Self::act(&mut out, format!("LaunchPoll({a})"));
                        Self::act(&mut out, format!("LaunchHeldFail({a})"));
                    } else if !out.last().is_some_and(|l| l.starts_with("LaunchCmdFail")) {
                        // an Err with no mapped effect before it
                        self.unmapped.push(format!("start of alloc {a} ended Err({e}) with no mapped cause"));
                    }
                }
            }
        }
        out
    }

    fn cp_crash(&mut self) {
        for v in self.st.values_mut() {
            if *v == AS_PENDING {
                *v = AS_TERMINATED;
            }
        }
        self.held.clear();
        self.faults += 1;
    }
    fn node_reboot(&mut self) {
        for v in self.st.values_mut() {
            if *v == AS_PENDING {
                *v = AS_TERMINATED;
            } else if *v == AS_RUNNING {
                *v = AS_FAILED;
            }
        }
        self.held.clear();
        self.faults += 1;
    }
}

#[derive(Debug, Clone, Copy)]
pub enum PStep {
    Launch,
    Kill,
    Drain,
    Pass(u8),
    Reboot,
    Restart,
    CrashMidEnsure,
    CommandFailure,
}

pub fn existing_schedule(seed: u64, salt: u64) -> Vec<PStep> {
    let mut rng = StdRng::seed_from_u64(seed ^ salt);
    let len = rng.gen_range(4..=12);
    (0..len)
        .map(|_| match rng.gen_range(0..16_u8) {
            0..=3 => PStep::Launch,
            4..=5 => PStep::Kill,
            6..=7 => PStep::Drain,
            8..=10 => PStep::Pass(rng.gen_range(1..=40)),
            11 => PStep::Reboot,
            12 => PStep::Restart,
            13 | 14 => PStep::CrashMidEnsure,
            _ => PStep::CommandFailure,
        })
        .collect()
}

fn expect_for(active: bool, claimed: bool, st: &BTreeMap<i64, i32>) -> String {
    let mut m = String::from("AL.mapBy(i => 0)");
    for (a, v) in st {
        if *v != AS_UNMINTED {
            m.push_str(&format!(".set({a}, {v})"));
        }
    }
    format!("st.active == {active} and (st.claim != 0) == {claimed} and st.as == {m} and Safety")
}

async fn project(rig: &Rig) -> (bool, bool) {
    // `VolumeBacking::claim_state` on the arbiter: Ok(Held)/Ok(Free)/Err(NotFound) (the conformance driver's mapping).
    match rig.pool.claim_state(&workload()).await {
        Ok(ClaimState::Held) => (true, true),
        Ok(ClaimState::Free) => (true, false),
        Err(_) => (false, false),
    }
}

fn alloc_of_pid(rig: &Rig, pid: u32) -> Option<i64> {
    let holders = rig.vmm.vsock_device_holders();
    (0..rig.next).find(|i| holders.get(&Rig::cid(*i)).copied() == Some(pid)).map(|i| i64::from(i) + 1)
}

/// Runs one planner step against the rig, returning the spec actions it produced.
async fn do_step(rig: &mut Rig, m: &mut Mapper, step: PStep) -> Result<(Vec<String>, String), String> {
    let mut pre: Vec<String> = Vec::new();
    let mut post: Vec<String> = Vec::new();
    let label;
    match step {
        PStep::Launch => {
            label = "Launch".to_owned();
            rig.begin_tracked();
            rig.settle().await;
        }
        PStep::Kill => {
            label = "Kill".to_owned();
            if let Some(pid) = rig.vmm.live_pids().first().copied() {
                let a = alloc_of_pid(rig, pid);
                rig.vmm.exit_process(pid, Some(9), None);
                if let Some(a) = a {
                    if m.st.get(&a) == Some(&AS_RUNNING) {
                        m.st.insert(a, AS_FAILED);
                    }
                    m.faults += 1;
                    pre.push(format!("VmmSigkill({a})"));
                } else {
                    m.unmapped.push(format!("killed pid {pid} has no alloc"));
                }
            }
        }
        PStep::Drain => {
            label = "Drain".to_owned();
            if rig.vmm.live_pids().is_empty() {
                let held = matches!(rig.pool.claim_state(&workload()).await, Ok(ClaimState::Held));
                rig.pool.drain(&workload());
                if held {
                    pre.push("Drain".to_owned());
                }
            }
        }
        PStep::Pass(s) => {
            label = format!("Pass({s})");
            if m.ready_in_pass {
                for _ in 0..s {
                    rig.pass(1).await;
                    rig.ready_attached_launches().await;
                }
            } else {
                rig.pass(u64::from(s)).await;
            }
        }
        PStep::Reboot => {
            label = "Reboot".to_owned();
            for pid in rig.vmm.live_pids() {
                rig.vmm.exit_process(pid, Some(9), None);
            }
            rig.pool.node_reboot();
            rig.control_plane_restart().await?;
            m.node_reboot();
            post.push("NodeReboot".to_owned());
        }
        PStep::Restart => {
            label = "Restart".to_owned();
            rig.control_plane_restart().await?;
            m.cp_crash();
            post.push("CpCrash".to_owned());
        }
        PStep::CrashMidEnsure => {
            label = "CrashMidEnsure".to_owned();
            rig.pool.pause_ensure_after_create(&workload());
            rig.begin_tracked();
            rig.settle().await;
            let parked = rig.pool.ensure_parked(&workload());
            // events so far: Begin (+ EnsureBegin with no end)
            let mut acts = m.consume(&rig.log);
            if parked {
                let a = i64::from(rig.next);
                acts.push(format!("LaunchEnsureCreate({a})"));
            }
            pre.extend(acts);
            rig.control_plane_restart().await?;
            rig.pool.resume_ensure(&workload());
            m.cp_crash();
            post.push("CpCrash".to_owned());
        }
        PStep::CommandFailure => {
            label = "CommandFailure".to_owned();
            rig.pool.fail_next_command();
            rig.begin_tracked();
            rig.settle().await;
        }
    }
    rig.settle().await;
    rig.ready_attached_launches().await;
    let mut acts = pre;
    acts.extend(m.consume(&rig.log));
    acts.extend(post);
    Ok((acts, label))
}

fn finish_trace(seed: u64, scenario: &str, steps: Vec<QStep>, m: &Mapper) -> Trace {
    Trace { seed, scenario: scenario.to_owned(), steps, na: m.launched.max(1), fb: m.faults }
}

pub struct Recorded {
    pub trace: Trace,
    pub unmapped: Vec<String>,
    pub wl_over_nonterminal: usize,
}

async fn record_state(rig: &Rig, m: &Mapper) -> String {
    let (active, claimed) = project(rig).await;
    expect_for(active, claimed, &m.st)
}

/// The existing schedule (volume-single-writer / volume-data-survives-restart), mapped.
pub async fn record_existing(seed: u64, salt: u64, name: &str) -> Result<Recorded, String> {
    let steps = existing_schedule(seed, salt);
    let name = name.to_owned();
    isolated(move || async move {
        let mut rig = Rig::new().await?;
        let mut m = Mapper::default();
        let mut out = Vec::new();
        for s in steps {
            let (acts, label) = do_step(&mut rig, &mut m, s).await?;
            let expect = record_state(&rig, &m).await;
            out.push(QStep { label, actions: acts, expect });
        }
        for l in rig.pending.drain(..) {
            l.start.abort();
        }
        let unmapped = m.unmapped.clone();
        Ok(Recorded { trace: finish_trace(seed, &name, out, &m), unmapped, wl_over_nonterminal: m.wl_over_nonterminal })
    })
    .await?
}

/// The guard-respecting planner: only steps whose spec guard holds in the observed state.
pub async fn record_guarded(seed: u64, name: &str, rdy: bool) -> Result<Recorded, String> {
    let name = name.to_owned();
    isolated(move || async move {
        let mut rng = StdRng::seed_from_u64(seed ^ 0x9e37);
        let len = rng.gen_range(5..=14);
        let mut rig = Rig::new().await?;
        let mut m = Mapper::default();
        m.ready_in_pass = rdy;
        let mut out = Vec::new();
        let mut launched = 0;
        for _ in 0..len {
            let inflight = rig.pending.iter().any(|l| !l.start.is_finished());
            let live = !rig.vmm.live_pids().is_empty();
            let held = matches!(rig.pool.claim_state(&workload()).await, Ok(ClaimState::Held));
            let can_launch = !inflight && !live && launched < 5;
            let mut cands: Vec<(PStep, u32)> = vec![
                (PStep::Pass(rng.gen_range(1..=40)), 3),
                (PStep::Reboot, 1),
                (PStep::Restart, 1),
            ];
            if can_launch {
                cands.push((PStep::Launch, 5));
                cands.push((PStep::CrashMidEnsure, 2));
                cands.push((PStep::CommandFailure, 1));
            }
            if live {
                cands.push((PStep::Kill, 3));
            }
            if !live && held {
                cands.push((PStep::Drain, 3));
            }
            let total: u32 = cands.iter().map(|c| c.1).sum();
            let mut pick = rng.gen_range(0..total);
            let mut chosen = cands[0].0;
            for (s, w) in &cands {
                if pick < *w {
                    chosen = *s;
                    break;
                }
                pick -= w;
            }
            if matches!(chosen, PStep::Launch | PStep::CrashMidEnsure | PStep::CommandFailure) {
                launched += 1;
            }
            let (acts, label) = do_step(&mut rig, &mut m, chosen).await?;
            let expect = record_state(&rig, &m).await;
            out.push(QStep { label, actions: acts, expect });
        }
        for l in rig.pending.drain(..) {
            l.start.abort();
        }
        let unmapped = m.unmapped.clone();
        Ok(Recorded { trace: finish_trace(seed, &name, out, &m), unmapped, wl_over_nonterminal: m.wl_over_nonterminal })
    })
    .await?
}

/// `volume-no-drain-failure-charges-budget`: the scripted flow of the existing evaluator, mapped.
pub async fn record_no_drain(seed: u64) -> Result<Recorded, String> {
    let delay = StdRng::seed_from_u64(seed ^ 0x0003).gen_range(0..BOUND_SECS);
    isolated(move || async move {
        let mut rig = Rig::new().await?;
        let mut m = Mapper::default();
        let mut out = Vec::new();
        // first launch to READY
        let first = rig.begin();
        let pid = rig.complete_ready(&first).await.ok_or("first launch must reach its VMM")?;
        rig.pending.push(first);
        rig.settle().await;
        let acts = m.consume(&rig.log);
        let e = record_state(&rig, &m).await;
        out.push(QStep { label: "first launch to READY".into(), actions: acts, expect: e });
        // kill
        let a1 = alloc_of_pid(&rig, pid).ok_or("pid has no alloc")?;
        rig.vmm.exit_process(pid, Some(9), None);
        m.st.insert(a1, AS_FAILED);
        m.faults += 1;
        let e = record_state(&rig, &m).await;
        out.push(QStep { label: "kill".into(), actions: vec![format!("VmmSigkill({a1})")], expect: e });
        // successor begins, time passes inside the bound
        let second = rig.begin();
        rig.pending.push(second);
        rig.pass(delay).await;
        rig.settle().await;
        let acts = m.consume(&rig.log);
        let e = record_state(&rig, &m).await;
        out.push(QStep { label: format!("successor + pass({delay})"), actions: acts, expect: e });
        // drain, then it attaches
        rig.pool.drain(&workload());
        rig.pass(2).await;
        rig.settle().await;
        let pending_second = rig.pending.pop().unwrap();
        let _ = rig.complete_ready(&pending_second).await;
        rig.pending.push(pending_second);
        rig.settle().await;
        let mut acts = vec!["Drain".to_owned()];
        acts.extend(m.consume(&rig.log));
        let e = record_state(&rig, &m).await;
        out.push(QStep { label: "drain + pass(2) + READY".into(), actions: acts, expect: e });
        for l in rig.pending.drain(..) {
            l.start.abort();
        }
        let unmapped = m.unmapped.clone();
        Ok(Recorded { trace: finish_trace(seed, "volume-no-drain-failure-charges-budget", out, &m), unmapped, wl_over_nonterminal: m.wl_over_nonterminal })
    })
    .await?
}

pub const VOL_SPEC_REL: &str = "../../../../specs/quint/node-local-volume/node_volume";

pub fn vol_import(na: usize, fb: usize) -> String {
    format!(
        "import node_volume(OFF = Set(), REC = true, OPS = Set(\"stop\", \"restart\", \"shutdown\", \"storeAbsent\", \"poolFull\"), NA = {na}, FB = {fb}, LIMIT = 6, DVMAX = 2).* from \"{VOL_SPEC_REL}\""
    )
}
pub const VOL_PRELUDE: &str = "init.then(Declare)";

async fn isolated<T, F, Fut>(make: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = T>,
{
    let (send, receive) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("volume-launch-rig".to_owned())
        .spawn(move || {
            let outcome = tokio::runtime::Builder::new_current_thread()
                .max_blocking_threads(1)
                .enable_all()
                .build()
                .map(|runtime| runtime.block_on(make()))
                .map_err(|error| format!("the rig runtime builds: {error}"));
            drop(send.send(outcome));
        })
        .map_err(|error| format!("the rig thread spawns: {error}"))?;
    receive.await.map_err(|_| "the rig thread ended without a result".to_owned())?
}
