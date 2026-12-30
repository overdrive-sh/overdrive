//! V-10 probe: for every live VM allocation of the REAL `VmDriver` over the REAL Cloud Hypervisor,
//! while the VMM process is alive, do (a) the three host surfaces `plan_reclamation` reads exist
//! and (b) the supervision claim `live_allocations()` reports hold?
//!
//! The sampler replays the production hydration order of `VmReclamation::hydrate_actual`
//! (`VmHostState::observe()` FIRST, then `Driver::live_allocations()`; vm_reclamation.rs:288-309)
//! in a tight loop on its own thread, with the row phase read BEFORE both (desired is hydrated
//! before actual), and evaluates the D14 planner predicate (ADR-0440 / feature-delta § 3.4d):
//!   row Active (Running) AND no host surface names the alloc AND `reclamation_authorised` (claim free).
//! An independent oracle (/proc, not the driver) says whether the VMM is alive at both reads.
#![allow(clippy::too_many_lines, clippy::cast_possible_wrap, clippy::cast_precision_loss)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use overdrive_core::SpiffeId;
use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use overdrive_core::guest_network::GuestNetworkExecWiring;
use overdrive_core::guest_transport::{
    GUEST_CID_BASE, GUEST_FLOW_CONTROL_PORT, GUEST_FLOW_STREAM_PORT, GUEST_NODE_GATEWAY, GuestCid,
    GuestFlowPorts, GuestTransportAssignment, LaunchToken, NodeVsockPortConfig,
};
use overdrive_core::id::{AllocationId, NodeId};
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, Driver, DriverPayload, Resources, VmPayload,
};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::traits::vm_host_state::VmHostState;
use overdrive_core::traits::vmm::Vmm;
use overdrive_core::vm::config::{
    Gid, HostArch, OVERDRIVE_VMM_UID, VmConfinement, VmmIdentity, clone_index_dir,
    clone_staging_dir,
};
use overdrive_host::{
    CloudHypervisorVmm, RealCgroupAccounting, RealCgroupFs, RealVmHostState, SystemClock,
    VsockBeaconIo,
};
use overdrive_sim::adapters::SimLaunchSupersession;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::vm_driver::VmHostLayout;
use overdrive_worker::{BeaconIntake, CgroupManager, GuestListenerBoard, VmDriver};

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const VM_RUN_ROOT: &str = "/run/overdrive/vm";
const CONFINED_GID: u32 = 4_200;
const CONFINED_RLIMIT_NOFILE: u64 = 256;
const STAGING_MODE: u32 = 0o710;

// Row phases the sampler reads (the probe stands in for the action shim's row writes).
const P_NONE: u8 = 0; // before start() is called (no row)
const P_STARTING: u8 = 1; // start() in flight: row Pending
const P_RUNNING: u8 = 2; // start() returned Ok: row Running (conservatively from the return)
const P_STOPPING: u8 = 3; // Driver::stop in flight: row still Running
const P_STOP_RETURNED: u8 = 4; // stop returned, terminal write not yet landed: row still Running
const P_TERMINAL: u8 = 5; // terminal row written; claim not yet released
const P_RELEASED: u8 = 6; // terminal row written and claim released
const P_LOST: u8 = 7; // control: claim released, terminal row NEVER written (row stays Running)

fn phase_name(p: u8) -> &'static str {
    match p {
        P_NONE => "none",
        P_STARTING => "starting(Pending)",
        P_RUNNING => "running",
        P_STOPPING => "stopping(Running)",
        P_STOP_RETURNED => "stop-returned(Running)",
        P_TERMINAL => "terminal-written",
        P_RELEASED => "released",
        P_LOST => "lost(Running,claim-free)",
        _ => "?",
    }
}
const fn row_running(p: u8) -> bool {
    matches!(p, P_RUNNING | P_STOPPING | P_STOP_RETURNED | P_LOST)
}

// ------------------------------------------------------------------ oracle: VMM liveness

fn proc_state(pid: i32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = stat.rsplit_once(')')?.1;
    after.trim_start().chars().next()
}
fn pid_alive(pid: i32) -> bool {
    matches!(proc_state(pid), Some(c) if c != 'Z' && c != 'X')
}
/// Find the VMM of `alloc` by scanning /proc cmdlines (independent of the driver).
fn scan_vmm_pid(alloc: &str) -> Option<i32> {
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else {
            continue;
        };
        let Ok(cmd) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
        let cmd = String::from_utf8_lossy(&cmd);
        if cmd.contains("cloud-hypervisor") && cmd.contains(alloc) {
            return Some(pid);
        }
    }
    None
}

// ------------------------------------------------------------------ sampler

struct Tracked {
    alloc: AllocationId,
    phase: Arc<AtomicU8>,
    pid: Arc<AtomicI32>, // 0 = not yet found
}

type StateKey = (u8, bool, bool, bool, bool, bool, bool, bool);

#[derive(Default, Clone, Debug)]
struct PerAlloc {
    samples: u64,
    /// (phase, claim, scope, run_dir, clone_link, clone_file, alive@observe, alive@claim)
    ///   -> (count, first sample idx, first t_us)
    hist: BTreeMap<StateKey, (u64, u64, u128)>,
    d14_predicate: u64,   // row Running & no surface & claim free (ignores the VMM)
    d14_while_alive: u64, // ... AND VMM alive at either read   (THE STRICT FALSIFIER)
    loose_while_alive: u64, // row Running & alive & (claim free OR any surface absent)
    claim_free_while_alive: u64, // any phase: alive & claim free
    surface_absent_while_alive_running: u64, // row Running & alive & some surface absent
    surfaces_without_claim: u64, // any phase: any surface present & claim free
    alive_without_all_surfaces_after_start: u64,
}

struct Report {
    per: BTreeMap<String, PerAlloc>,
    samples: u64,
    elapsed: Duration,
    max_gap: Duration,
}

struct Sampler {
    stop: Arc<AtomicBool>,
    tracked: Arc<Mutex<Vec<Tracked>>>,
    join: Option<std::thread::JoinHandle<Report>>,
}

impl Sampler {
    fn spawn(driver: VmDriver, host: Arc<RealVmHostState>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let tracked: Arc<Mutex<Vec<Tracked>>> = Arc::new(Mutex::new(Vec::new()));
        let (s2, t2) = (Arc::clone(&stop), Arc::clone(&tracked));
        let join = std::thread::spawn(move || {
            let rt =
                tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
            let mut per: BTreeMap<String, PerAlloc> = BTreeMap::new();
            let start = Instant::now();
            let mut last = start;
            let mut max_gap = Duration::ZERO;
            let mut samples = 0u64;
            while !s2.load(Ordering::Acquire) {
                // snapshot the tracked list; read phases FIRST (desired hydrates before actual)
                let snap: Vec<(AllocationId, u8, Arc<AtomicI32>)> = t2
                    .lock()
                    .expect("lock")
                    .iter()
                    .map(|t| (t.alloc.clone(), t.phase.load(Ordering::SeqCst), Arc::clone(&t.pid)))
                    .collect();
                if snap.is_empty() {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let alive_at = |alloc: &AllocationId, pid: &AtomicI32| -> bool {
                    let mut p = pid.load(Ordering::SeqCst);
                    if p == 0 {
                        if let Some(found) = scan_vmm_pid(alloc.as_str()) {
                            pid.store(found, Ordering::SeqCst);
                            p = found;
                        }
                    }
                    p != 0 && pid_alive(p)
                };
                // production order: observe() then live_allocations()
                let obs = rt.block_on(host.observe()).expect("observe");
                let alive1: Vec<bool> = snap.iter().map(|(a, _, pid)| alive_at(a, pid)).collect();
                let claims = driver.live_allocations().unwrap_or_default();
                let alive2: Vec<bool> = snap.iter().map(|(a, _, pid)| alive_at(a, pid)).collect();
                let now = Instant::now();
                max_gap = max_gap.max(now - last);
                last = now;
                samples += 1;
                for (i, (alloc, phase, _pid)) in snap.iter().enumerate() {
                    let scope = obs.scopes.contains_key(alloc);
                    let run_dir = obs.run_dirs.contains(alloc);
                    let clone_link = obs.clones.contains_key(alloc);
                    let clone_file = obs.clones.get(alloc).is_some_and(|p| Path::new(p).exists());
                    let claim = claims.contains(alloc);
                    let (a1, a2) = (alive1[i], alive2[i]);
                    let alive = a1 || a2;
                    let any_surface = scope || run_dir || clone_link;
                    let all_surfaces = scope && run_dir && clone_link;
                    let e = per.entry(alloc.as_str().to_owned()).or_default();
                    e.samples += 1;
                    let key: StateKey = (*phase, claim, scope, run_dir, clone_link, clone_file, a1, a2);
                    let idx = e.samples;
                    let t_us = start.elapsed().as_micros();
                    e.hist.entry(key).and_modify(|v| v.0 += 1).or_insert((1, idx, t_us));
                    if row_running(*phase) && !any_surface && !claim {
                        e.d14_predicate += 1;
                        if alive {
                            e.d14_while_alive += 1;
                        }
                    }
                    if row_running(*phase) && alive && (!claim || !all_surfaces) {
                        e.loose_while_alive += 1;
                        if !all_surfaces {
                            e.surface_absent_while_alive_running += 1;
                        }
                    }
                    if alive && !claim {
                        e.claim_free_while_alive += 1;
                    }
                    if any_surface && !claim {
                        e.surfaces_without_claim += 1;
                    }
                    if *phase == P_RUNNING && alive && !all_surfaces {
                        e.alive_without_all_surfaces_after_start += 1;
                    }
                }
            }
            Report { per, samples, elapsed: start.elapsed(), max_gap }
        });
        Self { stop, tracked, join: Some(join) }
    }

    fn track(&self, alloc: &AllocationId) -> (Arc<AtomicU8>, Arc<AtomicI32>) {
        let phase = Arc::new(AtomicU8::new(P_NONE));
        let pid = Arc::new(AtomicI32::new(0));
        self.tracked.lock().expect("lock").push(Tracked {
            alloc: alloc.clone(),
            phase: Arc::clone(&phase),
            pid: Arc::clone(&pid),
        });
        (phase, pid)
    }

    fn finish(mut self) -> Report {
        self.stop.store(true, Ordering::Release);
        self.join.take().expect("join").join().expect("sampler thread")
    }
}

/// Prints the report; returns true iff NO falsifying instant was sampled.
fn print_report(scenario: &str, r: &Report) -> bool {
    println!(
        "\n=== SCENARIO {scenario}: samples={} elapsed={:.2}s rate={:.0}/s max_gap={:?}",
        r.samples,
        r.elapsed.as_secs_f64(),
        r.samples as f64 / r.elapsed.as_secs_f64(),
        r.max_gap
    );
    let mut ok = true;
    for (alloc, p) in &r.per {
        println!("  alloc {alloc}: samples={}", p.samples);
        println!(
            "    d14_predicate(row Running & no surface & claim free)={}  d14_while_VMM_alive={}  loose_while_alive(row Running & alive & (claim free | surface absent))={}",
            p.d14_predicate, p.d14_while_alive, p.loose_while_alive
        );
        println!(
            "    claim_free_while_alive(any phase)={}  surface_absent_while_alive(row Running)={}  surfaces_present_while_claim_free(any phase)={}  alive_without_all_surfaces(after start returned)={}",
            p.claim_free_while_alive,
            p.surface_absent_while_alive_running,
            p.surfaces_without_claim,
            p.alive_without_all_surfaces_after_start
        );
        println!("    distinct states, in order of first appearance:");
        let mut rows: Vec<_> = p.hist.iter().collect();
        rows.sort_by_key(|(_, v)| v.1);
        for (k, v) in rows {
            println!(
                "      {:<26} claim={} scope={} run_dir={} clone_link={} clone_file={} | vmm_alive@observe={} vmm_alive@claim_read={} -> n={} first#{} t={}us",
                phase_name(k.0),
                u8::from(k.1),
                u8::from(k.2),
                u8::from(k.3),
                u8::from(k.4),
                u8::from(k.5),
                u8::from(k.6),
                u8::from(k.7),
                v.0,
                v.1,
                v.2
            );
        }
        if p.d14_while_alive != 0 || p.loose_while_alive != 0 || p.claim_free_while_alive != 0 {
            ok = false;
        }
    }
    ok
}

// ------------------------------------------------------------------ driver construction

struct Node {
    driver: VmDriver,
    host: Arc<RealVmHostState>,
    kernel: PathBuf,
    rootfs: PathBuf,
    _data: tempfile::TempDir,
    _wiring: GuestNetworkExecWiring,
}

fn staging_root() -> PathBuf {
    if let Some(run_id) = std::env::var_os("OVERDRIVE_METAL_RUN_ID") {
        let p = PathBuf::from("/srv/vm/metal").join(run_id.to_string_lossy().as_ref());
        if p.is_dir() {
            return p;
        }
    }
    PathBuf::from("/srv/vm/overdrive-testing")
}

fn probe_runner(board: &Arc<GuestListenerBoard>) -> Arc<ProbeRunner> {
    Arc::new(ProbeRunner::new(
        Arc::new(SimTcpProber::new()),
        Arc::new(SimHttpProber::new()),
        Arc::new(SystemClock),
        Arc::new(SimObservationStore::single_peer(NodeId::new("lost-exec-probe").expect("node id")))
            as Arc<dyn ObservationStore>,
        Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
        Arc::clone(board) as Arc<dyn overdrive_core::traits::GuestListenerReports>,
    ))
}

async fn build_node() -> Node {
    let root = PathBuf::from(CGROUP_ROOT);
    // control-plane slice + enrol this process (what compose does), then the workloads slice.
    let parent = root.join("overdrive.slice");
    std::fs::create_dir_all(&parent).expect("overdrive.slice");
    std::fs::write(parent.join("cgroup.subtree_control"), "+cpu +memory +io +pids\n")
        .expect("subtree_control");
    let cp = root.join("overdrive.slice/control-plane.slice");
    std::fs::create_dir_all(&cp).expect("control-plane.slice");
    std::fs::write(cp.join("cgroup.procs"), format!("{}\n", std::process::id())).expect("enrol");
    CgroupManager::new(root.clone(), Arc::new(RealCgroupFs::new()))
        .create_workloads_slice_with_controllers()
        .await
        .expect("workloads slice");

    let data = tempfile::Builder::new()
        .prefix("lost-exec-")
        .tempdir_in(staging_root())
        .expect("data dir");
    let staging = clone_staging_dir(data.path());
    let parent_dir = staging.parent().expect("parent").to_path_buf();
    std::fs::create_dir_all(&staging).expect("staging");
    // the data dir itself (a 0700 tempdir) must also be traversable by the confined gid
    for path in [data.path(), parent_dir.as_path(), staging.as_path()] {
        std::os::unix::fs::chown(path, Some(0), Some(CONFINED_GID)).expect("chown");
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(STAGING_MODE))
            .expect("chmod");
    }
    let kvm_gid = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/dev/kvm").expect("/dev/kvm").gid()
    };
    let layout = VmHostLayout {
        cgroup_root: root,
        run_dir_root: PathBuf::from(VM_RUN_ROOT),
        clone_index_dir: clone_index_dir(data.path()),
        clone_staging_dir: staging,
        arch: HostArch::X86_64,
        confinement: VmConfinement::confined(
            VmmIdentity {
                uid: OVERDRIVE_VMM_UID,
                gid: Gid::new(CONFINED_GID),
                supplementary: vec![Gid::new(kvm_gid)],
            },
            CONFINED_RLIMIT_NOFILE,
        ),
    };
    let vmm: Arc<dyn Vmm> = Arc::new(CloudHypervisorVmm::new());
    vmm.probe().await.expect("hypervisor probe");
    let wiring = GuestNetworkExecWiring::new(Arc::new(SystemClock));
    assert!(wiring.supervisor().open_after_boot());
    let board = Arc::new(GuestListenerBoard::new());
    let beacon =
        BeaconIntake::bind(Arc::new(VsockBeaconIo::new()), NodeVsockPortConfig::default().beacon())
            .await
            .expect("beacon intake");
    let host = Arc::new(RealVmHostState::new(
        PathBuf::from(CGROUP_ROOT),
        PathBuf::from(VM_RUN_ROOT),
        clone_index_dir(data.path()),
    ));
    let driver = VmDriver::new(
        vmm,
        Arc::new(SystemClock),
        Arc::new(RealCgroupFs::new()),
        Arc::new(RealCgroupAccounting::new()),
        probe_runner(&board),
        wiring.gate(),
        layout,
        beacon,
        board,
        None,
        Arc::clone(&host) as Arc<dyn VmHostState>,
        false,
    );
    Node {
        driver,
        host,
        kernel: PathBuf::from(
            std::env::var("OVERDRIVE_METAL_KERNEL").expect("OVERDRIVE_METAL_KERNEL"),
        ),
        rootfs: PathBuf::from(
            std::env::var("OVERDRIVE_METAL_ROOTFS").expect("OVERDRIVE_METAL_ROOTFS"),
        ),
        _data: data,
        _wiring: wiring,
    }
}

fn spec(node: &Node, alloc: &AllocationId, slot: u32) -> AllocationSpec {
    let ports =
        GuestFlowPorts::new(GUEST_FLOW_STREAM_PORT, GUEST_FLOW_CONTROL_PORT).expect("ports");
    AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: alloc.clone(),
        identity: SpiffeId::new("spiffe://overdrive.local/workload/lost-exec").expect("spiffe"),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/sbin/true".to_owned(),
            args: Vec::new(),
            kernel: node.kernel.clone(),
            rootfs: node.rootfs.clone(),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(500),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        transport: Some(GuestTransportAssignment::new(
            format!("100.95.0.{}", 2 + slot).parse().expect("addr"),
            GUEST_NODE_GATEWAY,
            GuestCid::new(GUEST_CID_BASE + slot).expect("cid"),
            LaunchToken::from_bytes([0x5a + u8::try_from(slot).expect("slot"); 16]).expect("token"),
            ports,
        )),
    }
}

// ------------------------------------------------------------------ shim-emulating helpers

struct Vm {
    alloc: AllocationId,
    phase: Arc<AtomicU8>,
    pid: Arc<AtomicI32>,
    handle: Option<AllocationHandle>,
}

impl Vm {
    fn new(sampler: &Sampler, name: &str) -> Self {
        let alloc = AllocationId::new(name).expect("alloc id");
        let (phase, pid) = sampler.track(&alloc);
        Self { alloc, phase, pid, handle: None }
    }
    /// `start`: row Pending while in flight, Running on return (the shim writes Running after).
    async fn start(&mut self, node: &Node, slot: u32) {
        self.phase.store(P_STARTING, Ordering::SeqCst);
        let handle = tokio::time::timeout(
            Duration::from_secs(120),
            node.driver.start(&spec(node, &self.alloc, slot), &SimLaunchSupersession::new()),
        )
        .await
        .expect("start within bound")
        .expect("READY admits the VM");
        if let Some(p) = handle.pid {
            self.pid.store(p as i32, Ordering::SeqCst);
        }
        self.phase.store(P_RUNNING, Ordering::SeqCst);
        self.handle = Some(handle);
    }
    /// shim StopAllocation: stop -> terminal row write -> release_supervision.
    async fn stop_and_release(&self, node: &Node) {
        let handle = self.handle.clone().expect("handle");
        self.phase.store(P_STOPPING, Ordering::SeqCst);
        let r = node.driver.stop(&handle).await;
        println!("  [{}] stop() -> {:?}", self.alloc, r.map_err(|e| e.to_string()));
        self.phase.store(P_STOP_RETURNED, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(15)).await; // the terminal write's own latency
        self.phase.store(P_TERMINAL, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(5)).await;
        node.driver.release_supervision(&self.alloc);
        self.phase.store(P_RELEASED, Ordering::SeqCst);
    }
}

fn kill_pid(pid: i32, sig: i32) {
    // SAFETY: plain kill(2) on a pid this probe learned from the driver's handle.
    let rc = unsafe { libc::kill(pid, sig) };
    assert_eq!(rc, 0, "kill({pid},{sig}) failed");
}

// ------------------------------------------------------------------ scenarios

type Verdicts = Vec<(String, bool)>;

/// S1: start -> steady state -> stop -> terminal row -> release.
async fn s1_steady_and_stop(node: &Node, out: &mut Verdicts) {
    let sampler = Sampler::spawn(node.driver.clone(), Arc::clone(&node.host));
    let mut vm = Vm::new(&sampler, "spk-s1-a");
    tokio::time::sleep(Duration::from_millis(200)).await;
    vm.start(node, 0).await;
    println!("  [s1] started pid={:?}", vm.handle.as_ref().and_then(|h| h.pid));
    tokio::time::sleep(Duration::from_secs(2)).await; // steady state
    // Kernel-fact check for "a live VMM always has its scope": the VMM is enrolled in the scope and
    // the kernel refuses to remove a populated cgroup (rmdir -> EBUSY) on this host's 7.0 kernel.
    {
        let pid = vm.handle.as_ref().and_then(|h| h.pid).expect("pid");
        let scope = Path::new(CGROUP_ROOT)
            .join("overdrive.slice/workloads.slice")
            .join(format!("{}.scope", vm.alloc.as_str()));
        let proc_cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
        let procs = std::fs::read_to_string(scope.join("cgroup.procs")).unwrap_or_default();
        let events = std::fs::read_to_string(scope.join("cgroup.events")).unwrap_or_default();
        println!("  [s1] /proc/{pid}/cgroup = {}", proc_cgroup.trim());
        println!("  [s1] scope cgroup.procs = {:?}", procs.split_whitespace().collect::<Vec<_>>());
        println!("  [s1] scope cgroup.events = {:?}", events.replace('\n', " "));
        let rm = std::fs::remove_dir(&scope);
        println!("  [s1] rmdir(populated scope) with VMM alive -> {:?}", rm.as_ref().map_err(|e| (e.kind(), e.raw_os_error())));
        assert!(rm.is_err(), "the kernel must refuse to remove a populated cgroup");
        let mut cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        cmdline.truncate(400);
        println!("  [s1] vmm cmdline[..400] = {}", String::from_utf8_lossy(&cmdline).replace('\0', " "));
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    vm.stop_and_release(node).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    out.push((
        "S1 start -> steady -> stop".into(),
        print_report("S1 start -> steady(4s) -> stop -> terminal -> release", &sampler.finish()),
    ));
}

/// S2: the guest exits by itself right after the shim's release_for_exit_emission (EXEC of an absent
/// binary): the natural-exit path; the exit observer then writes the terminal row and releases.
async fn s2_natural_exit(node: &Node, out: &mut Verdicts) {
    let sampler = Sampler::spawn(node.driver.clone(), Arc::clone(&node.host));
    let mut vm = Vm::new(&sampler, "spk-s2-a");
    let mut exits = node.driver.take_exit_receiver().expect("exit receiver");
    tokio::time::sleep(Duration::from_millis(200)).await;
    vm.start(node, 0).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let handle = vm.handle.clone().expect("handle");
    node.driver.release_for_exit_emission(&handle).await; // what the shim does after the Running write
    let ev = tokio::time::timeout(Duration::from_secs(30), exits.recv()).await;
    println!("  [s2] exit event within 30s: {:?}", ev.as_ref().map(|e| e.as_ref().map(|e| format!("{:?}", e.kind))));
    if ev.is_ok() {
        // exit observer: write the terminal row, then release (exit_observer.rs:321)
        vm.phase.store(P_TERMINAL, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(20)).await;
        node.driver.release_supervision(&vm.alloc);
        vm.phase.store(P_RELEASED, Ordering::SeqCst);
    } else {
        vm.stop_and_release(node).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    out.push((
        "S2 natural exit".into(),
        print_report("S2 natural exit (guest exits after EXEC release)", &sampler.finish()),
    ));
}

/// S3: SIGSTOP the VMM then stop: the longest stop (graceful path times out, escalates to SIGKILL).
async fn s3_stalled_vmm_stop(node: &Node, out: &mut Verdicts) {
    let sampler = Sampler::spawn(node.driver.clone(), Arc::clone(&node.host));
    let mut vm = Vm::new(&sampler, "spk-s3-a");
    tokio::time::sleep(Duration::from_millis(200)).await;
    vm.start(node, 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let pid = vm.handle.as_ref().and_then(|h| h.pid).expect("pid") as i32;
    kill_pid(pid, libc::SIGSTOP);
    let t = Instant::now();
    vm.stop_and_release(node).await;
    println!("  [s3] stop of a SIGSTOPped VMM took {:?}", t.elapsed());
    tokio::time::sleep(Duration::from_millis(500)).await;
    out.push((
        "S3 stalled VMM stop".into(),
        print_report("S3 SIGSTOPped VMM -> stop", &sampler.finish()),
    ));
}

/// S4: the VMM is killed while the row is Running (gate closed so the watcher blocks), then the shim's
/// StopAllocation runs on it.
async fn s4_crash_then_stop(node: &Node, out: &mut Verdicts) {
    let sampler = Sampler::spawn(node.driver.clone(), Arc::clone(&node.host));
    let mut vm = Vm::new(&sampler, "spk-s4-a");
    tokio::time::sleep(Duration::from_millis(200)).await;
    vm.start(node, 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let pid = vm.handle.as_ref().and_then(|h| h.pid).expect("pid") as i32;
    kill_pid(pid, libc::SIGKILL);
    tokio::time::sleep(Duration::from_secs(1)).await; // dead VMM, Live claim, surfaces present, watcher at gate
    vm.stop_and_release(node).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    out.push((
        "S4 crash then stop".into(),
        print_report("S4 SIGKILL VMM (row Running) -> stop -> release", &sampler.finish()),
    ));
}

/// S5: restart shapes. (a) successor with a NEW id started while the predecessor is stopping;
/// (c) double concurrent stop; (b) same-id re-start after release.
async fn s5_restart(node: &Node, out: &mut Verdicts) {
    let sampler = Sampler::spawn(node.driver.clone(), Arc::clone(&node.host));
    let mut a = Vm::new(&sampler, "spk-s5-a");
    let mut b = Vm::new(&sampler, "spk-s5-b");
    tokio::time::sleep(Duration::from_millis(200)).await;
    a.start(node, 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    // (a) restart: stop the predecessor while the successor starts
    let ((), ()) = tokio::join!(a.stop_and_release(node), b.start(node, 1));
    tokio::time::sleep(Duration::from_millis(800)).await;
    // (c) double concurrent stop of the successor
    let handle = b.handle.clone().expect("handle");
    b.phase.store(P_STOPPING, Ordering::SeqCst);
    let (r1, r2) = tokio::join!(node.driver.stop(&handle), node.driver.stop(&handle));
    println!(
        "  [s5] concurrent stop results: first_ok={} second={:?}",
        r1.is_ok(),
        r2.as_ref().map_err(std::string::ToString::to_string)
    );
    b.phase.store(P_STOP_RETURNED, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(15)).await;
    b.phase.store(P_TERMINAL, Ordering::SeqCst);
    node.driver.release_supervision(&b.alloc);
    b.phase.store(P_RELEASED, Ordering::SeqCst);
    // (b) same-id re-start of the first id (its row is Pending again, then Running)
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.start(node, 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    a.stop_and_release(node).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    out.push((
        "S5 restart shapes".into(),
        print_report(
            "S5 restart: successor overlap, double stop, same-id re-start",
            &sampler.finish(),
        ),
    ));
}

/// S6 (positive control for the lost-execution case itself): the stopper's terminal write fails, the
/// shim releases the claim and the row stays Running. D14 SHOULD fire here, and only after the VMM is dead.
async fn s6_lost_execution_control(node: &Node, out: &mut Verdicts) {
    let sampler = Sampler::spawn(node.driver.clone(), Arc::clone(&node.host));
    let mut vm = Vm::new(&sampler, "spk-s6-a");
    tokio::time::sleep(Duration::from_millis(200)).await;
    vm.start(node, 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let handle = vm.handle.clone().expect("handle");
    vm.phase.store(P_STOPPING, Ordering::SeqCst);
    let _ = node.driver.stop(&handle).await;
    vm.phase.store(P_STOP_RETURNED, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(15)).await;
    node.driver.release_supervision(&vm.alloc); // write failed -> release (action_shim/mod.rs:3601)
    vm.phase.store(P_LOST, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let rep = sampler.finish();
    let p = rep.per.get("spk-s6-a").cloned().unwrap_or_default();
    let ok_control = p.d14_predicate > 0 && p.d14_while_alive == 0;
    let _ = print_report("S6 CONTROL lost execution (stop ok, terminal write failed, claim released)", &rep);
    println!(
        "  CONTROL RESULT: d14_predicate={} (must be >0) d14_while_alive={} (must be 0) -> {}",
        p.d14_predicate,
        p.d14_while_alive,
        if ok_control { "as predicted" } else { "UNEXPECTED" }
    );
    out.push(("S6 lost-execution control (predicate fires, VMM dead)".into(), ok_control));
}

/// S7 (sampler sensitivity control): inject the falsifier on purpose and confirm the sampler flags it.
async fn s7_fault_injection_control(node: &Node, out: &mut Verdicts) {
    let sampler = Sampler::spawn(node.driver.clone(), Arc::clone(&node.host));
    let mut vm = Vm::new(&sampler, "spk-s7-a");
    tokio::time::sleep(Duration::from_millis(200)).await;
    vm.start(node, 0).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    // fault: free the claim AND remove run dir + clone file while the VMM runs (the cgroup scope cannot
    // be removed while populated, so remove what can be removed)
    node.driver.release_supervision(&vm.alloc);
    let run_dir = Path::new(VM_RUN_ROOT).join(vm.alloc.as_str());
    let _ = std::fs::remove_dir_all(&run_dir);
    let obs = node.host.observe().await.expect("observe");
    if let Some(link_target) = obs.clones.get(&vm.alloc) {
        let _ = std::fs::remove_file(link_target);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let rep = sampler.finish();
    let p = rep.per.get("spk-s7-a").cloned().unwrap_or_default();
    let flagged = p.claim_free_while_alive > 0 && p.loose_while_alive > 0;
    let _ = print_report("S7 CONTROL injected fault: claim freed + run dir removed under a live VMM", &rep);
    println!(
        "  CONTROL RESULT: claim_free_while_alive={} loose_while_alive={} d14_while_alive={} (strict needs the scope gone too; not injectable while populated) -> sampler {}",
        p.claim_free_while_alive,
        p.loose_while_alive,
        p.d14_while_alive,
        if flagged { "DETECTS the injected fault" } else { "BLIND (control failed)" }
    );
    out.push(("S7 fault-injection control (sampler detects)".into(), flagged));
    if let Some(pid) = vm.handle.as_ref().and_then(|h| h.pid) {
        // SAFETY: plain kill(2); the VMM may already have exited after the injected fault (ESRCH is fine).
        let _ = unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _ = std::fs::remove_dir_all(&run_dir);
    // the injected fault orphaned the dead VM's scope (its claim was freed on purpose): sweep it
    let scope = Path::new(CGROUP_ROOT)
        .join("overdrive.slice/workloads.slice")
        .join(format!("{}.scope", vm.alloc.as_str()));
    let _ = std::fs::write(scope.join("cgroup.kill"), "1");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let _ = std::fs::remove_dir(&scope);
}

/// S8: a crash-loop-shaped chain of restarts. Each successor (a NEW id, as the restart authority
/// issues) starts at the same instant the predecessor is stopped, at varied offsets, for many
/// cycles, so rare interleavings of start/stop/claim/surface changes get sampled.
async fn s8_restart_chain(node: &Node, out: &mut Verdicts) {
    let sampler = Sampler::spawn(node.driver.clone(), Arc::clone(&node.host));
    let mut prev = Vm::new(&sampler, "spk-s8-0");
    tokio::time::sleep(Duration::from_millis(200)).await;
    prev.start(node, 0).await;
    for i in 1..10u32 {
        let mut cur = Vm::new(&sampler, &format!("spk-s8-{i}"));
        tokio::time::sleep(Duration::from_millis(u64::from(i * 61 % 300))).await;
        let slot = i % 2;
        let ((), ()) = tokio::join!(prev.stop_and_release(node), cur.start(node, slot));
        prev = cur;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    prev.stop_and_release(node).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    out.push((
        "S8 restart chain (10 allocs, overlapped stop/start)".into(),
        print_report("S8 restart chain", &sampler.finish()),
    ));
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let want = |n: &str| args.is_empty() || args.iter().any(|a| a == n || a == "all");
    println!(
        "PROBE lost-exec-probe: uname_r={}",
        std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim()
    );
    let node = build_node().await;
    let mut verdicts: Verdicts = Vec::new();
    if want("s1") {
        s1_steady_and_stop(&node, &mut verdicts).await;
    }
    if want("s3") {
        s3_stalled_vmm_stop(&node, &mut verdicts).await;
    }
    if want("s4") {
        s4_crash_then_stop(&node, &mut verdicts).await;
    }
    if want("s5") {
        s5_restart(&node, &mut verdicts).await;
    }
    if want("s8") {
        s8_restart_chain(&node, &mut verdicts).await;
    }
    if want("s6") {
        s6_lost_execution_control(&node, &mut verdicts).await;
    }
    if want("s7") {
        s7_fault_injection_control(&node, &mut verdicts).await;
    }
    if want("s2") {
        s2_natural_exit(&node, &mut verdicts).await; // takes the exit receiver: last
    }
    println!("\n=== SUMMARY");
    let mut all = true;
    for (n, ok) in &verdicts {
        println!("  {} : {}", if *ok { "PASS" } else { "FAIL" }, n);
        all &= ok;
    }
    println!(
        "OVERALL: {}",
        if all {
            "V-10 HOLDS on every scenario (no falsifying instant sampled)"
        } else {
            "FALSIFIER OR CONTROL FAILURE (see above)"
        }
    );
    std::process::exit(i32::from(!all));
}
