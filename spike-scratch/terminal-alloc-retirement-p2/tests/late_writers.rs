//! P-2 / V-2 and V-4: do the two late writers occur on the production path?
//!   A: a probe-result row written after the allocation's row is terminal.
//!   B: a second `write_alloc_lifecycle` over a row that is already terminal.
//! Real `run_server` in a disposable guest; a recording decorator over the node's real
//! ObservationStore (injected through the accepted NodeAdapters port) logs each write with the
//! allocation row as it stood at that instant. Driven only through the public API
//! (submit, stop). A Service VM with TCP + HTTP readiness probes at a 1 s interval.

use std::sync::Arc;
use std::time::{Duration, Instant};

use overdrive_core::aggregate::WorkloadSpecInput;
use overdrive_core::traits::observation_store::ObservationStore;
use overdrive_system_conformance::guest_world::{
    AdapterAdjust, BootOptions, GuestWorld, staging_tempdir,
};
use overdrive_testing::guest_app::{
    GUEST_PEER_GUEST_PATH, V6_APP_PORT, V6_HTTP_PROBE_PORT, V6_POPULATION_BASE_PORT,
    V6_TCP_PROBE_PORT,
};
use overdrive_testing::guest_kit::{GuestImageSpec, GuestKit, kvm_module_files};
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::default_staging_root;
use tar_p2_probe::{RecordingObs, Timeline};

const CYCLES: u64 = 30;

use overdrive_system_conformance::PublicApi;
use overdrive_testing::guest_kit::GuestImage;


fn service_body(id: &str, kernel: &std::path::Path, rootfs: &std::path::Path) -> String {
    format!(
        "[service]\nid = \"{id}\"\nreplicas = 1\n\n[vm]\ncommand = \"{GUEST_PEER_GUEST_PATH}\"\n\
         args = [\"v6-peer\", \"1\"]\nkernel = \"{}\"\nrootfs = \"{}\"\n\n[resources]\n\
         cpu = \"500m\"\nmemory = \"128MiB\"\n\n\
         [[listener]]\nport = {V6_APP_PORT}\nprotocol = \"tcp\"\n\n\
         [[listener]]\nport = {V6_TCP_PROBE_PORT}\nprotocol = \"tcp\"\n\n\
         [[listener]]\nport = {V6_HTTP_PROBE_PORT}\nprotocol = \"tcp\"\n\n\
         [[listener]]\nport = {V6_POPULATION_BASE_PORT}\nprotocol = \"tcp\"\n\n\
         [[health_check.readiness]]\ntype = \"tcp\"\nhost = \"0.0.0.0\"\nport = {V6_TCP_PROBE_PORT}\n\
         interval_seconds = 1\ntimeout_seconds = 1\nmax_attempts = 30\nfailure_threshold = 1\nsuccess_threshold = 1\n\n\
         [[health_check.readiness]]\ntype = \"http\"\npath = \"/healthz\"\nport = {V6_HTTP_PROBE_PORT}\n\
         interval_seconds = 1\ntimeout_seconds = 1\nmax_attempts = 30\nfailure_threshold = 1\nsuccess_threshold = 1\n",
        kernel.display(),
        rootfs.display()
    )
}

fn count(tl: &Timeline, alloc12: &str, needle: &str) -> usize {
    tl.lines().iter().filter(|(_, l)| l.contains(alloc12) && l.contains(needle)).count()
}


async fn deploy_running(
    api: &PublicApi,
    kit: &GuestKit,
    image: &GuestImage,
    id: &str,
    tl: &Timeline,
) -> String {
    let body = service_body(id, &kit.kernel_path, &image.rootfs);
    let service = match WorkloadSpecInput::from_toml_str(&body).expect("spec parses") {
        WorkloadSpecInput::Service(s) => s,
        _ => unreachable!(),
    };
    let listeners: Vec<serde_json::Value> = service.listeners.iter()
        .map(|l| serde_json::json!({"port": l.port.get(), "protocol": l.protocol.as_str()})).collect();
    let req = serde_json::json!({ "spec": {
        "kind": "service", "id": id, "replicas": 1,
        "resources": {"cpu": "500m", "memory": "128MiB"},
        "vm": {"command": GUEST_PEER_GUEST_PATH, "args": ["v6-peer", "1"],
               "kernel": kit.kernel_path, "rootfs": image.rootfs},
        "listeners": listeners,
        "startup_probes": serde_json::to_value(&service.startup_probes).unwrap(),
        "readiness_probes": serde_json::to_value(&service.readiness_probes).unwrap(),
        "liveness_probes": serde_json::to_value(&service.liveness_probes).unwrap(),
    }});
    let r = api.post_json("/v1/workloads", &req).await.expect("submit");
    assert!(r.status().is_success(), "submit {id}: {:?}", r.text().await);
    let running = api.poll_until_running(id, Duration::from_secs(120)).await;
    let alloc = running.rows.first().unwrap().alloc_id.clone();
    let a12: String = alloc.chars().take(12).collect();
    tl.push(format!("MARK {id} Running alloc={a12}"));
    let t = Instant::now();
    while count(tl, &a12, "OBS write_probe_result") < 3 && t.elapsed() < Duration::from_secs(40) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    a12
}

fn summarize(tl: &Timeline, allocs: &[(String, String)], label: &str) {
    println!("---- SUMMARY {label} (per allocation) ----");
    let (mut pa, mut ot, mut ota) = (0, 0, 0);
    for (id, a12) in allocs {
        let all = count(tl, a12, "OBS write_probe_result");
        let pt = count(tl, a12, "alloc_row_terminal=true");
        let o = count(tl, a12, "prior_terminal=true");
        let oa = tl.lines().iter().filter(|(_, l)| l.contains(a12) && l.contains("prior_terminal=true") && l.contains("applied=true")).count();
        println!("SUMMARY {label} {id} alloc={a12} probe_writes={all} probe_writes_with_terminal_alloc_row={pt} lifecycle_writes_over_terminal_row={o} of_which_applied={oa}");
        pa += pt; ot += o; ota += oa;
    }
    println!("SUMMARY {label} TOTAL cycles={} probe_writes_after_terminal={pa} lifecycle_writes_over_terminal={ot} applied={ota}", allocs.len());
}

async fn boot(tl: &Timeline) -> (GuestWorld, GuestKit, overdrive_testing::guest_kit::GuestImage, tempfile::TempDir) {
    let kit = GuestKit::provision(&default_staging_root()).expect("guest kit");
    let tl2 = tl.clone();
    let adjust: AdapterAdjust = Arc::new(move |mut a| {
        let inner = Arc::clone(&a.boot.observation);
        a.boot.observation =
            Arc::new(RecordingObs { inner, tl: tl2.clone() }) as Arc<dyn ObservationStore>;
        a
    });
    let world = GuestWorld::boot_with(BootOptions { node_file: None, adapters: Some(adjust) }).await;
    let work = staging_tempdir("tar-p2-");
    let image = kit
        .image(work.path(), "tar-p2", &GuestImageSpec { extra: kvm_module_files(), ..GuestImageSpec::workload() })
        .expect("workload image");
    (world, kit, image, work)
}

fn find_vmm() -> Option<u32> {
    for e in std::fs::read_dir("/proc").ok()?.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
        let Ok(cmd) = std::fs::read(e.path().join("cmdline")) else { continue };
        let argv0 = String::from_utf8_lossy(cmd.split(|&b| b == 0).next().unwrap_or(&[])).into_owned();
        if std::path::Path::new(&argv0).file_name() == Some(std::ffi::OsStr::new("cloud-hypervisor")) {
            return Some(pid);
        }
    }
    None
}

/// Signal the VMM; returns whether a VMM process still existed to signal.
fn vmm_signal(sig: i32) -> bool {
    let Some(pid) = find_vmm() else { return false };
    // SAFETY: plain kill(2) of a pid just read from /proc.
    unsafe { libc::kill(pid as i32, sig) };
    true
}

fn uname(tl: &Timeline) {
    tl.push(format!("MARK uname -r = {}", String::from_utf8_lossy(
        &std::process::Command::new("uname").arg("-r").output().unwrap().stdout).trim()));
}

/// Variant A2 (stalled VMM: probes in flight cannot finish) and B2 (VMM dies at a varying offset
/// around the operator stop).
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p2_variants_stalled_vmm_and_racing_vmm_death() {
    let tl = Timeline::new();
    uname(&tl);
    let (world, kit, image, _work) = boot(&tl).await;
    let api = world.public_api();
    let mut stalled = Vec::new();
    for i in 0..6u64 {
        let id = format!("p2s-{i}");
        let a12 = deploy_running(api, &kit, &image, &id, &tl).await;
        let hit = vmm_signal(libc::SIGSTOP);
        tl.push(format!("MARK {id} VMM SIGSTOP delivered={hit} alloc={a12}"));
        tokio::time::sleep(Duration::from_millis(150 + 130 * i)).await;
        tl.push(format!("MARK {id} POST stop alloc={a12}"));
        api.stop_workload(&id).await;
        let _ = api.poll_until_every_row_terminal(&id, Duration::from_secs(90)).await;
        tl.push(format!("MARK {id} every row terminal alloc={a12}"));
        tokio::time::sleep(Duration::from_secs(5)).await;
        stalled.push((id, a12));
    }
    let mut racing = Vec::new();
    let offsets: [i64; 8] = [-300, -120, -40, 0, 25, 60, 120, 250];
    for (i, off) in offsets.iter().enumerate() {
        let id = format!("p2r-{i}");
        let a12 = deploy_running(api, &kit, &image, &id, &tl).await;
        tl.push(format!("MARK {id} stop/kill offset_ms={off} alloc={a12}"));
        let stop_api = api.clone();
        let stop_id = id.clone();
        if *off < 0 {
            let hit = vmm_signal(libc::SIGKILL);
            tl.push(format!("MARK {id} VMM SIGKILL delivered={hit} alloc={a12}"));
            tokio::time::sleep(Duration::from_millis(off.unsigned_abs())).await;
            tl.push(format!("MARK {id} POST stop alloc={a12}"));
            stop_api.stop_workload(&stop_id).await;
        } else {
            tl.push(format!("MARK {id} POST stop alloc={a12}"));
            let stopper = tokio::spawn(async move { stop_api.stop_workload(&stop_id).await });
            tokio::time::sleep(Duration::from_millis(*off as u64)).await;
            let hit = vmm_signal(libc::SIGKILL);
            tl.push(format!("MARK {id} VMM SIGKILL delivered={hit} alloc={a12}"));
            let _ = stopper.await;
        }
        let _ = api.poll_until_every_row_terminal(&id, Duration::from_secs(90)).await;
        tl.push(format!("MARK {id} every row terminal alloc={a12}"));
        tokio::time::sleep(Duration::from_secs(5)).await;
        racing.push((id, a12));
    }
    tl.dump();
    summarize(&tl, &stalled, "stalled-vmm");
    summarize(&tl, &racing, "racing-vmm-death");
    let _ = world.tear_down().await;
}

#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p2_late_probe_and_late_observer_writes_over_stop() {
    let tl = Timeline::new();
    println!("PROBE uname -r: {}", String::from_utf8_lossy(
        &std::process::Command::new("uname").arg("-r").output().unwrap().stdout).trim());
    let kit = GuestKit::provision(&default_staging_root()).expect("guest kit");
    let tl2 = tl.clone();
    let adjust: AdapterAdjust = Arc::new(move |mut a| {
        let inner = Arc::clone(&a.boot.observation);
        a.boot.observation =
            Arc::new(RecordingObs { inner, tl: tl2.clone() }) as Arc<dyn ObservationStore>;
        a
    });
    let world = GuestWorld::boot_with(BootOptions { node_file: None, adapters: Some(adjust) }).await;
    let work = staging_tempdir("tar-p2-");
    let image = kit
        .image(work.path(), "tar-p2", &GuestImageSpec { extra: kvm_module_files(), ..GuestImageSpec::workload() })
        .expect("workload image");
    let api = world.public_api();

    let mut allocs: Vec<(String, String)> = Vec::new();
    for i in 0..CYCLES {
        let id = format!("p2-{i}");
        let body = service_body(&id, &kit.kernel_path, &image.rootfs);
        let service = match WorkloadSpecInput::from_toml_str(&body).expect("spec parses") {
            WorkloadSpecInput::Service(s) => s,
            _ => unreachable!(),
        };
        let listeners: Vec<serde_json::Value> = service.listeners.iter()
            .map(|l| serde_json::json!({"port": l.port.get(), "protocol": l.protocol.as_str()})).collect();
        let req = serde_json::json!({ "spec": {
            "kind": "service", "id": id, "replicas": 1,
            "resources": {"cpu": "500m", "memory": "128MiB"},
            "vm": {"command": GUEST_PEER_GUEST_PATH, "args": ["v6-peer", "1"],
                   "kernel": kit.kernel_path, "rootfs": image.rootfs},
            "listeners": listeners,
            "startup_probes": serde_json::to_value(&service.startup_probes).unwrap(),
            "readiness_probes": serde_json::to_value(&service.readiness_probes).unwrap(),
            "liveness_probes": serde_json::to_value(&service.liveness_probes).unwrap(),
        }});
        let r = api.post_json("/v1/workloads", &req).await.expect("submit");
        assert!(r.status().is_success(), "submit {id}: {:?}", r.text().await);
        let running = api.poll_until_running(&id, Duration::from_secs(120)).await;
        let alloc = running.rows.first().unwrap().alloc_id.clone();
        let a12: String = alloc.chars().take(12).collect();
        tl.push(format!("MARK cycle={i} {id} Running alloc={a12}"));
        // Wait for at least two probe writes of this allocation, then stop at a varying phase.
        let t = Instant::now();
        while count(&tl, &a12, "OBS write_probe_result") < 2 && t.elapsed() < Duration::from_secs(40) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis((37 * i) % 1000)).await;
        tl.push(format!("MARK cycle={i} POST stop alloc={a12}"));
        api.stop_workload(&id).await;
        let _ = api.poll_until_every_row_terminal(&id, Duration::from_secs(60)).await;
        tl.push(format!("MARK cycle={i} API shows every row terminal alloc={a12}"));
        tokio::time::sleep(Duration::from_secs(5)).await; // let late writers show themselves
        tl.push(format!("MARK cycle={i} settled alloc={a12}"));
        allocs.push((id, a12));
    }

    tl.dump();
    println!("---- SUMMARY (per allocation) ----");
    let (mut probe_after, mut over_terminal, mut over_terminal_applied) = (0, 0, 0);
    for (id, a12) in &allocs {
        let pa = count(&tl, a12, "OBS write_probe_result") ;
        let pt = count(&tl, a12, "alloc_row_terminal=true");
        let ot = count(&tl, a12, "prior_terminal=true");
        let ota = tl.lines().iter().filter(|(_, l)| l.contains(a12) && l.contains("prior_terminal=true") && l.contains("applied=true")).count();
        println!("SUMMARY {id} alloc={a12} probe_writes={pa} probe_writes_with_terminal_alloc_row={pt} lifecycle_writes_over_terminal_row={ot} of_which_applied={ota}");
        probe_after += pt; over_terminal += ot; over_terminal_applied += ota;
    }
    println!("SUMMARY TOTAL cycles={CYCLES} probe_writes_after_terminal={probe_after} lifecycle_writes_over_terminal={over_terminal} applied={over_terminal_applied}");
    let _ = world.tear_down().await;
}
