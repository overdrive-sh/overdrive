//! Tier-3 acceptance — `Vmm` adapter equivalence (S-VM-90) plus the
//! `VmFixture` fail-loudly / idempotent-re-run smoke assertions (roadmap
//! step 01-06 AC6 — these have no test anywhere else in the roadmap).
//!
//! Gated `integration-tests,kvm-tests` (see `tests/integration.rs`) —
//! real Cloud Hypervisor boot needs `x86_64` + nested KVM, which this
//! workspace's Lima (arm64) cannot provide. Run via:
//!
//! ```text
//! cargo xtask metal run -- cargo nextest run -p overdrive-host \
//!   --features integration-tests,kvm-tests -E 'binary(integration)'
//! ```
//!
//! Per Mandate 9 (`nw-tdd-methodology`): this is a FIXED, hand-enumerated
//! call sequence at layer 3+ — `@example`, not `@property`.

#![allow(clippy::unused_async)]
#![allow(
    clippy::doc_markdown,
    reason = "per-test CONTRACT_SHAPE declarations are machine-readable repository contracts"
)]

use std::num::NonZeroU8;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use overdrive_core::AllocationId;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::guest_transport::{GUEST_CID_BASE, GuestCid};
use overdrive_core::traits::vmm::{VmControl, VmTermination, Vmm};
use overdrive_core::vm::config::{
    HostArch, KERNEL_MAGIC_WINDOW, KernelCmdline, KernelImage, MemoryPlan, OVERDRIVE_VMM_UID,
    RootfsPlan, VmConfig, VmConfinement, VmRunDir,
};
use overdrive_host::CloudHypervisorVmm;
use overdrive_sim::SimVmm;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{VmFixture, VmFixtureError, default_staging_root};
use serial_test::serial;

/// Small guest RAM — keeps every real boot in this suite light. Matches
/// the smallest point `MemoryPlan::derive`'s own measurement table
/// covers (128 MiB).
const GUEST_BYTES: u64 = 128 * 1024 * 1024;

/// The leased guest CID `GUEST_CID_BASE + offset` of one launch (CID-NOCLAIM):
/// the value `Vmm::create` puts on the `--vsock` argument. No claim is taken;
/// the VMM opens the device itself.
fn cid(offset: u32) -> GuestCid {
    GuestCid::new(GUEST_CID_BASE + offset).expect("an in-range guest CID")
}

fn read_kernel_header(path: &Path) -> Vec<u8> {
    use std::io::Read;
    let file = std::fs::File::open(path).expect("open staged kernel for header read");
    let mut buf = Vec::new();
    file.take(KERNEL_MAGIC_WINDOW as u64).read_to_end(&mut buf).expect("read kernel header");
    buf
}

fn validated_kernel(fixture: &VmFixture) -> KernelImage {
    let header = read_kernel_header(&fixture.kernel_path);
    KernelImage::validate(fixture.kernel_path.clone(), HostArch::X86_64, &header)
        .expect("fixture-staged kernel validates for x86_64")
}

fn sample_confinement() -> VmConfinement {
    VmConfinement::confined(super::production_vmm_identity(), 1024)
}

/// Build a real, fully-resolved `VmConfig` sharing `fixture`'s staged
/// kernel/rootfs. `alloc_suffix` controls the allocation id (and
/// therefore the derived rootfs clone destination + cgroup scope +
/// run-dir path) — callers reuse the SAME suffix across two calls to
/// exercise the "replace a stale clone destination" edge case.
fn sample_vm_config(fixture: &VmFixture, run_root: &Path, alloc_suffix: &str) -> VmConfig {
    // The supplied parent is fixture-owned; the production adapter owns only
    // the allocation child. Preserve its caller's uid and grant group traversal.
    std::fs::create_dir_all(run_root).expect("create invocation-owned run parent");
    std::os::unix::fs::chown(run_root, None, Some(OVERDRIVE_VMM_UID))
        .expect("give the production VMM group traversal through its run parent");
    std::fs::set_permissions(run_root, std::fs::Permissions::from_mode(0o710))
        .expect("set invocation-owned run parent traversal mode");
    let alloc = AllocationId::new(alloc_suffix).expect("valid alloc id");
    let master_bytes = std::fs::metadata(&fixture.rootfs_path).expect("stat staged rootfs").len();
    VmConfig {
        nested_virtualization: false,
        volume: None,
        alloc: alloc.clone(),
        kernel: validated_kernel(fixture),
        rootfs: RootfsPlan::for_alloc(
            fixture.rootfs_path.clone(),
            master_bytes,
            &alloc,
            // Vmm-level test: the clone (FICLONE) is what's exercised. Stage it
            // on the master's OWN filesystem — `run_root` is under the fixture's
            // reflink-capable staging root, so FICLONE is intra-fs (a foreign-fs
            // staging dir is the EXDEV fail-closed path, not this sequence).
            // ADR-0082 2026-08-18 fourth amendment: the clone lives in a
            // platform-owned staging dir, never beside the operator's master.
            run_root,
            // The index link is `VmDriver`'s concern, so this dir is inert here.
            std::path::Path::new("/run/overdrive/vm/clone-index"),
        ),
        cmdline: KernelCmdline::platform_default(HostArch::X86_64),
        memory: MemoryPlan::derive(GUEST_BYTES),
        vcpus: NonZeroU8::new(1).expect("1 is nonzero"),
        run_dir: VmRunDir::for_alloc(run_root, &alloc),
        confinement: sample_confinement(),
        cgroup_scope: CgroupPath::for_alloc(&alloc),
    }
}

/// The shared call sequence S-VM-90 drives against BOTH adapters: probe
/// (idempotent) -> create with `netns == None` (not an error) ->
/// terminate with a real grace window -> terminate again on the
/// now-dead VMM (idempotent `Ok(Killed)`) -> create again over the SAME
/// alloc id (replaces the stale clone destination, never adopts it) ->
/// terminate with `grace == ZERO` (immediate kill).
async fn drive_shared_sequence(vmm: &dyn Vmm, fixture: &VmFixture, run_root: &Path) {
    vmm.probe().await.expect("probe succeeds against a capable substrate");
    vmm.probe().await.expect("probe is idempotent -- second call also succeeds, no residue");

    let config_a = sample_vm_config(fixture, run_root, "vmmeq-a");
    std::fs::create_dir_all(config_a.run_dir.path()).expect("create run dir");
    let _scope_a = super::VmScope::create(&config_a);
    let clone_dest = config_a.rootfs.clone_dest().to_path_buf();

    let proc1 =
        vmm.create(&config_a, cid(0x0310)).await.expect("create succeeds with netns == None");
    assert!(clone_dest.exists(), "the rootfs clone destination must exist after create()");

    // At this (process-half) layer EITHER outcome is valid: the guest never
    // beacons in step 01-06's scope, so a real, un-beaconed CH process may
    // legitimately land in `ExitedWithinGrace` or `Killed` within the grace
    // window, and this call site cannot predict which. This step only
    // asserts that `terminate()` SUCCEEDS (see the `.expect(...)` below);
    // the discriminating assertions on WHICH variant comes back live on
    // `outcome_again` and `zero_grace_outcome` further down (both assert
    // `Killed`).
    vmm.terminate(&proc1.control, Duration::from_secs(5))
        .await
        .expect("terminate succeeds against a live VMM");

    let outcome_again = vmm
        .terminate(&proc1.control, Duration::from_secs(5))
        .await
        .expect("terminate on an already-dead VMM is Ok, not an error");
    assert!(
        matches!(outcome_again, VmTermination::Killed),
        "an already-dead VMM must ALWAYS report Killed (idempotent), got {outcome_again:?}"
    );

    // Second create() over the SAME alloc id -- clone_dest is IDENTICAL to
    // config_a's, and still exists on disk from the run above. The edge
    // case: create() must REPLACE it, not adopt it untouched.
    let config_b = sample_vm_config(fixture, run_root, "vmmeq-a");
    assert_eq!(
        config_b.rootfs.clone_dest(),
        clone_dest.as_path(),
        "same alloc id must derive the same clone destination -- precondition for this edge case"
    );
    std::fs::create_dir_all(config_b.run_dir.path()).expect("create run dir (idempotent)");
    // The same allocation, so the same scope: it already exists and `create` joins it again.
    let _scope_b = super::VmScope::create(&config_b);
    let proc2 = vmm
        .create(&config_b, cid(0x0311))
        .await
        .expect("create replaces a stale clone destination");
    assert!(clone_dest.exists(), "the replaced clone destination must exist");

    let zero_grace_outcome = vmm
        .terminate(&proc2.control, Duration::ZERO)
        .await
        .expect("terminate with grace == ZERO kills immediately, with no await");
    assert!(
        matches!(zero_grace_outcome, VmTermination::Killed),
        "grace == ZERO must resolve to Killed, got {zero_grace_outcome:?}"
    );
}

/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
async fn vmm_equivalence_sim_vmm() {
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("fixture provisions on this host");
    let run_root = staging_root.join("run-sim");

    let vmm = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    drive_shared_sequence(&vmm, &fixture, &run_root).await;

    // create() removes its clone if the spawn fails -- SimVmm's injection
    // hook exercises the edge case the real adapter proves via a broken
    // binary path in the companion CH test below.
    let config = sample_vm_config(&fixture, &run_root, "vmmeq-fail");
    std::fs::create_dir_all(config.run_dir.path()).expect("create run dir");
    let clone_dest = config.rootfs.clone_dest().to_path_buf();
    vmm.inject_create_failure();
    let result = vmm.create(&config, cid(0x0312)).await;
    assert!(result.is_err(), "an injected spawn failure must surface as Err");
    assert!(
        !clone_dest.exists(),
        "create() must remove its clone when the spawn fails -- no partial artifact may remain"
    );
}

/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
async fn vmm_equivalence_cloud_hypervisor_vmm() {
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("fixture provisions on this host");
    let run_root = staging_root.join("run-ch");

    let vmm = CloudHypervisorVmm::new()
        .with_image_dir(staging_root.join("probe-image-dir"))
        .with_run_dir_root(staging_root.join("probe-run-dir-root"));
    drive_shared_sequence(&vmm, &fixture, &run_root).await;

    // create() removes its clone if the spawn fails -- exercised here via
    // a deliberately broken `cloud-hypervisor` binary path so
    // `Command::spawn` itself fails, after the FICLONE clone has already
    // succeeded.
    let broken =
        CloudHypervisorVmm::new().with_binary(PathBuf::from("/nonexistent/cloud-hypervisor"));
    let config = sample_vm_config(&fixture, &run_root, "vmmeq-fail-ch");
    std::fs::create_dir_all(config.run_dir.path()).expect("create run dir");
    let clone_dest = config.rootfs.clone_dest().to_path_buf();
    let result = broken.create(&config, cid(0x0313)).await;
    assert!(result.is_err(), "a broken cloud-hypervisor binary path must surface as Err");
    assert!(
        !clone_dest.exists(),
        "create() must remove its clone when the spawn fails -- no partial artifact may remain"
    );
}

// ---------------------------------------------------------------------
// VmFixture smoke -- fail-loudly-on-missing-prerequisite + idempotent
// re-run (roadmap step 01-06 AC6; no other test in the roadmap covers
// either behavior).
// ---------------------------------------------------------------------

/// Every directory in `PATH` EXCEPT the one containing `cloud-hypervisor`
/// — leaves `uname` / `mkfs.ext4` / `which` (every
/// OTHER tool `VmFixture::provision` needs) resolvable, so the ONLY
/// prerequisite this test deliberately breaks is `cloud-hypervisor`
/// itself.
fn path_without_cloud_hypervisor() -> String {
    let ch_dir = std::process::Command::new("which")
        .arg("cloud-hypervisor")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .and_then(|resolved| Path::new(&resolved).parent().map(Path::to_path_buf))
        .expect(
            "cloud-hypervisor must be resolvable via `which` on this host before we can hide it",
        );

    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|dir| Path::new(dir) != ch_dir.as_path())
        .collect::<Vec<_>>()
        .join(":")
}

#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
#[serial(env)]
async fn vm_fixture_provision_fails_loudly_on_a_broken_cloud_hypervisor_path() {
    let original_path = std::env::var_os("PATH");
    let broken_path = path_without_cloud_hypervisor();
    // SAFETY: `#[serial(env)]` guarantees exclusive access to `PATH` for
    // the duration of this test.
    unsafe {
        std::env::set_var("PATH", &broken_path);
    }

    let staging_root = std::env::temp_dir().join("overdrive-vmm-fail-loudly-test");
    let result = tokio::task::spawn_blocking(move || VmFixture::provision(&staging_root))
        .await
        .expect("blocking task did not panic");

    // SAFETY: restoring the pre-test PATH; still inside the
    // `#[serial(env)]` window.
    unsafe {
        match &original_path {
            Some(p) => std::env::set_var("PATH", p),
            None => std::env::remove_var("PATH"),
        }
    }

    let err =
        result.expect_err("provision must fail when cloud-hypervisor is unresolvable on PATH");
    assert!(
        matches!(err, VmFixtureError::CloudHypervisorMissing { .. }),
        "a broken cloud-hypervisor path must fail with a NAMED, actionable error -- never a \
         downstream timeout. got: {err:?}"
    );
}

#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
async fn vm_fixture_provision_is_idempotent_and_reuses_staged_artifacts() {
    let staging_root = default_staging_root();

    let first = VmFixture::provision(&staging_root).expect("first provision succeeds");
    let rootfs_mtime_before =
        std::fs::metadata(&first.rootfs_path).expect("stat rootfs").modified().expect("mtime");
    let kernel_mtime_before =
        std::fs::metadata(&first.kernel_path).expect("stat kernel").modified().expect("mtime");

    let second = VmFixture::provision(&staging_root)
        .expect("second provision succeeds (re-verify, not re-bake)");

    assert_eq!(first.kernel_path, second.kernel_path, "re-run must resolve the SAME kernel path");
    assert_eq!(first.rootfs_path, second.rootfs_path, "re-run must resolve the SAME rootfs path");

    let rootfs_mtime_after =
        std::fs::metadata(&second.rootfs_path).expect("stat rootfs").modified().expect("mtime");
    let kernel_mtime_after =
        std::fs::metadata(&second.kernel_path).expect("stat kernel").modified().expect("mtime");
    assert_eq!(
        rootfs_mtime_before, rootfs_mtime_after,
        "a second provision() must REUSE the staged rootfs image, not rebuild it"
    );
    assert_eq!(
        kernel_mtime_before, kernel_mtime_after,
        "a second provision() must REUSE the staged kernel, not re-stage it"
    );
}

// ---------------------------------------------------------------------
// Step 03-05 / DWD-24 — bounded VMM diagnostics equivalence.
// ---------------------------------------------------------------------

/// CONTRACT_SHAPE: bounded-change.
///
/// Repeated live reads and the terminal `VmmExit` projection observe ONE
/// bounded diagnostic stream: the live console tail and the final stderr tail
/// are coherent for both adapters.
///
/// This is what makes the boot-deadline arm trustworthy. If the live
/// snapshot and the terminal projection were assembled separately, an
/// operator reading a deadline failure and an operator reading the
/// eventual exit row would be told different things about one process.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
async fn vmm_live_console_tail_is_coherent_with_final_exit_stderr_tail_for_both_adapters() {
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("fixture provisions on this host");

    // --- SimVmm: scripted output, observed live and then finally. ---
    let sim_run_root = staging_root.join("run-sim-tail");
    let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    let scripted = "cloud-hypervisor: warn: vsock ready\ncloud-hypervisor: fatal: giving up";
    sim.inject_console_output(scripted.as_bytes().to_vec());
    sim.inject_exit(Some(3), None);

    let config = sample_vm_config(&fixture, &sim_run_root, "vmmeq-tail-sim");
    std::fs::create_dir_all(config.run_dir.path()).expect("create run dir");
    let mut process = sim.create(&config, cid(0x0314)).await.expect("sim create succeeds");

    // Repeated live reads are stable with no intervening append.
    let live_first = process.diagnostics.console_tail();
    let live_second = process.diagnostics.console_tail();
    assert_eq!(live_first, live_second, "two live reads with no append must be equal");
    assert_eq!(
        live_first.as_deref(),
        Some(scripted),
        "the live tail must render exactly what was captured",
    );

    sim.terminate(&process.control, Duration::ZERO).await.expect("terminate the sim process");
    let sim_exit = process.exit.recv().await.expect("the sim process reports its ending");
    assert_eq!(
        sim_exit.stderr_tail, live_first,
        "SimVmm's final stderr tail must be the SAME capture the live reader observed",
    );

    // --- CloudHypervisorVmm: a real process that really writes stderr. ---
    let ch_run_root = staging_root.join("run-ch-tail");
    let ch_config = sample_vm_config(&fixture, &ch_run_root, "vmmeq-tail-ch");
    std::fs::create_dir_all(ch_config.run_dir.path()).expect("create run dir");
    let _ch_scope = super::VmScope::create(&ch_config);
    let ch = CloudHypervisorVmm::new();
    let mut ch_process = ch.create(&ch_config, cid(0x0315)).await.expect("real CH spawns");

    let ch_exit = ch_process.exit.recv().await.expect("the real CH process reports its ending");
    let ch_live = ch_process.diagnostics.console_tail();
    assert_eq!(
        ch_exit.stderr_tail, ch_live,
        "CloudHypervisorVmm's final stderr tail must be the SAME capture the live reader \
         observes — a separately assembled tail is exactly the incoherence this guards",
    );
    let _ = ch.terminate(&ch_process.control, Duration::ZERO).await;
}

/// CONTRACT_SHAPE: bounded-change.
///
/// An early process exit retains its exact exit code, terminating signal, and
/// final stderr tail through both the `SimVmm` and real Cloud Hypervisor
/// adapters.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
async fn vmm_early_exit_preserves_code_signal_and_stderr_tail_for_both_adapters() {
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("fixture provisions on this host");

    // --- SimVmm: a scripted ending with an exact code and signal. ---
    let sim_run_root = staging_root.join("run-sim-early");
    let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    sim.inject_console_output(b"cloud-hypervisor: fatal: bad disk".to_vec());
    sim.inject_exit(Some(101), Some(11));

    let config = sample_vm_config(&fixture, &sim_run_root, "vmmeq-early-sim");
    std::fs::create_dir_all(config.run_dir.path()).expect("create run dir");
    let mut process = sim.create(&config, cid(0x0316)).await.expect("sim create succeeds");
    sim.terminate(&process.control, Duration::ZERO).await.expect("terminate the sim process");

    let sim_exit = process.exit.recv().await.expect("the sim process reports its ending");
    assert_eq!(sim_exit.exit_code, Some(101), "the scripted exit code must survive");
    assert_eq!(sim_exit.signal, Some(11), "the scripted terminating signal must survive");
    assert_eq!(
        sim_exit.stderr_tail.as_deref(),
        Some("cloud-hypervisor: fatal: bad disk"),
        "the captured stderr must survive alongside the code and signal",
    );

    // --- CloudHypervisorVmm: a REAL process ending, really observed. ---
    let ch_run_root = staging_root.join("run-ch-early");
    let ch_config = sample_vm_config(&fixture, &ch_run_root, "vmmeq-early-ch");
    std::fs::create_dir_all(ch_config.run_dir.path()).expect("create run dir");
    let _ch_scope = super::VmScope::create(&ch_config);
    let ch = CloudHypervisorVmm::new();
    let mut ch_process = ch.create(&ch_config, cid(0x0317)).await.expect("real CH spawns");

    // Kill it and observe the REAL reported ending — the adapter must
    // report a code or a signal, never silence.
    let _ = ch.terminate(&ch_process.control, Duration::ZERO).await;
    let ch_exit = ch_process.exit.recv().await.expect("the real CH process reports its ending");
    assert!(
        ch_exit.exit_code.is_some() || ch_exit.signal.is_some(),
        "a real ending must report a code or a signal, not silence: {ch_exit:?}",
    );
}

// ---------------------------------------------------------------------
// Node-local persistent volume (GH #348, ADR-0348, ADR-0352) — the
// `terminate` outcomes and scope membership on both adapters.
//
// `KilledNotReaped` cannot be produced by the real adapter on demand: it
// needs a process the kernel will not reap after SIGKILL, which only a
// held device or a failing disk gives. It is not faked here. The outcome
// and its late reap are covered on `SimVmm` alone, in
// `overdrive-sim` `tests/acceptance/sim_stuck_vm_contract.rs`, and on the
// real kernel by the held-scope fixture in `vm_host_state_scope_kill.rs`.
// ---------------------------------------------------------------------

/// A control handle for a process this adapter never spawned.
fn control_of_an_unknown_process() -> VmControl {
    VmControl { pid: u32::MAX - 1, api_socket: PathBuf::from("/nonexistent/never-spawned.sock") }
}

/// ADR-0348 item 4 ("an already-gone pid is `Ok(Killed)`"; "`terminate` is idempotent"). Owner
/// path: `Vmm::terminate`. Fault: a process neither adapter ever tracked. Oracle: `Killed` from
/// both, and `Killed` again for the same handle. Neither adapter signals a pid it does not own.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(host_pure)]
#[tokio::test]
async fn terminate_of_a_process_the_adapter_never_spawned_is_killed_on_both_adapters() {
    let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    let real = CloudHypervisorVmm::new();
    let control = control_of_an_unknown_process();

    for (kind, vmm) in [("sim", &sim as &dyn Vmm), ("real", &real as &dyn Vmm)] {
        for grace in [Duration::ZERO, Duration::from_secs(5)] {
            let outcome = vmm
                .terminate(&control, grace)
                .await
                .unwrap_or_else(|error| panic!("{kind}: an unknown pid is Ok, got {error:?}"));
            assert_eq!(
                outcome,
                VmTermination::Killed,
                "{kind}: an already-gone pid must report Killed with grace {grace:?}"
            );
        }
    }
}

/// ADR-0348 item 4 ("on `Ok(Killed)` the process is reaped"). Owner path: `Vmm::terminate` over a
/// live launch. Oracle: `Killed`; the exit watch reports an ending; the process is gone (the real
/// adapter's pid no longer exists, the sim's is neither live nor unreaped and holds no device).
/// `Killed` must mean reaped on both adapters.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
async fn a_killed_vmm_is_reaped_before_terminate_returns_on_both_adapters() {
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("fixture provisions on this host");

    // --- SimVmm ---
    let sim = SimVmm::new(std::sync::Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    let sim_config = sample_vm_config(&fixture, &staging_root.join("run-sim-reaped"), "vmmeq-rp-s");
    std::fs::create_dir_all(sim_config.run_dir.path()).expect("create run dir");
    let mut sim_process = sim.create(&sim_config, cid(0x0330)).await.expect("sim create");
    let sim_pid = sim_process.control.pid;

    let sim_outcome = sim
        .terminate(&sim_process.control, Duration::ZERO)
        .await
        .expect("terminate succeeds against a live sim VMM");

    assert_eq!(sim_outcome, VmTermination::Killed);
    assert!(!sim.is_live(sim_pid) && !sim.is_unreaped(sim_pid), "the sim VMM is reaped");
    assert!(sim.vsock_device_holders().is_empty(), "a reaped sim VMM holds no device");
    sim_process.exit.recv().await.expect("the reaped sim VMM reports its ending");

    // --- CloudHypervisorVmm ---
    let ch = CloudHypervisorVmm::new();
    let ch_config = sample_vm_config(&fixture, &staging_root.join("run-ch-reaped"), "vmmeq-rp-c");
    std::fs::create_dir_all(ch_config.run_dir.path()).expect("create run dir");
    let _ch_scope = super::VmScope::create(&ch_config);
    let mut ch_process = ch.create(&ch_config, cid(0x0331)).await.expect("real CH spawns");
    let ch_pid = ch_process.control.pid;

    let ch_outcome = ch
        .terminate(&ch_process.control, Duration::ZERO)
        .await
        .expect("terminate succeeds against a live VMM");

    assert_eq!(ch_outcome, VmTermination::Killed);
    assert!(
        !Path::new(&format!("/proc/{ch_pid}")).exists(),
        "Killed means reaped: the real VMM pid {ch_pid} must be gone when terminate returns"
    );
    ch_process.exit.recv().await.expect("the reaped real VMM reports its ending");
}

/// ADR-0352 ("`Vmm::create` creates the VMM process inside its allocation's scope"; "a member of
/// `config.cgroup_scope` until reaped"). Owner path: `CloudHypervisorVmm::create` over the real
/// cgroup root (`with_cgroup_root`). The driver makes the scope before `create`; the test plays
/// that part. Oracle: the VMM's pid is listed in the scope's `cgroup.procs` right after `create`.
/// The `SimVmm` half of the equivalence waits for a scope-membership observable on `SimVmm`.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
async fn a_created_vmm_is_a_member_of_its_scope_on_the_real_adapter() {
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("fixture provisions on this host");
    let config = sample_vm_config(&fixture, &staging_root.join("run-ch-member"), "vmmeq-member");
    std::fs::create_dir_all(config.run_dir.path()).expect("create run dir");
    let scope_dir = config.cgroup_scope.resolve(Path::new("/sys/fs/cgroup"));
    std::fs::create_dir_all(&scope_dir).expect("the driver creates the scope before create");

    let ch = CloudHypervisorVmm::new().with_cgroup_root(PathBuf::from("/sys/fs/cgroup"));
    let process = ch.create(&config, cid(0x0332)).await.expect("create into an existing scope");
    let pid = process.control.pid;
    let members = std::fs::read_to_string(scope_dir.join("cgroup.procs"))
        .expect("read the scope's cgroup.procs");
    ch.terminate(&process.control, Duration::ZERO).await.expect("terminate the VMM");
    std::fs::remove_dir(&scope_dir).expect("remove the emptied scope");

    assert!(
        members.lines().any(|line| line.trim() == pid.to_string()),
        "the VMM must be a member of config.cgroup_scope from create, \
         but pid {pid} is not in the scope's cgroup.procs: {members:?}"
    );
}

/// ADR-0352 ("a refused placement (a scope that is gone ...) fails `create` and creates no
/// process"). Owner path: `CloudHypervisorVmm::create` over the real cgroup root. Fault: the scope
/// directory does not exist. Oracle: `create` is `Err`; any process it did create is reaped before
/// the assertion so a failing run leaks nothing.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test]
async fn create_into_a_missing_scope_fails_on_the_real_adapter() {
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("fixture provisions on this host");
    let config = sample_vm_config(&fixture, &staging_root.join("run-ch-missing"), "vmmeq-missing");
    std::fs::create_dir_all(config.run_dir.path()).expect("create run dir");
    let scope_dir = config.cgroup_scope.resolve(Path::new("/sys/fs/cgroup"));
    assert!(!scope_dir.exists(), "precondition: no scope for this allocation");

    let ch = CloudHypervisorVmm::new().with_cgroup_root(PathBuf::from("/sys/fs/cgroup"));
    let result = ch.create(&config, cid(0x0333)).await;
    let refused = result.is_err();
    if let Ok(process) = result {
        ch.terminate(&process.control, Duration::ZERO).await.expect("terminate the stray VMM");
    }

    assert!(refused, "create into a scope that does not exist must fail, and it succeeded");
}
