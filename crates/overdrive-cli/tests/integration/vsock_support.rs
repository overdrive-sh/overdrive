//! Shared support of the vsock native-metal lanes driven through
//! `overdrive serve` + `overdrive deploy` (GH #295): the walking skeleton
//! (`vsock_walking_skeleton`, P6-S13), the native fault matrix
//! (`vsock_fault_matrix`, P6-S14) and the density and fail-closed cells
//! (`vsock_density`, P6-S15 / V-9).
//!
//! **Production composition, no test wiring.** Every lane boots the
//! in-process `overdrive serve` through `serve_fixture::serve` (`DataplaneChoice::Host`) — the same
//! `run_server` composition `overdrive serve` runs, the real `EbpfDataplane`
//! and the mTLS and guest-network owners composed, only the KEK injected
//! (`SimKek`; the kernel keyring refuses a cold boot) — and submits VM
//! workloads through the public deploy handler. Nothing here installs a
//! rule, binds a listener, programs a map or supplies an address that
//! `run_server` does not (CLAUDE.md § "Build vertical slices through
//! production entry points").
//!
//! **Lane setup.** Run `cargo xtask guest-kit-prepare` (under `cargo xtask
//! metal run --`) before these lanes: it builds `ovd_fwd.ko` for the running
//! kernel and the static guest program. `GuestKit::provision` builds
//! nothing; it refuses `LaneNotPrepared`, naming that command, when they are
//! missing.
//!
//! **Guests.** Each VM spec names the guest kit's kernel and a guest-kit root
//! filesystem (`overdrive_testing::guest_kit`, EVMOD-GUEST-KIT: the kit's
//! `overdrive-init` and its `ovd_fwd.ko`); the operator command is the guest
//! application `overdrive-guest-peer` (`overdrive_testing::guest_app`), an
//! ordinary identity-unaware program that opens plain TCP and UDP sockets.
//!
//! **The far side.** A `RemotePeer`: TCP and UDP servers in their own
//! network namespace on a leased test `/24`, off-host from the node's point
//! of view; the source address of every connection it accepts is the
//! node's veth address, which proves the guest's bytes crossed the host's
//! forwarder.
//!
//! **Observation.** Operator surfaces (`overdrive workload describe`), the
//! remote peer's own sockets, the guest console log the VMM writes for the
//! allocation (the guest application's stdout), and the kernel's process
//! table (the VMM process, its `--vsock` argument, `/dev/vhost-vsock`
//! holders).

#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]
#![allow(dead_code, reason = "shared by three kvm-gated lane modules")]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::net::{SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use overdrive_cli::commands::deploy::{DeployArgs, StopArgs, deploy, stop};
use overdrive_cli::commands::serve::ServeHandle;
use overdrive_cli::commands::workload::{DescribeArgs, WorkloadDescribeOutput, describe};
use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse, AllocStatusRowBody};
use overdrive_core::id::AllocationId;
use overdrive_core::vm::config::VmRunDir;
use overdrive_testing::guest_app::GUEST_PEER_GUEST_PATH;
use overdrive_testing::guest_kit::{GuestImage, GuestImageSpec, GuestKit, kvm_module_files};
use overdrive_testing::vm_fixture::default_staging_root;
use overdrive_testing::vmm_process::process_alive;
use tempfile::TempDir;
use tracing_subscriber::EnvFilter;

/// Where the VM driver keeps each allocation's run directory (and the
/// console log the VMM writes there).
const VM_RUN_ROOT: &str = "/run/overdrive/vm";

fn retained_consoles() -> &'static Mutex<BTreeMap<String, Vec<u8>>> {
    static CONSOLES: OnceLock<Mutex<BTreeMap<String, Vec<u8>>>> = OnceLock::new();
    CONSOLES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn all_console_diagnostics() -> String {
    let consoles = retained_consoles().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut output = String::new();
    for (alloc, bytes) in consoles.iter() {
        writeln!(&mut output, "--- allocation={alloc} ---").expect("write console heading");
        output.push_str(&String::from_utf8_lossy(bytes));
        if !output.ends_with('\n') {
            output.push('\n');
        }
    }
    drop(consoles);
    output
}

fn init_serve_trace_output() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let filter = EnvFilter::new(
            "info,overdrive_control_plane=info,overdrive_worker=debug,overdrive_dataplane=debug",
        );
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_target(true)
            .compact()
            .try_init();
    });
}

/// Test-local read observer for the production console file. The natural-exit
/// watcher removes the run directory before it emits the `ExitEvent` that
/// makes the terminal row observable, so a post-terminal path read is
/// necessarily empty. Retain only bytes that the existing console file
/// exposed before accepted cleanup; production still owns and removes the
/// file on its original schedule.
struct ConsoleCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ConsoleCapture {
    fn start() -> Self {
        retained_consoles().lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("vsock-console-capture".to_owned())
            .spawn(move || {
                while !thread_stop.load(Ordering::SeqCst) {
                    if let Ok(entries) = std::fs::read_dir(VM_RUN_ROOT) {
                        for entry in entries.flatten() {
                            let alloc = entry.file_name().to_string_lossy().into_owned();
                            let Ok(bytes) = std::fs::read(entry.path().join("console.log")) else {
                                continue;
                            };
                            if bytes.is_empty() {
                                continue;
                            }
                            let mut consoles = retained_consoles()
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            let retained = consoles.entry(alloc).or_default();
                            if bytes.len() >= retained.len() {
                                *retained = bytes;
                            }
                            drop(consoles);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
            .expect("spawn the test-local console capture");
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for ConsoleCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Guest RAM of every lane VM (the kit's stock kernel boots in it).
pub(super) const LANE_VM_MEMORY_BYTES: u64 = 128 * 1024 * 1024;

/// One booted `serve` with the guest kit and a workload image.
pub(super) struct Lane {
    pub(super) kit: GuestKit,
    pub(super) image: GuestImage,
    handle: Option<ServeHandle>,
    pub(super) server_tmp: TempDir,
    _console_capture: ConsoleCapture,
}

impl Lane {
    /// Provisions the guest kit, boots `serve` in its production
    /// composition, and builds the workload image `name` next to its data
    /// directory (same filesystem: the VM driver reflinks the rootfs master
    /// into the data directory).
    pub(super) async fn boot(name: &str) -> Self {
        Self::boot_with_node_file(name, None).await
    }

    /// [`Self::boot`] with `serve --node-config` naming a node configuration file whose body
    /// is `node_file` (nested-virtualization-for-vm-workloads: the declaration lives there).
    pub(super) async fn boot_with_node_file(name: &str, node_file: Option<&str>) -> Self {
        init_serve_trace_output();
        let kit = GuestKit::provision(&default_staging_root())
            .expect("precondition: the guest kit provisions (kernel, ovd_fwd.ko, guest programs)");
        let server_tmp = server_tmp_on_staging_root();
        let data_dir = server_tmp.path().join("data");
        let config_dir = server_tmp.path().join("conf");
        std::fs::create_dir_all(&data_dir).expect("create V-6 server data dir");
        std::fs::create_dir_all(&config_dir).expect("create V-6 operator config dir");
        let mut args = super::serve_fixture::serve_args(
            "127.0.0.1:0".parse::<SocketAddr>().expect("bind addr"),
            data_dir,
            config_dir,
        );
        if let Some(body) = node_file {
            let path = server_tmp.path().join("node.toml");
            std::fs::write(&path, body).expect("write the node configuration file");
            args.node_config = Some(path);
        }
        let handle = super::serve_fixture::serve(args, super::serve_fixture::DataplaneChoice::Host)
            .await
            .expect("serve must start (host dataplane)");
        let image = kit
            .image(
                server_tmp.path(),
                name,
                &GuestImageSpec { extra: kvm_module_files(), ..GuestImageSpec::workload() },
            )
            .expect("the workload image");
        let console_capture = ConsoleCapture::start();
        Self { kit, image, handle: Some(handle), server_tmp, _console_capture: console_capture }
    }

    /// The operator config the deploy and describe handlers read.
    pub(super) fn cfg(&self) -> PathBuf {
        config_path(self.server_tmp.path())
    }

    /// Deploys a VM Job whose operator command is the guest application
    /// with `args`; returns the workload id.
    pub(super) async fn deploy_job(&self, id: &str, args: &[&str]) -> String {
        self.submit_job(id, args, "").await.unwrap_or_else(|e| panic!("deploy {id}: {e}"))
    }

    /// [`Self::deploy_job`] with `nested_virtualization = true` in `[vm]`; the error is returned.
    pub(super) async fn try_deploy_nested_job(
        &self,
        id: &str,
        args: &[&str],
    ) -> Result<String, overdrive_cli::http_client::CliError> {
        self.submit_job(id, args, "nested_virtualization = true\n").await
    }

    /// Submits a VM Job running the guest application with `args`; `vm_extra` is appended to `[vm]`.
    async fn submit_job(
        &self,
        id: &str,
        args: &[&str],
        vm_extra: &str,
    ) -> Result<String, overdrive_cli::http_client::CliError> {
        let args_toml = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(", ");
        let body = format!(
            "[job]\nid = \"{id}\"\n\n[vm]\ncommand = \"{GUEST_PEER_GUEST_PATH}\"\nargs = [{args_toml}]\n\
             kernel = \"{}\"\nrootfs = \"{}\"\n{vm_extra}\n[resources]\ncpu = \"500m\"\n\
             memory = \"{LANE_VM_MEMORY_BYTES}B\"\n",
            self.kit.kernel_path.display(),
            self.image.rootfs.display(),
        );
        let spec = write_toml(self.server_tmp.path(), &format!("{id}.toml"), &body);
        deploy(DeployArgs { spec, config_path: self.cfg() }).await.map(|out| out.workload_id)
    }

    async fn deploy_service_toml(&self, id: &str, body: &str) -> String {
        let spec = write_toml(self.server_tmp.path(), &format!("{id}.toml"), body);
        deploy(DeployArgs { spec, config_path: self.cfg() })
            .await
            .unwrap_or_else(|e| panic!("deploy Service {id}: {e}"))
            .workload_id
    }

    /// Stops a workload through the operator verb.
    pub(super) async fn stop(&self, id: &str) {
        stop(StopArgs { id: id.to_owned(), config_path: self.cfg() })
            .await
            .unwrap_or_else(|e| panic!("stop {id}: {e}"));
    }

    /// The workload's allocation rows.
    pub(super) async fn rows(&self, id: &str) -> Vec<AllocStatusRowBody> {
        self.snapshot(id).await.rows
    }

    pub(super) async fn snapshot(&self, id: &str) -> AllocStatusResponse {
        describe(DescribeArgs { id: id.to_owned(), config_path: self.cfg() })
            .await
            .unwrap_or_else(|e| panic!("describe {id}: {e}"))
            .snapshot
    }

    /// Polls until `done` holds over the rows, or panics with the last rows.
    pub(super) async fn wait_rows(
        &self,
        id: &str,
        bound: Duration,
        what: &str,
        done: impl Fn(&[AllocStatusRowBody]) -> bool,
    ) -> Vec<AllocStatusRowBody> {
        let deadline = tokio::time::Instant::now() + bound;
        loop {
            let rows = self.rows(id).await;
            if done(&rows) {
                return rows;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "workload {id}: {what} not reached within {bound:?}; rows: {rows:#?}"
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// The first allocation of `id` once it is Running.
    pub(super) async fn running_alloc(&self, id: &str, bound: Duration) -> AllocationId {
        let rows = self
            .wait_rows(id, bound, "a Running allocation", |rows| {
                rows.iter().any(|r| r.state == AllocStateWire::Running)
            })
            .await;
        let row = rows.iter().find(|r| r.state == AllocStateWire::Running).expect("a Running row");
        AllocationId::new(&row.alloc_id).expect("a valid allocation id")
    }

    pub(super) async fn wait_console(
        &self,
        alloc: &AllocationId,
        bound: Duration,
        done: impl Fn(&str) -> bool,
    ) -> Result<String, String> {
        wait_console(alloc, bound, done).await.map_err(|console| {
            format!(
                "allocation={alloc}\n{console}\nall allocation consoles:\n{}",
                all_console_diagnostics()
            )
        })
    }

    /// Graceful shutdown.
    pub(super) async fn shutdown(mut self) {
        if let Some(handle) = self.handle.take() {
            handle.shutdown().await.expect("clean shutdown");
        }
    }
}

/// A row's allocation id.
pub(super) fn alloc_of(row: &AllocStatusRowBody) -> AllocationId {
    AllocationId::new(&row.alloc_id).expect("a valid allocation id")
}

/// The pid and NUL-joined argv of the live `cloud-hypervisor` process of
/// `alloc` (matched by its run directory in the argv), or `None`.
pub(super) fn hypervisor_of(alloc: &AllocationId) -> Option<(u32, String)> {
    let needle =
        VmRunDir::for_alloc(Path::new(VM_RUN_ROOT), alloc).path().to_string_lossy().into_owned();
    for entry in std::fs::read_dir("/proc").expect("read /proc").flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else { continue };
        let argv0 = cmdline.split(|b| *b == 0).next().unwrap_or(&[]);
        if !String::from_utf8_lossy(argv0).ends_with("cloud-hypervisor") {
            continue;
        }
        let argv = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        if argv.contains(&needle) && process_alive(pid) {
            return Some((pid, argv));
        }
    }
    None
}

/// The allocation's guest console so far.
pub(super) fn console_of(alloc: &AllocationId) -> String {
    let path = VmRunDir::for_alloc(Path::new(VM_RUN_ROOT), alloc).console_log();
    let live = std::fs::read(path).unwrap_or_default();
    let bytes = if live.is_empty() {
        retained_consoles()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&alloc.to_string())
            .cloned()
            .unwrap_or_default()
    } else {
        live
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Waits up to `bound` for the allocation's console to satisfy `done`.
pub(super) async fn wait_console(
    alloc: &AllocationId,
    bound: Duration,
    done: impl Fn(&str) -> bool,
) -> Result<String, String> {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        let console = console_of(alloc);
        if done(&console) {
            return Ok(console);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(console);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Formats an address for a guest application argument.
pub(super) fn arg(addr: SocketAddrV4) -> String {
    addr.to_string()
}

// ---------------------------------------------------------------------
// Serve-side helpers shared by the VM and vsock suites.
// ---------------------------------------------------------------------

/// A server-side tempdir (holding `data/` + `conf/`) on the reflink-capable
/// staging root, NOT the system tmpdir. Required because each per-launch rootfs
/// clone is FICLONE'd into `clone_staging_dir(data_dir)`, and FICLONE is
/// intra-filesystem (ADR-0082 2026-08-18 fourth amendment): with `data_dir` on
/// tmpfs and the master on the xfs staging root, the clone would fail `EXDEV`
/// and the VM boot would refuse. Co-locating `data_dir` with the masters
/// respects the production invariant (one VM data partition holds both).
pub(super) fn server_tmp_on_staging_root() -> TempDir {
    tempfile::Builder::new()
        .prefix("vm-serve-")
        .tempdir_in(default_staging_root())
        .expect("server tempdir on the reflink-capable staging root")
}

pub(super) fn config_path(tmp: &Path) -> PathBuf {
    tmp.join("conf").join(".overdrive").join("config")
}

// ---------------------------------------------------------------------
// Spec authoring + polling
// ---------------------------------------------------------------------

/// A `[job]`+`[vm]`+`[resources]` TOML — the shape `WorkloadSpecInput::
/// from_toml_str`'s job-family branch parses (confirmed GREEN by
/// S-VM-06/S-VM-07 in the VM parser acceptance suite).
pub(super) fn vm_job_toml(
    id: &str,
    command: &str,
    args: &[&str],
    kernel: &Path,
    rootfs: &Path,
) -> String {
    let args_toml = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(", ");
    format!(
        "[job]\nid = \"{id}\"\n\n[vm]\ncommand = \"{command}\"\nargs = [{args_toml}]\n\
         kernel = \"{}\"\nrootfs = \"{}\"\n\n[resources]\ncpu = '500m'\n\
         memory = '128MiB'\n",
        kernel.display(),
        rootfs.display(),
    )
}

pub(super) fn write_toml(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write toml");
    path
}

/// Polls `workload describe` every 500ms until the workload's first
/// allocation row reaches a terminal [`AllocStateWire`] (`Terminated` or
/// `Failed`), returning the final snapshot. Real wall-clock polling —
/// this is a Tier-3 test against a real kernel boot, there is no
/// `SimClock` at this layer. `max_wait` should comfortably exceed
/// `VM_BOOT_DEADLINE` (30s) for scenarios that must observe the deadline
/// elapse.
pub(super) async fn poll_until_terminal(
    cfg: &Path,
    workload_id: &str,
    max_wait: Duration,
) -> WorkloadDescribeOutput {
    poll_until_state(
        cfg,
        workload_id,
        |state| matches!(state, AllocStateWire::Terminated | AllocStateWire::Failed),
        "a terminal state",
        max_wait,
    )
    .await
}

/// [`poll_until_state`] specialised to `Running`. Multiple VM and guest-stack
/// scenarios share it so their row-selection rule and timeout diagnostics
/// cannot drift.
pub(super) async fn poll_until_running(
    cfg: &Path,
    workload_id: &str,
    max_wait: Duration,
) -> WorkloadDescribeOutput {
    poll_until_state(
        cfg,
        workload_id,
        |state| state == AllocStateWire::Running,
        "Running",
        max_wait,
    )
    .await
}

/// The ONE row-selection rule and the ONE timeout message every poller in
/// this file shares (the shape `PublicApi::poll_first_row` in `tests/conformance/src/vm_job.rs` settled on).
///
/// Fails fast on a terminal first row it does not want. An allocation never
/// leaves `Terminated` or `Failed` (`AllocState::is_terminal`; a restart is a
/// fresh allocation, never this row), and this poller reads only the first
/// row, so such a row can never become wanted. Waiting out `max_wait` would
/// only delay the same verdict (a baseline guest-boot failure otherwise cost
/// each body its full 90 s).
async fn poll_until_state(
    cfg: &Path,
    workload_id: &str,
    wanted: impl Fn(AllocStateWire) -> bool,
    wanted_label: &str,
    max_wait: Duration,
) -> WorkloadDescribeOutput {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let out =
            describe(DescribeArgs { id: workload_id.to_owned(), config_path: cfg.to_owned() })
                .await
                .expect("workload describe must succeed while polling");
        if out.snapshot.rows.first().is_some_and(|row| wanted(row.state)) {
            return out;
        }
        if let Some(row) =
            out.snapshot.rows.first().filter(|row| {
                matches!(row.state, AllocStateWire::Terminated | AllocStateWire::Failed)
            })
        {
            panic!(
                "workload {workload_id} reached the terminal state {:?} and can never reach \
                 {wanted_label}; observed row: {row:?}",
                row.state,
            );
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "workload {workload_id} did not reach {wanted_label} within {max_wait:?}; \
             last observed row: {:?}",
            out.snapshot.rows.first(),
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// How long a failed native body's teardown may run before [`TeardownBound`]
/// ends the test process.
const TEARDOWN_BOUND: Duration = Duration::from_secs(30);

/// Bounds the teardown of a native body that boots an in-process `serve` and
/// then fails.
///
/// After such a body panics, `#[tokio::test]` drops its runtime, and tokio's
/// runtime drop waits without limit for blocking-pool work. The in-process
/// serve's DNS responder loop runs there and stops only on the graceful
/// `ServeHandle::shutdown` the panicking body never reaches, so the test
/// otherwise hangs until nextest's `terminate-after` (600 s for the #295
/// native-fault modules, `.config/nextest.toml`).
///
/// Declare it as a body's FIRST statement so it drops last. When it drops
/// while the thread is unwinding, it arms a watchdog thread. After
/// [`TEARDOWN_BOUND`] the watchdog writes `cgroup.kill` for every workload
/// scope the body created (so no Cloud Hypervisor outlives the run; the
/// module is in `host-kernel-shared`, so no other test's scope can be new),
/// reports what it killed, and exits the process with libtest's failure
/// status 101. The panic message is already on stderr by then. A body that
/// passes, or whose teardown ends inside the bound, is unaffected: the
/// process exits first.
pub(super) struct TeardownBound {
    baseline: BTreeSet<String>,
}

impl TeardownBound {
    const WORKLOAD_SCOPES: &'static str = "/sys/fs/cgroup/overdrive.slice/workloads.slice";

    /// Records the workload scopes that exist before the body runs.
    pub(super) fn arm() -> Self {
        Self { baseline: Self::workload_scopes() }
    }

    fn workload_scopes() -> BTreeSet<String> {
        match std::fs::read_dir(Self::WORKLOAD_SCOPES) {
            Ok(entries) => entries
                .map(|entry| {
                    entry
                        .expect("read a workload scope entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .filter(|name| {
                    name.starts_with("alloc-")
                        && Path::new(name).extension().is_some_and(|extension| extension == "scope")
                })
                .collect(),
            Err(error) if error.kind() == ErrorKind::NotFound => BTreeSet::new(),
            Err(error) => panic!("read {}: {error}", Self::WORKLOAD_SCOPES),
        }
    }
}

impl Drop for TeardownBound {
    #[allow(
        clippy::print_stderr,
        reason = "the watchdog runs after the body panicked; stderr, which the harness captures, \
                  is its only channel for saying what it killed and why the process ends"
    )]
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let baseline = std::mem::take(&mut self.baseline);
        std::thread::spawn(move || {
            std::thread::sleep(TEARDOWN_BOUND);
            let created: Vec<String> = match std::fs::read_dir(Self::WORKLOAD_SCOPES) {
                Ok(entries) => entries
                    .filter_map(|entry| match entry {
                        Ok(entry) => Some(entry.file_name().to_string_lossy().into_owned()),
                        Err(error) => {
                            eprintln!("teardown bound: read a workload scope entry: {error}");
                            None
                        }
                    })
                    .filter(|name| {
                        name.starts_with("alloc-")
                            && Path::new(name)
                                .extension()
                                .is_some_and(|extension| extension == "scope")
                            && !baseline.contains(name)
                    })
                    .collect(),
                Err(error) => {
                    eprintln!("teardown bound: cannot list {}: {error}", Self::WORKLOAD_SCOPES);
                    Vec::new()
                }
            };
            for scope in &created {
                let kill = Path::new(Self::WORKLOAD_SCOPES).join(scope).join("cgroup.kill");
                if let Err(error) = std::fs::write(&kill, "1") {
                    eprintln!("teardown bound: write {}: {error}", kill.display());
                }
            }
            eprintln!(
                "teardown bound: the failed body's teardown exceeded {TEARDOWN_BOUND:?} (the \
                 in-process serve was never shut down); killed the workload scopes it created: \
                 {created:?}; ending the test process"
            );
            std::process::exit(101);
        });
    }
}
