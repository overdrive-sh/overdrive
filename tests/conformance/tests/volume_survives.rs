//! Node-local persistent volume (GH #348, ADR-0311, ADR-0315, ADR-0317, ADR-0318): the operator
//! journey through the production server in a `volume-pool` guest (a nested-launch guest that carries
//! the volume pool), with the real Cloud Hypervisor fork and the real LVM pool. Nothing is installed
//! that production does not install: the pool is the guest's own, probed at boot by the host bundle.
//!
//! # Owner path, stimulus, oracle
//!
//! Each test boots the production server in a disposable guest (`GuestWorld`) and drives it through
//! `PublicApi` only: submit, stop and restart a Service workload, read its allocation rows. Faults
//! enter only at the kernel: a killed VMM, a suspended device (the old writer's in-flight I/O is
//! held, so its claim outlives its process), a device whose writes error, a second exclusive opener
//! of the device. `GuestWorld::kill` abandons the server while its VMM survives and
//! `GuestWorld::reboot` starts the replacement over the same data directory. Allocation ids are read
//! from rows.
//!
//! The guest command is a tiny script (`/sbin/boots`) that appends one 512-byte record `BOOT-<k>` to
//! the volume's first free block with an fsync and then sleeps (the drain tests run
//! `/sbin/boots-writing`, which keeps a write in flight; the failed-flush test runs
//! `/sbin/flushprobe`). The volume device is the device-mapper node
//! `/dev/mapper/overdrive-ovd--<hash>`. The test reads the device back from the host with direct I/O
//! (the volume is only read there; the VMM holds the writer claim), so what survives is observed in
//! the volume itself, never in guest-reported state.
//!
//! # Tier and placement
//!
//! Tier 3, real guest kernel, real VMM, example-only, one named test per scenario. Placement:
//! `guest = "cgroup-default", profile = "volume-pool"`. The guest is the isolation boundary, so no
//! cross-test serialisation is declared.

#![cfg(feature = "integration-tests")]
#![allow(clippy::missing_panics_doc, clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::doc_markdown,
    reason = "the repository-mandated CONTRACT_SHAPE declaration is an exact machine-read line"
)]

use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::OFlag;
use nix::sys::signal::{Signal, kill as send_signal};
use nix::unistd::Pid;
use overdrive_control_plane::api::{AllocStateWire, AllocStatusResponse};
use overdrive_core::TransitionReason;
use overdrive_core::aggregate::WorkloadSpecInput;
use overdrive_core::id::AllocationId;
use overdrive_system_conformance::PublicApi;
use overdrive_system_conformance::guest_world::GuestWorld;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{
    VmFixture, default_staging_root, install_guest_binary, with_mounted_rootfs_copy,
};
use overdrive_testing::vmm_process::{
    hypervisor_argv_for_alloc, hypervisor_pid_for_alloc, no_cloud_hypervisor_process_for_alloc,
    no_cloud_hypervisor_process_for_workload, vsock_cid,
};
use tempfile::TempDir;

const BLOCK: u64 = 512;
const LISTENER_PORT: u16 = 18081;
const BLOCK_LEN: usize = 512;

/// The cgroup directory every workload allocation scope lives under.
const WORKLOAD_SCOPES: &str = "/sys/fs/cgroup/overdrive.slice/workloads.slice";

/// The directory the driver creates each allocation's run directory under.
const VM_RUN_ROOT: &str = "/run/overdrive/vm";

/// The guest command: record the boot in the volume's first free block, fsync, sleep.
const BOOTS_SCRIPT: &str = r#"(while :; do nc -l -p 18081 >/dev/null 2>&1 || sleep 1; done) &
dev=/dev/disk/by-id/virtio-ovd-volume
[ -b "$dev" ] || dev=/dev/vdb
k=0
while [ "$(dd if=$dev bs=512 skip=$k count=1 2>/dev/null | head -c 5)" = "BOOT-" ]; do k=$((k+1)); done
printf 'BOOT-%s' "$k" | dd of=$dev bs=512 seek=$k count=1 conv=sync,fsync 2>/dev/null
exec sleep 3600"#;

/// The drain journey's guest command (spike B2b setup): the same boot record, then a write loop
/// that always has one `O_DIRECT` + fsync write in flight (block 4096, clear of the records), so a
/// suspended device holds a pending write and the old VMM's claim outlives its process.
const BOOTS_WRITING_SCRIPT: &str = r#"(while :; do nc -l -p 18081 >/dev/null 2>&1 || sleep 1; done) &
dev=/dev/disk/by-id/virtio-ovd-volume
[ -b "$dev" ] || dev=/dev/vdb
k=0
while [ "$(dd if=$dev bs=512 skip=$k count=1 2>/dev/null | head -c 5)" = "BOOT-" ]; do k=$((k+1)); done
printf 'BOOT-%s' "$k" | dd of=$dev bs=512 seek=$k count=1 conv=sync,fsync 2>/dev/null
while :; do
  dd if=/dev/zero of=$dev bs=512 seek=4096 count=1 oflag=direct conv=fsync 2>/dev/null || :
done"#;

/// The failed-flush journey's guest command (S-VOL-T3-11): an `O_DIRECT` write, a control `fsync`
/// on the block device that must succeed, a marker block saying so, then an `fsync` loop with
/// nothing dirty (so its only work is the flush); the first failing `fsync` ends the guest with
/// exit code 7, which the host reads from the allocation row.
const FLUSH_PROBE_SCRIPT: &str = r#"(while :; do nc -l -p 18081 >/dev/null 2>&1 || sleep 1; done) &
dev=/dev/disk/by-id/virtio-ovd-volume
[ -b "$dev" ] || dev=/dev/vdb
printf 'FLUSH-WRITTEN' | dd of=$dev bs=512 seek=0 count=1 oflag=direct conv=sync 2>/dev/null || exit 3
dd if=/dev/null of=$dev bs=512 count=0 conv=notrunc,fsync 2>/dev/null || exit 4
printf 'FLUSH-CONTROL-OK' | dd of=$dev bs=512 seek=1 count=1 oflag=direct conv=sync 2>/dev/null || exit 5
while :; do
  sleep 1
  dd if=/dev/null of=$dev bs=512 count=0 conv=notrunc,fsync 2>/dev/null || exit 7
done"#;

/// A workload with no volume (S-VOL-T3-12 boot variant, the second launch): only the declared
/// listener, so the startup gate passes.
const LISTEN_SCRIPT: &str = r"(while :; do nc -l -p 18081 >/dev/null 2>&1 || sleep 1; done) &
exec sleep 3600";

/// Stages a per-test copy of the shared rootfs with a static busybox shell and the guest scripts.
fn stage_rootfs(tmp: &Path, fixture: &VmFixture) -> PathBuf {
    let scripts: [(&str, &str); 4] = [
        ("listen", LISTEN_SCRIPT),
        ("boots", BOOTS_SCRIPT),
        ("boots-writing", BOOTS_WRITING_SCRIPT),
        ("flushprobe", FLUSH_PROBE_SCRIPT),
    ];
    let busybox = [Path::new("/bin/busybox"), Path::new("/usr/bin/busybox")]
        .into_iter()
        .find(|candidate| candidate.is_file())
        .expect("a static busybox on the guest");
    with_mounted_rootfs_copy(tmp, fixture, |mnt| {
        let bin = mnt.join("bin");
        install_guest_binary(busybox, &bin.join("busybox"));
        for applet in ["sh", "sleep", "dd", "head", "printf", "nc"] {
            let target = bin.join(applet);
            if target.exists() {
                std::fs::remove_file(&target).expect("replace a guest busybox applet");
            }
            std::os::unix::fs::symlink("busybox", &target).expect("busybox applet");
        }
        std::fs::create_dir_all(mnt.join("sbin")).expect("guest /sbin");
        for (name, body) in scripts {
            let installed = mnt.join("sbin").join(name);
            std::fs::write(&installed, format!("#!/bin/sh\nset -eu\n{body}\n"))
                .expect("install script");
            std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
        }
    })
}

/// The `[vm.volume]` declaration the volume journeys make.
fn volume_declaration() -> serde_json::Value {
    serde_json::json!({ "size": "1GiB" })
}

/// The startup probes `overdrive deploy` sends for a Service that declares a listener and no
/// `[[health_check.startup]]` section: the parser's D15 default `GuestListeners` descriptor. The
/// journeys obtain it from the production parser itself (`WorkloadSpecInput::from_toml_str`), so
/// they run under the same startup gate an operator's deploy applies.
fn default_startup_probes() -> serde_json::Value {
    let spec = format!(
        "[service]\nid = \"startup-gate\"\nreplicas = 1\n\n[[listener]]\nport = {LISTENER_PORT}\n\
         protocol = \"tcp\"\n\n[vm]\ncommand = \"/sbin/listen\"\nargs = []\n\
         kernel = \"/kernel\"\nrootfs = \"/rootfs\"\n\n[resources]\ncpu = \"500m\"\n\
         memory = \"128MiB\"\n"
    );
    match WorkloadSpecInput::from_toml_str(&spec).expect("the default-gate spec parses") {
        WorkloadSpecInput::Service(service) => {
            assert_eq!(service.startup_probes.len(), 1, "the D15 default gate is one descriptor");
            serde_json::to_value(&service.startup_probes).expect("encode the startup probes")
        }
        other => panic!("a [service] spec parsed as {:?}", other.kind()),
    }
}

/// A single-replica Service request: `workload restart` and a stop-then-resume place a successor
/// only for a Service (a Job's restart after its stop is a no-op). The one declared listener is the
/// Service admission shape; the guest scripts open it (a background `nc` loop on `LISTENER_PORT`).
/// The startup probes are the production parser's default gate for a Service with a listener (see
/// [`default_startup_probes`]), not the explicit opt-out.
fn service_request(
    id: &str,
    command: &str,
    kernel: &Path,
    rootfs: &Path,
    volume: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut vm = serde_json::json!({
        "command": command, "args": [], "kernel": kernel, "rootfs": rootfs,
    });
    if let Some(volume) = volume {
        vm["volume"] = volume;
    }
    serde_json::json!({ "spec": {
        "kind": "service",
        "id": id,
        "replicas": 1,
        "resources": { "cpu": "500m", "memory": "128MiB" },
        "vm": vm,
        "listeners": [{ "port": LISTENER_PORT, "protocol": "tcp" }],
        "startup_probes": default_startup_probes(),
        "readiness_probes": [],
        "liveness_probes": [],
    }})
}

/// Polls until some allocation is `Running` and is not `not_alloc`.
async fn running_other_than(
    api: &PublicApi,
    id: &str,
    not_alloc: Option<&str>,
    max_wait: Duration,
) -> AllocStatusResponse {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let out = api.describe_once(id).await;
        if out.rows.iter().any(|row| {
            row.state == AllocStateWire::Running && Some(row.alloc_id.as_str()) != not_alloc
        }) {
            return out;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{id} never reached Running; rows: {:?}",
            out.rows
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn running_alloc(out: &AllocStatusResponse) -> String {
    out.rows
        .iter()
        .find(|row| row.state == AllocStateWire::Running)
        .expect("a running allocation")
        .alloc_id
        .clone()
}

/// `workload restart` through the public API; the request must be accepted.
async fn restart(api: &PublicApi, id: &str) {
    let response = api.restart_workload(id).await;
    assert!(response.status().is_success(), "workload restart of {id}: {}", response.status());
}

/// The workload's volume device node: the one `overdrive-ovd--<32 hex>` node under `/dev/mapper`
/// (dm name `<vg>-<lv>` with every `-` doubled; VG `overdrive`, LV `ovd-<hash>`; the scratch
/// volumes of the boot probe, `overdrive-ovd--probe--<x>`, are not 32 hex and are excluded).
fn volume_device() -> PathBuf {
    let nodes: Vec<PathBuf> = std::fs::read_dir("/dev/mapper")
        .expect("read /dev/mapper")
        .map(|entry| entry.expect("read a /dev/mapper entry"))
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.strip_prefix(VOLUME_NODE_PREFIX).is_some_and(|hash| {
                hash.len() == 32
                    && hash.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        })
        .map(|entry| entry.path())
        .collect();
    assert_eq!(nodes.len(), 1, "exactly one volume node: {nodes:?}");
    nodes.into_iter().next().expect("one node")
}

/// The allocation id of a row's `alloc_id` text.
fn alloc_id(alloc: &str) -> AllocationId {
    AllocationId::new(alloc).expect("server allocation id is valid")
}

const VOLUME_NODE_PREFIX: &str = "overdrive-ovd--";

/// Block `k` of the device, read with direct I/O (never through the host page cache).
fn read_block(device: &Path, k: u64) -> Vec<u8> {
    let out = Command::new("dd")
        .arg(format!("if={}", device.display()))
        .arg("iflag=direct")
        .arg(format!("bs={BLOCK}"))
        .arg(format!("skip={k}"))
        .arg("count=1")
        .output()
        .expect("spawn dd");
    assert!(out.status.success(), "dd: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn boot_records(device: &Path) -> Vec<String> {
    let mut records = Vec::new();
    for k in 0..16 {
        let block = read_block(device, k);
        if !block.starts_with(b"BOOT-") {
            break;
        }
        records.push(
            String::from_utf8_lossy(
                &block[..block.iter().position(|b| *b == 0).unwrap_or(BLOCK_LEN)],
            )
            .into_owned(),
        );
    }
    records
}

/// Waits until the device holds exactly `n` boot records.
async fn wait_for_records(device: &Path, n: usize, max_wait: Duration) -> Vec<String> {
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        let records = boot_records(device);
        if records.len() >= n {
            return records;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the volume holds {records:?}, wanted {n} records"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn expected(n: usize) -> Vec<String> {
    (0..n).map(|k| format!("BOOT-{k}")).collect()
}

/// The argv of the live `cloud-hypervisor` process serving `alloc`.
fn cloud_hypervisor_argv(alloc: &str) -> Vec<String> {
    let alloc = AllocationId::new(alloc).expect("a server allocation id is valid");
    hypervisor_argv_for_alloc(&alloc).split_whitespace().map(str::to_owned).collect()
}

/// The CID of every live VMM (a `cloud-hypervisor` process whose command line carries a
/// `--vsock cid=`): a killed VMM held in exit is a zombie with an empty command line and is not
/// listed.
fn live_vmm_cids() -> Vec<u32> {
    let mut cids = Vec::new();
    for entry in std::fs::read_dir("/proc").expect("read /proc").flatten() {
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else { continue };
        let args: Vec<String> =
            cmdline.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        if args.first().is_some_and(|a| a.ends_with("cloud-hypervisor"))
            && args.iter().any(|a| a.contains("cid="))
        {
            cids.push(vsock_cid(&args.join(" ")));
        }
    }
    cids
}

/// Whether a thread of `pid` is an io_uring worker blocked in a device flush (`submit_bio_wait`):
/// the guest's `fsync` of the volume, punted to the VMM's io-wq and held by a suspended device.
/// A plain in-flight write is held without blocking any thread and does not hang the VMM's exit;
/// a held flush does (the thread cannot be killed, so the VMM's leader stays an unreapable zombie).
fn flush_blocked_in_vmm(pid: u32) -> bool {
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return false };
    tasks.flatten().any(|task| {
        let path = task.path();
        let Ok(stat) = std::fs::read_to_string(path.join("stat")) else { return false };
        let Some((head, rest)) = stat.rsplit_once(')') else { return false };
        head.contains("(iou-wrk")
            && rest.trim_start().starts_with('D')
            && std::fs::read_to_string(path.join("wchan")).is_ok_and(|w| w == "submit_bio_wait")
    })
}

/// Suspends the volume device until the VMM `pid` has a flush held by it, so the kill that follows
/// leaves the VMM unable to exit (the claim outlives it). Whether the guest's next request after a
/// suspend is a write or a flush depends on where its write-then-fsync loop was, so a suspend that
/// holds only a write is resumed and retried.
async fn suspend_with_a_flush_held(name: &str, pid: u32) {
    let dmsetup = |verb: &str| {
        assert!(
            Command::new("dmsetup").args([verb, name]).status().expect("dmsetup").success(),
            "dmsetup {verb}"
        );
    };
    for attempt in 0..60_u64 {
        dmsetup("suspend");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            if flush_blocked_in_vmm(pid) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        dmsetup("resume");
        tokio::time::sleep(Duration::from_millis(100 + (attempt * 37) % 400)).await;
    }
    panic!("the suspended volume never held a flush of the VMM (pid {pid})");
}

fn kill(pid: u32) {
    send_signal(Pid::from_raw(i32::try_from(pid).expect("a pid fits i32")), Signal::SIGKILL)
        .expect("SIGKILL the VMM");
}

/// Abandon the server while its VMM survives (`kill_for_test`); the gateway is disabled on this node.
async fn kill_server(world: &mut GuestWorld) {
    let residue = world.kill().await;
    assert!(
        residue.gateway.is_none(),
        "the gateway is disabled on this node, so the killed server reports no gateway stage: \
         {residue:?}",
    );
}

/// One volume journey: the staged guest and the production server in its guest.
struct Journey {
    fixture: VmFixture,
    /// Holds the staged rootfs; removed when the test ends.
    _tmp: TempDir,
    rootfs: PathBuf,
    world: GuestWorld,
}

impl Journey {
    async fn new() -> Self {
        let staging = default_staging_root();
        let fixture = VmFixture::provision(&staging).expect("provision the shared VM fixture");
        let tmp = tempfile::Builder::new()
            .prefix("vm-volume-art-")
            .tempdir_in(&staging)
            .expect("tempdir");
        let rootfs = stage_rootfs(tmp.path(), &fixture);
        let world = GuestWorld::boot().await;
        Self { fixture, _tmp: tmp, rootfs, world }
    }

    const fn api(&self) -> &PublicApi {
        self.world.public_api()
    }

    /// End the journey: stop the workload and wait for every retained allocation to be terminal, so
    /// no VMM outlives the server, then tear the world down and wait for the host to be as it was.
    async fn finish(self, workload_id: &str) {
        self.api().stop_workload(workload_id).await;
        self.api().poll_until_every_row_terminal(workload_id, Duration::from_secs(90)).await;
        self.world.tear_down().await.expect("shutdown");
    }

    async fn deploy(&self, id: &str) -> String {
        self.deploy_running("/sbin/boots", id).await
    }

    async fn deploy_without_volume(&self, id: &str) -> String {
        let request =
            service_request(id, "/sbin/listen", &self.fixture.kernel_path, &self.rootfs, None);
        self.api().submit_workload(id, &request).await;
        id.to_owned()
    }

    async fn deploy_running(&self, command: &str, id: &str) -> String {
        let request = service_request(
            id,
            command,
            &self.fixture.kernel_path,
            &self.rootfs,
            Some(volume_declaration()),
        );
        self.api().submit_workload(id, &request).await;
        id.to_owned()
    }
}

/// S-VOL-T3-07, T3-10: create, write, `workload restart`, read back: the volume the first
/// allocation wrote is the volume the successor attaches, with its data; the volume node is
/// `root:<VMM gid>` mode `0660`; the VMM's second disk is the single render site's golden (explicit
/// raw image type, direct I/O, the fixed serial) and follows the rootfs disk.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn data_written_by_the_guest_survives_a_workload_restart() {
    let journey = Journey::new().await;
    let api = journey.api();
    let id = journey.deploy("vol-restart").await;
    let first = running_other_than(api, &id, None, Duration::from_secs(120)).await;
    let first_alloc = running_alloc(&first);
    let device = volume_device();
    assert_eq!(wait_for_records(&device, 1, Duration::from_secs(60)).await, expected(1));

    let meta = std::fs::metadata(&device).expect("stat the volume node");
    assert_eq!(meta.uid(), 0, "the node is root-owned");
    assert_ne!(meta.gid(), 0, "the node's group is the confined VMM's");
    assert_eq!(meta.mode() & 0o777, 0o660, "mode 0660");

    let argv = cloud_hypervisor_argv(&first_alloc);
    let disks: Vec<&String> = argv.iter().skip_while(|a| *a != "--disk").skip(1).collect();
    let volume_disk =
        format!("path={},image_type=raw,direct=on,serial=ovd-volume", device.display());
    assert!(
        disks.iter().any(|d| d.as_str() == volume_disk),
        "the volume disk is the golden argument: {argv:?}"
    );
    // The rootfs disk is the argv golden's rootfs shape: `path=<clone>,image_type=raw`, with
    // `,readonly=on` for a read-only image, and no `serial=` (the volume's alone).
    let rootfs_at = disks
        .iter()
        .position(|d| {
            d.starts_with("path=")
                && !d.contains("serial=")
                && (d.ends_with(",image_type=raw") || d.ends_with(",image_type=raw,readonly=on"))
        })
        .expect("the argv carries the rootfs disk (`path=<clone>,image_type=raw`)");
    let volume_at = disks
        .iter()
        .position(|d| d.as_str() == volume_disk)
        .expect("the argv carries the volume disk, the golden argument");
    assert!(rootfs_at < volume_at, "the volume follows the rootfs disk: {disks:?}");

    restart(api, &id).await;
    running_other_than(api, &id, Some(&first_alloc), Duration::from_secs(120)).await;
    assert_eq!(
        wait_for_records(&device, 2, Duration::from_secs(60)).await,
        expected(2),
        "the successor found the first allocation's record and appended its own"
    );
    assert_eq!(volume_device(), device, "the same volume");
    journey.finish(&id).await;
}

/// S-VOL-T3-07 (durability through a guest flush): a record the guest fsynced is on the device
/// after the VMM is killed by SIGKILL, and the replacement reads it.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_record_the_guest_flushed_survives_a_killed_vmm() {
    let journey = Journey::new().await;
    let api = journey.api();
    let id = journey.deploy("vol-killed").await;
    let first = running_other_than(api, &id, None, Duration::from_secs(120)).await;
    let first_alloc = running_alloc(&first);
    let device = volume_device();
    wait_for_records(&device, 1, Duration::from_secs(60)).await;
    kill(hypervisor_pid_for_alloc(&alloc_id(&first_alloc)));
    running_other_than(api, &id, Some(&first_alloc), Duration::from_secs(150)).await;
    assert_eq!(wait_for_records(&device, 2, Duration::from_secs(60)).await, expected(2));
    journey.finish(&id).await;
}

/// S-VOL-T3-07 (stop keeps the volume, resume reattaches): an operator stop ends the allocation and
/// keeps the volume; restarting the stopped workload attaches the same volume with its data.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_operator_stop_keeps_the_volume_and_a_resume_reattaches_it() {
    let journey = Journey::new().await;
    let api = journey.api();
    let id = journey.deploy("vol-stop").await;
    let first = running_other_than(api, &id, None, Duration::from_secs(120)).await;
    let first_alloc = running_alloc(&first);
    let device = volume_device();
    wait_for_records(&device, 1, Duration::from_secs(60)).await;
    api.stop_workload(&id).await;
    let stopped = api.poll_until_every_row_terminal(&id, Duration::from_secs(60)).await;
    assert!(
        stopped.rows.iter().all(|row| row.state == AllocStateWire::Terminated),
        "the workload stopped cleanly; rows: {:?}",
        stopped.rows
    );
    assert!(device.exists(), "the stop keeps the volume");
    assert_eq!(boot_records(&device), expected(1), "the stop keeps the data");
    restart(api, &id).await;
    running_other_than(api, &id, Some(&first_alloc), Duration::from_secs(120)).await;
    assert_eq!(wait_for_records(&device, 2, Duration::from_secs(60)).await, expected(2));
    journey.finish(&id).await;
}

/// S-VOL-T3-09 (single writer across a replacement, spike B2b): the guest keeps a write in flight
/// (`/sbin/boots-writing` loops `O_DIRECT` + fsync writes), so when the device is suspended that
/// write is held and the VMM is killed, so its claim outlives its process; `workload
/// restart` mints the successor, which waits for the CLAIM, not the process: a second exclusive
/// opener is refused while it is held, the successor is not `Running` and did not fail, and once the
/// device resumes the claim drains and the successor attaches and sees the data.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replacement_waits_for_the_claim_while_the_old_writers_io_drains() {
    let journey = Journey::new().await;
    let api = journey.api();
    let id = journey.deploy_running("/sbin/boots-writing", "vol-drain").await;
    let first = running_other_than(api, &id, None, Duration::from_secs(120)).await;
    let first_alloc = running_alloc(&first);
    let device = volume_device();
    wait_for_records(&device, 1, Duration::from_secs(60)).await;
    let name = device.file_name().expect("node name").to_string_lossy().into_owned();
    let dmsetup = |verb: &str| {
        assert!(
            Command::new("dmsetup").args([verb, &name]).status().expect("dmsetup").success(),
            "dmsetup {verb}"
        );
    };
    // The guest's write loop has a write in flight: once suspended, the device holds it.
    dmsetup("suspend");
    kill(hypervisor_pid_for_alloc(&alloc_id(&first_alloc)));
    restart(api, &id).await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_claim_held_by_a_dead_writer(&device, &first_alloc);
    let waiting = api.describe_once(&id).await;
    assert!(
        !waiting
            .rows
            .iter()
            .any(|row| row.state == AllocStateWire::Running && row.alloc_id != first_alloc),
        "the successor does not run while the claim is held"
    );
    assert!(
        !waiting
            .rows
            .iter()
            .any(|row| row.state == AllocStateWire::Failed && row.alloc_id != first_alloc),
        "waiting for the drain is not a failure"
    );
    dmsetup("resume");
    running_other_than(api, &id, Some(&first_alloc), Duration::from_secs(120)).await;
    assert_eq!(wait_for_records(&device, 2, Duration::from_secs(60)).await, expected(2));
    journey.finish(&id).await;
}

/// The `/dev/dm-N` name of the volume's device-mapper node, read from sysfs by its dm name.
fn dm_block_name(device: &Path) -> String {
    let name = device.file_name().expect("node name").to_string_lossy().into_owned();
    for entry in std::fs::read_dir("/sys/block").expect("read /sys/block").flatten() {
        let dm_name = entry.path().join("dm").join("name");
        if std::fs::read_to_string(&dm_name).is_ok_and(|n| n.trim() == name) {
            return entry.file_name().to_string_lossy().into_owned();
        }
    }
    panic!("no /sys/block/dm-* entry carries the dm name {name}");
}

fn dmsetup_output(args: &[&str]) -> String {
    let out = Command::new("dmsetup").args(args).output().expect("spawn dmsetup");
    assert!(out.status.success(), "dmsetup {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The volume's current table with every `linear` segment rewritten to `flakey`, down for the
/// whole test: `<start> <len> flakey <dev> <offset> 0 <down> 1 error_writes`.
fn flakey_table(current: &str, down_seconds: u32) -> String {
    current
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            assert!(
                f.len() >= 5 && f[2] == "linear",
                "the volume's normal table is linear segments: {line}"
            );
            format!("{} {} flakey {} {} 0 {down_seconds} 1 error_writes", f[0], f[1], f[3], f[4])
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// S-VOL-T3-11 (a failed host flush reaches the guest's `fsync` as an error in the production
/// write-back attachment, ADR-0316): the guest wrote its volume with `O_DIRECT` and a control
/// `fsync` on the block device succeeded; the test then swaps the volume's device-mapper table to `dm-flakey` erroring writes while the VMM
/// runs, so with nothing dirty the guest's next `fsync` has only the flush to do, and it must return
/// an error (the guest ends with exit code 7). Faults enter only at the kernel device.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_host_flush_reaches_the_guests_fsync_as_an_error() {
    let journey = Journey::new().await;
    let api = journey.api();
    let id = journey.deploy_running("/sbin/flushprobe", "vol-flush").await;
    let first = running_other_than(api, &id, None, Duration::from_secs(120)).await;
    let first_alloc = running_alloc(&first);
    let device = volume_device();

    // The control: the guest's O_DIRECT write reached the device and its fsync succeeded, so it
    // said so in the second block.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !read_block(&device, 1).starts_with(b"FLUSH-CONTROL-OK") {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the control fsync on the normal linear table must succeed and be reported"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        read_block(&device, 0).starts_with(b"FLUSH-WRITTEN"),
        "the guest's O_DIRECT write is on the device"
    );

    // The precondition: the volume's dm device reports a write cache, or the guest's disk has none
    // and the flush never leaves the guest.
    let dm = dm_block_name(&device);
    let cache = std::fs::read_to_string(format!("/sys/block/{dm}/queue/write_cache"))
        .expect("read the dm device's write_cache");
    assert_eq!(
        cache.trim(),
        "write back",
        "precondition: the volume's dm device must report a write cache; without a write cache the \
         kernel completes the empty flush OK and the test would mean nothing"
    );

    // Swap the table: suspend, load the flakey table, resume.
    let name = device.file_name().expect("node name").to_string_lossy().into_owned();
    let table = flakey_table(&dmsetup_output(&["table", &name]), 3600);
    assert!(Command::new("dmsetup").args(["suspend", &name]).status().expect("dmsetup").success());
    let mut load = Command::new("dmsetup")
        .args(["load", &name])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("spawn dmsetup load");
    std::io::Write::write_all(
        load.stdin.as_mut().expect("dmsetup stdin"),
        format!("{table}\n").as_bytes(),
    )
    .expect("write the flakey table");
    assert!(load.wait().expect("dmsetup load").success(), "load the dm-flakey table");
    assert!(Command::new("dmsetup").args(["resume", &name]).status().expect("dmsetup").success());

    // The guest's fsync returns an error: its loop ends with exit code 7 (its control fsyncs
    // succeeded, so any other ending is not this).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let reason = loop {
        let out = api.describe_once(&id).await;
        if let Some(row) = out
            .rows
            .iter()
            .find(|row| row.alloc_id == first_alloc && row.state != AllocStateWire::Running)
        {
            break row.reason.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the guest's fsync on the failing volume must return an error, ending the guest; rows: {:?}",
            out.rows
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    // The exit status rides on the transition reason: the row-level `exit_code` is not populated
    // in Phase 1.
    let exit_code = match &reason {
        Some(TransitionReason::WorkloadCrashedImmediately { exit_code, .. }) => *exit_code,
        _ => None,
    };
    assert_eq!(
        exit_code,
        Some(7),
        "the guest's fsync on the failing volume must return an error (the guest ends with exit 7); reason: {reason:?}"
    );
    journey.world.tear_down().await.expect("shutdown");
}

/// Fails on any `Failed` or charged (`restart_count > 0`) row of an allocation other than
/// `predecessor`.
fn assert_nothing_failed_or_charged(
    out: &AllocStatusResponse,
    predecessor: Option<&str>,
    path: &str,
) {
    for row in &out.rows {
        if Some(row.alloc_id.as_str()) == predecessor {
            continue;
        }
        assert_ne!(
            row.state,
            AllocStateWire::Failed,
            "a superseded launch writes no Failed row (path: {path}); rows: {:?}",
            out.rows
        );
        assert_eq!(
            row.restart_count, 0,
            "a superseded launch charges nothing (path: {path}); rows: {:?}",
            out.rows
        );
    }
}

/// S-VOL-T3-12 (boundary 4 and 4a, a stop while a replacement waits on a held claim): the old
/// writer's in-flight write is held by a suspended device so its claim outlives its process, the
/// replacement launch waits on the claim, and `workload stop` returns promptly (well under the 30 s
/// claim bound) because the stop supersedes the launch. No `Failed` row appears, no allocation is
/// charged, the volume is kept, and a later `workload restart` attaches it with its data.
/// Shape: example. Owner: `WorkloadLifecycle` + `VmDriver::start` through the production server.
/// Oracle: allocation rows, the volume device contents. Tier 3.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workload_stop_during_a_held_claim_returns_promptly_with_no_failed_row() {
    let journey = Journey::new().await;
    let api = journey.api();
    let id = journey.deploy_running("/sbin/boots-writing", "vol-stop-held").await;
    let first = running_other_than(api, &id, None, Duration::from_secs(120)).await;
    let first_alloc = running_alloc(&first);
    let device = volume_device();
    wait_for_records(&device, 1, Duration::from_secs(60)).await;
    let name = device.file_name().expect("node name").to_string_lossy().into_owned();
    let dmsetup = |verb: &str| {
        assert!(
            Command::new("dmsetup").args([verb, &name]).status().expect("dmsetup").success(),
            "dmsetup {verb}"
        );
    };
    // The old writer's flush is held: its claim outlives its process.
    let old_vmm = hypervisor_pid_for_alloc(&alloc_id(&first_alloc));
    suspend_with_a_flush_held(&name, old_vmm).await;
    kill(old_vmm);
    restart(api, &id).await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_claim_held_by_a_dead_writer(&device, &first_alloc);

    let started = tokio::time::Instant::now();
    api.stop_workload(&id).await;
    let took = started.elapsed();
    assert!(
        took < Duration::from_secs(10),
        "workload stop during a held claim must return promptly, not wait out the 30 s claim bound; took {took:?}"
    );
    // The stuck VMM is still a member of its scope (its flush is held in exit): nothing removes
    // the scope under it, and the lease is held for as long as the scope is (ADR-0349, RB-2).
    assert!(
        workload_scope(&first_alloc).exists(),
        "a scope whose last task is still exiting is kept, never removed under it: the VMM of {first_alloc} holds the device"
    );
    // Supersession: the stop ends the waiting launch, so even once the 30 s claim bound has
    // elapsed with the claim still held, nothing runs and the replacement has not failed. Without
    // supersession the stop leaves the workload unsettled: either the launch waits out the bound
    // and writes a `Failed` row for the held volume, or an allocation is still `Running`.
    tokio::time::sleep(Duration::from_secs(40)).await;
    let after_bound = api.describe_once(&id).await;
    for row in &after_bound.rows {
        let superseded_failure = row.alloc_id != first_alloc && row.state == AllocStateWire::Failed;
        assert!(
            row.state != AllocStateWire::Running && !superseded_failure,
            "a superseded launch must neither fail nor start once the claim bound has elapsed; rows: {:?}",
            after_bound.rows
        );
    }
    assert_nothing_failed_or_charged(
        &after_bound,
        Some(&first_alloc),
        "stop of a held-claim replacement",
    );
    assert!(device.exists(), "the stop keeps the volume");
    assert!(
        no_cloud_hypervisor_process_for_workload(&id),
        "the stopped workload has no VMM process while the claim is held: the replacement never started"
    );
    assert_claim_held_by_a_dead_writer(&device, &first_alloc);

    // The device drains: the superseded replacement must still never run or fail.
    dmsetup("resume");
    tokio::time::sleep(Duration::from_secs(10)).await;
    // Once the I/O drains the VMM is reaped, `VmReclamation` removes the emptied scope (its next
    // pass is within `VM_RECLAMATION_SWEEP_INTERVAL`), and the lease is released through the
    // scope's absence (ADR-0156 amended).
    let scope = workload_scope(&first_alloc);
    let removal_deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    while scope.exists() && tokio::time::Instant::now() < removal_deadline {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        !scope.exists(),
        "after the drain the emptied scope is removed by the reclamation pass"
    );
    let after_drain = api.describe_once(&id).await;
    assert_nothing_failed_or_charged(
        &after_drain,
        Some(&first_alloc),
        "stop of a held-claim replacement",
    );
    assert!(
        !after_drain.rows.iter().any(|row| row.state == AllocStateWire::Running),
        "the replacement never appears after the old writer drains; rows: {:?}",
        after_drain.rows
    );
    assert!(
        no_cloud_hypervisor_process_for_workload(&id),
        "no VMM process starts for the stopped workload after the claim clears"
    );

    // The volume is reattached by a later restart with its data.
    restart(api, &id).await;
    running_other_than(api, &id, Some(&first_alloc), Duration::from_secs(120)).await;
    assert_eq!(
        wait_for_records(&device, 2, Duration::from_secs(60)).await,
        expected(2),
        "the reattached volume holds the first allocation's record and the successor's"
    );
    journey.finish(&id).await;
}

/// S-VOL-T3-12, boot variant (ADR-0350, ADR-0354; boundary 4 after a crash): the server dies while a
/// VMM it launched cannot be reaped (its flush is held by a suspended device, so its scope cannot
/// be removed), and a replacement server boots on the same directories. The boot proceeds past the
/// stuck VM instead of refusing: it ends the dead VM's row as platform-reclaimed, keeps its
/// scope for the reclamation pass and reserves its guest address. After the device drains, the
/// scope is removed and the workload is launched again with its volume and its data, with no
/// `Failed` row and nothing charged.
/// Shape: example. Owner: server boot reclamation + `VmReclamation` + `WorkloadLifecycle`.
/// Oracle: whether the second boot returns, the scope directory, allocation rows, the volume
/// device contents. Tier 3.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_boots_past_a_vm_stuck_in_exit_left_over_by_a_serve_crash() {
    let mut journey = Journey::new().await;
    let id = journey.deploy_running("/sbin/boots-writing", "vol-boot-held").await;
    let first = running_other_than(journey.api(), &id, None, Duration::from_secs(120)).await;
    let first_alloc = running_alloc(&first);
    let device = volume_device();
    wait_for_records(&device, 1, Duration::from_secs(60)).await;
    let name = device.file_name().expect("node name").to_string_lossy().into_owned();
    let old_vmm = hypervisor_pid_for_alloc(&alloc_id(&first_alloc));
    // The stuck VMM's CID, read from its own `--vsock cid=` argument while it is alive: a killed
    // VMM held in exit is a zombie whose command line is gone.
    let stuck_cid = vsock_cid(&cloud_hypervisor_argv(&first_alloc).join(" "));
    // The stuck VMM's guest address (its CID derives from it one to one), read from its own row.
    let stuck_addr = first
        .rows
        .iter()
        .find(|row| row.alloc_id == first_alloc)
        .and_then(|row| row.workload_addr)
        .expect("the running VM's row carries its guest address");
    suspend_with_a_flush_held(&name, old_vmm).await;
    kill(old_vmm);

    // The server dies without a graceful drain; the stuck VMM and its scope survive it.
    kill_server(&mut journey.world).await;
    assert!(
        workload_scope(&first_alloc).exists(),
        "the stuck VM's scope outlives the crashed server while its flush is held"
    );

    // The second boot must not refuse for a VM it cannot remove (a refused boot panics here).
    journey.world.reboot().await;
    let api = journey.api();
    assert!(
        workload_scope(&first_alloc).exists(),
        "boot keeps the scope of the VM it could not remove for the reclamation pass"
    );

    // A launch while the stuck VMM's scope is held never receives the stuck VMM's CID: the
    // platform withholds a CID for as long as a task of the VMM that bound it is still exiting.
    let other = journey.deploy_without_volume("vol-boot-other").await;
    running_other_than(api, &other, None, Duration::from_secs(120)).await;
    // No launch attempt of either workload (the second workload, or the stuck workload's own
    // replacement) was handed the stuck VMM's guest address, in any row state, and none failed
    // or was charged for a refused CID.
    for workload in [&other, &id] {
        let described = api.describe_once(workload).await;
        for row in described.rows.iter().filter(|row| row.alloc_id != first_alloc) {
            assert_ne!(
                row.workload_addr,
                Some(stuck_addr),
                "allocation {} of {workload} was handed the stuck VMM's guest address {stuck_addr}; rows: {:?}",
                row.alloc_id,
                described.rows
            );
        }
        assert_nothing_failed_or_charged(&described, Some(&first_alloc), "launch past a stuck VMM");
    }
    let live = live_vmm_cids();
    assert!(
        !live.contains(&stuck_cid),
        "no VMM launched while the stuck VMM's scope is held (the second workload or the stuck \
         workload's own replacement) may carry the stuck VMM's CID {stuck_cid}; live CIDs: {live:?}"
    );
    assert!(
        workload_scope(&first_alloc).exists(),
        "the stuck VMM's scope is still held when the second launch took its CID"
    );

    // The device drains: the scope is removed and the workload is launched again with its data.
    assert!(
        Command::new("dmsetup").args(["resume", &name]).status().expect("dmsetup").success(),
        "dmsetup resume"
    );
    let scope = workload_scope(&first_alloc);
    let removal_deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    while scope.exists() && tokio::time::Instant::now() < removal_deadline {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        !scope.exists(),
        "after the drain the emptied scope is removed by the reclamation pass"
    );
    let relaunched =
        running_other_than(api, &id, Some(&first_alloc), Duration::from_secs(120)).await;
    assert_nothing_failed_or_charged(&relaunched, Some(&first_alloc), "boot past a stuck VM");
    assert_eq!(
        wait_for_records(&device, 2, Duration::from_secs(60)).await,
        expected(2),
        "the relaunch attaches the volume with the first allocation's record and its own"
    );
    // The second workload's VM must not outlive the server either.
    api.stop_workload(&other).await;
    api.poll_until_every_row_terminal(&other, Duration::from_secs(90)).await;
    journey.finish(&id).await;
}

/// S-VOL-T3-13 (boundary 4, a stop during the guest boot; the Tier-3 twin of the volume driver's
/// `alive[a]` read in the Quint conformance driver): the VMM has been created and the guest has
/// not yet reported ready when `workload stop` arrives. The launch is abandoned, the VMM process
/// is terminated, no `Failed` row appears and nothing is charged, the volume is kept, and a later
/// `workload restart` attaches it again. A stop that loses the race to the guest's readiness is an
/// ordinary success that the stop then stops; the assertions after the stop hold either way.
/// Shape: example. Owner: `WorkloadLifecycle` + `VmDriver::start` through the production server.
/// Oracle: the process table, allocation rows, the volume device node. Tier 3.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workload_stop_during_guest_boot_terminates_the_vmm_and_keeps_the_volume() {
    let journey = Journey::new().await;
    let api = journey.api();
    assert!(
        no_cloud_hypervisor_process_for_workload("vol-stop-boot"),
        "no VMM exists before the deploy"
    );
    let id = journey.deploy("vol-stop-boot").await;
    // The VMM exists and no allocation is Running yet: the launch is in its guest-boot wait.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while no_cloud_hypervisor_process_for_workload(&id) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the launch must create its VMM before the stop ({id})"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Which path the stop takes depends on the race with the guest's readiness: a `Running` row
    // before the stop means the guest won (an ordinary stop of a running allocation), none means
    // the launch is still in its guest-boot wait (the abandon). Both are acceptable; the failure
    // text names the path taken.
    let running_before_stop =
        api.describe_once(&id).await.rows.iter().any(|row| row.state == AllocStateWire::Running);
    let path = if running_before_stop {
        "ordinary stop (a Running row was observed before the stop)"
    } else {
        "abandon (no Running row was observed before the stop)"
    };
    api.stop_workload(&id).await;

    let gone = tokio::time::Instant::now() + Duration::from_secs(30);
    while !no_cloud_hypervisor_process_for_workload(&id) {
        assert!(
            tokio::time::Instant::now() < gone,
            "a stop during guest boot must terminate the VMM process ({id}); path: {path}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    let after_stop = api.describe_once(&id).await;
    assert_nothing_failed_or_charged(&after_stop, None, path);
    assert!(
        !after_stop.rows.iter().any(|row| row.state == AllocStateWire::Running),
        "the stopped workload has no running allocation (path: {path}); rows: {:?}",
        after_stop.rows
    );
    let device = volume_device();
    assert!(device.exists(), "the stop keeps the volume (path: {path})");

    restart(api, &id).await;
    running_other_than(api, &id, None, Duration::from_secs(120)).await;
    wait_for_records(&device, 1, Duration::from_secs(60)).await;
    journey.finish(&id).await;
}

/// The cgroup scope of allocation `alloc` (ADR-0349, ADR-0351: removed only by the populated-first
/// `kill_scope`, so present for as long as a task of the VMM, which is a member from its first
/// instruction, is still exiting).
fn workload_scope(alloc: &str) -> PathBuf {
    Path::new(WORKLOAD_SCOPES).join(format!("{alloc}.scope"))
}

/// Opens `device` read-write with `O_EXCL`, the kernel's block-device exclusive hold.
fn open_exclusive(device: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(OFlag::O_EXCL.bits())
        .open(device)
}

/// The old writer's claim is held although its process is gone: no VMM process exists for the allocation, and a
/// second `O_EXCL` open of the device is refused with `EBUSY`.
fn assert_claim_held_by_a_dead_writer(device: &Path, old_alloc: &str) {
    assert!(
        no_cloud_hypervisor_process_for_alloc(&alloc_id(old_alloc)),
        "the old writer's VMM process for {old_alloc} is gone while its claim is held"
    );
    let error = open_exclusive(device)
        .expect_err("the old writer's claim is held: a second exclusive open is refused");
    assert_eq!(
        error.raw_os_error(),
        Some(Errno::EBUSY as i32),
        "the second exclusive open is refused as busy (the claim), not for another reason: {error}"
    );
}

/// The block the holder writes through its own exclusive hold, so the test can tell afterwards
/// that the holder's data survived the launch that lost the device.
const HOLDER_MARK: &[u8] = b"HOLDER-DATA";

/// The worker's claim wait bound (`VOLUME_CLAIM_BOUND`), the latest a claim-wait failure can land.
const CLAIM_WAIT_BOUND: Duration = Duration::from_secs(30);

/// A second opener that takes the volume's exclusive hold the moment a launch has finished its
/// claim wait and begun its host setup, and keeps it until released.
///
/// The launch's run directory under `/run/overdrive/vm/<alloc>` is the production side effect that
/// marks that moment: `VmDriver::provision_vmm` creates it right after the claim read `Free`, then
/// spends seconds on the cgroup and the rootfs clone before the VMM opens the device. The watcher
/// only observes that directory; it installs nothing production does not install.
struct LateHolder {
    release: std::sync::mpsc::Sender<()>,
    raced: tokio::sync::mpsc::UnboundedReceiver<(String, std::time::Instant)>,
    thread: std::thread::JoinHandle<()>,
}

impl LateHolder {
    fn arm() -> Self {
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (raced_tx, raced) =
            tokio::sync::mpsc::unbounded_channel::<(String, std::time::Instant)>();
        let thread = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(150);
            let launch = loop {
                let listing = std::fs::read_dir(VM_RUN_ROOT).map(|entries| {
                    entries
                        .flatten()
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                });
                if let Ok(names) = &listing
                    && let Some(name) = names.first()
                {
                    assert_eq!(
                        names.len(),
                        1,
                        "the holder raced one launch; {VM_RUN_ROOT} holds {names:?}"
                    );
                    break name.clone();
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "no launch began its host setup; {VM_RUN_ROOT}: {listing:?}"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            let device = volume_device();
            let mut hold = open_exclusive(&device)
                .expect("the holder takes the exclusive hold after the claim wait");
            let mut block = [0u8; BLOCK_LEN];
            block[..HOLDER_MARK.len()].copy_from_slice(HOLDER_MARK);
            std::io::Write::write_all(&mut hold, &block).expect("the holder writes its block");
            hold.sync_all().expect("the holder flushes its block");
            raced_tx.send((launch, std::time::Instant::now())).expect("report the raced launch");
            let _ = released.recv();
            drop(hold);
        });
        Self { release, raced, thread }
    }

    /// The allocation whose launch the hold was taken against. Polls without blocking the
    /// runtime, which also runs the server.
    async fn raced_launch(&mut self) -> (String, std::time::Instant) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(150);
        loop {
            match self.raced.try_recv() {
                Ok(raced) => return raced,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    panic!("the holder stopped before it took a hold against a launch")
                }
            }
            assert!(tokio::time::Instant::now() < deadline, "no launch was raced by the holder");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn release(self) {
        let _ = self.release.send(());
        self.thread.join().expect("the holder thread");
    }
}

/// S-VOL-T3-14 (boundary 4, a claim taken in the gap between the claim wait and the VMM open):
/// a launch has read the volume's claim `Free`, and another holder takes the device exclusively
/// while the launch does its host setup. The VMM's own exclusive open then fails `EBUSY`, and
/// that is reported as `VolumeUnavailable { Held }`, the same typed failure as a claim still held
/// after the wait, not as a generic VMM boot failure. No VMM is left running for the failed
/// attempt and the holder's volume data is untouched.
/// Shape: example. Owner: `VmDriver::start` through the production server. Oracle: allocation rows
/// (the attempt's reason), the process table, the volume device contents. Tier 3.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "volume-pool")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claim_taken_after_the_claim_wait_fails_the_launch_as_a_held_volume() {
    let journey = Journey::new().await;
    let api = journey.api();
    // A stale run directory from an earlier run would make the holder race the wrong launch and
    // fire before the claim wait ended, so the precondition is an empty launch directory.
    let stale: Vec<String> = std::fs::read_dir(VM_RUN_ROOT)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    assert!(stale.is_empty(), "no launch directory exists before the deploy; found {stale:?}");
    let mut holder = LateHolder::arm();
    let id = journey.deploy("vol-late-hold").await;
    let (raced, held_at) = holder.raced_launch().await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    let (failed, failed_after_hold) = loop {
        let out = api.describe_once(&id).await;
        if let Some(row) =
            out.rows.iter().find(|row| row.alloc_id == raced && row.state == AllocStateWire::Failed)
        {
            break (row.clone(), held_at.elapsed());
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the launch that lost the device never failed ({raced}); rows: {:?}",
            out.rows
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let no_vmm_left = no_cloud_hypervisor_process_for_alloc(&alloc_id(&raced));
    let device = volume_device();
    holder.release();
    let block = read_block(&device, 0);

    assert_eq!(
        failed.reason,
        Some(TransitionReason::VmVolumeUnavailable {
            cause: overdrive_core::volume::VolumeUnavailableCause::Held
        }),
        "a claim taken after the claim wait must fail the launch as a held volume; row: {failed:?}"
    );
    // The claim wait is bounded at 30 s (`VOLUME_CLAIM_BOUND` in the worker) and fails with the same
    // reason. A launch whose hold landed inside the claim wait would only fail at that bound; one
    // failed by the VMM's own busy open (exit 111) fails long before it.
    assert!(
        failed_after_hold < CLAIM_WAIT_BOUND / 2,
        "the launch failed {failed_after_hold:?} after the hold; that is the claim wait, not the VMM's busy open"
    );
    assert!(no_vmm_left, "no VMM is left running for the failed attempt ({raced})");
    assert!(block.starts_with(HOLDER_MARK), "the holder's data is intact after the failed launch");
    journey.world.tear_down().await.expect("shutdown");
}
