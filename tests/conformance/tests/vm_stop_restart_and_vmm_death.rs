//! Slice 03 / AC-11 + AC-12 — exit classification is guest-authoritative,
//! never derived from the hypervisor's own exit status (AC-11, GH #42,
//! brief §105 / feature-delta `[D3]`), and the operator stop verb drives a
//! bounded graceful-shutdown sequence over the guest's beacon before any
//! hard kill (AC-12, ADR-0082 §D4).
//!
//! # What this file proves, and what it does NOT touch
//!
//! This is the **operator-facing Tier-3 proof** of the `[D3]` exit-
//! classification join. The classification machinery itself — the
//! guest-report-vs-VMM-signal join `classify_vm_exit`
//! (`crates/overdrive-worker/src/vm_driver.rs`), the
//! `ExitEvent → AllocStatusRow` mapping `exit_observer::classify`
//! (`crates/overdrive-control-plane/src/worker/exit_observer.rs`), and the
//! `WorkloadLifecycle` restart/backoff branch
//! (`crates/overdrive-reconcilers/src/workload_lifecycle.rs`) — is
//! **REUSED UNCHANGED** (feature-delta `[D3]` reuse rows 6/7/11/15;
//! `classify_vm_exit` itself landed at step 01-07). This step drives that
//! already-wired path end-to-end through the production operator surface —
//! a real in-process `overdrive serve` + `overdrive deploy` /
//! `overdrive job stop` direct handler calls (per `crates/overdrive-cli/
//! CLAUDE.md` § "Integration tests — no subprocess") against a REAL Cloud
//! Hypervisor VMM, under `cargo xtask metal run --` as root on a real
//! `x86_64+KVM` box (Lima on Apple Silicon has no nested KVM).
//!
//! No production file is modified by this step: it is a proof, not a build.
//!
//! # The north-star lie this file refuses (`[D3]`, intake precedent #3)
//!
//! The reference implementation derived `ExitKind` from the **host**
//! `cloud-hypervisor` process's `wait()` status — and a guest that boots,
//! runs, and powers off **cleanly exits the VMM `0`** regardless of what
//! happened inside it. Every VM would then report success. `[D3]` refuses
//! that in three distinct situations, none collapsed:
//!
//! | Situation | Honest classification | Scenario |
//! |---|---|---|
//! | Agent reported the guest's exit status | guest's `CleanExit` / `Crashed` | S-VM-44 (exit 0) |
//! | VMM exited with **no** agent report | `Crashed`, cause names the un-reported death | S-VM-42 (panic), S-VM-43 (host kill) |
//! | Operator stop | `intentional_stop`, no restart budget | S-VM-45 |
//!
//! # The scenarios (AC-11: S-VM-42..45; AC-12: S-VM-46..48)
//!
//! * **S-VM-42** — a guest that exits the hypervisor cleanly (`0`) WITHOUT
//!   ever beaconing READY lands `Failed / VmGuestExitUnreported`, never
//!   `Terminated` with a completed condition. `@mandatory:mutation_target`
//!   (K1 north star): a mutation collapsing the unreported-death arm into
//!   `CleanExit` must be killed. The fixture replaces `/sbin/init` with a
//!   static binary that `sync(2)`s and `reboot(POWER_OFF)`s immediately —
//!   the honest realisation of `[D3]`'s "boots, panics, powers off cleanly,
//!   VMM exits 0" row (a real guest kernel *panic* under `panic=1` reboots
//!   in a loop and never exits, which is S-VM-36's `VmBootDeadlineExceeded`
//!   — the load-bearing fixture property here is "VMM exits 0, no agent
//!   report", which a clean power-off-before-beacon produces deterministically).
//!
//! * **S-VM-43** — a hypervisor that is killed by the host (SIGKILL — the
//!   exact signal the kernel cgroup OOM killer delivers) after the guest is
//!   Running lands `Failed / WorkloadCrashedImmediately` — the SAME
//!   classification (via the SAME `exit_observer::classify`) and SAME
//!   `WorkloadLifecycle` run-once finalisation a crashed **process** Job
//!   receives, consuming NO restart budget (K5 crash treatment parity). Two
//!   design facts shape the observable here, and BOTH narrow the scenario's
//!   literal Gherkin:
//!   1. A *real* cgroup OOM of a correctly-`MemoryPlan`-padded VM is not
//!      deterministically inducible from guest behaviour (the padding exists
//!      precisely to prevent it), so the host-delivered kill *signal* is
//!      modelled directly; the `VmOutOfMemory` *diagnosis* is S-VM-19's
//!      separate concern, whereas S-VM-43's claim is purely that a host kill
//!      is a **crash**, not a clean exit.
//!   2. A microVM can back the supported workload kinds, including Service
//!      and a Job crash **finalises without restarting** by design (the
//!      run-once contract; `workload_lifecycle.rs` Job-kind natural-exit
//!      handler, `is_natural_exit`). So the Gherkin's "same *ceiling*, same
//!      *backoff curve*" sub-clause describes the Service restart-budget
//!      branch a VM never reaches; the observable **parity** is that a
//!      host-killed VM Job is treated *identically to a crashed process Job*
//!      — Failed, `WorkloadCrashedImmediately`, finalised run-once,
//!      `restart_count == 0` — through the SAME reconciler, with no
//!      VM-specific exit path. (Surfaced to acceptance-designer as a
//!      DISTILL crafter-note candidate on S-VM-43, mirroring S-VM-44's
//!      workspace-negative-clause note.)
//!
//! * **S-VM-44** — a guest whose command exits `0` and reports it over the
//!   beacon lands `Terminated` with `Stopped { by: Process }`, which
//!   `WorkloadLifecycle::classify_natural_exit_terminal` maps to
//!   `TerminalCondition::Completed { exit_code: 0 }`. The scenario's
//!   original second Then — "this is the ONLY path in the workspace to that
//!   terminal state" — is a workspace-negative claim no port-observable
//!   assertion can make (DISTILL crafter note); it is discharged as the
//!   `@mandatory:mutation_target` annotation on `[D3]`'s §105 join, whose
//!   COMPLEMENT is asserted by S-VM-42/S-VM-43 (a non-agent-reported exit
//!   does NOT reach this state) and S-VM-02 (a non-zero agent report does
//!   not either).
//!
//! * **S-VM-45** — an operator stop lands `Terminated` attributed to the
//!   operator/reconciler, NOT a crash, and consumes NO restart budget
//!   (`restart_count == 0`, `restart_budget.used == 0`).
//!
//! * **S-VM-46** (AC-12) — stopping a running VM drives ADR-0082 §D4's
//!   graceful-shutdown sequence (the `SHUTDOWN` write on the guest's
//!   already-open beacon, then the `Vmm::terminate` escalation) to
//!   `Terminated / Stopped { by: Operator }`, the SAME driver-agnostic
//!   terminal a stopped process workload reaches. The **first real
//!   evidence for the host→guest `SHUTDOWN` write** (the spike exercised
//!   guest→host only, `findings.md:2787`) — a mechanism proof, not a
//!   regression guard.
//!
//! * **S-VM-47** (AC-12, error path) — a guest that ignores the `SHUTDOWN`
//!   request (the shipped `overdrive-init` blocked on its long-lived child,
//!   never reaching its post-command `read_shutdown_or_eof`) is still
//!   stopped within the bounded grace (`VM_SHUTDOWN_REQUEST_DEADLINE` 2s +
//!   `VM_STOP_GRACE` 10s), escalated to `Vmm::terminate`'s SIGKILL, and
//!   lands the operator-stop terminal — NEVER `WorkloadCrashedImmediately`,
//!   even though the SIGKILL'd VMM is indistinguishable in isolation from
//!   S-VM-43's host kill.
//!
//! * **S-VM-48** (AC-12, edge case) — a VM whose guest MODIFIED its rootfs
//!   clone and was then RESTARTED boots from a fresh `FICLONE` copy of the
//!   operator's read-only master (the prior modification is absent), and the
//!   master file on the host is byte-unchanged. This scenario exercises a
//!   Job-kind VM, whose natural exit is final under its run-once contract.
//!   Therefore the replacement trigger is Platform Reclamation, not natural
//!   exit. The scenario proves the same observable invariant through Platform
//!   Reclamation followed by the corrective fresh-successor replacement: a reclaimed
//!   Job whose intent still stands is re-driven by `WorkloadLifecycle`, re-invoking
//!   `CloudHypervisorVmm::create`, whose per-launch `ficlone_rootfs` clones
//!   the read-only master afresh and never mutates it. A PROOF of that
//!   already-wired mechanism end to end, not a build (no production file is
//!   modified by this scenario either).
//!
//! # Where this runs
//!
//! Each test boots its own production server inside a disposable `cgroup-default`
//! guest (`GuestWorld`) and drives it only through the public API; the guest is
//! the isolation boundary, so no cross-test serialisation is declared. The
//! guest-control doubles (`GuestControlVmm`, `GuestControlBeacon`) are injected
//! through `NodeAdapters.vm.vmm` / `.beacon`.

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::missing_panics_doc,
    clippy::unwrap_used,
    clippy::expect_used,
    // real_uid/eff_uid/real_gid/eff_gid mirror /proc/<pid>/status's own
    // real/effective columns -- the names are intentionally parallel.
    clippy::similar_names
)]

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse};
use overdrive_core::TransitionReason;
use overdrive_core::guest_transport::GuestCid;
use overdrive_core::id::AllocationId;
use overdrive_core::traits::vmm::{
    Result as VmmResult, VmControl, VmProcess, VmTermination, Vmm, VmmProbeError,
};
use overdrive_core::transition_reason::StoppedBy;
use overdrive_core::vm::beacon::{BeaconConnKey, BeaconIo, BeaconSocket};
use overdrive_core::vm::config::{VmConfig, VmRunDir};
use overdrive_host::CloudHypervisorVmm;
use overdrive_system_conformance::PublicApi;
use overdrive_system_conformance::guest_world::{AdapterAdjust, BootOptions, GuestWorld};
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{
    VmFixture, build_spin_binary, default_staging_root, stage_rootfs_with_extra_binary,
};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt as _;

/// The node beacon and hypervisor ports a case replaces; they travel together.
struct VmPorts {
    vmm: Arc<dyn Vmm>,
    beacon: Arc<dyn BeaconIo>,
}

/// The adjustment that replaces `vm.vmm` / `vm.beacon` at every boot of a world.
fn replace_vm_ports(ports: VmPorts) -> AdapterAdjust {
    Arc::new(move |mut adapters| {
        adapters.vm.vmm = Arc::clone(&ports.vmm);
        adapters.vm.beacon = Arc::clone(&ports.beacon);
        adapters
    })
}

/// A submitted workload: the id the public API accepted it under.
struct Submitted {
    workload_id: String,
}

/// Submits one single-replica VM Job (`[job]`+`[vm]`+`[resources]`) through the
/// public API; each allocation sources its own kernel and rootfs from its `vm` block.
async fn deploy_vm_job(
    api: &PublicApi,
    id: &str,
    command: &str,
    kernel: &Path,
    rootfs: &Path,
) -> Submitted {
    let body = serde_json::json!({ "spec": {
        "kind": "job",
        "id": id,
        "replicas": 1,
        "resources": { "cpu": "500m", "memory": "128MiB" },
        "vm": { "command": command, "args": [], "kernel": kernel, "rootfs": rootfs },
    }});
    api.submit_workload(id, &body).await;
    Submitted { workload_id: id.to_owned() }
}

// ---------------------------------------------------------------------
// Polling — the row-selection rule and timeout message every scenario shares.
// ---------------------------------------------------------------------

async fn describe_once(api: &PublicApi, workload_id: &str) -> AllocStatusResponse {
    api.try_alloc_status(workload_id)
        .await
        .unwrap_or_else(|cause| panic!("workload status must succeed while polling: {cause}"))
}

struct StatePollOutcome {
    reached: bool,
    last: AllocStatusResponse,
}

async fn poll_until_state_outcome(
    api: &PublicApi,
    workload_id: &str,
    wanted: AllocStateWire,
    max_wait: Duration,
) -> StatePollOutcome {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let out = describe_once(api, workload_id).await;
        if out.rows.first().is_some_and(|row| row.state == wanted) {
            return StatePollOutcome { reached: true, last: out };
        }
        if tokio::time::Instant::now() >= deadline {
            return StatePollOutcome { reached: false, last: out };
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn poll_until_state(
    api: &PublicApi,
    workload_id: &str,
    wanted: AllocStateWire,
    max_wait: Duration,
) -> AllocStatusResponse {
    let outcome = poll_until_state_outcome(api, workload_id, wanted, max_wait).await;
    assert!(
        outcome.reached,
        "workload {workload_id} did not reach {wanted:?} within {max_wait:?}; last row: {:?}",
        outcome.last.rows.first(),
    );
    outcome.last
}

async fn poll_until_running(
    api: &PublicApi,
    workload_id: &str,
    max_wait: Duration,
) -> AllocStatusResponse {
    poll_until_state(api, workload_id, AllocStateWire::Running, max_wait).await
}

async fn poll_until_terminated(
    api: &PublicApi,
    workload_id: &str,
    max_wait: Duration,
) -> AllocStatusResponse {
    poll_until_state(api, workload_id, AllocStateWire::Terminated, max_wait).await
}

async fn poll_until_terminal(
    api: &PublicApi,
    workload_id: &str,
    max_wait: Duration,
) -> Option<AllocStatusResponse> {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let out = describe_once(api, workload_id).await;
        if out.rows.first().is_some_and(|row| {
            matches!(row.state, AllocStateWire::Terminated | AllocStateWire::Failed)
                && row.terminal.is_some()
        }) {
            return Some(out);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Polls until the first allocation row is `Failed`, recording EVERY state
/// observed along the way so a scenario can assert on the states the
/// allocation passed THROUGH (e.g. "never Running") and not merely on where
/// it landed.
async fn poll_until_failed_recording_states(
    api: &PublicApi,
    workload_id: &str,
    max_wait: Duration,
) -> (AllocStatusResponse, Vec<AllocStateWire>) {
    let deadline = tokio::time::Instant::now() + max_wait;
    let mut observed = Vec::new();
    loop {
        let out = describe_once(api, workload_id).await;
        if let Some(row) = out.rows.first() {
            if observed.last() != Some(&row.state) {
                observed.push(row.state);
            }
            if row.state == AllocStateWire::Failed {
                return (out, observed);
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "workload {workload_id} did not reach Failed within {max_wait:?}; observed: {observed:?}",
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn write_guest_script(tmp: &Path, name: &str, body: &str) -> PathBuf {
    let path = tmp.join(name);
    std::fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n"))
        .expect("write guest supervision script");
    let mut permissions = std::fs::metadata(&path).expect("stat guest script").permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("chmod guest script");
    path
}

fn build_exit_code_binary(tmp: &Path, exit_code: u8) -> PathBuf {
    let src = tmp.join(format!("exit{exit_code}.rs"));
    std::fs::write(&src, format!("fn main() {{ std::process::exit({exit_code}); }}"))
        .expect("write tiny exit-code source");
    let out = tmp.join(format!("exit{exit_code}"));
    rustc_static_musl(&src, &out);
    out
}

/// Cross-builds a static-musl PID-1 replacement that `sync(2)`s then
/// `reboot(2)`s with `LINUX_REBOOT_CMD_POWER_OFF` — a clean guest power-off
/// that never dials the beacon. Booted as `/sbin/init`, it makes
/// `cloud-hypervisor` exit `0` within a couple of seconds without the guest
/// ever reaching READY, which is exactly `start`'s three-way boot race
/// resolving on its VMM-exit arm → `VmStartFailure::GuestExitUnreported`.
///
/// The raw syscalls are issued by hand because a `rustc`-only cross-build
/// (no Cargo project) cannot pull the `libc` crate. x86_64-only, which the
/// fixture already is (`stage_kernel` rejects aarch64). `sync` before the
/// power-off flushes the rootfs so the run is deterministic; the trailing
/// `loop` guarantees the binary never *returns* from `main` (a PID-1 exit
/// would panic the kernel and, under `panic=1`, reboot-loop into
/// `VmBootDeadlineExceeded` instead — the wrong terminal).
fn build_poweroff_init_binary(tmp: &Path) -> PathBuf {
    let src = tmp.join("poweroff_init.rs");
    std::fs::write(
        &src,
        r#"fn main() {
    unsafe {
        // sync(2) — __NR_sync = 162 on x86_64.
        core::arch::asm!(
            "syscall",
            inlateout("rax") 162_usize => _,
            lateout("rcx") _,
            lateout("r11") _,
        );
        // reboot(magic1, magic2, cmd, arg) — __NR_reboot = 169 on x86_64.
        // magic1 = 0xfee1dead, magic2 = 672274793 (0x28121969),
        // cmd = LINUX_REBOOT_CMD_POWER_OFF = 0x4321fedc, arg = 0.
        core::arch::asm!(
            "syscall",
            inlateout("rax") 169_usize => _,
            in("rdi") 0xfee1dead_usize,
            in("rsi") 672274793_usize,
            in("rdx") 0x4321fedc_usize,
            in("r10") 0_usize,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    // Unreachable on success (the machine powers off); never let PID 1 exit.
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}
"#,
    )
    .expect("write the poweroff-init source");
    let out = tmp.join("poweroff_init");
    rustc_static_musl(&src, &out);
    out
}

/// The one `rustc` invocation every guest-binary helper here shares.
fn rustc_static_musl(src: &Path, out: &Path) {
    let status = Command::new("rustc")
        .args(["--edition", "2021", "-C", "opt-level=0", "-C", "target-feature=+crt-static"])
        .args(["--target", "x86_64-unknown-linux-musl"])
        .arg("-o")
        .arg(out)
        .arg(src)
        .status()
        .expect("spawn rustc for a static-musl guest binary");
    assert!(status.success(), "rustc must build the static-musl guest binary at {}", out.display());
}

fn install_static_guest_shell(mount: &Path) {
    let busybox = [Path::new("/bin/busybox"), Path::new("/usr/bin/busybox")]
        .into_iter()
        .find(|candidate| candidate.is_file())
        .expect("native guest-supervision fixture requires host busybox-static");
    let description =
        Command::new("file").arg(busybox).output().expect("inspect native busybox fixture");
    assert!(description.status.success(), "file must inspect busybox-static");
    assert!(
        String::from_utf8_lossy(&description.stdout).contains("statically linked"),
        "guest shell must be static: {}",
        String::from_utf8_lossy(&description.stdout)
    );
    let bin = mount.join("bin");
    std::fs::create_dir_all(&bin).expect("create guest /bin");
    install_guest_binary(busybox, &bin.join("busybox"));
    for applet in ["sh", "sleep", "setsid"] {
        let destination = bin.join(applet);
        if destination.exists() {
            std::fs::remove_file(&destination).expect("replace guest busybox applet");
        }
        std::os::unix::fs::symlink("busybox", &destination)
            .expect("install guest busybox applet symlink");
    }
}

fn stage_rootfs_with_guest_script(
    tmp: &Path,
    fixture: &VmFixture,
    script: &Path,
    guest_name: &str,
) -> PathBuf {
    with_mounted_rootfs_copy(tmp, fixture, |mount| {
        install_static_guest_shell(mount);
        install_guest_binary(script, &mount.join("sbin").join(guest_name));
    })
}

/// Stages a PER-TEST COPY of the shared fixture's rootfs with BOTH init
/// entry points (`/sbin/init` and `/init`) overwritten by `host_bin` — the
/// S-VM-42 fixture. Overwriting is required rather than injecting a new
/// name: the kernel boots the rootfs's own `/sbin/init` (no `init=` in the
/// platform cmdline), so to prevent the beaconing `overdrive-init` from ever
/// running, its two on-disk copies must be replaced.
fn stage_rootfs_replacing_init(tmp: &Path, fixture: &VmFixture, host_bin: &Path) -> PathBuf {
    with_mounted_rootfs_copy(tmp, fixture, |mnt| {
        install_guest_binary(host_bin, &mnt.join("sbin").join("init"));
        install_guest_binary(host_bin, &mnt.join("init"));
    })
}

/// Copy the shared rootfs, loopback-mount the copy, run `edit` against the
/// mount point, unmount, and return the per-test copy. The single
/// `losetup`/`mount`/`umount` plumbing both stagers above share.
fn with_mounted_rootfs_copy(tmp: &Path, fixture: &VmFixture, edit: impl FnOnce(&Path)) -> PathBuf {
    let rootfs_copy = tmp.join("rootfs.ext4");
    std::fs::copy(&fixture.rootfs_path, &rootfs_copy)
        .expect("copy the shared fixture rootfs into a per-test working copy");

    let mnt = tmp.join("rootfs-mnt");
    std::fs::create_dir_all(&mnt).expect("create loopback mount point");

    let losetup_out = Command::new("losetup")
        .args(["--find", "--show"])
        .arg(&rootfs_copy)
        .output()
        .expect("spawn losetup --find --show");
    assert!(
        losetup_out.status.success(),
        "losetup --find --show failed: {}",
        String::from_utf8_lossy(&losetup_out.stderr),
    );
    let loop_dev = String::from_utf8_lossy(&losetup_out.stdout).trim().to_owned();

    let mount_status =
        Command::new("mount").arg(&loop_dev).arg(&mnt).status().expect("spawn mount");
    assert!(mount_status.success(), "mount {loop_dev} {} failed", mnt.display());

    edit(&mnt);

    let umount_status = Command::new("umount").arg(&mnt).status().expect("spawn umount");
    assert!(umount_status.success(), "umount {} failed", mnt.display());
    // Best-effort detach — a leaked loop device affects host hygiene, not
    // the correctness of any assertion below.
    let _ = Command::new("losetup").arg("-d").arg(&loop_dev).status();

    rootfs_copy
}

/// Copy `host_bin` to `dest` and make it executable — the per-file
/// installation both stagers share.
fn install_guest_binary(host_bin: &Path, dest: &Path) {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).expect("create the guest binary's parent directory");
    }
    std::fs::copy(host_bin, dest).expect("copy the static binary into the mounted rootfs");
    let mut perms = std::fs::metadata(dest).expect("stat the copied guest binary").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(dest, perms).expect("chmod the copied guest binary executable");
}

// ---------------------------------------------------------------------
// Polling — the row-selection rule and timeout message every scenario
// shares (the shape `vm_walking_skeleton.rs` / `vm_boot_failure_vocabulary.rs`
// settled on).
// ---------------------------------------------------------------------

fn cloud_hypervisor_pid_for_alloc(alloc: &AllocationId) -> u32 {
    let run_dir = VmRunDir::for_alloc(Path::new("/run/overdrive/vm"), alloc);
    let needle = run_dir.path().to_string_lossy().into_owned();
    for entry in std::fs::read_dir("/proc").expect("read /proc") {
        let Ok(entry) = entry else { continue };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else { continue };
        let argv0 = cmdline.split(|&byte| byte == 0).next().unwrap_or(&[]);
        let argv0 = String::from_utf8_lossy(argv0);
        if Path::new(argv0.as_ref()).file_name() != Some(std::ffi::OsStr::new("cloud-hypervisor")) {
            continue;
        }
        if String::from_utf8_lossy(&cmdline).contains(&needle) {
            return pid;
        }
    }
    panic!("no live cloud-hypervisor process found whose argv references {needle}")
}

fn alloc_id_of(out: &AllocStatusResponse) -> AllocationId {
    let row = out.rows.first().expect("one allocation row for the deployed workload");
    AllocationId::new(&row.alloc_id).expect("server allocation id is valid")
}

// ---------------------------------------------------------------------------
// S-VM-48 helpers — the marker guest, the restart poller and the
// operator-artifact fingerprint of the reclaim-then-fresh-start cycle.
// ---------------------------------------------------------------------------

async fn poll_exact_allocation_state(
    api: &PublicApi,
    workload: &str,
    alloc: &AllocationId,
    wanted: AllocStateWire,
    max_wait: Duration,
) -> AllocStatusResponse {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let out = describe_once(api, workload).await;
        if out.rows.iter().any(|row| row.alloc_id == alloc.as_str() && row.state == wanted) {
            return out;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "allocation {alloc} did not reach {wanted:?}; rows={:?}",
            out.rows,
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Polls until Platform Reclamation retains the predecessor and a distinct VM
/// allocation reaches Running with fresh-row history fields.
async fn poll_until_fresh_vm_running(
    api: &PublicApi,
    workload_id: &str,
    predecessor_id: &str,
    max_wait: Duration,
) -> AllocStatusResponse {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let out = describe_once(api, workload_id).await;
        let predecessor_retained = out.rows.iter().any(|row| {
            row.alloc_id == predecessor_id
                && row.state == AllocStateWire::Terminated
                && matches!(
                    row.reason,
                    Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed })
                )
        });
        let fresh_running = out.rows.iter().any(|row| {
            row.alloc_id != predecessor_id
                && row.state == AllocStateWire::Running
                && row.restart_count == 0
                && row.last_terminated.is_none()
        });
        if predecessor_retained && fresh_running {
            return out;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "workload {workload_id} did not retain predecessor {predecessor_id} and publish a \
             fresh Running VM within {max_wait:?}; rows={:?}",
            out.rows,
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// A compact `(length, content-hash)` fingerprint of the operator's rootfs
/// artifact, STREAMED through a hasher so a 64 MiB ext4 image never lands two
/// full copies in memory. Dependency-free (`DefaultHasher`) — a real mutation
/// to the image changes the fingerprint; a byte-identical file preserves it.
/// This is the direct host-side proof of S-VM-48's second Then (the master is
/// byte-unchanged); FICLONE only ever READS the master, and the guest's
/// writes land on its own copy-on-write clone.
fn rootfs_fingerprint(path: &Path) -> (u64, u64) {
    use std::hash::Hasher;
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).expect("open the operator rootfs artifact to fingerprint");
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut buf = [0u8; 8192];
    let mut len: u64 = 0;
    loop {
        let read =
            file.read(&mut buf).expect("read the operator rootfs artifact while fingerprinting");
        if read == 0 {
            break;
        }
        len = len.saturating_add(read as u64);
        hasher.write(&buf[..read]);
    }
    (len, hasher.finish())
}

/// Cross-builds a static-musl guest command that MODIFIES its rootfs on a
/// fresh clone and then spins — the S-VM-48 guest. On boot it checks for a
/// marker file at the rootfs root:
///
/// * marker PRESENT — a prior life's write survived, i.e. this boot adopted a
///   MUTATED clone. The clean-copy invariant is violated; exit `66` so the
///   allocation lands a crash terminal `poll_until_fresh_vm_running` never reaches.
///   This branch must NEVER fire on a fresh clone.
/// * marker ABSENT — a fresh clone. WRITE the marker (the "modified its
///   rootfs" Given), then RE-READ it to confirm the write actually landed on
///   the mounted block device — a silent drop exits `77`/`78` loudly, so
///   boot #1 never reaches `Running` and the test fails at its baseline
///   rather than passing vacuously. Then spin forever so the allocation stays
///   `Running` (reclaimable + restartable + observable — the long-lived shape
///   S-VM-28's cycle needs).
///
/// The guest runs as PID-1's child (root) with the rootfs mounted `rw`
/// (`root=/dev/vda rw`, `KernelCmdline::platform_default`), so the write to
/// `/` genuinely mutates the clone's ext4. Same static-musl cross-build every
/// guest helper in this file uses.
fn build_marker_or_spin_binary(tmp: &Path) -> PathBuf {
    let src = tmp.join("marker_or_spin.rs");
    std::fs::write(
        &src,
        r#"fn main() {
    let marker = std::path::Path::new("/overdrive-rootfs-clean-marker");
    if marker.exists() {
        // Booted from a MUTATED clone: a prior life's write survived. The
        // clean-copy invariant is violated -- crash so the fresh-VM poller
        // never reaches a valid replacement.
        std::process::exit(66);
    }
    // Fresh clone: MODIFY the rootfs, then confirm the modification really
    // landed on the mounted block device. A rootfs that silently drops the
    // write would void the premise, so make that failure loud -- boot #1
    // would then never reach Running and the test fails at its baseline.
    if std::fs::write(marker, b"modified-by-a-prior-life").is_err() {
        std::process::exit(77);
    }
    if !marker.exists() {
        std::process::exit(78);
    }
    // Stay alive so the allocation stays Running (reclaimable + restartable).
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}
"#,
    )
    .expect("write the marker-or-spin guest source");
    let out = tmp.join("marker_or_spin");
    rustc_static_musl(&src, &out);
    out
}

// ---------------------------------------------------------------------------
// S-VM-42 — a guest that exits the VMM 0 without an agent report is a crash.
// ---------------------------------------------------------------------------

/// S-VM-42 / `@mandatory:mutation_target` (K1) — a guest whose `/sbin/init`
/// powers the machine off cleanly BEFORE ever beaconing READY makes
/// `cloud-hypervisor` exit `0`, yet the allocation lands
/// `Failed / VmGuestExitUnreported`, never `Terminated` with a completed
/// condition. This is the north-star refusal: `ExitKind` is NOT derived from
/// the hypervisor's own `0` exit.
///
/// ```gherkin
/// Given Ana has deployed a VM workload whose guest exits the VMM cleanly
///   without reporting an exit status over the beacon
/// When the hypervisor process exits with status 0
/// Then the allocation is Failed with TransitionReason::VmGuestExitUnreported
/// And the allocation is NOT Terminated with a completed condition
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guest_exit_without_agent_report_is_unreported_crash_never_completed() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let tmp = tempfile::Builder::new()
        .prefix("vm-unreported-")
        .tempdir_in(default_staging_root())
        .expect("tempdir on the reflink-capable staging root (never tmpfs -- cloud-hypervisor disk I/O needs O_DIRECT, which tmpfs cannot support)");
    let poweroff = build_poweroff_init_binary(tmp.path());
    let rootfs = stage_rootfs_replacing_init(tmp.path(), &fixture, &poweroff);

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    // The command never runs: the replaced init powers off before exec.
    let submit =
        deploy_vm_job(api, "vm-unreported", "/sbin/never", &fixture.kernel_path, &rootfs).await;

    // Comfortably exceeds VM_BOOT_DEADLINE (30s): a clean power-off resolves
    // start's boot race on its VMM-exit arm within seconds, so a 90s ceiling
    // proves the VMM EXITED (this arm) rather than the deadline elapsing.
    let (out, observed) =
        poll_until_failed_recording_states(api, &submit.workload_id, Duration::from_secs(90)).await;
    let row = out.rows.first().expect("one failed allocation row");

    // Never Running: the guest never beaconed READY.
    assert!(
        !observed.contains(&AllocStateWire::Running),
        "a guest that never beacons must NEVER pass through Running; observed: {observed:?}",
    );

    // Failed, not Terminated — the hypervisor's clean 0 did NOT become a
    // completed terminal.
    assert_eq!(
        row.state,
        AllocStateWire::Failed,
        "a VMM exit with no agent report must be Failed, never Terminated; reason={:?}",
        row.reason,
    );

    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");
    assert!(
        matches!(reason, TransitionReason::VmGuestExitUnreported { .. }),
        "the un-reported guest death must be named VmGuestExitUnreported, got {reason:?}",
    );
    // The hypervisor exited cleanly (0) — the signal path is untaken, which
    // is what makes this the "VMM exits 0, yet still a crash" refusal.
    assert!(
        matches!(reason, TransitionReason::VmGuestExitUnreported { vmm_signal: None, .. }),
        "the hypervisor exited (status 0), not signalled: {reason:?}",
    );

    // The complement of S-VM-44: this terminal is NOT the completed one.
    assert_ne!(
        row.state,
        AllocStateWire::Terminated,
        "a VMM exit with no agent report must never reach the completed terminal",
    );
    assert!(
        row.last_terminated.is_none()
            || !matches!(
                row.last_terminated.as_ref().and_then(|t| t.terminal.clone()),
                Some(overdrive_core::TerminalCondition::Completed { .. })
            ),
        "no completed condition may be attached to an un-reported guest death: {:?}",
        row.last_terminated,
    );

    world.tear_down().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------------
// S-VM-43 — a host-killed hypervisor is a crash and restarts like a process.
// ---------------------------------------------------------------------------

/// S-VM-43 / `@kpi:K5` — a hypervisor SIGKILL'd by the host (the exact
/// signal the cgroup OOM killer delivers) after the guest is Running lands
/// `Failed / WorkloadCrashedImmediately` — the SAME crash classification
/// `exit_observer::classify` gives a crashed **process**, finalised by the
/// SAME `WorkloadLifecycle` reconciler under the run-once Job contract,
/// consuming NO restart budget. This is the K5/[D3] north-star refusal from
/// the other direction to S-VM-42: a host kill of the VMM is a CRASH, never
/// swallowed as the VMM's clean exit and never an operator stop.
///
/// ```gherkin
/// Given Ana has deployed a VM workload and its hypervisor process is
///   killed by the host
/// When the platform observes the hypervisor exit without an agent report
/// Then the allocation is Failed
/// And the crash is treated by the same reconciler as a crashed process
///   workload (finalised run-once, no restart budget consumed)
/// ```
///
/// NOTE (design-vs-Gherkin, surfaced to acceptance-designer): the scenario's
/// original second Then said "same *ceiling*, same *backoff curve*", which
/// describes the Service restart-budget branch. A microVM is Job-only
/// (a VM Service follows its guest-grounded lifecycle) and a Job crash finalises
/// without restart by design, so that sub-clause is unobservable for a VM.
/// The observable **parity** asserted here is that a host-killed VM Job is
/// treated identically to a crashed process Job — Failed,
/// `WorkloadCrashedImmediately`, `restart_count == 0` — through the SAME
/// classifier and reconciler, with no VM-specific exit path.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_killed_hypervisor_is_a_crash_treated_like_a_crashed_process() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let tmp = tempfile::Builder::new()
        .prefix("vm-hostkill-")
        .tempdir_in(default_staging_root())
        .expect("tempdir on the reflink-capable staging root (never tmpfs -- cloud-hypervisor disk I/O needs O_DIRECT, which tmpfs cannot support)");
    let spin = build_spin_binary(tmp.path());
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &spin, "spin");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let submit =
        deploy_vm_job(api, "vm-hostkill", "/sbin/spin", &fixture.kernel_path, &rootfs).await;
    let running = poll_until_running(api, &submit.workload_id, Duration::from_secs(90)).await;
    let alloc = alloc_id_of(&running);

    // The host kills the hypervisor with SIGKILL — the signal a cgroup OOM
    // kill delivers. `kill -KILL` needs no libc dep and runs as root here.
    let pid = cloud_hypervisor_pid_for_alloc(&alloc);
    let kill_status = Command::new("kill")
        .arg("-KILL")
        .arg(pid.to_string())
        .status()
        .expect("spawn kill -KILL against this allocation's hypervisor");
    assert!(kill_status.success(), "kill -KILL {pid} must succeed");

    // The platform observes the hypervisor exit without an agent report and
    // classifies it as a crash through the SAME exit_observer as a process
    // crash — Failed, not a clean exit and not an intentional stop.
    let (out, observed) =
        poll_until_failed_recording_states(api, &submit.workload_id, Duration::from_secs(90)).await;
    let row = out.rows.first().expect("one failed allocation row");

    assert_eq!(
        row.state,
        AllocStateWire::Failed,
        "a host-killed hypervisor must be Failed (a crash), never a clean terminal; observed: \
         {observed:?}, reason={:?}",
        row.reason,
    );

    let reason =
        row.reason.clone().expect("a crashed VM allocation must carry a structured reason");
    // The SAME reason a crashed PROCESS produces (`exit_observer::classify`'s
    // `Crashed` arm → `WorkloadCrashedImmediately`). The `signal` is left
    // unpinned: whether the drained VMM exit or the broken guest connection
    // resolves first in the watcher's biased race decides whether the signal
    // survives onto the row, and both orderings are a crash — the load-bearing
    // fact this scenario defends is the classification, not the signal byte.
    assert!(
        matches!(reason, TransitionReason::WorkloadCrashedImmediately { .. }),
        "a host-killed hypervisor must be classified WorkloadCrashedImmediately — the same crash \
         reason a killed process produces — got {reason:?}",
    );
    // Never swallowed as the boot-race un-reported death (S-VM-42's arm, which
    // only `start` produces before the guest is Running) and never counted as
    // an operator stop (S-VM-45's inverse).
    assert!(
        !matches!(
            reason,
            TransitionReason::VmGuestExitUnreported { .. } | TransitionReason::Stopped { .. }
        ),
        "a host-killed running guest is a crash, not a boot-race unreported death nor a stop: \
         {reason:?}",
    );

    // Treated identically to a crashed process Job: the run-once contract
    // finalises the crash and consumes NO restart budget — exactly what a
    // crashed process Job (which also does not restart) would show.
    assert_eq!(
        row.restart_count, 0,
        "a crashed VM Job is finalised run-once like a crashed process Job, consuming no restart \
         budget; got restart_count={}",
        row.restart_count,
    );
    assert!(
        out.restart_budget.as_ref().is_none_or(|b| b.used == 0),
        "a crashed VM Job consumes no restart budget: {:?}",
        out.restart_budget,
    );

    // No live hypervisor remains: the SIGKILL'd process is dead and the Job
    // did not restart, so there is nothing to reap. The crashed generation's
    // run-dir / clone residue is disposed by a later serve's VM-reclamation
    // boot pass (the same GC the sibling Tier-3 files rely on), not by this
    // test — mirroring production, where the crashed VMM's own watcher
    // performs no teardown.
    world.tear_down().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------------
// S-VM-44 — only an agent-reported exit produces the completed terminal.
// ---------------------------------------------------------------------------

/// S-VM-44 — a guest whose command exits `0` and reports it over the beacon
/// lands `Terminated` with `Stopped { by: Process }`, which
/// `WorkloadLifecycle::classify_natural_exit_terminal` maps to
/// `TerminalCondition::Completed { exit_code: 0 }`. `Stopped { by: Process }`
/// is produced by `exit_observer::classify` ONLY on the guest's
/// `ExitKind::CleanExit`, so its presence proves the completed terminal came
/// from the AGENT's report — never the hypervisor's own status.
///
/// ```gherkin
/// Given Ana has deployed a VM workload whose guest command exits 0 and
///   reports it
/// When the VM shuts down
/// Then the allocation is Terminated with completed exit code 0
/// ```
///
/// The original second Then — "this is the ONLY path in the workspace to
/// that state" — is a workspace-negative claim discharged as the
/// `@mandatory:mutation_target` on §105's join (module doc), whose COMPLEMENT
/// S-VM-42 (un-reported death is Failed) and S-VM-02 (a non-zero report is
/// Failed) assert.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn agent_reported_exit_zero_reaches_the_completed_terminal() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let tmp = tempfile::Builder::new()
        .prefix("vm-exit0-")
        .tempdir_in(default_staging_root())
        .expect("tempdir on the reflink-capable staging root (never tmpfs -- cloud-hypervisor disk I/O needs O_DIRECT, which tmpfs cannot support)");
    let exit0 = build_exit_code_binary(tmp.path(), 0);
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &exit0, "exit0");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let submit = deploy_vm_job(api, "vm-exit0", "/sbin/exit0", &fixture.kernel_path, &rootfs).await;
    let out = poll_until_terminated(api, &submit.workload_id, Duration::from_secs(60)).await;
    let row = out.rows.first().expect("one terminated allocation row");

    assert_eq!(
        row.state,
        AllocStateWire::Terminated,
        "an agent-reported clean exit must reach Terminated, got {:?} (reason={:?})",
        row.state,
        row.reason,
    );
    // The CleanExit-branch reason — `classify_natural_exit_terminal` maps
    // exactly this (`Terminated` + `Stopped { by: Process }`) to
    // `Completed { exit_code: 0 }`. A non-zero guest exit would be
    // `WorkloadCrashedImmediately` (S-VM-02) and a VMM death would be
    // `VmGuestExitUnreported` (S-VM-42) — neither reaches this reason.
    assert_eq!(
        row.reason,
        Some(TransitionReason::Stopped { by: StoppedBy::Process }),
        "only the guest's own EXIT 0 produces the completed terminal (Stopped by Process)",
    );

    world.tear_down().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------------
// S-VM-45 — an operator stop is never counted as a crash.
// ---------------------------------------------------------------------------

/// S-VM-45 — an operator stop lands `Terminated` attributed to the
/// operator/reconciler (NOT a crash) and consumes NO restart budget.
///
/// ```gherkin
/// Given Ana has a running VM workload
/// When she stops it with the operator stop verb
/// Then the allocation is Terminated as operator-stopped
/// And no restart budget is consumed
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_stop_is_terminated_and_consumes_no_restart_budget() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let tmp = tempfile::Builder::new()
        .prefix("vm-opstop-")
        .tempdir_in(default_staging_root())
        .expect("tempdir on the reflink-capable staging root (never tmpfs -- cloud-hypervisor disk I/O needs O_DIRECT, which tmpfs cannot support)");
    let spin = build_spin_binary(tmp.path());
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &spin, "spin");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let submit = deploy_vm_job(api, "vm-opstop", "/sbin/spin", &fixture.kernel_path, &rootfs).await;
    poll_until_running(api, &submit.workload_id, Duration::from_secs(90)).await;

    // The operator stop verb (`overdrive job stop`, per crates/overdrive-cli
    // CLAUDE.md the same `commands::deploy::stop` handler every workload
    // uses).
    api.stop_workload(&submit.workload_id).await;

    let out = poll_until_terminated(api, &submit.workload_id, Duration::from_secs(30)).await;
    let row = out.rows.first().expect("one terminated allocation row");

    assert_eq!(
        row.state,
        AllocStateWire::Terminated,
        "an operator stop must reach Terminated, got {:?} (reason={:?})",
        row.state,
        row.reason,
    );
    // Attributed to the operator/reconciler stop, never a crash.
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::Stopped { by: StoppedBy::Operator | StoppedBy::Reconciler }),
        ),
        "an operator stop must be attributed to Operator/Reconciler, never a crash: {:?}",
        row.reason,
    );
    assert!(
        !matches!(row.reason, Some(TransitionReason::WorkloadCrashedImmediately { .. })),
        "an operator stop is never a crash: {:?}",
        row.reason,
    );

    // No restart budget consumed — the reconciler exempts intentional stops
    // from the restart branch, so nothing ever incremented this allocation's
    // count or the workload-level budget.
    assert_eq!(
        row.restart_count, 0,
        "an operator stop must consume no restart budget (restart_count), got {}",
        row.restart_count,
    );
    assert!(
        out.restart_budget.as_ref().is_none_or(|b| b.used == 0),
        "an operator stop must leave the restart budget unused: {:?}",
        out.restart_budget,
    );

    world.tear_down().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------------
// S-VM-46 — an operator stop drives the graceful-shutdown sequence to the
// operator-stop terminal, the SAME terminal a process workload reaches.
// ---------------------------------------------------------------------------

/// S-VM-46 / `@ac-12` — stopping a running VM workload drives the ADR-0082
/// §D4 graceful-shutdown sequence — `VmDriver::stop` writes `SHUTDOWN` on
/// the guest's already-open beacon connection BEFORE escalating to
/// `Vmm::terminate` (AC-1) — and the allocation lands
/// `Terminated / Stopped { by: Operator }`, the SAME driver-agnostic
/// terminal a stopped process (`ExecDriver`) workload reaches. The parity
/// in the scenario title is structural: there is no VM-specific stop
/// reason — `TransitionReason::Stopped { by: Operator }` is the one reason
/// every driver's operator stop produces, so a VM reaching it IS parity.
///
/// **First real evidence for the host→guest `SHUTDOWN` write** (ADR-0082
/// §D4, `findings.md:2787` — the spike exercised the vsock connection
/// guest→host only). This is the first scenario to run the real `stop()`
/// — which writes `SHUTDOWN\n` on a real, live beacon connection held to a
/// real guest — end to end against a real Cloud Hypervisor VMM. It is a
/// mechanism proof, not a regression guard.
///
/// With the shipped `overdrive-init`, a guest running a long-lived command
/// is blocked in `exec_operator_command` and never reaches its
/// post-command `read_shutdown_or_eof`, so the best-effort `SHUTDOWN` write
/// is not consumed by the busy guest and the `Vmm::terminate` escalation is
/// what stops the VM (concurrent-`SHUTDOWN`-during-execution is deferred —
/// `overdrive-init` module doc). The observable is invariant across that
/// detail: the allocation lands the operator-stop terminal, never a crash.
///
/// ```gherkin
/// Given Ana has a running VM workload
/// When she runs the operator stop verb
/// Then the guest is asked to shut down gracefully over its open vsock
///   connection
/// And the allocation reaches Terminated as operator-stopped
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_a_vm_reaches_the_operator_stop_terminal_like_a_process() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let tmp = tempfile::Builder::new()
        .prefix("vm-stop46-")
        .tempdir_in(default_staging_root())
        .expect("tempdir on the reflink-capable staging root (never tmpfs -- cloud-hypervisor disk I/O needs O_DIRECT, which tmpfs cannot support)");
    let spin = build_spin_binary(tmp.path());
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &spin, "spin");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let submit = deploy_vm_job(api, "vm-stop46", "/sbin/spin", &fixture.kernel_path, &rootfs).await;
    poll_until_running(api, &submit.workload_id, Duration::from_secs(90)).await;

    // The operator stop verb drives VmDriver::stop's §D4 sequence: the
    // SHUTDOWN write on the beacon, then VM_SHUTDOWN_REQUEST_DEADLINE, then
    // Vmm::terminate. Same `commands::deploy::stop` handler every workload
    // uses (crates/overdrive-cli CLAUDE.md).
    api.stop_workload(&submit.workload_id).await;

    let out = poll_until_terminated(api, &submit.workload_id, Duration::from_secs(30)).await;
    let row = out.rows.first().expect("one terminated allocation row");

    assert_eq!(
        row.state,
        AllocStateWire::Terminated,
        "an operator stop must reach Terminated, got {:?} (reason={:?})",
        row.state,
        row.reason,
    );
    // The operator-stop terminal — the SAME reason a stopped process
    // workload produces (there is no VM-specific stop reason). Reconciler
    // is accepted alongside Operator for the reason S-VM-45 accepts it: the
    // terminal is authored on the operator-stop intent, not a VM path.
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::Stopped { by: StoppedBy::Operator | StoppedBy::Reconciler }),
        ),
        "a VM operator stop must reach the operator-stop terminal, never a crash: {:?}",
        row.reason,
    );
    assert!(
        !matches!(row.reason, Some(TransitionReason::WorkloadCrashedImmediately { .. })),
        "the graceful-then-escalate stop sequence is never a crash: {:?}",
        row.reason,
    );
    // Converges like any other stopped workload: no restart, no budget
    // consumed (the reconciler exempts the operator-stop intent from the
    // restart branch), exactly as a stopped process workload shows.
    assert_eq!(
        row.restart_count, 0,
        "an operator-stopped VM consumes no restart budget (restart_count), got {}",
        row.restart_count,
    );
    assert!(
        out.restart_budget.as_ref().is_none_or(|b| b.used == 0),
        "an operator-stopped VM leaves the restart budget unused: {:?}",
        out.restart_budget,
    );

    world.tear_down().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------------
// S-VM-47 — an unresponsive guest is stopped within the bounded grace and
// is never classified a crash.
// ---------------------------------------------------------------------------

/// S-VM-47 / `@ac-12` `@error_path` — a running VM whose guest ignores the
/// `SHUTDOWN` request is still stopped within the bounded grace
/// (`VM_SHUTDOWN_REQUEST_DEADLINE` 2s + `VM_STOP_GRACE` 10s), escalated to
/// `Vmm::terminate`'s SIGKILL, and lands `Terminated / Stopped { by:
/// Operator }` — NEVER `WorkloadCrashedImmediately`, even though the VMM
/// dies to a SIGKILL that in isolation looks exactly like the host kill
/// S-VM-43 classifies as a crash. The operator-stop intent is what refuses
/// the crash classification.
///
/// The shipped `overdrive-init` IS the "guest ignores shutdown requests"
/// Given: it is blocked in `exec_operator_command` running the long-lived
/// `/sbin/spin` child and never reaches its post-command
/// `read_shutdown_or_eof`, so the host's best-effort `SHUTDOWN` write is
/// unconsumed and the `Vmm::terminate` escalation is the only thing that
/// stops the VM. Without `VM_SHUTDOWN_REQUEST_DEADLINE` bounding step 1 and
/// `VM_STOP_GRACE` bounding step 2, such a guest would let `stop` hang
/// indefinitely — the bound is exactly what this scenario defends (ADR-0082
/// §D4, "Without the step-1 deadline this ADR's own claim has no
/// mechanism").
///
/// ```gherkin
/// Given Ana has a running VM workload whose guest ignores shutdown requests
/// When she runs the operator stop verb
/// Then the allocation reaches Terminated as operator-stopped within the
///   grace period
/// And it is NOT classified as a crash
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unresponsive_guest_is_stopped_within_bounded_grace_never_a_crash() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let tmp = tempfile::Builder::new()
        .prefix("vm-stop47-")
        .tempdir_in(default_staging_root())
        .expect("tempdir on the reflink-capable staging root (never tmpfs -- cloud-hypervisor disk I/O needs O_DIRECT, which tmpfs cannot support)");
    let spin = build_spin_binary(tmp.path());
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &spin, "spin");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let submit = deploy_vm_job(api, "vm-stop47", "/sbin/spin", &fixture.kernel_path, &rootfs).await;
    poll_until_running(api, &submit.workload_id, Duration::from_secs(90)).await;

    // VM_SHUTDOWN_REQUEST_DEADLINE (2s) + VM_STOP_GRACE (10s) = 12s is the
    // driver-side escalation bound (both private consts in vm_driver.rs).
    // The operator-observable terminal adds the reconciler observe -> emit
    // StopAllocation -> action-shim -> author-terminal latency on top, so
    // the end-to-end ceiling is padded to 30s (the window S-VM-45 already
    // proves sufficient for this same spin-guest stop path). A hang — the
    // failure mode the two constants exist to prevent — would blow past
    // both this ceiling and the 60s poll window below.
    let bounded_grace_ceiling = Duration::from_secs(30);

    let started = tokio::time::Instant::now();
    api.stop_workload(&submit.workload_id).await;
    let out = poll_until_terminated(api, &submit.workload_id, Duration::from_secs(60)).await;
    let elapsed = started.elapsed();
    let row = out.rows.first().expect("one terminated allocation row");

    assert_eq!(
        row.state,
        AllocStateWire::Terminated,
        "an unresponsive guest's operator stop must reach Terminated, got {:?} (reason={:?})",
        row.state,
        row.reason,
    );
    // Bounded grace: the escalation lands the terminal well within the
    // constant-derived ceiling rather than hanging on the unresponsive
    // guest — the property VM_SHUTDOWN_REQUEST_DEADLINE + VM_STOP_GRACE
    // exist to guarantee.
    assert!(
        elapsed <= bounded_grace_ceiling,
        "an unresponsive guest must reach Terminated within the bounded grace \
         (2s deadline + 10s grace + reconciler slack, ceiling {bounded_grace_ceiling:?}); \
         took {elapsed:?}",
    );
    // Still an operator stop, never a crash — even though the VMM died to a
    // SIGKILL indistinguishable in isolation from S-VM-43's host kill. The
    // operator-stop intent wins the classification.
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::Stopped { by: StoppedBy::Operator | StoppedBy::Reconciler }),
        ),
        "an unresponsive guest's stop is still an operator stop, never a crash: {:?}",
        row.reason,
    );
    assert!(
        !matches!(row.reason, Some(TransitionReason::WorkloadCrashedImmediately { .. })),
        "the SIGKILL escalation of an operator stop must NOT be classified a crash: {:?}",
        row.reason,
    );
    // No restart budget consumed — an operator stop is exempt from the
    // restart branch regardless of how the VMM ultimately died.
    assert_eq!(
        row.restart_count, 0,
        "an operator-stopped VM consumes no restart budget (restart_count), got {}",
        row.restart_count,
    );
    assert!(
        out.restart_budget.as_ref().is_none_or(|b| b.used == 0),
        "an operator-stopped VM leaves the restart budget unused: {:?}",
        out.restart_budget,
    );

    world.tear_down().await.expect("clean shutdown");
}

// ---------------------------------------------------------------------------
// S-VM-48 — a restarted VM boots from a clean, unmodified rootfs copy.
// ---------------------------------------------------------------------------

/// S-VM-48 / `@ac-12` `@edge_case` — a VM workload that MODIFIED its rootfs
/// clone and was then RESTARTED boots from a fresh `FICLONE` copy of the
/// operator's original artifact (the prior modification is absent), and the
/// operator's artifact file on the host is byte-unchanged across the whole
/// restart cycle.
///
/// # Design-real restart trigger (reframed from the DISTILL Gherkin)
///
/// This scenario exercises a Job-kind VM, whose natural exit is final under its
/// run-once contract. It proves the same observable invariant through Platform
/// Reclamation of the predecessor followed by ADR-0105's fresh successor in
/// the existing `RestartAllocation` (DD-1) — the exact boot-epoch sequence
/// `vm_reclamation_tier3.rs`'s transitioned S-VM-28 drives. That replacement
/// re-invokes `CloudHypervisorVmm::create`, whose per-launch
/// `ficlone_rootfs` clones the read-only master afresh (removing any prior
/// clone first) and never mutates the master. This is a PROOF of that
/// already-wired mechanism end to end through the operator surface, not a
/// build — no production file is modified.
///
/// # Why the assertions are non-vacuous
///
/// The guest MODIFIES its rootfs on a fresh clone (writes a marker, then
/// re-reads it to confirm the write actually landed on the mounted block
/// device — a silent drop exits loudly, so boot #1 reaching `Running` PROVES
/// the modification is real), then spins. On the RESTART boot the guest sees
/// NO marker (fresh clone) and spins again under a distinct Running row with
/// `restart_count == 0` and no prior termination. Had the replacement booted the MUTATED clone, the guest
/// would find the marker and exit `66` → a crash terminal, and
/// `poll_until_fresh_vm_running` would time out. So the replacement reaching `Running`
/// under a fresh allocation identity IS the proof the boot was from a clean
/// copy.
///
/// ```gherkin
/// Given a VM workload modified its rootfs, then its allocation was
///   platform-reclaimed while its intent still stood
/// When the platform restarts the allocation
/// Then the new allocation boots from an unmodified copy of the operator's
///   original artifact (the prior modification is absent)
/// And the operator's artifact file on the host is byte-unchanged
/// ```
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[expect(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]
async fn restarted_vm_boots_from_a_clean_unmodified_rootfs_copy() {
    let fixture =
        VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture");
    let tmp = tempfile::Builder::new()
        .prefix("vm-clean-rootfs-")
        .tempdir_in(default_staging_root())
        .expect("tempdir on the reflink-capable staging root (never tmpfs -- cloud-hypervisor disk I/O needs O_DIRECT, which tmpfs cannot support)");
    let marker = build_marker_or_spin_binary(tmp.path());
    // The operator's rootfs artifact = a per-test COPY of the fixture rootfs
    // with the marker guest injected at /sbin/marker. This staged file IS the
    // FICLONE master; the clone lands beside it (RootfsPlan::for_alloc).
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &marker, "marker");

    // The operator's artifact, fingerprinted BEFORE any launch.
    let fingerprint_before = rootfs_fingerprint(&rootfs);

    // Boot #1 -- deploy the marker guest; it modifies its rootfs clone and
    // reaches Running. Reaching Running PROVES the modification landed (a
    // failed/dropped write exits 66/77/78 -> the alloc never reaches Running).
    let mut world = GuestWorld::boot().await;
    let submit = deploy_vm_job(
        world.public_api(),
        "vm-clean-rootfs",
        "/sbin/marker",
        &fixture.kernel_path,
        &rootfs,
    )
    .await;
    let baseline =
        poll_until_running(world.public_api(), &submit.workload_id, Duration::from_secs(90)).await;
    let baseline_row = baseline.rows.first().expect("one running row");
    let predecessor_id = baseline_row.alloc_id.clone();
    assert_eq!(baseline_row.restart_count, 0, "sanity: a first start is not a restart");

    // Unclean shutdown -- NEVER stop(). The workload's intent still stands
    // (DD-1); the real cloud-hypervisor process survives (kill_on_drop(false))
    // and the row stays non-terminal, so boot #2's boot-epoch VmReclamation
    // reclaims it and the SAME live serve session's WorkloadLifecycle
    // re-drives it under a fresh identity (S-VM-28's transitioned sequence).
    world.shutdown().await.expect("shutdown boot #1 without stopping the workload");

    // Boot #2 -- SAME data_dir. The boot-epoch reclaim discards the mutated
    // clone; the intent-still-stands re-drive starts a fresh allocation,
    // re-invoking create() -> a FRESH FICLONE of the read-only master.
    world.reboot().await;

    // The replacement guest booted from a fresh clone: it found NO marker and
    // spun again -> Running under a fresh identity. Had it booted the mutated
    // clone, it would exit 66 (crash) and this poll would time out.
    let restarted = poll_until_fresh_vm_running(
        world.public_api(),
        &submit.workload_id,
        &predecessor_id,
        Duration::from_secs(120),
    )
    .await;
    let predecessor_row = restarted
        .rows
        .iter()
        .find(|row| row.alloc_id == predecessor_id)
        .expect("PlatformReclaimed predecessor remains in history");
    assert!(matches!(
        predecessor_row.reason,
        Some(TransitionReason::Stopped { by: StoppedBy::PlatformReclaimed })
    ));
    let restarted_row = restarted
        .rows
        .iter()
        .find(|row| row.alloc_id != predecessor_id && row.state == AllocStateWire::Running)
        .expect("fresh replacement Running row");
    assert_eq!(restarted_row.restart_count, 0);
    assert!(restarted_row.last_terminated.is_none());
    let replacement_id =
        AllocationId::new(&restarted_row.alloc_id).expect("replacement allocation id is valid");
    // Explicit complement: the fresh allocation is Running (it booted the
    // clean copy), NEVER a crash terminal (which a stale-marker boot produces).
    assert_eq!(
        restarted_row.state,
        AllocStateWire::Running,
        "the restart must boot the clean copy and reach Running, never a crash; reason={:?}",
        restarted_row.reason,
    );
    assert!(
        !matches!(restarted_row.reason, Some(TransitionReason::WorkloadCrashedImmediately { .. })),
        "a restart booting a clean rootfs is never a crash (a stale-marker boot would be): {:?}",
        restarted_row.reason,
    );

    // S-VM-48's second Then, host-direct: the operator's original artifact is
    // byte-unchanged across the whole modify-then-restart cycle. FICLONE only
    // ever READS the master (copy-on-write); the guest's writes land on its
    // clone, never the master.
    let fingerprint_after = rootfs_fingerprint(&rootfs);
    assert_eq!(
        fingerprint_after, fingerprint_before,
        "the operator's rootfs artifact must be byte-unchanged (len,hash) before and after the \
         restart cycle; before={fingerprint_before:?} after={fingerprint_after:?}",
    );

    // Reap the restarted (still-live) spin VM via the production stop path
    // before shutdown: kill_on_drop(false) means nothing kills a still-Running
    // VM merely because this process exits (same leak class the sibling
    // long-lived-spin scenarios guard against).
    world.public_api().stop_workload(&submit.workload_id).await;
    poll_exact_allocation_state(
        world.public_api(),
        &submit.workload_id,
        &replacement_id,
        AllocStateWire::Terminated,
        Duration::from_secs(30),
    )
    .await;

    world.tear_down().await.expect("clean shutdown");
}

// vm-lifecycle-latency native complements. The control-stream decorator below
// sits at the node beacon intake's existing `BeaconIo` port (DG-4): Cloud
// Hypervisor, the real `VsockBeaconIo` and the rootfs's production
// overdrive-init still execute unchanged. It forwards every control line and,
// per script, substitutes, repeats or appends whole lines, or closes the
// connection, so the acceptance matrix can deliver EOF, invalid and duplicate
// messages that the well-behaved production BeaconWriter cannot originate.

#[derive(Clone, Copy, Debug)]
enum GuestControlScript {
    Pass,
    RepeatShutdown,
    ExecThenShutdown,
    ExecThenEof,
    ExecThenMalformed,
    ExecThenDuplicate,
    EofBeforeExec,
    MalformedBeforeExec,
    ShutdownBeforeExec,
}

#[derive(Clone, Default)]
struct GuestControlEvidence {
    guest_to_host: Arc<Mutex<Vec<u8>>>,
    host_to_guest: Arc<Mutex<Vec<u8>>>,
    consoles: Arc<Mutex<Vec<String>>>,
}

impl GuestControlEvidence {
    fn guest_text(&self) -> String {
        String::from_utf8_lossy(
            &self.guest_to_host.lock().expect("guest transcript mutex not poisoned"),
        )
        .into_owned()
    }

    fn host_text(&self) -> String {
        String::from_utf8_lossy(
            &self.host_to_guest.lock().expect("host transcript mutex not poisoned"),
        )
        .into_owned()
    }

    /// The serial console of every VM this server ran, snapshotted when its
    /// VMM exited (before teardown reclaims the run directory).
    fn console_text(&self) -> String {
        self.consoles.lock().expect("console mutex not poisoned").join("\n")
    }
}

/// A real Cloud Hypervisor whose exit watch snapshots the guest console into
/// the evidence before the driver observes the exit.
struct GuestControlVmm {
    inner: CloudHypervisorVmm,
    evidence: GuestControlEvidence,
}

#[async_trait]
impl Vmm for GuestControlVmm {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }

    async fn probe(&self) -> Result<(), VmmProbeError> {
        self.inner.probe().await
    }

    async fn create(&self, config: &VmConfig, cid: GuestCid) -> VmmResult<VmProcess> {
        let VmProcess { control, mut exit, diagnostics } = self.inner.create(config, cid).await?;
        let console = config.run_dir.console_log();
        let consoles = Arc::clone(&self.evidence.consoles);
        let (exit_tx, exit_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            if let Some(ending) = exit.recv().await {
                let text = std::fs::read_to_string(&console).unwrap_or_else(|error| {
                    format!("<console {} unreadable: {error}>", console.display())
                });
                consoles.lock().expect("console mutex not poisoned").push(text);
                let _ = exit_tx.send(ending);
            }
        });
        Ok(VmProcess {
            control,
            exit: overdrive_core::traits::vmm::VmExitWatch::new(exit_rx),
            diagnostics,
        })
    }

    async fn terminate(&self, control: &VmControl, grace: Duration) -> VmmResult<VmTermination> {
        self.inner.terminate(control, grace).await
    }
}

/// The real node beacon listener, with the scripted control-stream fault in
/// front of it.
struct GuestControlBeacon {
    inner: overdrive_host::VsockBeaconIo,
    script: GuestControlScript,
    evidence: GuestControlEvidence,
    /// Connections the script closed early; their later reads report end of
    /// stream, their later writes are dropped, and the driver's own close is
    /// absorbed.
    closed: Mutex<BTreeSet<u64>>,
}

impl GuestControlBeacon {
    async fn write(&self, socket: &BeaconSocket, line: &str) -> std::io::Result<()> {
        self.inner.write_line(socket, line).await
    }

    async fn end_stream(&self, socket: &BeaconSocket) {
        let first = self.closed.lock().expect("closed-set mutex not poisoned").insert(socket.raw());
        if first {
            self.inner.close(BeaconSocket::from_raw(socket.raw())).await;
        }
    }
}

#[async_trait]
impl BeaconIo for GuestControlBeacon {
    async fn bind(
        &self,
        port: overdrive_core::guest_transport::VsockListenPort,
    ) -> std::io::Result<overdrive_core::vm::config::VsockPort> {
        self.inner.bind(port).await
    }

    async fn accept(&self) -> std::io::Result<(BeaconSocket, BeaconConnKey)> {
        self.inner.accept().await
    }

    async fn read_line(&self, socket: &BeaconSocket) -> std::io::Result<Option<String>> {
        if self.closed.lock().expect("closed-set mutex not poisoned").contains(&socket.raw()) {
            return Ok(None);
        }
        let line = self.inner.read_line(socket).await?;
        if let Some(line) = line.as_deref() {
            let mut transcript =
                self.evidence.guest_to_host.lock().expect("guest transcript mutex not poisoned");
            transcript.extend_from_slice(line.as_bytes());
            transcript.push(b'\n');
        }
        Ok(line)
    }

    async fn write_line(&self, socket: &BeaconSocket, line: &str) -> std::io::Result<()> {
        {
            let mut transcript =
                self.evidence.host_to_guest.lock().expect("host transcript mutex not poisoned");
            transcript.extend_from_slice(line.as_bytes());
            transcript.push(b'\n');
        }
        if self.closed.lock().expect("closed-set mutex not poisoned").contains(&socket.raw()) {
            return Ok(());
        }
        let is_exec = line.starts_with("EXEC ");
        let is_shutdown = line == "SHUTDOWN";
        match (self.script, is_exec, is_shutdown) {
            (GuestControlScript::EofBeforeExec, true, _) => {
                self.end_stream(socket).await;
                Ok(())
            }
            (GuestControlScript::MalformedBeforeExec, true, _) => {
                self.write(socket, "EXEC not-json").await
            }
            (GuestControlScript::ShutdownBeforeExec, true, _) => {
                self.write(socket, "SHUTDOWN").await
            }
            (GuestControlScript::ExecThenShutdown, true, _) => {
                self.write(socket, line).await?;
                self.write(socket, "SHUTDOWN").await
            }
            (GuestControlScript::ExecThenEof, true, _) => {
                self.write(socket, line).await?;
                self.end_stream(socket).await;
                Ok(())
            }
            (GuestControlScript::ExecThenMalformed, true, _) => {
                self.write(socket, line).await?;
                self.write(socket, "not-a-beacon-frame").await
            }
            (GuestControlScript::ExecThenDuplicate, true, _) => {
                self.write(socket, line).await?;
                self.write(socket, line).await
            }
            (GuestControlScript::RepeatShutdown, _, true) => {
                self.write(socket, "SHUTDOWN").await?;
                self.write(socket, "SHUTDOWN").await
            }
            _ => self.write(socket, line).await,
        }
    }

    async fn close(&self, socket: BeaconSocket) {
        let already =
            self.closed.lock().expect("closed-set mutex not poisoned").remove(&socket.raw());
        if !already {
            self.inner.close(socket).await;
        }
    }
}

/// Real-VMM `VmPorts` whose node beacon port carries `script`.
fn guest_control_override(script: GuestControlScript) -> (VmPorts, GuestControlEvidence) {
    let evidence = GuestControlEvidence::default();
    let vm_ports = VmPorts {
        vmm: Arc::new(GuestControlVmm {
            inner: CloudHypervisorVmm::new(),
            evidence: evidence.clone(),
        }),
        beacon: Arc::new(GuestControlBeacon {
            inner: overdrive_host::VsockBeaconIo::new(),
            script,
            evidence: evidence.clone(),
            closed: Mutex::new(BTreeSet::new()),
        }),
    };
    (vm_ports, evidence)
}

async fn run_guest_control_case(
    fixture: &VmFixture,
    label: &str,
    script: GuestControlScript,
    command_body: &str,
    terminal_wait: Duration,
) -> (AllocStatusResponse, GuestControlEvidence) {
    let fixture_tmp = tempfile::Builder::new()
        .prefix(&format!("vll-{label}-"))
        .tempdir_in(default_staging_root())
        .expect("guest-control fixture dir");
    let command = write_guest_script(fixture_tmp.path(), "control-case", command_body);
    let rootfs =
        stage_rootfs_with_guest_script(fixture_tmp.path(), fixture, &command, "vll-control-case");
    let (vm_ports, evidence) = guest_control_override(script);
    let mut world = GuestWorld::boot_with(BootOptions {
        node_file: None,
        adapters: Some(replace_vm_ports(vm_ports)),
    })
    .await;
    let submitted = deploy_vm_job(
        world.public_api(),
        label,
        "/sbin/vll-control-case",
        &fixture.kernel_path,
        &rootfs,
    )
    .await;
    let terminal =
        poll_until_terminal(world.public_api(), &submitted.workload_id, terminal_wait).await;
    let Some(terminal) = terminal else {
        world.public_api().stop_workload(&submitted.workload_id).await;
        let _ = world.shutdown().await;
        panic!("S-VLL-10b: {label} did not terminate after the controlled stream fault");
    };
    // Before EXEC, ADR-0103 deliberately starts no child and returns the
    // original receive error through init's fatal-poweroff path. That path is
    // not an operator stop: its exit watcher authors the terminal observation,
    // and `FinalizeFailed` has neither a `Driver::stop` call nor the discarded
    // `LiveVm` cleanup payload. Do not apply the during-execution host-artifact
    // oracle to those no-child cases. Once EXEC is accepted, retain the full
    // artifact complement alongside the group/session teardown oracle.
    if !matches!(
        script,
        GuestControlScript::EofBeforeExec
            | GuestControlScript::MalformedBeforeExec
            | GuestControlScript::ShutdownBeforeExec
    ) {
        let alloc = alloc_id_of(&terminal);
        if let Some(cleanup_error) =
            wait_for_vm_artifact_absence(&alloc, &rootfs, world.data_dir()).await
        {
            let _ = world.shutdown().await;
            panic!("S-VLL-10b: {label}: {cleanup_error}");
        }
    }
    world.tear_down().await.expect("shutdown guest-control server");
    (terminal, evidence)
}

#[derive(Clone, Debug)]
struct CapturedLifecycleEvent {
    name: &'static str,
    fields: std::collections::BTreeMap<String, String>,
}

#[derive(Clone)]
struct LifecycleTraceLayer {
    events: Arc<Mutex<Vec<CapturedLifecycleEvent>>>,
    enabled: Arc<std::sync::atomic::AtomicBool>,
}

impl Default for LifecycleTraceLayer {
    fn default() -> Self {
        Self {
            events: Arc::new(Mutex::new(Vec::new())),
            enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        }
    }
}

#[derive(Default)]
struct LifecycleFieldVisitor {
    fields: std::collections::BTreeMap<String, String>,
}

impl Visit for LifecycleFieldVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.fields
            .insert(field.name().to_owned(), format!("{value:?}").trim_matches('"').to_owned());
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields.insert(field.name().to_owned(), value.to_owned());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.fields.insert(field.name().to_owned(), value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.fields.insert(field.name().to_owned(), value.to_string());
    }
}

impl<S> Layer<S> for LifecycleTraceLayer
where
    S: Subscriber,
{
    fn on_event(&self, event: &Event<'_>, _context: tracing_subscriber::layer::Context<'_, S>) {
        if !self.enabled.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let name = event.metadata().name();
        if !matches!(
            name,
            "vm.lifecycle.create_enter"
                | "vm.lifecycle.created"
                | "vm.lifecycle.ready"
                | "vm.beacon.exec.released"
                | "vm.lifecycle.stop_enter"
                | "vm.lifecycle.writer_finished"
                | "vmm.process.reaped"
                | "vm.lifecycle.cleanup_calls_finished"
                | "convergence.evaluation.admitted"
                | "convergence.evaluation.completed"
        ) {
            return;
        }
        let mut visitor = LifecycleFieldVisitor::default();
        event.record(&mut visitor);
        self.events
            .lock()
            .expect("lifecycle-event mutex not poisoned")
            .push(CapturedLifecycleEvent { name, fields: visitor.fields });
    }
}

fn install_lifecycle_trace()
-> (Arc<Mutex<Vec<CapturedLifecycleEvent>>>, Arc<std::sync::atomic::AtomicBool>) {
    let layer = LifecycleTraceLayer::default();
    let events = Arc::clone(&layer.events);
    let enabled = Arc::clone(&layer.enabled);
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer))
        .expect("this nextest process's tracing subscriber is installed once");
    (events, enabled)
}

async fn wait_for_vm_artifact_absence(
    alloc: &AllocationId,
    rootfs: &Path,
    data_dir: &Path,
) -> Option<String> {
    let plan = overdrive_core::vm::config::RootfsPlan::for_alloc(
        rootfs.to_path_buf(),
        std::fs::metadata(rootfs).map(|meta| meta.len()).unwrap_or_default(),
        alloc,
        &overdrive_core::vm::config::clone_staging_dir(data_dir),
        &overdrive_core::vm::config::clone_index_dir(data_dir),
    );
    let run_dir = VmRunDir::for_alloc(Path::new("/run/overdrive/vm"), alloc);
    let cgroup = overdrive_core::cgroup::CgroupPath::for_alloc(alloc)
        .resolve(Path::new(overdrive_control_plane::cgroup_preflight::DEFAULT_CGROUP_ROOT));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let present = [
            run_dir.path().to_path_buf(),
            cgroup.clone(),
            plan.clone_dest().to_path_buf(),
            plan.index_link().to_path_buf(),
        ]
        .into_iter()
        .filter(|path| path.exists())
        .collect::<Vec<_>>();
        if present.is_empty() {
            return None;
        }
        if tokio::time::Instant::now() >= deadline {
            return Some(format!("driver artifacts remain after cleanup calls: {present:?}"));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn assert_normal_vmm_reap(events: &Arc<Mutex<Vec<CapturedLifecycleEvent>>>, alloc: &AllocationId) {
    let events = events.lock().expect("lifecycle-event mutex not poisoned");
    let alloc_text = alloc.to_string();
    let created = events
        .iter()
        .find(|event| {
            event.name == "vm.lifecycle.created" && event.fields.get("alloc") == Some(&alloc_text)
        })
        .unwrap_or_else(|| panic!("missing vm.lifecycle.created for {alloc}"));
    let pid = created.fields.get("pid").expect("created event carries pid").clone();
    let reaped = events
        .iter()
        .find(|event| event.name == "vmm.process.reaped" && event.fields.get("pid") == Some(&pid))
        .unwrap_or_else(|| panic!("missing vmm.process.reaped for {alloc}"))
        .clone();
    drop(events);
    assert!(
        reaped.fields.get("exit_code").is_some_and(|value| value == "0" || value == "Some(0)"),
        "VMM must exit normally after guest poweroff: {reaped:?}"
    );
    assert!(
        reaped.fields.get("signal").is_none_or(|value| value == "None"),
        "a forced VMM exit cannot pass the healthy observation: {reaped:?}"
    );
}

/// CONTRACT_SHAPE: bounded-change.
/// S-VLL-10a. Real production init in a guest: cooperative direct child plus
/// same-group descendant; direct exits first; natural exit races SHUTDOWN;
/// ignored TERM reaches one 5s grace then SIGKILL/reap; repeated SHUTDOWN never
/// resets it. Characterize deliberate group escape only until poweroff.
/// Observe guest-recorded process-group/reap status, exact direct-child EXIT
/// once, normal/forced VMM exit and complete allocation artifact complement.
#[allow(clippy::doc_markdown, reason = "exact per-test contract declaration")]
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guest_supervisor_reaps_its_command_group_and_preserves_direct_child_status() {
    let (events, _trace_enabled) = install_lifecycle_trace();
    let fixture = VmFixture::provision(&default_staging_root()).expect("provision VM fixture");

    // Direct child exits first while a cooperative same-group descendant is
    // still alive.  The supervisor must retain 23, terminate/reap the
    // descendant, emit one EXIT, and power off without waiting for SHUTDOWN.
    let natural_tmp = tempfile::Builder::new()
        .prefix("vll-s10a-natural-")
        .tempdir_in(default_staging_root())
        .expect("natural-exit fixture dir");
    let natural_script = write_guest_script(
        natural_tmp.path(),
        "direct-first",
        "( trap 'exit 0' TERM; while :; do /bin/sleep 1; done ) &\nexit 23",
    );
    let natural_rootfs = stage_rootfs_with_guest_script(
        natural_tmp.path(),
        &fixture,
        &natural_script,
        "vll-direct-first",
    );
    let (natural_override, natural_evidence) = guest_control_override(GuestControlScript::Pass);
    let mut natural_world = GuestWorld::boot_with(BootOptions {
        node_file: None,
        adapters: Some(replace_vm_ports(natural_override)),
    })
    .await;
    let natural_api = natural_world.public_api();
    let natural_submit = deploy_vm_job(
        natural_api,
        "vll-s10a-natural",
        "/sbin/vll-direct-first",
        &fixture.kernel_path,
        &natural_rootfs,
    )
    .await;
    let Some(natural_terminal) =
        poll_until_terminal(natural_api, &natural_submit.workload_id, Duration::from_secs(15))
            .await
    else {
        natural_api.stop_workload(&natural_submit.workload_id).await;
        let _ = natural_world.shutdown().await;
        panic!(
            "S-VLL-10a: production init waited for post-EXIT SHUTDOWN instead of powering off after group completion"
        );
    };
    let natural_row = natural_terminal.rows.first().expect("natural terminal row");
    assert_eq!(
        natural_row.exit_code,
        Some(23),
        "the direct child's exact status survives descendant teardown"
    );
    assert_eq!(
        natural_evidence.guest_text().matches("EXIT 23\n").count(),
        1,
        "successful supervision emits the saved direct-child EXIT exactly once"
    );
    let natural_console = natural_evidence.console_text();
    assert!(
        natural_console.contains("group-complete"),
        "missing group-complete: {natural_console}"
    );
    assert!(
        natural_console.contains("poweroff-requested"),
        "missing poweroff-requested: {natural_console}"
    );
    let natural_alloc = alloc_id_of(&natural_terminal);
    assert_normal_vmm_reap(&events, &natural_alloc);
    assert_eq!(
        wait_for_vm_artifact_absence(&natural_alloc, &natural_rootfs, natural_world.data_dir())
            .await,
        None
    );
    natural_world.tear_down().await.expect("shutdown natural-exit server");

    // EXEC and SHUTDOWN arrive back to back while the direct child is
    // live.  Whether its natural timer or SIGTERM handling wins, the direct
    // child deliberately returns 29; a late/repeated control message cannot
    // replace that saved status or cause a second EXIT.
    let (raced_terminal, raced_evidence) = run_guest_control_case(
        &fixture,
        "vll-s10a-natural-shutdown-race",
        GuestControlScript::ExecThenShutdown,
        "trap 'exit 29' TERM\n/bin/sleep 1\nexit 29",
        Duration::from_secs(15),
    )
    .await;
    let raced_row = raced_terminal.rows.first().expect("raced terminal row");
    assert_eq!(raced_row.exit_code, Some(29), "direct status survives the control race");
    assert_eq!(raced_evidence.guest_text().matches("EXIT 29\n").count(), 1);
    let raced_console = raced_evidence.console_text();
    assert!(raced_console.contains("shutdown-received"), "missing race receipt: {raced_console}");
    assert!(raced_console.contains("group-complete"), "missing raced reap: {raced_console}");
    assert_normal_vmm_reap(&events, &alloc_id_of(&raced_terminal));

    // Both the direct child and its descendant ignore TERM.  Two
    // back-to-back SHUTDOWN frames must establish only one five-second deadline.  The guest
    // then SIGKILLs/reaps the group and powers off early enough to remain
    // inside the host's single ten-second grace.
    let forced_tmp = tempfile::Builder::new()
        .prefix("vll-s10a-forced-")
        .tempdir_in(default_staging_root())
        .expect("forced fixture dir");
    let forced_script = write_guest_script(
        forced_tmp.path(),
        "ignore-term",
        "trap '' TERM\n( trap '' TERM; while :; do /bin/sleep 1; done ) &\nwhile :; do /bin/sleep 1; done",
    );
    let forced_rootfs = stage_rootfs_with_guest_script(
        forced_tmp.path(),
        &fixture,
        &forced_script,
        "vll-ignore-term",
    );
    let (forced_override, forced_evidence) =
        guest_control_override(GuestControlScript::RepeatShutdown);
    let forced_world = GuestWorld::boot_with(BootOptions {
        node_file: None,
        adapters: Some(replace_vm_ports(forced_override)),
    })
    .await;
    let forced_api = forced_world.public_api();
    let forced_submit = deploy_vm_job(
        forced_api,
        "vll-s10a-forced",
        "/sbin/vll-ignore-term",
        &fixture.kernel_path,
        &forced_rootfs,
    )
    .await;
    poll_until_running(forced_api, &forced_submit.workload_id, Duration::from_secs(90)).await;
    let stop_started = std::time::Instant::now();
    forced_api.stop_workload(&forced_submit.workload_id).await;
    let forced_terminal =
        poll_until_terminated(forced_api, &forced_submit.workload_id, Duration::from_secs(20))
            .await;
    let stop_elapsed = stop_started.elapsed();
    assert!(
        stop_elapsed < Duration::from_secs(8),
        "one guest grace must fit inside the host grace; repeated SHUTDOWN cannot extend it: {stop_elapsed:?}"
    );
    assert_eq!(
        forced_evidence.host_text().matches("SHUTDOWN\n").count(),
        1,
        "the real host submits one request; the beacon decorator duplicates it only on the guest side"
    );
    let forced_console = forced_evidence.console_text();
    assert!(forced_console.contains("shutdown-received"), "missing receipt: {forced_console}");
    assert!(forced_console.contains("group-complete"), "missing reap boundary: {forced_console}");
    assert!(
        forced_console.contains("poweroff-requested"),
        "missing poweroff boundary: {forced_console}"
    );
    let forced_guest = forced_evidence.guest_text();
    assert_eq!(
        forced_guest.lines().filter(|line| line.starts_with("EXIT ")).collect::<Vec<_>>(),
        ["EXIT 137"],
        "the TERM-resistant direct child must report the exact SIGKILL-mapped status once"
    );
    let forced_alloc = alloc_id_of(&forced_terminal);
    assert_normal_vmm_reap(&events, &forced_alloc);
    assert_eq!(
        wait_for_vm_artifact_absence(&forced_alloc, &forced_rootfs, forced_world.data_dir()).await,
        None
    );
    forced_world.tear_down().await.expect("shutdown forced-group server");

    // A deliberately escaped descendant is not claimed as graceful-group
    // coverage.  It must not hold PID 1 indefinitely after the direct child
    // finishes; guest poweroff is the boundary that disposes it.
    let escape_tmp = tempfile::Builder::new()
        .prefix("vll-s10a-escape-")
        .tempdir_in(default_staging_root())
        .expect("escape fixture dir");
    let escape_script = write_guest_script(
        escape_tmp.path(),
        "group-escape",
        "/bin/setsid /bin/sh -c 'trap \"\" TERM; while :; do /bin/sleep 1; done' &\nexit 7",
    );
    let escape_rootfs = stage_rootfs_with_guest_script(
        escape_tmp.path(),
        &fixture,
        &escape_script,
        "vll-group-escape",
    );
    let (escape_override, escape_evidence) = guest_control_override(GuestControlScript::Pass);
    let escape_world = GuestWorld::boot_with(BootOptions {
        node_file: None,
        adapters: Some(replace_vm_ports(escape_override)),
    })
    .await;
    let escape_api = escape_world.public_api();
    let escape_submit = deploy_vm_job(
        escape_api,
        "vll-s10a-escape",
        "/sbin/vll-group-escape",
        &fixture.kernel_path,
        &escape_rootfs,
    )
    .await;
    let escape_terminal =
        poll_until_terminal(escape_api, &escape_submit.workload_id, Duration::from_secs(15))
            .await
            .expect("escaped descendant cannot hold guest poweroff indefinitely");
    assert_eq!(escape_terminal.rows.first().and_then(|row| row.exit_code), Some(7));
    assert_eq!(escape_evidence.guest_text().matches("EXIT 7\n").count(), 1);
    let escape_alloc = alloc_id_of(&escape_terminal);
    assert_normal_vmm_reap(&events, &escape_alloc);
    assert_eq!(
        wait_for_vm_artifact_absence(&escape_alloc, &escape_rootfs, escape_world.data_dir()).await,
        None
    );
    escape_world.tear_down().await.expect("shutdown escape server");
}

/// CONTRACT_SHAPE: bounded-change.
/// S-VLL-10b. Before EXEC: EOF, malformed and unexpected frame start no child.
/// During execution: EOF, malformed frame and duplicate EXEC preserve framing
/// and bounded teardown
/// with no false EXIT. Source-local File/process-boundary tests pin every exact
/// typed error; this qualified-native case retains group, reap and poweroff
/// evidence separately. EINTR retains deadlines; ESRCH is absence; ECHILD
/// cannot lose direct status. Real accepted host/init control path, not a
/// second guest supervisor.
#[allow(clippy::doc_markdown, reason = "exact per-test contract declaration")]
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guest_control_stream_errors_keep_bounded_teardown_and_original_error() {
    let fixture = VmFixture::provision(&default_staging_root()).expect("provision VM fixture");
    let never_run = "exit 0";

    for (label, script) in [
        ("vll-s10b-pre-eof", GuestControlScript::EofBeforeExec),
        ("vll-s10b-pre-malformed", GuestControlScript::MalformedBeforeExec),
        ("vll-s10b-pre-unexpected", GuestControlScript::ShutdownBeforeExec),
    ] {
        let (terminal, evidence) =
            run_guest_control_case(&fixture, label, script, never_run, Duration::from_secs(30))
                .await;
        // The source-local File-boundary test proves that the operator closure
        // is never entered.  At this native boundary, a finalized Failed row
        // is published only after the VMM exit watcher has consumed the clean
        // guest poweroff and the host has reaped the VMM.  The bounded poll
        // above and the wire transcript are the durable host observations;
        // serial console delivery is deliberately not part of this oracle.
        let row = terminal.rows.first().expect("one finalized pre-EXEC allocation row");
        assert_eq!(
            row.state,
            AllocStateWire::Failed,
            "{label} must remain a failed no-report execution, never a completed operator command"
        );
        assert!(
            matches!(row.terminal.as_ref(), Some(overdrive_core::TerminalCondition::Failed { .. })),
            "{label} must finalize as failure, never as a completed operator command: {:?}",
            row.terminal
        );
        assert!(
            matches!(
                row.reason.as_ref(),
                Some(TransitionReason::WorkloadCrashedImmediately { signal: None, .. })
            ),
            "{label} must reach terminal observation through clean guest poweroff, not forced VMM termination: {:?}",
            row.reason
        );
        let guest_transcript = evidence.guest_text();
        assert_eq!(
            guest_transcript.lines().filter(|line| line.starts_with("READY ")).count(),
            1,
            "{label} must exercise the accepted native READY-to-first-EXEC boundary"
        );
        assert_eq!(
            guest_transcript.matches("EXIT ").count(),
            0,
            "a pre-EXEC failure cannot fabricate EXIT"
        );
    }

    // After EXEC, EOF/malformed/duplicate control retain their original cause
    // only after the live group has been bounded and reaped.  A second EXIT is
    // never fabricated.  The 60-second command makes it impossible for a
    // legacy child.wait-before-control implementation to pass by natural exit.
    for (label, script) in [
        ("vll-s10b-post-eof", GuestControlScript::ExecThenEof),
        ("vll-s10b-post-malformed", GuestControlScript::ExecThenMalformed),
        ("vll-s10b-post-duplicate", GuestControlScript::ExecThenDuplicate),
    ] {
        let started = std::time::Instant::now();
        let (_terminal, evidence) = run_guest_control_case(
            &fixture,
            label,
            script,
            "trap 'exit 41' TERM\nwhile :; do /bin/sleep 1; done",
            Duration::from_secs(8),
        )
        .await;
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "{label} must terminate inside one five-second group grace"
        );
        let console = evidence.console_text();
        // Keep this qualified-native oracle on effects that survive guest
        // shutdown. The source-local File/process-boundary acceptance test
        // independently distinguishes Io(UnexpectedEof), BeaconParse and
        // UnexpectedBeaconMessage(Exec); serial console text is not that
        // typed-cause oracle.
        assert_eq!(
            evidence.guest_text().matches("EXIT ").count(),
            0,
            "failed running streams never emit a successful or duplicate EXIT"
        );
        assert!(console.contains("group-complete"), "{label} must reap before error: {console}");
        assert!(
            console.contains("poweroff-requested"),
            "{label} must reach the existing fatal poweroff path: {console}"
        );
    }
}
