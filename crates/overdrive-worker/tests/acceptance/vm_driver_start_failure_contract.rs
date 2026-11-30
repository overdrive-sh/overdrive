//! 03-05 component-scope acceptance for `VmDriver`'s typed start-failure
//! join (DWD-24).
//!
//! `@contract-shape:bounded-change` — every scenario enters through the
//! public `Driver::start` port against a `Vmm` double and observes only
//! the returned cause/detail pair plus the allocation-scoped cleanup
//! surface. Nothing here reads driver internals.
//!
//! The `Vmm` doubles below are built entirely from the port's own public
//! surface (`VmProcess` / `VmExitWatch::new` / `VmmDiagnostics::new`), so
//! no production API exists for testing's sake.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use overdrive_core::byte_size::ByteSize;
use overdrive_core::cpu_quantity::CpuQuantity;
use std::os::unix::fs::FileTypeExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use overdrive_core::SpiffeId;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::guest_transport::GuestCid;
use overdrive_core::id::AllocationId;
use overdrive_core::id::NodeId;
use overdrive_core::traits::driver::{
    AllocationHandle, AllocationSpec, Driver, DriverError, DriverPayload, DriverStartClass,
    DriverType, Resources, VmPayload, VmStartFailure,
};
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_core::traits::vmm::{
    Result as VmmResult, VmControl, VmExitWatch, VmProcess, VmTermination, Vmm, VmmDiagnostics,
    VmmError, VmmExit, VmmProbeError,
};
use overdrive_core::vm::config::{
    Gid, HostArch, KERNEL_MAGIC_WINDOW, RootfsPlan, VmConfig, VmConfinement, VmRunDir, VmmIdentity,
};
use overdrive_sim::adapters::cgroup_fs::SimOp;
use overdrive_sim::adapters::clock::SimClock;
use overdrive_sim::adapters::observation_store::SimObservationStore;
use overdrive_sim::adapters::probers::{SimHttpProber, SimTcpProber};
use overdrive_sim::{SimCgroupAccounting, SimCgroupFs, SimVmHostState, SimVmm};
use overdrive_worker::VmDriver;
use overdrive_worker::probe_runner::ProbeRunner;
use overdrive_worker::vm_driver::VmHostLayout;
use tempfile::TempDir;
use tokio::sync::{Mutex, Semaphore, oneshot};

use super::support::{BeaconHarness, GuestSession};

// ---------------------------------------------------------------------
// Fixtures — mirror `vm_driver_stop_totality.rs`'s established shapes.
// ---------------------------------------------------------------------

fn probe_runner(board: &Arc<overdrive_worker::GuestListenerBoard>) -> Arc<ProbeRunner> {
    Arc::new(ProbeRunner::new(
        Arc::new(SimTcpProber::new()),
        Arc::new(SimHttpProber::new()),
        Arc::new(SimClock::new()),
        Arc::new(SimObservationStore::single_peer(
            NodeId::new("vm-start-failure").expect("valid node ID"),
            0,
        )) as Arc<dyn ObservationStore>,
        Arc::new(overdrive_sim::adapters::guest_stream_dial::SimGuestStreamDial::new()),
        Arc::clone(board) as Arc<dyn overdrive_core::traits::GuestListenerReports>,
    ))
}

/// The kernel image this fixture stages, and the path the `[vm]` spec
/// built by [`build_spec`] names. ADR-0083 §D3a: artifacts are
/// per-allocation, so the driver reads THIS path out of the spec's own
/// `VmPayload` — there is no node-level artifact anywhere to fall back to.
fn fixture_kernel_path(tmp: &TempDir) -> PathBuf {
    tmp.path().join("vmlinuz")
}

/// The master rootfs image this fixture stages, and the path the `[vm]`
/// spec built by [`build_spec`] names.
fn fixture_rootfs_path(tmp: &TempDir) -> PathBuf {
    tmp.path().join("master.img")
}

/// Stage both artifacts on disk. The bytes must REALLY be there:
/// `VmDriver::start` opens the path the spec names and re-validates the
/// kernel header for every allocation (ADR-0082 §D2.4 / ADR-0083 §D3b),
/// which is what makes a deleted or replaced artifact observable as an
/// allocation failure. Called by [`build_layout`], which every test
/// invokes before [`build_spec`].
fn stage_fixture_artifacts(tmp: &TempDir) {
    std::fs::write(fixture_rootfs_path(tmp), b"deterministic-fixture-rootfs-bytes")
        .expect("write synthetic master rootfs");
    let mut header = vec![0u8; KERNEL_MAGIC_WINDOW];
    header[..4].copy_from_slice(b"\x7fELF");
    std::fs::write(fixture_kernel_path(tmp), &header).expect("stage the synthetic kernel image");
}

fn build_layout(tmp: &TempDir) -> VmHostLayout {
    stage_fixture_artifacts(tmp);
    VmHostLayout {
        cgroup_root: tmp.path().join("cgroup"),
        run_dir_root: tmp.path().join("run"),
        clone_index_dir: tmp.path().join("clone-index"),
        clone_staging_dir: tmp.path().join("clone-staging"),
        arch: HostArch::X86_64,
        confinement: VmConfinement::confined(
            VmmIdentity { uid: 1000, gid: Gid::new(994), supplementary: vec![] },
            1024,
        ),
    }
}

/// A VM spec whose transport carries the leased CID
/// `GUEST_CID_BASE + cid_offset` — one launch. A restart or a duplicate
/// request is a second launch: build a second spec for it.
fn build_spec(alloc: &AllocationId, tmp: &TempDir, cid_offset: u32) -> AllocationSpec {
    AllocationSpec {
        declared_listeners: Vec::new(),
        alloc: alloc.clone(),
        identity: SpiffeId::new("spiffe://overdrive.local/workload/vm-fail")
            .expect("valid spiffe id"),
        driver: DriverPayload::Vm(VmPayload {
            volume: None,
            command: "/sbin/init".to_owned(),
            args: vec![],
            kernel: fixture_kernel_path(tmp),
            rootfs: fixture_rootfs_path(tmp),
            nested_virtualization: false,
        }),
        resources: Resources {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(128 * 1024 * 1024),
        },
        probe_descriptors: Vec::new(),
        transport: Some(super::support::transport(
            "100.96.0.6".parse().expect("valid fixture guest address"),
            "100.96.0.5".parse().expect("valid fixture gateway"),
            cid_offset,
        )),
    }
}

/// A `VmDriver` over `vmm` whose beacon intake is a [`BeaconHarness`]
/// coupled to `sim` (the VMM whose processes fixture guests run in; a fresh
/// unused one for doubles that never admit a guest).
async fn build_driver(
    sim: &SimVmm,
    vmm: Arc<dyn Vmm>,
    layout: VmHostLayout,
) -> (VmDriver, SimClock, SimCgroupFs, SimVmHostState, BeaconHarness) {
    let clock = SimClock::new();
    let cgroup_fs = SimCgroupFs::new();
    let host_state = SimVmHostState::new();
    let fs: Arc<dyn overdrive_core::traits::CgroupFs> = Arc::new(cgroup_fs.clone());
    let accounting: Arc<dyn overdrive_core::traits::cgroup_accounting::CgroupAccounting> =
        Arc::new(SimCgroupAccounting::new());
    let wiring =
        overdrive_core::guest_network::GuestNetworkExecWiring::new(Arc::new(clock.clone()));
    assert!(wiring.supervisor().open_after_boot());
    let beacon = BeaconHarness::new(sim);
    let guest_listener_board = Arc::new(overdrive_worker::GuestListenerBoard::new());
    let driver = VmDriver::new(
        beacon.vmm(vmm),
        Arc::new(clock.clone()),
        fs,
        accounting,
        probe_runner(&guest_listener_board),
        wiring.gate(),
        layout,
        beacon.intake().await,
        guest_listener_board,
        None,
        std::sync::Arc::new(host_state.clone()),
        false,
    );
    (driver, clock, cgroup_fs, host_state, beacon)
}

/// Seeds `alloc`'s VM scope on the host-state port, as the platform's cgroup would hold it.
/// The driver removes it only through `VmHostState::kill_scope` (ADR-0351).
fn seed_scope(host_state: &SimVmHostState, alloc: &AllocationId) {
    host_state.set_scope(alloc.clone(), std::collections::BTreeSet::new());
}

/// Spawn `start`; the guest connects with READY once its VMM exists; the
/// start completes and its Running gate is released.
async fn start_ready(
    driver: &VmDriver,
    spec: &AllocationSpec,
    beacon: &BeaconHarness,
) -> (AllocationHandle, GuestSession) {
    let task_driver = driver.clone();
    let owned_spec = spec.clone();
    let task = tokio::spawn(async move {
        task_driver.start(&owned_spec, &overdrive_sim::adapters::SimLaunchSupersession::new()).await
    });
    let guest = beacon.dial_ready(spec).await;
    let handle = task.await.expect("start task did not panic").expect("READY completes the start");
    driver.release_for_exit_emission(&handle).await;
    (handle, guest)
}

async fn stop_ready(driver: &VmDriver, handle: &AllocationHandle, clock: &SimClock) {
    let driver = driver.clone();
    let handle = handle.clone();
    let task = tokio::spawn(async move { driver.stop(&handle).await });
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    clock.tick(Duration::from_secs(2));
    task.await.expect("stop task did not panic").expect("stop the live VM owner");
}

/// Extract the typed failure from a rejected start.
fn expect_rejection(err: DriverError) -> overdrive_core::traits::driver::DriverStartFailure {
    match err {
        DriverError::StartRejected { failure } => failure,
        other => panic!("expected StartRejected, got {other:?}"),
    }
}

fn expect_vm_class(err: DriverError) -> (VmStartFailure, String) {
    let failure = expect_rejection(err);
    let detail = failure.detail.clone();
    match failure.class {
        DriverStartClass::Vm(vm) => (vm, detail),
        other => panic!("expected a VM class, got {other:?}"),
    }
}

// ---------------------------------------------------------------------
// `Vmm` doubles, built from the port's own public surface.
// ---------------------------------------------------------------------

/// Fails `create` with a caller-chosen typed `VmmError`, so the driver's
/// STRUCTURAL join can be observed independently of any prose.
struct FailsCreate {
    make: Box<dyn Fn() -> VmmError + Send + Sync>,
}

struct CreateBarrierVmm {
    inner: SimVmm,
    target: AllocationId,
    entered: Mutex<Option<oneshot::Sender<()>>>,
    release: Semaphore,
    create_calls: AtomicUsize,
}

#[async_trait]
impl Vmm for CreateBarrierVmm {
    fn kind(&self) -> &'static str {
        "create-barrier-sim"
    }

    async fn probe(&self) -> std::result::Result<(), VmmProbeError> {
        Ok(())
    }

    async fn create(&self, config: &VmConfig, cid: GuestCid) -> VmmResult<VmProcess> {
        self.create_calls.fetch_add(1, Ordering::SeqCst);
        if config.alloc == self.target {
            let entered = self.entered.lock().await.take();
            if let Some(entered) = entered {
                let _ = entered.send(());
            }
            self.release.acquire().await.expect("barrier stays open").forget();
        }
        self.inner.create(config, cid).await
    }

    async fn terminate(&self, control: &VmControl, grace: Duration) -> VmmResult<VmTermination> {
        self.inner.terminate(control, grace).await
    }
}

fn artifact_tree(root: &Path) -> Vec<(PathBuf, String, Vec<u8>)> {
    fn visit(root: &Path, path: &Path, out: &mut Vec<(PathBuf, String, Vec<u8>)>) {
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            return;
        };
        let relative = path.strip_prefix(root).unwrap_or(path).to_path_buf();
        if metadata.file_type().is_symlink() {
            out.push((
                relative,
                "symlink".to_owned(),
                std::fs::read_link(path)
                    .expect("read fixture symlink")
                    .as_os_str()
                    .as_encoded_bytes()
                    .to_vec(),
            ));
        } else if metadata.is_dir() {
            out.push((relative, "dir".to_owned(), Vec::new()));
            let mut children = std::fs::read_dir(path)
                .expect("read fixture directory")
                .map(|entry| entry.expect("read fixture entry").path())
                .collect::<Vec<_>>();
            children.sort();
            for child in children {
                visit(root, &child, out);
            }
        } else if metadata.file_type().is_socket() {
            out.push((relative, "socket".to_owned(), Vec::new()));
        } else {
            out.push((
                relative,
                "file".to_owned(),
                std::fs::read(path).expect("read fixture file"),
            ));
        }
    }

    let mut out = Vec::new();
    visit(root, root, &mut out);
    out
}

#[async_trait]
impl Vmm for FailsCreate {
    fn kind(&self) -> &'static str {
        "fails-create"
    }
    async fn probe(&self) -> std::result::Result<(), VmmProbeError> {
        Ok(())
    }
    async fn create(&self, _config: &VmConfig, _cid: GuestCid) -> VmmResult<VmProcess> {
        Err((self.make)())
    }
    async fn terminate(&self, _c: &VmControl, _g: Duration) -> VmmResult<VmTermination> {
        Ok(VmTermination::Killed)
    }
}

/// Reports a scripted hypervisor ending immediately, before any guest
/// could beacon — the §D3 `exit.recv()` arm.
struct ExitsBeforeBeacon {
    exit: VmmExit,
}

#[async_trait]
impl Vmm for ExitsBeforeBeacon {
    fn kind(&self) -> &'static str {
        "exits-before-beacon"
    }
    async fn probe(&self) -> std::result::Result<(), VmmProbeError> {
        Ok(())
    }
    async fn create(&self, config: &VmConfig, _cid: GuestCid) -> VmmResult<VmProcess> {
        let (diagnostics, writer) = VmmDiagnostics::new();
        if let Some(tail) = self.exit.stderr_tail.as_deref() {
            writer.append(tail.as_bytes());
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(self.exit.clone());
        Ok(VmProcess {
            control: VmControl { pid: 424_242, api_socket: config.run_dir.api_socket() },
            exit: VmExitWatch::new(rx),
            diagnostics,
        })
    }
    async fn terminate(&self, _c: &VmControl, _g: Duration) -> VmmResult<VmTermination> {
        Ok(VmTermination::Killed)
    }
}

/// Never beacons and never exits, but DOES emit console output — the
/// §D3 deadline arm, which can only read a LIVE capture.
struct SilentButNoisy {
    console: &'static str,
}

#[async_trait]
impl Vmm for SilentButNoisy {
    fn kind(&self) -> &'static str {
        "silent-but-noisy"
    }
    async fn probe(&self) -> std::result::Result<(), VmmProbeError> {
        Ok(())
    }
    async fn create(&self, config: &VmConfig, _cid: GuestCid) -> VmmResult<VmProcess> {
        let (diagnostics, writer) = VmmDiagnostics::new();
        writer.append(self.console.as_bytes());
        // Deliberately leak the sender: a dropped sender resolves
        // `recv()` to `None`, which is itself an "exited" signal.
        let (tx, rx) = tokio::sync::oneshot::channel::<VmmExit>();
        std::mem::forget(tx);
        Ok(VmProcess {
            control: VmControl { pid: 424_243, api_socket: config.run_dir.api_socket() },
            exit: VmExitWatch::new(rx),
            diagnostics,
        })
    }
    async fn terminate(&self, _c: &VmControl, _g: Duration) -> VmmResult<VmTermination> {
        Ok(VmTermination::Killed)
    }
}

// ---------------------------------------------------------------------
// Scenarios.
// ---------------------------------------------------------------------

/// Changing only a `VmmError`'s rendered prose cannot change the VM start
/// class selected from its structured facts.
#[tokio::test]
async fn vm_start_failure_class_is_independent_of_vmm_diagnostic_wording() {
    // Same structured absence, three unrelated diagnostics.
    let prose = ["cloud-hypervisor is gone", "binaire introuvable", "spawn ...: whatever"];
    let mut observed = Vec::new();

    for text in prose {
        let tmp = TempDir::new().expect("tempdir");
        let layout = build_layout(&tmp);
        let vmm = FailsCreate {
            make: Box::new(move || VmmError::HypervisorAbsent {
                searched: vec!["/usr/bin/cloud-hypervisor".to_owned()],
                source: std::io::Error::new(std::io::ErrorKind::NotFound, text),
            }),
        };
        let (driver, _clock, _fs, _host_state, _beacon) = build_driver(
            &SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new())),
            Arc::new(vmm),
            layout,
        )
        .await;
        let alloc = AllocationId::new("alloc-wording").expect("valid alloc id");

        let err = driver
            .start(
                &build_spec(&alloc, &tmp, 0),
                &overdrive_sim::adapters::SimLaunchSupersession::new(),
            )
            .await
            .expect_err("create failure rejects");
        let (class, detail) = expect_vm_class(err);
        observed.push((class, detail));
    }

    for (class, _) in &observed {
        assert_eq!(
            class,
            &VmStartFailure::HypervisorAbsent {
                searched: vec!["/usr/bin/cloud-hypervisor".to_owned()],
            },
            "the class must come from the VmmError VARIANT, never its prose",
        );
    }
    // The diagnostics really did differ — the invariance above is not
    // vacuous.
    assert_ne!(observed[0].1, observed[1].1, "the fixture must vary the diagnostic");
}

/// The low-level diagnostic crosses `VmDriver` unchanged and separately
/// from the structured VM cause.
#[tokio::test]
async fn vm_start_failure_preserves_verbatim_vmm_diagnostic_detail() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    let vmm = FailsCreate {
        make: Box::new(|| VmmError::RootfsNotFound {
            path: std::path::PathBuf::from("/srv/vm/root.ext4"),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "No such file or directory (os error 2)",
            ),
        }),
    };
    let (driver, _clock, _fs, _host_state, _beacon) = build_driver(
        &SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new())),
        Arc::new(vmm),
        layout,
    )
    .await;
    let alloc = AllocationId::new("alloc-verbatim").expect("valid alloc id");

    let err = driver
        .start(&build_spec(&alloc, &tmp, 0), &overdrive_sim::adapters::SimLaunchSupersession::new())
        .await
        .expect_err("create failure rejects");
    let (class, detail) = expect_vm_class(err);

    assert_eq!(
        class,
        VmStartFailure::RootfsNotFound { path: "/srv/vm/root.ext4".to_owned() },
        "the structured cause names the exact configured path",
    );
    assert_eq!(
        detail, "No such file or directory (os error 2)",
        "the adapter's own diagnostic must cross the driver unchanged",
    );
}

/// When the VMM exits before READY, the start rejection retains the
/// process exit code, terminating signal, and final stderr tail.
#[tokio::test]
async fn vm_early_exit_failure_preserves_exit_code_signal_and_final_stderr_tail() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    let vmm = ExitsBeforeBeacon {
        exit: VmmExit {
            exit_code: Some(17),
            signal: Some(6),
            stderr_tail: Some("cloud-hypervisor: fatal: bad disk\nabort".to_owned()),
        },
    };
    let (driver, _clock, _fs, _host_state, _beacon) = build_driver(
        &SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new())),
        Arc::new(vmm),
        layout,
    )
    .await;
    let alloc = AllocationId::new("alloc-early-exit").expect("valid alloc id");

    let err = driver
        .start(&build_spec(&alloc, &tmp, 0), &overdrive_sim::adapters::SimLaunchSupersession::new())
        .await
        .expect_err("early VMM exit rejects start");
    let (class, detail) = expect_vm_class(err);

    assert_eq!(
        class,
        VmStartFailure::GuestExitUnreported { vmm_exit_code: Some(17), vmm_signal: Some(6) },
        "the resolved VmmExit's code and signal must survive as structured facts",
    );
    assert_eq!(
        detail, "cloud-hypervisor: fatal: bad disk\nabort",
        "the hypervisor's final stderr tail must be the preserved diagnostic",
    );
}

/// When the boot deadline wins, the rejection retains the configured
/// deadline in milliseconds and the LIVE console tail — the only source
/// available, since no `VmmExit` exists on this arm.
#[tokio::test]
async fn vm_boot_deadline_failure_preserves_deadline_milliseconds_and_live_console_tail() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    let run_dir_root = layout.run_dir_root.clone();
    let vmm =
        SilentButNoisy { console: "[    0.78] Run /sbin/init as init process\npanic: no init" };
    let (driver, clock, _fs, _host_state, _beacon) = build_driver(
        &SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new())),
        Arc::new(vmm),
        layout,
    )
    .await;
    let alloc = AllocationId::new("alloc-deadline-tail").expect("valid alloc id");
    let spec = build_spec(&alloc, &tmp, 0);

    let driver_task = driver.clone();
    let spec_owned = spec.clone();
    let start = tokio::spawn(async move {
        driver_task.start(&spec_owned, &overdrive_sim::adapters::SimLaunchSupersession::new()).await
    });

    // Advance logical time until the deadline arm resolves. Mirrors the
    // established pattern in `vm_driver_stop_totality.rs`.
    for _ in 0..200 {
        if start.is_finished() {
            break;
        }
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
        clock.tick(Duration::from_secs(30));
    }

    let err = start
        .await
        .expect("start task did not panic")
        .expect_err("boot deadline rejects start when nothing beacons");
    let (class, detail) = expect_vm_class(err);

    match class {
        VmStartFailure::BootDeadlineExceeded { deadline_ms, console_tail } => {
            assert_eq!(deadline_ms, 30_000, "the real configured deadline, in milliseconds");
            assert_eq!(
                console_tail.as_deref(),
                Some("[    0.78] Run /sbin/init as init process\npanic: no init"),
                "the LIVE console tail must be captured, not reconstructed from timeout text",
            );
        }
        other => panic!("expected BootDeadlineExceeded, got {other:?}"),
    }
    assert!(
        !detail.contains("elapsed with no beacon"),
        "the captured console output is the diagnostic, not the timeout sentence: {detail}",
    );

    // The deadline arm still cleans up (§D3's most leak-prone arm).
    let run_dir = VmRunDir::for_alloc(&run_dir_root, &alloc);
    assert!(!run_dir.path().exists(), "the deadline arm must remove the run directory");
}

/// The same rejected start driven first as an initial start and then as a
/// restart exposes byte-identical cause/detail pairs.
/// Outcome anchor: DISCUSS Elevator Pitch
/// CONTRACT_SHAPE: bounded-change.
#[allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]
#[tokio::test]
async fn initial_and_restart_start_expose_identical_cause_and_detail_pairs() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    // Delete the configured rootfs so BOTH attempts fail identically.
    std::fs::remove_file(fixture_rootfs_path(&tmp)).expect("remove the configured rootfs master");
    let configured = fixture_rootfs_path(&tmp).display().to_string();
    let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    let (driver, _clock, _fs, _host_state, _beacon) =
        build_driver(&sim, Arc::new(sim.clone()), layout).await;
    let alloc = AllocationId::new("alloc-restart-parity").expect("valid alloc id");
    let spec = build_spec(&alloc, &tmp, 0);
    // A restart is a second launch of the allocation: placement hands it a
    // fresh lease (CID-NOCLAIM), so it carries its own transport.
    let restart_spec = build_spec(&alloc, &tmp, 0);

    let first = expect_vm_class(
        driver
            .start(&spec, &overdrive_sim::adapters::SimLaunchSupersession::new())
            .await
            .expect_err("initial start rejects"),
    );
    driver.release_supervision(&alloc);
    let second = expect_vm_class(
        driver
            .start(&restart_spec, &overdrive_sim::adapters::SimLaunchSupersession::new())
            .await
            .expect_err("restart start rejects"),
    );
    driver.release_supervision(&alloc);

    assert_eq!(
        first.0,
        VmStartFailure::RootfsNotFound { path: configured },
        "the initial start names the exact configured rootfs path",
    );
    assert_eq!(first, second, "initial and restart starts must persist identical cause/detail");
}

/// CONTRACT_SHAPE: bounded-change.
/// Outcome anchor: DISCUSS Elevator Pitch
#[allow(
    clippy::doc_markdown,
    clippy::too_many_lines,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]
#[tokio::test]
async fn duplicate_start_request_is_rejected_without_replacement_cross_ownership_or_leak() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    let run_dir_root = layout.run_dir_root.clone();
    let clone_staging = layout.clone_staging_dir.clone();
    let clone_index = layout.clone_index_dir.clone();
    let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    let target = AllocationId::new("alloc-duplicate-target").expect("valid target id");
    let sibling = AllocationId::new("alloc-duplicate-sibling").expect("valid sibling id");
    let (entered_tx, entered_rx) = oneshot::channel();
    let barrier_vmm = Arc::new(CreateBarrierVmm {
        inner: sim.clone(),
        target: target.clone(),
        entered: Mutex::new(Some(entered_tx)),
        release: Semaphore::new(0),
        create_calls: AtomicUsize::new(0),
    });
    let (driver, clock, cgroup_fs, host_state, beacon) =
        build_driver(&sim, barrier_vmm.clone(), layout).await;
    let target_spec = build_spec(&target, &tmp, 0);
    let sibling_spec = build_spec(&sibling, &tmp, 1);
    // A duplicate request is a second launch request for the target: it
    // carries its own transport (the target.s leased CID).
    let duplicate_spec = || build_spec(&target, &tmp, 0);
    seed_scope(&host_state, &target);
    seed_scope(&host_state, &sibling);

    let (sibling_handle, _sibling_beacon) = start_ready(&driver, &sibling_spec, &beacon).await;
    let sibling_pid = sibling_handle.pid.expect("sibling start returns a VMM pid");
    let target_task_driver = driver.clone();
    let target_task_spec = target_spec.clone();
    let target_task = tokio::spawn(async move {
        target_task_driver
            .start(&target_task_spec, &overdrive_sim::adapters::SimLaunchSupersession::new())
            .await
    });
    entered_rx.await.expect("target start reaches the deterministic create barrier");

    let starting_claims = driver.live_allocations().expect("VM driver reports claims");
    let starting_cgroups = cgroup_fs.snapshot();
    let starting_run_tree = artifact_tree(&run_dir_root);
    let starting_clone_tree = artifact_tree(&clone_staging);
    let starting_index_tree = artifact_tree(&clone_index);
    assert_eq!(barrier_vmm.create_calls.load(Ordering::SeqCst), 2);
    assert!(sim.is_live(sibling_pid), "the sibling is the sole created process at the barrier");
    assert!(
        !sim.is_live(sibling_pid + 1),
        "the target process is not created before the barrier releases"
    );

    let duplicate = driver
        .start(&duplicate_spec(), &overdrive_sim::adapters::SimLaunchSupersession::new())
        .await
        .expect_err("a second start while the first is Starting is rejected");
    let rejection = expect_rejection(duplicate);
    assert!(
        matches!(
            rejection.class,
            DriverStartClass::Vm(VmStartFailure::AllocationAlreadyOwned { ref alloc })
                if alloc == &target
        ),
        "duplicate ownership must carry the allocation identity structurally: {:?}",
        rejection.class
    );
    assert!(
        rejection.detail.contains("already has an active VM"),
        "the stable detail identifies the ownership conflict: {}",
        rejection.detail
    );
    assert_eq!(
        driver.live_allocations().expect("VM driver reports claims"),
        starting_claims,
        "the Starting duplicate cannot replace either claim"
    );
    assert_eq!(cgroup_fs.snapshot(), starting_cgroups, "Starting cgroups are byte-exact");
    assert_eq!(artifact_tree(&run_dir_root), starting_run_tree, "Starting run tree is exact");
    assert_eq!(artifact_tree(&clone_staging), starting_clone_tree, "Starting clone tree is exact");
    assert_eq!(artifact_tree(&clone_index), starting_index_tree, "Starting index tree is exact");
    assert_eq!(barrier_vmm.create_calls.load(Ordering::SeqCst), 2, "no replacement create");
    assert!(sim.is_live(sibling_pid), "the independent sibling remains live");

    barrier_vmm.release.add_permits(1);
    let _target_beacon = beacon.dial_ready(&target_spec).await;
    let target_handle = target_task
        .await
        .expect("target start task did not panic")
        .expect("original target start completes");
    driver.release_for_exit_emission(&target_handle).await;
    let target_pid = target_handle.pid.expect("VM start returns a VMM pid");

    let live_claims = driver.live_allocations().expect("VM driver reports claims");
    let live_cgroups = cgroup_fs.snapshot();
    let live_run_tree = artifact_tree(&run_dir_root);
    let live_clone_tree = artifact_tree(&clone_staging);
    let live_index_tree = artifact_tree(&clone_index);
    let live_duplicate = expect_rejection(
        driver
            .start(&duplicate_spec(), &overdrive_sim::adapters::SimLaunchSupersession::new())
            .await
            .expect_err("a duplicate Live start is rejected"),
    );
    assert!(matches!(
        live_duplicate.class,
        DriverStartClass::Vm(VmStartFailure::AllocationAlreadyOwned { ref alloc }) if alloc == &target
    ));
    assert_eq!(driver.live_allocations(), Some(live_claims));
    assert_eq!(cgroup_fs.snapshot(), live_cgroups, "Live cgroups are byte-exact");
    assert_eq!(artifact_tree(&run_dir_root), live_run_tree, "Live run tree is exact");
    assert_eq!(artifact_tree(&clone_staging), live_clone_tree, "Live clone tree is exact");
    assert_eq!(artifact_tree(&clone_index), live_index_tree, "Live index tree is exact");
    assert_eq!(
        barrier_vmm.create_calls.load(Ordering::SeqCst),
        2,
        "Live duplicate does not create"
    );
    assert!(sim.is_live(target_pid), "the original target remains live");
    assert!(sim.is_live(sibling_pid), "the sibling remains live");

    stop_ready(&driver, &target_handle, &clock).await;
    stop_ready(&driver, &sibling_handle, &clock).await;
    driver.release_supervision(&target);
    driver.release_supervision(&sibling);
    assert_eq!(driver.live_allocations(), Some(Vec::new()));
    assert!(!sim.is_live(target_pid));
    assert!(!sim.is_live(sibling_pid));
    assert!(!host_state.has_scope(&target), "ordinary stop removes the target scope");
    assert!(!host_state.has_scope(&sibling), "ordinary stop removes the sibling scope");
    assert!(!VmRunDir::for_alloc(&run_dir_root, &target).path().exists());
    assert!(!VmRunDir::for_alloc(&run_dir_root, &sibling).path().exists());
}

/// CONTRACT_SHAPE: bounded-change.
/// Outcome anchor: DISCUSS Elevator Pitch
#[allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]
#[allow(
    clippy::too_many_lines,
    reason = "one scenario: the sibling baseline, two failed starts, and every preserved fact"
)]
#[tokio::test]
async fn failed_start_cleanup_twice_converges_to_the_same_residue_free_state() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    let run_dir_root = layout.run_dir_root.clone();
    let clone_staging = layout.clone_staging_dir.clone();
    let clone_index = layout.clone_index_dir.clone();
    let layout_cgroup_root = layout.cgroup_root.clone();
    let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    let (driver, clock, cgroup_fs, host_state, beacon) =
        build_driver(&sim, Arc::new(sim.clone()), layout).await;
    let sibling = AllocationId::new("alloc-cleanup-twice-sibling").expect("valid sibling id");
    let target = AllocationId::new("alloc-cleanup-twice-target").expect("valid target id");
    let sibling_spec = build_spec(&sibling, &tmp, 0);
    seed_scope(&host_state, &sibling);
    let (sibling_handle, _sibling_beacon) = start_ready(&driver, &sibling_spec, &beacon).await;
    let sibling_pid = sibling_handle.pid.expect("sibling VMM pid");
    let sibling_claims = driver.live_allocations().expect("VM driver reports claims");
    // The sibling's own cgroup subtree. The target's leftover directories are the platform's to
    // remove through `kill_scope`, not the driver's, so only the sibling's entries are compared.
    let sibling_scope = CgroupPath::for_alloc(&sibling).resolve(&layout_cgroup_root);
    let sibling_subtree = || {
        cgroup_fs
            .snapshot()
            .into_iter()
            .filter(|(path, _)| path.starts_with(&sibling_scope))
            .collect::<Vec<_>>()
    };
    let sibling_cgroups = sibling_subtree();
    // Every cgroup entry outside the sibling's and the target's own subtrees: the shared parents.
    // A failed start and its cleanup touch nothing else.
    let target_scope = CgroupPath::for_alloc(&target).resolve(&layout_cgroup_root);
    let outside_both = || {
        cgroup_fs
            .snapshot()
            .into_iter()
            .filter(|(path, _)| {
                !path.starts_with(&sibling_scope) && !path.starts_with(&target_scope)
            })
            .collect::<Vec<_>>()
    };
    let target_subtree = || {
        cgroup_fs
            .snapshot()
            .into_iter()
            .filter(|(path, _)| path.starts_with(&target_scope))
            .collect::<Vec<_>>()
    };
    let outside_both_before = outside_both();
    let mut target_subtrees = Vec::new();

    std::fs::remove_file(fixture_rootfs_path(&tmp)).expect("remove target rootfs master");
    let target_plan =
        RootfsPlan::for_alloc(fixture_rootfs_path(&tmp), 0, &target, &clone_staging, &clone_index);

    let mut residue_snapshots = Vec::new();
    for attempt in 1..=2 {
        // Each attempt starts from a platform that holds the target's scope again.
        seed_scope(&host_state, &target);
        // Every fresh start is its own launch with its own transport.
        let target_spec = build_spec(&target, &tmp, 1);
        let failure = expect_rejection(
            driver
                .start(&target_spec, &overdrive_sim::adapters::SimLaunchSupersession::new())
                .await
                .expect_err("the missing rootfs rejects every fresh start"),
        );
        assert!(
            matches!(failure.class, DriverStartClass::Vm(VmStartFailure::RootfsNotFound { .. })),
            "attempt {attempt} retains the production rootfs classification"
        );
        let residue = (
            VmRunDir::for_alloc(&run_dir_root, &target).path().exists(),
            target_plan.clone_dest().exists(),
            target_plan.index_link().exists(),
            host_state.has_scope(&target),
            driver.live_allocations().expect("VM driver reports claims").contains(&target),
        );
        assert_eq!(
            residue,
            (false, false, false, false, true),
            "attempt {attempt} removes every VM resource while retaining only the disposition-authorship claim"
        );
        driver.release_supervision(&target);
        assert_eq!(
            driver.live_allocations().expect("VM driver reports claims"),
            sibling_claims,
            "attempt {attempt} preserves independent supervision"
        );
        assert_eq!(
            sibling_subtree(),
            sibling_cgroups,
            "attempt {attempt} preserves the independent cgroup exactly"
        );
        assert_eq!(
            outside_both(),
            outside_both_before,
            "attempt {attempt} touches no cgroup entry outside the sibling's subtree beyond the \
             target's own"
        );
        target_subtrees.push(target_subtree());
        assert!(host_state.has_scope(&sibling), "attempt {attempt} preserves the sibling's scope");
        assert!(sim.is_live(sibling_pid), "attempt {attempt} preserves the sibling VMM");
        residue_snapshots.push(residue);
    }
    assert_eq!(
        residue_snapshots[0], residue_snapshots[1],
        "replaying failed-start cleanup is convergent"
    );
    assert_eq!(
        target_subtrees[0], target_subtrees[1],
        "replaying failed-start cleanup leaves the target's own cgroup entries unchanged"
    );

    stop_ready(&driver, &sibling_handle, &clock).await;
    driver.release_supervision(&sibling);
}

/// Every non-OK VM start arm leaves no VMM process, cgroup scope, per-launch
/// rootfs clone, or run directory. Its supervision claim remains only until
/// the action shim resolves the Failed disposition write.
/// Outcome anchor: DISCUSS Elevator Pitch
/// CONTRACT_SHAPE: bounded-change.
#[allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]
#[tokio::test]
async fn every_vm_start_rejection_leaves_no_vm_resources() {
    // Three genuinely different rejection arms: pre-provision preflight,
    // `Vmm::create` refusal, and the boot-race VMM-exit arm.
    for arm in ["preflight", "create", "early-exit"] {
        let tmp = TempDir::new().expect("tempdir");
        let layout = build_layout(&tmp);
        let run_dir_root = layout.run_dir_root.clone();
        let rootfs_master = fixture_rootfs_path(&tmp);

        let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
        let vmm: Arc<dyn Vmm> = match arm {
            "preflight" => {
                std::fs::remove_file(fixture_rootfs_path(&tmp)).expect("remove configured rootfs");
                Arc::new(sim.clone())
            }
            "create" => {
                sim.inject_create_failure();
                Arc::new(sim.clone())
            }
            _ => Arc::new(ExitsBeforeBeacon {
                exit: VmmExit { exit_code: Some(1), signal: None, stderr_tail: None },
            }),
        };

        let (driver, _clock, _fs, host_state, _beacon) = build_driver(&sim, vmm, layout).await;
        let alloc = AllocationId::new("alloc-cleanup").expect("valid alloc id");
        seed_scope(&host_state, &alloc);
        let err = driver
            .start(
                &build_spec(&alloc, &tmp, 0),
                &overdrive_sim::adapters::SimLaunchSupersession::new(),
            )
            .await
            .expect_err("start rejects");
        assert!(matches!(err, DriverError::StartRejected { .. }), "[{arm}] must reject");

        assert_eq!(
            driver.live_allocations(),
            Some(vec![alloc.clone()]),
            "[{arm}] the disposition-authorship claim remains held",
        );

        let run_dir = VmRunDir::for_alloc(&run_dir_root, &alloc);
        assert!(!run_dir.path().exists(), "[{arm}] the run directory must be removed");

        let master_bytes = std::fs::metadata(&rootfs_master).map_or(0, |m| m.len());
        let rootfs_plan = RootfsPlan::for_alloc(
            rootfs_master,
            master_bytes,
            &alloc,
            // Same staging dir the layout gives `VmDriver::start` (B1 fix): the
            // clone lands here, and the cleanup path must remove it from here.
            &tmp.path().join("clone-staging"),
            std::path::Path::new("/run/overdrive/vm/clone-index"),
        );
        assert!(
            !rootfs_plan.clone_dest().exists(),
            "[{arm}] the per-launch rootfs clone must be removed",
        );

        assert!(!host_state.has_scope(&alloc), "[{arm}] the scope must be removed");

        if arm != "preflight" {
            assert!(!sim.is_live(1_000_000), "[{arm}] no hypervisor process may survive");
        }
        driver.release_supervision(&alloc);
        assert_eq!(driver.live_allocations(), Some(Vec::new()));
    }
}

/// Outcome anchor: DISCUSS Elevator Pitch
/// CONTRACT_SHAPE: bounded-change.
#[allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]
#[tokio::test]
async fn run_directory_create_failure_attempts_the_complete_known_cleanup_partition() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    std::fs::write(&layout.run_dir_root, b"not a directory")
        .expect("make the run-directory root non-traversable");
    let alloc = AllocationId::new("alloc-run-dir-create-failure").expect("valid alloc id");
    let (driver, _clock, _fs, host_state, _beacon) = build_driver(
        &SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new())),
        Arc::new(SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()))),
        layout.clone(),
    )
    .await;
    host_state.script_kill_scope_failure(std::io::ErrorKind::PermissionDenied);

    let failure = expect_rejection(
        driver
            .start(
                &build_spec(&alloc, &tmp, 0),
                &overdrive_sim::adapters::SimLaunchSupersession::new(),
            )
            .await
            .expect_err("run-directory creation must reject"),
    );

    assert_eq!(failure.class, DriverStartClass::Unclassified { driver: DriverType::Vm });
    for expected in [
        "primary rejection:",
        "create VM run directory:",
        "cgroup scope kill:",
        "run directory remove:",
    ] {
        assert!(failure.detail.contains(expected), "missing `{expected}` in {}", failure.detail);
    }
    assert_eq!(
        driver.live_allocations(),
        Some(vec![alloc.clone()]),
        "the disposition claim survives total cleanup until Failed is authored",
    );
    driver.release_supervision(&alloc);
}

/// Outcome anchor: DISCUSS Elevator Pitch
/// CONTRACT_SHAPE: bounded-change.
#[allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]
#[tokio::test]
async fn cgroup_create_failure_attempts_cleanup_and_removes_the_run_directory() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    let alloc = AllocationId::new("alloc-cgroup-create-failure").expect("valid alloc id");
    let scope_dir = CgroupPath::for_alloc(&alloc).resolve(&layout.cgroup_root);
    let run_dir = VmRunDir::for_alloc(&layout.run_dir_root, &alloc);
    let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    let (driver, _clock, cgroup_fs, host_state, _beacon) =
        build_driver(&sim, Arc::new(sim.clone()), layout).await;
    cgroup_fs.inject_error(SimOp::CreateDir, scope_dir, std::io::ErrorKind::PermissionDenied);
    host_state.script_kill_scope_failure(std::io::ErrorKind::PermissionDenied);

    let failure = expect_rejection(
        driver
            .start(
                &build_spec(&alloc, &tmp, 0),
                &overdrive_sim::adapters::SimLaunchSupersession::new(),
            )
            .await
            .expect_err("cgroup creation must reject"),
    );

    assert_eq!(failure.class, DriverStartClass::Unclassified { driver: DriverType::Vm });
    for expected in ["primary rejection:", "create workload scope:", "cgroup scope kill:"] {
        assert!(failure.detail.contains(expected), "missing `{expected}` in {}", failure.detail);
    }
    assert!(!run_dir.path().exists(), "cleanup removes the pre-cgroup run directory");
    assert!(!sim.is_live(1_000_000), "the cgroup-create arm never starts a VMM");
    assert_eq!(driver.live_allocations(), Some(vec![alloc.clone()]));
    driver.release_supervision(&alloc);
}

/// A start that is rejected for a NON-absence reason must not be
/// relabelled as absence. Guards the `.claude/rules/development.md`
/// § Errors discipline at the one boundary where a wrong diagnosis sends
/// an operator to check the wrong thing entirely.
#[tokio::test]
async fn a_permission_error_is_never_reported_as_a_missing_artifact() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    let vmm = FailsCreate {
        make: Box::new(|| {
            VmmError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Permission denied (os error 13)",
            ))
        }),
    };
    let (driver, _clock, _fs, _host_state, _beacon) = build_driver(
        &SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new())),
        Arc::new(vmm),
        layout,
    )
    .await;
    let alloc = AllocationId::new("alloc-eacces").expect("valid alloc id");

    let err = driver
        .start(&build_spec(&alloc, &tmp, 0), &overdrive_sim::adapters::SimLaunchSupersession::new())
        .await
        .expect_err("io failure rejects start");
    let failure = expect_rejection(err);

    assert!(
        matches!(failure.class, DriverStartClass::Unclassified { driver: DriverType::Vm }),
        "a permission failure must reach the unknown fallback, never an absence class: {:?}",
        failure.class,
    );
    assert!(
        failure.detail.contains("Permission denied"),
        "the real cause must survive in the diagnostic: {}",
        failure.detail,
    );
}

/// Counts `Vmm::create` calls; everything else is the inner `SimVmm`.
struct CreateCountingVmm {
    inner: SimVmm,
    create_calls: Arc<AtomicUsize>,
}

#[async_trait]
impl Vmm for CreateCountingVmm {
    fn kind(&self) -> &'static str {
        "create-counting-sim"
    }

    async fn probe(&self) -> std::result::Result<(), VmmProbeError> {
        Ok(())
    }

    async fn create(&self, config: &VmConfig, cid: GuestCid) -> VmmResult<VmProcess> {
        self.create_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.create(config, cid).await
    }

    async fn terminate(&self, control: &VmControl, grace: Duration) -> VmmResult<VmTermination> {
        self.inner.terminate(control, grace).await
    }
}

/// Gate G-2 (ADR-0371): an opted-in launch on a driver whose node does not declare nested
/// virtualization is rejected with the named cause, before any claim, run directory, scope or
/// `Vmm::create`; the check follows the transport check.
/// CONTRACT_SHAPE: bounded-change.
#[allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]
#[tokio::test]
async fn opted_in_start_on_a_node_without_the_declaration_is_refused_before_any_effect() {
    let tmp = TempDir::new().expect("tempdir");
    let layout = build_layout(&tmp);
    let run_dir_root = layout.run_dir_root.clone();
    let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    let create_calls = Arc::new(AtomicUsize::new(0));
    let vmm = CreateCountingVmm { inner: sim.clone(), create_calls: Arc::clone(&create_calls) };
    let (driver, _clock, _fs, host_state, _beacon) =
        build_driver(&sim, Arc::new(vmm), layout).await;
    let alloc = AllocationId::new("alloc-nested-refused").expect("valid alloc id");
    seed_scope(&host_state, &alloc);

    let opted_in = |mut spec: AllocationSpec| {
        let DriverPayload::Vm(payload) = &mut spec.driver;
        payload.nested_virtualization = true;
        spec
    };

    // The transport check comes first: an opted-in spec with no transport is the transport defect.
    let mut no_transport = opted_in(build_spec(&alloc, &tmp, 0));
    no_transport.transport = None;
    let err = driver
        .start(&no_transport, &overdrive_sim::adapters::SimLaunchSupersession::new())
        .await
        .expect_err("a spec with no transport is rejected");
    assert!(
        matches!(err, DriverError::GuestTransportMissing { .. }),
        "the transport check precedes the nested gate: {err:?}",
    );

    let err = driver
        .start(
            &opted_in(build_spec(&alloc, &tmp, 0)),
            &overdrive_sim::adapters::SimLaunchSupersession::new(),
        )
        .await
        .expect_err("an opted-in launch on an undeclared node is refused");
    let (class, _detail) = expect_vm_class(err);

    assert_eq!(class, VmStartFailure::NestedNotOffered);
    assert_eq!(create_calls.load(Ordering::SeqCst), 0, "no guest was created");
    assert_eq!(driver.live_allocations(), Some(Vec::new()), "nothing was claimed");
    assert!(
        !VmRunDir::for_alloc(&run_dir_root, &alloc).path().exists(),
        "no run directory was created",
    );
    assert!(host_state.has_scope(&alloc), "the refused launch touched no cgroup scope");
}
