//! The VM workload journey, driven through the server's public API: a `[vm]` job runs to completion and
//! its guest exit code reaches the operator, a guest that never starts is never reported Running, the
//! hypervisor is contained in the allocation's cgroup scope, the boot-deadline arm leaks nothing, a guest
//! exit report outranks the hypervisor's own teardown exit, a VM that exceeds its declared memory is
//! diagnosed as out-of-memory, and two VM jobs on one node each boot from the rootfs their own spec named
//! (GH #42, US-VM-1; S-VM-01, 02, 03, 05, 11, 14, 15, 19, 54).
//!
//! # Owner path, stimulus, oracle
//!
//! Each test boots the production server inside a disposable `cgroup-default` guest (`GuestWorld`, the
//! real adapters and the real dataplane) and submits a VM job through `PublicApi`. The kernel and rootfs
//! reach the driver through the job's own `vm` block; no node-level artifact is configured. Oracle: the
//! allocation rows the public API describes, and, where the claim is about the host, the guest's own
//! `/proc`, cgroupfs and run directories read through `overdrive_testing::vmm_process`.
//!
//! # Tier and placement
//!
//! Tier 3, `nested-launch-rustc` guest. Example-only (Mandate 9). The guest is the isolation boundary, so
//! no cross-test serialisation is declared.

#![cfg(feature = "integration-tests")]
#![allow(clippy::missing_panics_doc, clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse};
use overdrive_core::TransitionReason;
use overdrive_core::cgroup::CgroupPath;
use overdrive_core::id::AllocationId;
use overdrive_core::vm::config::{MemoryPlan, RootfsPlan, VmRunDir, clone_staging_dir};
use overdrive_system_conformance::PublicApi;
use overdrive_system_conformance::guest_world::GuestWorld;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{
    VmFixture, build_spin_binary, build_static_binary, default_staging_root,
    stage_rootfs_with_extra_binary,
};
use overdrive_testing::vmm_process::{
    find_cloud_hypervisor_pid, hypervisor_argv_for_alloc, no_cloud_hypervisor_process_running,
};

const MEMORY_128_MIB: u64 = 134_217_728;

/// Submits one single-replica VM Job (`[job]`+`[vm]`+`[resources]`) through the public API.
async fn deploy_vm_job(
    api: &PublicApi,
    id: &str,
    command: &str,
    kernel: &Path,
    rootfs: &Path,
) -> String {
    let body = serde_json::json!({ "spec": {
        "kind": "job",
        "id": id,
        "replicas": 1,
        "resources": { "cpu": "500m", "memory": "128MiB" },
        "vm": { "command": command, "args": [], "kernel": kernel, "rootfs": rootfs },
    }});
    api.submit_workload(id, &body).await;
    id.to_owned()
}

fn staging_tempdir(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(default_staging_root())
        .expect("tempdir on the reflink-capable staging root (never tmpfs -- cloud-hypervisor disk I/O needs O_DIRECT, which tmpfs cannot support)")
}

fn fixture() -> VmFixture {
    VmFixture::provision(&default_staging_root()).expect("provision the shared VM fixture")
}

/// A static guest binary that exits with `exit_code`.
fn exit_code_binary(tmp: &Path, exit_code: u8) -> PathBuf {
    build_static_binary(
        tmp,
        &format!("exit{exit_code}"),
        &format!("fn main() {{ std::process::exit({exit_code}); }}"),
    )
}

/// An EMPTY, validly-formatted 64 MiB ext4 image with no staged content at all, no `/sbin/init`: the
/// kernel's no-`init=` fallback search exhausts every candidate and the guest never beacons, so the boot
/// deadline elapses.
fn empty_rootfs(tmp: &Path) -> PathBuf {
    let path = tmp.join("empty-rootfs.ext4");
    {
        let file = std::fs::File::create(&path).expect("create empty rootfs image");
        file.set_len(64 * 1024 * 1024).expect("size empty rootfs image");
    }
    let status = Command::new("mkfs.ext4")
        .arg("-F")
        .args(["-L", "overdrive-vm-ws-empty"])
        .arg(&path)
        .status()
        .expect("spawn mkfs.ext4 for the empty rootfs image");
    assert!(status.success(), "mkfs.ext4 must format the empty rootfs image");
    path
}

async fn describe_once(api: &PublicApi, workload_id: &str) -> AllocStatusResponse {
    api.try_alloc_status(workload_id)
        .await
        .unwrap_or_else(|cause| panic!("workload status must succeed while polling: {cause}"))
}

/// Polls until the first allocation row is in `wanted`, recording every state observed on the way.
async fn poll_until_state(
    api: &PublicApi,
    workload_id: &str,
    wanted: AllocStateWire,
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
            if row.state == wanted {
                return (out, observed);
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "workload {workload_id} did not reach {wanted:?} within {max_wait:?}; observed: \
             {observed:?}",
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn poll_until_running(
    api: &PublicApi,
    workload_id: &str,
    max_wait: Duration,
) -> AllocStatusResponse {
    poll_until_state(api, workload_id, AllocStateWire::Running, max_wait).await.0
}

/// Polls until the first allocation row is terminal (`Terminated` or `Failed`, with its terminal
/// condition recorded).
async fn poll_until_terminal(
    api: &PublicApi,
    workload_id: &str,
    max_wait: Duration,
) -> AllocStatusResponse {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let out = describe_once(api, workload_id).await;
        if out.rows.first().is_some_and(|row| {
            matches!(row.state, AllocStateWire::Terminated | AllocStateWire::Failed)
                && row.terminal.is_some()
        }) {
            return out;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "workload {workload_id} did not reach a terminal state within {max_wait:?}; last row: \
             {:?}",
            out.rows.first(),
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Drives a never-self-terminating guest through the operator stop verb and confirms it lands
/// `Terminated`. Hygiene, not an acceptance claim: production spawns the VMM with `kill_on_drop(false)`,
/// so a still-Running guest would outlive the server's shutdown.
async fn stop_and_confirm_terminated(api: &PublicApi, workload_id: &str) {
    api.stop_workload(workload_id).await;
    let stopped = poll_until_terminal(api, workload_id, Duration::from_secs(30)).await;
    assert_eq!(
        stopped.rows.first().expect("one allocation row for the stopped workload").state,
        AllocStateWire::Terminated,
        "an operator stop must drive the never-self-terminating allocation {workload_id} to \
         Terminated before the server is torn down",
    );
}

/// S-VM-01 — a VM workload runs to completion and its exit code reaches the operator.
///
/// ```gherkin
/// Given Ana has deployed a VM workload whose guest command exits 0
/// When the guest finishes
/// Then the allocation is Terminated
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_workload_runs_to_completion_and_exit_code_reaches_operator() {
    let fixture = fixture();
    let tmp = staging_tempdir("vm-ws-");
    let exit0 = exit_code_binary(tmp.path(), 0);
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &exit0, "exit0");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let id = deploy_vm_job(api, "vm-exit0", "/sbin/exit0", &fixture.kernel_path, &rootfs).await;

    let out = poll_until_terminal(api, &id, Duration::from_secs(60)).await;
    let row = out.rows.first().expect("one allocation row for a freshly-deployed job");
    assert_eq!(
        row.state,
        AllocStateWire::Terminated,
        "a guest that exits 0 must reach Terminated (classify()'s CleanExit branch), got {:?} \
         (reason={:?})",
        row.state,
        row.reason,
    );

    world.tear_down().await.expect("clean shutdown");
}

/// S-VM-02 — a non-zero guest exit code is reported, never the hypervisor's own (a clean guest poweroff
/// makes the hypervisor exit 0 whatever the supervised workload returned).
///
/// ```gherkin
/// Given Ana has deployed a VM workload whose guest command exits 7
/// When the guest finishes
/// Then the allocation is Failed with the guest's exit code 7
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_non_zero_guest_exit_code_is_reported_not_the_hypervisors() {
    let fixture = fixture();
    let tmp = staging_tempdir("vm-ws-");
    let exit7 = exit_code_binary(tmp.path(), 7);
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &exit7, "exit7");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let id = deploy_vm_job(api, "vm-exit7", "/sbin/exit7", &fixture.kernel_path, &rootfs).await;

    let out = poll_until_terminal(api, &id, Duration::from_secs(60)).await;
    let row = out.rows.first().expect("one allocation row for a freshly-deployed job");
    assert_eq!(
        row.state,
        AllocStateWire::Failed,
        "a guest that exits 7 must reach Failed (classify()'s Crashed branch), got {:?}",
        row.state,
    );
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(7),
                signal: None,
                ..
            })
        ),
        "the reported exit_code must be the GUEST's 7, never the VMM's own clean 0 -- got \
         reason={:?}",
        row.reason,
    );

    world.tear_down().await.expect("clean shutdown");
}

/// S-VM-03 — a guest whose rootfs has no working init never reaches Running: the boot deadline (30s)
/// elapses, the allocation goes Pending directly to Failed, and every polled snapshot along the way is a
/// state other than Running (K2 guardrail).
///
/// ```gherkin
/// Given Ana has deployed a VM workload whose rootfs has no working init
/// When the boot deadline elapses
/// Then the allocation is Failed
/// And no observation along the way reported it Running
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_guest_that_never_starts_is_never_reported_running() {
    let fixture = fixture();
    let tmp = staging_tempdir("vm-ws-");
    let broken_rootfs = empty_rootfs(tmp.path());

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let id = deploy_vm_job(
        api,
        "vm-broken-init",
        "/sbin/anything",
        &fixture.kernel_path,
        &broken_rootfs,
    )
    .await;

    // Poll continuously, comfortably past the 30s boot deadline.
    let (_, observed) =
        poll_until_state(api, &id, AllocStateWire::Failed, Duration::from_secs(90)).await;
    assert!(
        !observed.contains(&AllocStateWire::Running),
        "a guest with no working init must NEVER be reported Running (K2 guardrail); observed: \
         {observed:?}",
    );

    world.tear_down().await.expect("clean shutdown");
}

/// S-VM-05 — the platform contains the hypervisor it started: the real `cloud-hypervisor` process this
/// allocation's driver spawned is confined to the allocation's own cgroup scope.
///
/// ```gherkin
/// Given Ana has a VM workload Running
/// When the hypervisor process's cgroup is read
/// Then it names the allocation's own scope
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_platform_contains_the_hypervisor_it_started() {
    let fixture = fixture();
    let tmp = staging_tempdir("vm-ws-");
    // A long-lived guest: the assertion reads the LIVE, Running process's containment.
    let spin = build_spin_binary(tmp.path());
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &spin, "spin");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let id = deploy_vm_job(api, "vm-contained", "/sbin/spin", &fixture.kernel_path, &rootfs).await;
    poll_until_running(api, &id, Duration::from_secs(60)).await;

    let vmm_pid = find_cloud_hypervisor_pid();
    let cgroup_contents = std::fs::read_to_string(format!("/proc/{vmm_pid}/cgroup"))
        .expect("read /proc/<pid>/cgroup");
    assert!(
        cgroup_contents.contains(id.as_str()) || cgroup_contents.contains("vm-contained"),
        "the cloud-hypervisor process's cgroup must resolve to the allocation's own workload \
         scope, got: {cgroup_contents}"
    );

    stop_and_confirm_terminated(api, &id).await;
    world.tear_down().await.expect("clean shutdown");
}

/// S-VM-14 — the deadline arm of the three-way boot race leaks nothing: a guest that never beacons ready
/// reaches Failed once the boot deadline elapses, and no hypervisor process, run directory, rootfs clone
/// or cgroup scope remains for the allocation. The supervision claim is released as the last statement of
/// the same synchronous cleanup that performs every other asserted effect, and no operator surface
/// exposes it, so the other four effects landing is the black-box evidence.
///
/// ```gherkin
/// Given Ana has deployed a VM workload whose guest never beacons ready
/// When the boot deadline elapses
/// Then the allocation is Failed
/// And no hypervisor process, rootfs clone, run directory or cgroup scope remains
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_deadline_arm_leaks_nothing() {
    let fixture = fixture();
    let tmp = staging_tempdir("vm-ws-");
    let broken_rootfs = empty_rootfs(tmp.path());

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let id =
        deploy_vm_job(api, "vm-deadline", "/sbin/anything", &fixture.kernel_path, &broken_rootfs)
            .await;

    let out = poll_until_terminal(api, &id, Duration::from_secs(90)).await;
    let row = out.rows.first().expect("one allocation row for a freshly-deployed job");
    assert_eq!(
        row.state,
        AllocStateWire::Failed,
        "a guest that never beacons ready must reach Failed once the boot deadline elapses, got \
         {:?}",
        row.state,
    );
    let alloc =
        AllocationId::new(&row.alloc_id).expect("server-echoed alloc_id parses as AllocationId");

    assert!(
        no_cloud_hypervisor_process_running(),
        "the deadline arm's cleanup must terminate the VMM process; none may remain"
    );

    let master_bytes = std::fs::metadata(&broken_rootfs).expect("stat the broken rootfs").len();
    let rootfs_plan = RootfsPlan::for_alloc(
        broken_rootfs.clone(),
        master_bytes,
        &alloc,
        // The clone lands in the platform staging dir under the server data dir; the deadline arm
        // must remove it from there.
        &clone_staging_dir(world.data_dir()),
        Path::new("/run/overdrive/vm/clone-index"),
    );
    assert!(
        !rootfs_plan.clone_dest().exists(),
        "the deadline arm's cleanup must remove the per-launch rootfs clone at {}",
        rootfs_plan.clone_dest().display()
    );

    let run_dir = VmRunDir::for_alloc(Path::new("/run/overdrive/vm"), &alloc);
    assert!(
        !run_dir.path().exists(),
        "the deadline arm's cleanup must remove the run directory at {}",
        run_dir.path().display()
    );

    let scope_dir = CgroupPath::for_alloc(&alloc).resolve(Path::new("/sys/fs/cgroup"));
    assert!(
        !scope_dir.exists(),
        "the deadline arm's cleanup must remove the cgroup scope at {}",
        scope_dir.display()
    );

    world.tear_down().await.expect("clean shutdown");
}

/// S-VM-15 — a guest EXIT report is never overwritten by the hypervisor's own teardown exit: the guest
/// writes `EXIT 7` and only then powers off, so every real guest exit races its report against the clean
/// hypervisor exit that follows. A lost race would report `exit_code: None` instead of the guest's 7.
///
/// ```gherkin
/// Given Ana has deployed a VM workload whose guest command exits 7
/// When the guest powers off and the hypervisor exits cleanly
/// Then the reported exit code is the guest's 7
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_guest_exit_report_is_never_overwritten_by_vmm_teardown_exit() {
    let fixture = fixture();
    let tmp = staging_tempdir("vm-ws-");
    let exit7 = exit_code_binary(tmp.path(), 7);
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &exit7, "exitreport");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let id = deploy_vm_job(
        api,
        "vm-exit-report-priority",
        "/sbin/exitreport",
        &fixture.kernel_path,
        &rootfs,
    )
    .await;

    let out = poll_until_terminal(api, &id, Duration::from_secs(60)).await;
    let row = out.rows.first().expect("one allocation row for a freshly-deployed job");
    assert_eq!(
        row.state,
        AllocStateWire::Failed,
        "a guest that exits 7 must reach Failed, got {:?}",
        row.state,
    );
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::WorkloadCrashedImmediately {
                exit_code: Some(7),
                signal: None,
                ..
            })
        ),
        "the guest's EXIT report must arrive and be classified before the ExitEvent is emitted \
         -- a lost race would report exit_code: None (the VMM's own clean, signal-less \
         teardown exit) instead of the guest's real 7; got reason={:?}",
        row.reason,
    );

    world.tear_down().await.expect("clean shutdown");
}

/// S-VM-11 — cloud-hypervisor present and healthy composes the `Vm` driver entry: a real-substrate boot
/// accepts a `[vm]` deploy. The registry reporting the VM driver as supported is observable only through
/// deploy acceptance: `PublicApi::submit_workload` asserts the `inserted` outcome, and a node with no VM
/// entry would instead classify the allocation Failed at dispatch.
///
/// ```gherkin
/// Given a node with cloud-hypervisor present and healthy
/// When Ana deploys a [vm] spec
/// Then the deploy is accepted as a fresh insert
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_registry_reports_vm_supported_when_cloud_hypervisor_present_and_healthy() {
    let fixture = fixture();
    let tmp = staging_tempdir("vm-ws-");
    let exit0 = exit_code_binary(tmp.path(), 0);
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &exit0, "exit0vm11");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    // `submit_workload` asserts a 200 and the `inserted` outcome.
    deploy_vm_job(api, "vm-registry-supported", "/sbin/exit0vm11", &fixture.kernel_path, &rootfs)
        .await;

    world.tear_down().await.expect("clean shutdown");
}

/// S-VM-19 — a VM that exceeds its declared memory is diagnosed as OOM, never a bare signal 9.
///
/// Forces a REAL cgroup OOM: once the allocation is Running (its scope exists, the guest booted under the
/// full declared 128 MiB), the test overwrites the real `<scope>/memory.max` with a much tighter value,
/// reproducing the "wrong `reserve_bytes`" state the diagnosis exists to catch. The memory-hog guest then
/// breaches the tightened ceiling and the kernel OOM-kills the confined hypervisor, so `memory.events`'s
/// `oom_kill` is a real kernel-incremented fact when the exit watcher reads it. `limit_bytes` is asserted
/// against `MemoryPlan::derive(declared).cgroup_max_bytes()`, the ceiling the driver captured at start,
/// never the tightened value written afterwards.
///
/// ```gherkin
/// Given Ana has a VM workload Running whose guest keeps allocating memory
/// When the allocation's memory ceiling is breached and the kernel kills the hypervisor
/// Then the allocation is Failed with VmOutOfMemory naming the original ceiling
/// ```
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vm_that_exceeds_declared_memory_is_diagnosed_as_oom_not_bare_signal_9() {
    const TIGHTENED_MEMORY_MAX_BYTES: u64 = 24 * 1024 * 1024;

    let fixture = fixture();
    let tmp = staging_tempdir("vm-ws-");
    // Grows and dirties an anonymous buffer without bound; `resize` writes every new byte, so the
    // pages are genuinely committed, and the stride touch is insurance against a stdlib fast path.
    let memhog = build_static_binary(
        tmp.path(),
        "memhog",
        "fn main() {\n\
         \x20   let mut buf: Vec<u8> = Vec::new();\n\
         \x20   let chunk: usize = 2 * 1024 * 1024;\n\
         \x20   loop {\n\
         \x20       let start = buf.len();\n\
         \x20       buf.resize(start + chunk, 0xABu8);\n\
         \x20       let mut i = start;\n\
         \x20       while i < buf.len() {\n\
         \x20           buf[i] = buf[i].wrapping_add(1);\n\
         \x20           i += 4096;\n\
         \x20       }\n\
         \x20       std::thread::sleep(std::time::Duration::from_millis(100));\n\
         \x20   }\n\
         }\n",
    );
    let rootfs = stage_rootfs_with_extra_binary(tmp.path(), &fixture, &memhog, "memhog");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let id = deploy_vm_job(api, "vm-oom", "/sbin/memhog", &fixture.kernel_path, &rootfs).await;

    // Running first: the cgroup scope must exist before its real memory.max can be tightened.
    let running = poll_until_running(api, &id, Duration::from_secs(60)).await;
    let alloc = AllocationId::new(&running.rows.first().expect("the Running row").alloc_id)
        .expect("server-echoed alloc_id parses as AllocationId");

    let scope_memory_max =
        CgroupPath::for_alloc(&alloc).resolve(Path::new("/sys/fs/cgroup")).join("memory.max");
    std::fs::write(&scope_memory_max, TIGHTENED_MEMORY_MAX_BYTES.to_string()).unwrap_or_else(
        |err| {
            panic!(
                "write a tightened real memory.max at {}: {err} -- the alloc's cgroup scope must \
                 already exist (Running was confirmed above)",
                scope_memory_max.display()
            )
        },
    );

    let out = poll_until_terminal(api, &id, Duration::from_secs(60)).await;
    let row = out.rows.first().expect("one allocation row for a freshly-deployed job");
    assert_eq!(
        row.state,
        AllocStateWire::Failed,
        "a genuinely cgroup-OOM-killed VM must reach Failed (a crash), never Terminated, got {:?} \
         (reason={:?})",
        row.state,
        row.reason,
    );
    let expected_limit_bytes = MemoryPlan::derive(MEMORY_128_MIB).cgroup_max_bytes();
    match &row.reason {
        Some(TransitionReason::VmOutOfMemory { limit_bytes, oom_kill_count }) => {
            assert_eq!(
                *limit_bytes, expected_limit_bytes,
                "limit_bytes must be MemoryPlan::cgroup_max_bytes() -- the ORIGINALLY-COMPUTED \
                 ceiling VmDriver captured at start, never this test's artificially-tightened value"
            );
            assert!(
                *oom_kill_count > 0,
                "oom_kill_count must be a REAL, kernel-incremented positive fact -- got 0"
            );
        }
        other => panic!(
            "a VM whose real, artificially-tightened memory.max was genuinely breached must be \
             diagnosed TransitionReason::VmOutOfMemory{{limit_bytes, oom_kill_count}}, NEVER a \
             bare signal 9 / WorkloadCrashedImmediately -- got {other:?}"
        ),
    }

    world.tear_down().await.expect("clean shutdown");
}

/// S-VM-54 / `@contract-shape:bounded-change` — two VM jobs deployed to ONE running node, naming
/// DIFFERENT rootfs images, both reach Running, and each boots from the image its own spec named.
///
/// ```gherkin
/// Given a kernel and two distinct ext4 rootfs images staged in separate directories
/// And a node with no kernel or rootfs configured anywhere
/// When Ana deploys one spec naming each image
/// Then both allocations reach Running
/// And each booted from the rootfs image its own spec named
/// ```
///
/// Two discriminators, each load-bearing. Host-side: the two masters sit in two different parent
/// directories and each allocation derives its own clone in the platform staging dir, which a re-introduced
/// node-level default cannot imitate. In-guest: each image carries a different long-lived guest binary and
/// each spec names only its own, so a mismatched image could not stay Running. The allocation-scoped
/// `hypervisor_argv_for_alloc` is used because `find_cloud_hypervisor_pid` assumes exactly one VM.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_vm_jobs_on_one_serve_each_boot_from_the_rootfs_their_own_spec_named() {
    let fixture = fixture();
    let tmp_one = staging_tempdir("vm-ws-s54-one-");
    let tmp_two = staging_tempdir("vm-ws-s54-two-");
    let spin_one = build_spin_binary(tmp_one.path());
    let spin_two = build_spin_binary(tmp_two.path());
    let rootfs_one = stage_rootfs_with_extra_binary(tmp_one.path(), &fixture, &spin_one, "spinone");
    let rootfs_two = stage_rootfs_with_extra_binary(tmp_two.path(), &fixture, &spin_two, "spintwo");

    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let id_one =
        deploy_vm_job(api, "vm-s54-one", "/sbin/spinone", &fixture.kernel_path, &rootfs_one).await;
    let id_two =
        deploy_vm_job(api, "vm-s54-two", "/sbin/spintwo", &fixture.kernel_path, &rootfs_two).await;

    // 90s: comfortably above the 30s boot deadline for two concurrent real guest boots.
    let running_one = poll_until_running(api, &id_one, Duration::from_secs(90)).await;
    let running_two = poll_until_running(api, &id_two, Duration::from_secs(90)).await;
    let row_one = running_one.rows.first().expect("one allocation row for the first job");
    let row_two = running_two.rows.first().expect("one allocation row for the second job");
    for row in [row_one, row_two] {
        assert_eq!(
            row.reason,
            Some(TransitionReason::Started),
            "a Running VM allocation carries the beacon-win progress marker; got {:?}",
            row.reason,
        );
    }
    let alloc_one = AllocationId::new(&row_one.alloc_id).expect("alloc_id parses");
    let alloc_two = AllocationId::new(&row_two.alloc_id).expect("alloc_id parses");

    let staging_dir = clone_staging_dir(world.data_dir());
    let clone_of = |rootfs: &Path, alloc: &AllocationId, index_dir: &Path| {
        let master_bytes = std::fs::metadata(rootfs).expect("stat the rootfs master").len();
        RootfsPlan::for_alloc(rootfs.to_path_buf(), master_bytes, alloc, &staging_dir, index_dir)
            .clone_dest()
            .to_path_buf()
    };
    let clone_one = clone_of(&rootfs_one, &alloc_one, tmp_one.path());
    let clone_two = clone_of(&rootfs_two, &alloc_two, tmp_two.path());

    assert!(
        clone_one.exists(),
        "the first allocation's per-launch clone must exist in the platform staging dir, at {}",
        clone_one.display(),
    );
    assert!(
        clone_two.exists(),
        "the second allocation's per-launch clone must exist in the platform staging dir, at {}",
        clone_two.display(),
    );
    assert_ne!(
        clone_one,
        clone_two,
        "each allocation must derive its OWN distinct per-launch clone; got the same path {}",
        clone_one.display(),
    );
    assert!(
        !clone_one.starts_with(tmp_one.path())
            && !clone_one.starts_with(tmp_two.path())
            && !clone_two.starts_with(tmp_one.path())
            && !clone_two.starts_with(tmp_two.path()),
        "the per-launch clones must live in the platform staging dir, NEVER under either operator's \
         own image directory (tmp_one={}, tmp_two={}) -- a node-level artifact default (or the pre-B1 \
         beside-the-master placement) is exactly what that would look like",
        tmp_one.path().display(),
        tmp_two.path().display(),
    );

    let argv_one = hypervisor_argv_for_alloc(&alloc_one);
    let argv_two = hypervisor_argv_for_alloc(&alloc_two);
    assert!(
        argv_one.contains(&clone_one.to_string_lossy().into_owned()),
        "the first allocation's live hypervisor argv must name ITS OWN clone {}; got: {argv_one}",
        clone_one.display(),
    );
    assert!(
        argv_two.contains(&clone_two.to_string_lossy().into_owned()),
        "the second allocation's live hypervisor argv must name ITS OWN clone {}; got: {argv_two}",
        clone_two.display(),
    );
    assert!(
        !argv_one.contains(&rootfs_two.to_string_lossy().into_owned()),
        "the first allocation's hypervisor argv must not reference the OTHER spec's master {}",
        rootfs_two.display(),
    );
    assert!(
        !argv_two.contains(&rootfs_one.to_string_lossy().into_owned()),
        "the second allocation's hypervisor argv must not reference the OTHER spec's master {}",
        rootfs_one.display(),
    );

    for id in [&id_one, &id_two] {
        stop_and_confirm_terminated(api, id).await;
    }
    world.tear_down().await.expect("clean shutdown");
}
