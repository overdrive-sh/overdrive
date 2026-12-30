//! Declared `[resources]` size the guest's real hardware (ADR-0082 sizing): `cpu` sets the guest's
//! online vCPU count, `memory` its RAM. Four tests: a two-core request, a sub-core request that still
//! boots one usable vCPU, a 2 GiB memory request, and both figures together on one VM shape.
//!
//! # Owner path, stimulus, oracle
//!
//! Each test boots the production server inside a disposable `cgroup-default` guest (`GuestWorld`,
//! the real adapters and the real dataplane) and submits a `[vm]` job through `PublicApi`. The figures
//! are observed from INSIDE the guest, never against the constructed hypervisor config: the injected
//! guest command reads its own online CPU count (`available_parallelism`, the guest kernel's
//! `sched_getaffinity`) or its own total RAM (`sysinfo(2)`) and exits with it. `overdrive-init`
//! forwards the exit status onto the beacon, the host classifies it, and it lands in the allocation
//! row's reason as `WorkloadCrashedImmediately { exit_code }`. A guest that never booted fails the
//! boot deadline with no exit code, so a terminal row that carries the code is also the proof that
//! the guest reached Running and executed on real vCPUs and real memory.
//!
//! # Tier and placement
//!
//! Tier 3, `nested-launch-rustc` guest. The guest is the isolation boundary, so no cross-test
//! serialisation is declared.

#![cfg(feature = "integration-tests")]
#![allow(clippy::missing_panics_doc, clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::path::PathBuf;
use std::time::Duration;

use overdrive_control_plane::api::AllocStatusResponse;
use overdrive_core::TransitionReason;
use overdrive_system_conformance::guest_world::GuestWorld;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{
    VmFixture, build_static_binary, default_staging_root, stage_rootfs_with_extra_binary,
};
use tempfile::TempDir;

/// How long a guest takes to boot, run its report command and settle terminal.
const TERMINAL_WAIT: Duration = Duration::from_secs(90);

/// 2 GiB: the declared operator figure, and the RAM the guest observes.
const DECLARED_MEMORY_BYTES: u64 = 2_147_483_648;

/// The 8-bit exit-code channel cannot carry raw bytes, so the guest reports RAM in 16 MiB units.
const UNIT_BYTES: u64 = 16 * 1024 * 1024;

/// 2 GiB in report units.
const DECLARED_UNITS: i32 = 128;

/// The guest kernel reserves a little of the declared RAM (up to 128 MiB, 8 units); it never sees
/// more than the hypervisor gave it.
const MIN_UNITS: i32 = DECLARED_UNITS - 8;

/// A guest that exits with its own online vCPU count: `available_parallelism` resolves through
/// `sched_getaffinity(2)`, needing neither `/proc` (the minimal rootfs mounts none) nor coreutils.
const REPORT_CPUS_SOURCE: &str = "fn main() {\n    let n = std::thread::available_parallelism()\n        \
     .map(|v| v.get())\n        .unwrap_or(0);\n    std::process::exit(n as i32);\n}\n";

/// A guest that exits with its own total RAM in 16 MiB units, read through `sysinfo(2)`. The struct
/// mirrors the kernel's x86_64 layout; only `totalram` and `mem_unit` are read.
const REPORT_MEM_SOURCE: &str = "#[repr(C)]\nstruct SysInfo {\n    uptime: i64,\n    loads: [u64; 3],\n    \
     totalram: u64,\n    freeram: u64,\n    sharedram: u64,\n    bufferram: u64,\n    \
     totalswap: u64,\n    freeswap: u64,\n    procs: u16,\n    pad: u16,\n    \
     totalhigh: u64,\n    freehigh: u64,\n    mem_unit: u32,\n    _tail: [u8; 16],\n}\n\
     extern \"C\" {\n    fn sysinfo(info: *mut SysInfo) -> i32;\n}\n\
     fn main() {\n    \
     let mut si: SysInfo = unsafe { std::mem::zeroed() };\n    \
     let rc = unsafe { sysinfo(&mut si as *mut SysInfo) };\n    \
     if rc != 0 {\n        std::process::exit(255);\n    }\n    \
     let unit = if si.mem_unit == 0 { 1u64 } else { si.mem_unit as u64 };\n    \
     let total_bytes = si.totalram.saturating_mul(unit);\n    \
     let units_16mib = (total_bytes / (16u64 * 1024 * 1024)).min(255);\n    \
     std::process::exit(units_16mib as i32);\n}\n";

/// A guest rootfs with one report binary staged, beside the shared fixture's kernel.
struct ReportGuest {
    fixture: VmFixture,
    /// Holds the staged rootfs; removed when the test ends.
    _dir: TempDir,
    rootfs: PathBuf,
}

/// Build `source` as a static guest binary and stage it at `/sbin/<guest_name>`.
fn stage_report_guest(prefix: &str, guest_name: &str, source: &str) -> ReportGuest {
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("provision the shared VM fixture");
    let dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(&staging_root)
        .expect("tempdir on the reflink-capable staging root (never tmpfs)");
    let binary = build_static_binary(dir.path(), guest_name, source);
    let rootfs = stage_rootfs_with_extra_binary(dir.path(), &fixture, &binary, guest_name);
    ReportGuest { fixture, _dir: dir, rootfs }
}

/// The exit code the guest reported, carried by the first row's
/// `WorkloadCrashedImmediately { exit_code }`. Panics with the actual row for any other terminal
/// shape (a boot-deadline failure with no exit code means the guest never reached Running).
fn guest_reported_exit_code(out: &AllocStatusResponse, what: &str) -> i32 {
    let row = out.rows.first().expect("one allocation row for the deployed VM job");
    match row.reason {
        Some(TransitionReason::WorkloadCrashedImmediately { exit_code: Some(code), .. }) => code,
        ref other => panic!(
            "the guest must report its {what} as an exit code (proving it reached Running and \
             executed), got state={:?} reason={other:?}",
            row.state,
        ),
    }
}

/// The `[resources]` memory string the public API takes for `bytes`.
fn memory_figure(bytes: u64) -> String {
    format!("{bytes}B")
}

fn assert_two_gib_observed(observed_units: i32) {
    assert!(
        (MIN_UNITS..=DECLARED_UNITS).contains(&observed_units),
        "declared memory = 2 GiB must be observed as ~2 GiB inside the guest (sysinfo totalram, \
         never the generated hypervisor config): expected {MIN_UNITS}..={DECLARED_UNITS} units of \
         16 MiB (a little below 2 GiB for kernel reservation, never above), got {observed_units} \
         ({} MiB)",
        observed_units * 16,
    );
}

/// A VM declaring `cpu = 2000m` boots a guest that reports exactly two online CPUs, observed from
/// inside the guest: `round_up(2000 / 1000) = 2`.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn declared_cpu_2000_yields_two_guest_online_cpus() {
    let guest = stage_report_guest("vm-resources-", "reportcpus", REPORT_CPUS_SOURCE);
    let world = GuestWorld::boot().await;
    let api = world.public_api();

    let workload = api
        .deploy_vm_job_sized(
            "vm-cpu-2000",
            "/sbin/reportcpus",
            &guest.fixture.kernel_path,
            &guest.rootfs,
            "2000m",
            "256MiB",
        )
        .await;
    let out = api.poll_until_terminal(&workload, TERMINAL_WAIT).await;
    assert_eq!(
        guest_reported_exit_code(&out, "online vCPU count"),
        2,
        "cpu = '2000m' must derive 2 vCPUs (round_up(2000/1000)) and the guest must observe \
         exactly 2 online CPUs FROM INSIDE (available_parallelism), never VmConfig.vcpus",
    );

    world.tear_down().await.expect("clean shutdown");
}

/// A VM declaring `cpu = 250m` (sub-core) still boots a usable guest with exactly ONE online CPU
/// (floor at one, no fractional vCPU). The guest reporting exit code 1 proves both: it observed one
/// online CPU, and it reached Running and executed (a 0-vCPU VM would be unbootable and would fail
/// the boot deadline with no exit code).
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sub_core_cpu_250_yields_one_guest_online_cpu_and_reaches_running() {
    let guest = stage_report_guest("vm-resources-", "reportcpus", REPORT_CPUS_SOURCE);
    let world = GuestWorld::boot().await;
    let api = world.public_api();

    let workload = api
        .deploy_vm_job_sized(
            "vm-cpu-250",
            "/sbin/reportcpus",
            &guest.fixture.kernel_path,
            &guest.rootfs,
            "250m",
            "256MiB",
        )
        .await;
    let out = api.poll_until_terminal(&workload, TERMINAL_WAIT).await;
    assert_eq!(
        guest_reported_exit_code(&out, "online vCPU count"),
        1,
        "cpu = '250m' must floor at 1 vCPU (max(1, round_up(250/1000))) and the guest must \
         observe exactly 1 online CPU FROM INSIDE; the exit code arriving at all proves the \
         allocation reached Running and executed (a 0-vCPU VM would be unbootable)",
    );

    world.tear_down().await.expect("clean shutdown");
}

/// A VM declaring `memory = 2 GiB` boots a guest that observes approximately 2 GiB of RAM from
/// inside (its own `sysinfo(2)` `totalram`, never the generated hypervisor config), and the
/// allocation row carries the declared figure verbatim.
///
/// The guest reports its RAM in 16 MiB units (2 GiB is 128), so the host asserts a tolerance band
/// `[MIN_UNITS, DECLARED_UNITS]`: a little below the declared figure for the guest kernel's own
/// reservation, never above. Exact equality would be wrong.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn declared_memory_2gib_is_guest_observed_and_reported_by_describe() {
    assert_eq!(DECLARED_MEMORY_BYTES / UNIT_BYTES, 128, "the report units match the 2 GiB figure");
    let guest = stage_report_guest("vm-resources-", "reportmem", REPORT_MEM_SOURCE);
    let world = GuestWorld::boot().await;
    let api = world.public_api();

    let workload = api
        .deploy_vm_job_sized(
            "vm-mem-2gib",
            "/sbin/reportmem",
            &guest.fixture.kernel_path,
            &guest.rootfs,
            "1000m",
            &memory_figure(DECLARED_MEMORY_BYTES),
        )
        .await;
    let out = api.poll_until_terminal(&workload, TERMINAL_WAIT).await;

    // The guest observes approximately 2 GiB FROM INSIDE (sysinfo totalram).
    assert_two_gib_observed(guest_reported_exit_code(&out, "total RAM in 16 MiB units"));

    // The status snapshot carries the declared figure verbatim.
    assert_eq!(
        out.rows
            .first()
            .expect("one allocation row for the deployed VM job")
            .resources
            .memory
            .bytes(),
        DECLARED_MEMORY_BYTES,
        "the status row must carry the declared memory verbatim",
    );

    world.tear_down().await.expect("clean shutdown");
}

/// A VM declaring `cpu = 2000m` AND `memory = 2 GiB` boots a guest that observes BOTH exactly two
/// online vCPUs AND ~2 GiB of RAM, from inside the guest, on the single private memory backing.
///
/// The 8-bit exit-code channel carries one figure per boot, so the same declared size is deployed
/// twice against one server: once reporting online vCPUs, once reporting total RAM. Both deploys
/// carry the identical `[resources]`, so the claim is "for one VM shape, both sizing dimensions land
/// correctly".
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn declared_cpu_and_memory_match_guest_observed_on_single_private_backing() {
    let cpu_guest = stage_report_guest("vm-resources-cpu-", "reportcpus", REPORT_CPUS_SOURCE);
    let mem_guest = stage_report_guest("vm-resources-mem-", "reportmem", REPORT_MEM_SOURCE);
    let world = GuestWorld::boot().await;
    let api = world.public_api();
    let memory = memory_figure(DECLARED_MEMORY_BYTES);

    // Dimension 1: the derived vCPU count, guest-observed.
    let cpu_workload = api
        .deploy_vm_job_sized(
            "vm-parity-cpu",
            "/sbin/reportcpus",
            &cpu_guest.fixture.kernel_path,
            &cpu_guest.rootfs,
            "2000m",
            &memory,
        )
        .await;
    let cpu_out = api.poll_until_terminal(&cpu_workload, TERMINAL_WAIT).await;
    assert_eq!(
        guest_reported_exit_code(&cpu_out, "online vCPU count"),
        2,
        "cpu = '2000m' (with memory = 2 GiB) must derive 2 vCPUs and the guest must observe \
         exactly 2 online CPUs FROM INSIDE, on the single private backing",
    );

    // Dimension 2: the declared memory, guest-observed, the same declared size.
    let mem_workload = api
        .deploy_vm_job_sized(
            "vm-parity-mem",
            "/sbin/reportmem",
            &mem_guest.fixture.kernel_path,
            &mem_guest.rootfs,
            "2000m",
            &memory,
        )
        .await;
    let mem_out = api.poll_until_terminal(&mem_workload, TERMINAL_WAIT).await;
    assert_two_gib_observed(guest_reported_exit_code(&mem_out, "total RAM in 16 MiB units"));

    world.tear_down().await.expect("clean shutdown");
}
