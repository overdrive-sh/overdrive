//! Host-side `/proc` readers and process-liveness helpers for Tier-3 tests
//! that observe a real `cloud-hypervisor` process.
//!
//! Every locator matches `argv[0]` of `/proc/<pid>/cmdline`, never
//! `/proc/<pid>/comm`: `TASK_COMM_LEN` caps `comm` at 15 visible characters
//! and `cloud-hypervisor` is 16, so a `comm` match can never succeed.

#![cfg(target_os = "linux")]
#![allow(clippy::doc_markdown, reason = "kernel and process names in prose")]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    clippy::too_long_first_doc_paragraph,
    clippy::similar_names,
    reason = "test-support readers: an unreadable /proc entry or a malformed field fails the test loudly"
)]

use std::path::Path;
use std::time::Duration;

use overdrive_core::cgroup::CgroupPath;
use overdrive_core::id::AllocationId;
use overdrive_core::vm::config::{RootfsPlan, VmRunDir, clone_staging_dir};

/// The directory the driver creates each allocation's run directory under.
const VM_RUN_ROOT: &str = "/run/overdrive/vm";

/// The pid and space-joined argv of a live `cloud-hypervisor` process whose argv contains `needle`,
/// or `None`.
///
/// Matches on `argv[0]`, never the `TASK_COMM_LEN`-truncated `/proc/<pid>/comm` (15 chars,
/// shorter than the 16-char binary name).
fn live_hypervisor_containing(needle: &str) -> Option<(u32, String)> {
    for entry_result in std::fs::read_dir("/proc").expect("read /proc") {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read /proc entry while locating {needle}: {error}"),
        };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let cmdline = match std::fs::read(entry.path().join("cmdline")) {
            Ok(cmdline) => cmdline,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read /proc cmdline while locating {needle}: {error}"),
        };
        let argv0 = cmdline.split(|&byte| byte == 0).next().unwrap_or(&[]);
        let argv0 = String::from_utf8_lossy(argv0);
        if Path::new(argv0.as_ref()).file_name() != Some(std::ffi::OsStr::new("cloud-hypervisor")) {
            continue;
        }
        let argv = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        if argv.contains(needle) {
            return Some((pid, argv));
        }
    }
    None
}

/// The run-directory path of `alloc`: the needle every per-VM socket path of the allocation
/// carries in the hypervisor's argv.
fn alloc_needle(alloc: &AllocationId) -> String {
    VmRunDir::for_alloc(Path::new(VM_RUN_ROOT), alloc).path().to_string_lossy().into_owned()
}

/// The full space-joined argv of the live `cloud-hypervisor` process serving THIS allocation,
/// located by the allocation's own [`VmRunDir`] path.
///
/// [`find_cloud_hypervisor_pid`] cannot be used where more than one VM is booted concurrently:
/// its own contract pins "exactly one VM is booted at the time of the call".
pub fn hypervisor_argv_for_alloc(alloc: &AllocationId) -> String {
    let (_, argv) = live_hypervisor_containing(&alloc_needle(alloc))
        .unwrap_or_else(|| panic!("no live cloud-hypervisor process found for {alloc}"));
    argv
}

/// The pid of the live `cloud-hypervisor` process serving THIS allocation; panics when none.
pub fn hypervisor_pid_for_alloc(alloc: &AllocationId) -> u32 {
    let (pid, _) = live_hypervisor_containing(&alloc_needle(alloc))
        .unwrap_or_else(|| panic!("no live cloud-hypervisor process found for {alloc}"));
    pid
}

/// `true` when no `cloud-hypervisor` process is alive for THIS allocation: no live argv references
/// the allocation's run directory, where every per-VM socket path of the allocation lives.
///
/// Scoped to the allocation rather than the host: sibling VM tests may run their own hypervisors,
/// and a host-global scan would fail on THEIR processes while proving nothing about this start.
pub fn no_cloud_hypervisor_process_for_alloc(alloc: &AllocationId) -> bool {
    live_hypervisor_containing(&alloc_needle(alloc)).is_none()
}

/// `true` when no `cloud-hypervisor` process is alive for ANY allocation of `workload_id`
/// (allocation ids are `alloc-<workload id>-<n>`), including a successor whose row does not exist
/// yet.
pub fn no_cloud_hypervisor_process_for_workload(workload_id: &str) -> bool {
    live_hypervisor_containing(&format!("{VM_RUN_ROOT}/alloc-{workload_id}-")).is_none()
}

/// Every allocation-scoped VM resource a rejected or aborted start must leave behind: none. Named
/// once so every test asserts the SAME four facts: no hypervisor process, no per-launch rootfs
/// clone (under the platform staging dir below `data_dir`), no run directory, no cgroup scope.
pub fn assert_no_allocation_scoped_vm_residue(
    alloc: &AllocationId,
    rootfs_master: &Path,
    data_dir: &Path,
) {
    let rootfs_plan = RootfsPlan::for_alloc(
        rootfs_master.to_path_buf(),
        0,
        alloc,
        &clone_staging_dir(data_dir),
        Path::new("/run/overdrive/vm/clone-index"),
    );
    let run_dir = VmRunDir::for_alloc(Path::new(VM_RUN_ROOT), alloc);
    let scope_dir = CgroupPath::for_alloc(alloc).resolve(Path::new("/sys/fs/cgroup"));

    assert!(
        no_cloud_hypervisor_process_for_alloc(alloc),
        "a rejected VM start must leave no hypervisor process behind for {}",
        run_dir.path().display(),
    );
    assert!(
        !rootfs_plan.clone_dest().exists(),
        "a rejected VM start must leave no per-launch rootfs clone at {}",
        rootfs_plan.clone_dest().display(),
    );
    assert!(
        !run_dir.path().exists(),
        "a rejected VM start must leave no run directory at {}",
        run_dir.path().display(),
    );
    assert!(
        !scope_dir.exists(),
        "a rejected VM start must leave no cgroup scope at {}",
        scope_dir.display(),
    );
}

/// Finds the single running `cloud-hypervisor` process's pid by scanning
/// `/proc` for a matching `argv[0]` basename. Assumes exactly one VM is
/// booted at the time of the call (true of a test that runs in a guest of its own with
/// one allocation).
///
/// Matches on `argv[0]` (the first NUL-delimited field of
/// `/proc/<pid>/cmdline`), NOT `/proc/<pid>/comm`: the kernel's
/// `TASK_COMM_LEN` caps `comm` at 15 visible characters (16 bytes
/// including the trailing NUL), and `"cloud-hypervisor"` is exactly 16
/// characters, so the kernel-reported `comm` for the real binary is
/// always truncated to `"cloud-hyperviso"` — confirmed directly against
/// the real binary on the metal box (`argv[0]` reads `cloud-hypervisor`,
/// len 16; `comm` reads `cloud-hyperviso`, len 15). A `comm`-based exact
/// match can never succeed against this binary name, which is why this
/// helper previously panicked even when a real VMM was running.
pub fn find_cloud_hypervisor_pid() -> u32 {
    for entry_result in std::fs::read_dir("/proc").expect("read /proc") {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read /proc entry while locating Cloud Hypervisor: {error}"),
        };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let cmdline_path = entry.path().join("cmdline");
        let cmdline = match std::fs::read(&cmdline_path) {
            Ok(cmdline) => cmdline,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read {}: {error}", cmdline_path.display()),
        };
        let argv0 = cmdline.split(|&b| b == 0).next().unwrap_or(&[]);
        let argv0 = String::from_utf8_lossy(argv0);
        if Path::new(argv0.as_ref()).file_name() == Some(std::ffi::OsStr::new("cloud-hypervisor")) {
            return pid;
        }
    }
    panic!("no running cloud-hypervisor process found in /proc");
}

/// The parsed `Seccomp:` mode from one `/proc/<pid>/task/<tid>/status`
/// file. `0` is `SECCOMP_MODE_DISABLED` (no filter installed on that
/// thread); a confined thread reports `2` (`SECCOMP_MODE_FILTER`, the mode
/// `--seccomp true` installs).
pub fn thread_seccomp_mode(vmm_pid: u32, tid: &str) -> u32 {
    let path = format!("/proc/{vmm_pid}/task/{tid}/status");
    let status = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Seccomp:") {
            return rest
                .trim()
                .parse::<u32>()
                .unwrap_or_else(|e| panic!("parse Seccomp: field in {path}: {e}"));
        }
    }
    panic!("no Seccomp: field found in {path}")
}

/// Every thread's `comm` name for `vmm_pid`, keyed by tid, read via
/// `/proc/<pid>/task/<tid>/comm`. Cloud Hypervisor names its threads
/// distinctly (`vmm`, `http-server`, `vcpu0`, ...) -- all well under
/// `TASK_COMM_LEN`'s 15-visible-character cap, unlike `cloud-hypervisor`
/// itself (see [`find_cloud_hypervisor_pid`]'s doc comment).
pub fn thread_names(vmm_pid: u32) -> std::collections::BTreeMap<String, String> {
    let task_dir = format!("/proc/{vmm_pid}/task");
    let mut out = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(&task_dir).unwrap_or_else(|e| panic!("read {task_dir}: {e}")) {
        let entry = entry.unwrap_or_else(|e| panic!("read {task_dir} entry: {e}"));
        let tid = entry.file_name().to_string_lossy().into_owned();
        let comm_path = entry.path().join("comm");
        let comm = std::fs::read_to_string(&comm_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", comm_path.display()));
        out.insert(tid, comm.trim().to_owned());
    }
    out
}

/// `true` iff no `cloud-hypervisor` process is running anywhere on the
/// host. Mirrors [`find_cloud_hypervisor_pid`]'s `/proc` scan, inverted.
/// A test runs in a disposable guest of its own, so "no CH process found
/// anywhere" is an honest "this allocation's VMM is gone" signal; a caller
/// that shares its host with other VMs must use an allocation-scoped locator
/// instead.
///
/// Matches on `argv[0]` via `/proc/<pid>/cmdline`, NOT `/proc/<pid>/comm`:
/// `comm` caps at 15 visible characters and `"cloud-hypervisor"` is exactly
/// 16, so a `comm`-based match can never succeed and the helper would be
/// vacuously `true` whatever process remained.
pub fn no_cloud_hypervisor_process_running() -> bool {
    let entries = std::fs::read_dir("/proc").expect("read /proc");
    for entry_result in entries {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read /proc entry while checking Cloud Hypervisor: {error}"),
        };
        let Ok(_pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let cmdline_path = entry.path().join("cmdline");
        let cmdline = match std::fs::read(&cmdline_path) {
            Ok(cmdline) => cmdline,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read {}: {error}", cmdline_path.display()),
        };
        let argv0 = cmdline.split(|&b| b == 0).next().unwrap_or(&[]);
        let argv0 = String::from_utf8_lossy(argv0);
        if Path::new(argv0.as_ref()).file_name() == Some(std::ffi::OsStr::new("cloud-hypervisor")) {
            return false;
        }
    }
    true
}

/// The CID of a VMM's one `--vsock cid=<cid>,backend=vhost-kernel` device.
pub fn vsock_cid(argv: &str) -> u32 {
    let at = argv.find("cid=").unwrap_or_else(|| panic!("no --vsock cid= in {argv}"));
    argv[at + 4..]
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|digits| digits.parse().ok())
        .unwrap_or_else(|| panic!("a decimal CID in {argv}"))
}

/// Whether `pid` is a live (not zombie) process.
pub fn process_alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| stat.rsplit_once(") ").map(|(_, rest)| !rest.starts_with('Z')))
        .unwrap_or(false)
}

/// Waits up to `bound` for `pid` to end.
pub async fn wait_process_gone(pid: u32, bound: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + bound;
    while process_alive(pid) {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    true
}

/// `/proc/<pid>/status`'s `Uid:` / `Gid:` lines → `(real_uid, eff_uid,
/// real_gid, eff_gid)`. The thread-group LEADER's status reports the whole
/// PROCESS's uid/gid — uid-drop is process-wide, unlike seccomp which installs
/// per-thread (spike P5 correction 1) — so the leader is the correct read for
/// the uid/gid assertions here.
pub fn proc_status_ids(pid: u32) -> (u32, u32, u32, u32) {
    let status =
        std::fs::read_to_string(format!("/proc/{pid}/status")).expect("read /proc/<pid>/status");
    let cols = |rest: &str| -> Vec<u32> {
        rest.split_whitespace().filter_map(|c| c.parse::<u32>().ok()).collect()
    };
    let mut uid: Option<(u32, u32)> = None;
    let mut gid: Option<(u32, u32)> = None;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let c = cols(rest);
            uid = Some((c[0], c[1]));
        } else if let Some(rest) = line.strip_prefix("Gid:") {
            let c = cols(rest);
            gid = Some((c[0], c[1]));
        }
    }
    let (real_uid, eff_uid) = uid.expect("/proc status carries a Uid: line");
    let (real_gid, eff_gid) = gid.expect("/proc status carries a Gid: line");
    (real_uid, eff_uid, real_gid, eff_gid)
}

/// A named `/proc/<pid>/limits` row → `(soft, hard)`, with `unlimited` mapped
/// to `u64::MAX`. `limit_name` matches the row label exactly (`"Max file
/// size"`, `"Max open files"`); the two columns after the label are the soft
/// and hard limits.
pub fn proc_limit(pid: u32, limit_name: &str) -> (u64, u64) {
    let limits =
        std::fs::read_to_string(format!("/proc/{pid}/limits")).expect("read /proc/<pid>/limits");
    let parse = |tok: &str| -> u64 {
        if tok == "unlimited" {
            u64::MAX
        } else {
            tok.parse::<u64>().expect("numeric limit column")
        }
    };
    for line in limits.lines() {
        if let Some(rest) = line.strip_prefix(limit_name) {
            let c: Vec<&str> = rest.split_whitespace().collect();
            return (parse(c[0]), parse(c[1]));
        }
    }
    panic!("no {limit_name:?} row in /proc/{pid}/limits");
}

/// `/proc/<pid>/cmdline` split into argv tokens (NUL-separated, empties
/// dropped). After the `prlimit → setpriv → cloud-hypervisor` execve chain
/// this is the FINAL `cloud-hypervisor` argv — the wrapper images are
/// replaced in place (same pid), so the hypervisor's own flags (including
/// `--landlock` / `--landlock-rules`) are what remain.
pub fn proc_cmdline_args(pid: u32) -> Vec<String> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).expect("read /proc/<pid>/cmdline");
    raw.split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}
