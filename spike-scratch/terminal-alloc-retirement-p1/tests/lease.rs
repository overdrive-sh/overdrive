//! P-1 / V-8: is the lease (and scope) of a TERMINAL allocation row released by the production
//! path while the workload head is `Deleting`?
//!
//! Real `run_server` over the real adapters in a disposable guest; drive only the public API.
//! Fault: a real empty child cgroup inside the allocation's scope makes the scope's rmdir fail
//! (the shape `tests/conformance/tests/vm_reclamation.rs` uses), so the terminal row is written
//! while the scope survives and the lease stays held (Retiring).
//!
//!   mode Stop      : stop (head stays Declared), hold blocker, clear it; reclaim path alone.
//!   mode HeldDelete: DELETE, with the completion commit held at the intent-store port, so the head
//!                    stays `Deleting` (the state the proposed RetiringAllocations stage produces).
//!   mode Delete    : DELETE with no hold (current production behaviour) -- baseline.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use overdrive_control_plane::node_adapters::IntentStoreAdapter;
use overdrive_core::traits::intent_store::IntentStore;
use overdrive_system_conformance::PublicApi;
use overdrive_system_conformance::guest_world::{
    AdapterAdjust, BootOptions, GuestWorld, VM_RUN_ROOT, WORKLOAD_SCOPES,
};
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::{
    VmFixture, build_spin_binary, default_staging_root, stage_rootfs_with_extra_binary,
};
use tar_p1_probe::{GatedIntentStore, Timeline};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Stop,
    HeldDelete,
    Delete,
}

fn scope(alloc: &str) -> PathBuf {
    Path::new(WORKLOAD_SCOPES).join(format!("{alloc}.scope"))
}

async fn delete_outcome(api: &PublicApi, id: &str) -> String {
    let r = api
        .delete_accepting(&format!("/v1/workloads/{id}?volumes=false"), "application/json")
        .await
        .expect("delete request is sent");
    let status = r.status();
    let body: serde_json::Value = r.json().await.unwrap_or_default();
    format!("{status} {}", body["outcome"].as_str().unwrap_or("?"))
}

async fn wait_for(bound: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + bound;
    while Instant::now() < end {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    f()
}

async fn run(mode: Mode) {
    let tl = Timeline::install();
    println!("PROBE uname -r: {}", String::from_utf8_lossy(
        &std::process::Command::new("uname").arg("-r").output().unwrap().stdout).trim());
    let staging_root = default_staging_root();
    let fixture = VmFixture::provision(&staging_root).expect("fixture");
    let dir = tempfile::Builder::new().prefix("tar-p1-").tempdir_in(&staging_root).unwrap();
    let bin = build_spin_binary(dir.path());
    let rootfs = stage_rootfs_with_extra_binary(dir.path(), &fixture, &bin, "spin");

    let gate_slot: Arc<Mutex<Option<Arc<GatedIntentStore>>>> = Arc::default();
    let slot = Arc::clone(&gate_slot);
    let adjust: AdapterAdjust = Arc::new(move |mut a| {
        let g = Arc::new(GatedIntentStore::over(Arc::clone(a.boot.stores.intent.store())));
        a.boot.stores.intent = IntentStoreAdapter::new(
            Arc::clone(&g) as Arc<dyn IntentStore>,
            a.boot.stores.intent.path().to_path_buf(),
        );
        *slot.lock().unwrap() = Some(g);
        a
    });
    let world = GuestWorld::boot_with(BootOptions { node_file: None, adapters: Some(adjust) }).await;
    let gate = gate_slot.lock().unwrap().clone().expect("gate installed");
    let api = world.public_api();

    let id = "tar-p1";
    api.deploy_vm_job(id, "/sbin/spin", &fixture.kernel_path, &rootfs).await;
    let running = api.poll_until_running(id, Duration::from_secs(90)).await;
    let alloc = running.rows.first().unwrap().alloc_id.clone();
    tl.mark(format!("Running alloc={alloc} scope_exists={} run_dir_exists={}",
        scope(&alloc).exists(), Path::new(VM_RUN_ROOT).join(&alloc).exists()));

    let blocker = scope(&alloc).join("blocker");
    std::fs::create_dir(&blocker).expect("blocker cgroup");
    tl.mark("blocker child cgroup created inside the scope");

    match mode {
        Mode::Stop => {
            api.stop_workload(id).await;
            tl.mark("POST stop sent");
        }
        Mode::HeldDelete | Mode::Delete => {
            let o = delete_outcome(api, id).await;
            tl.mark(format!("DELETE sent -> {o}"));
            if mode == Mode::HeldDelete {
                gate.fail_commits_putting(&format!("workloads/{id}/current"));
                tl.mark("every commit that puts the head key is now refused (Busy) at the intent-store port");
            }
        }
    }

    // Terminal row (for a plain Delete the head completes and the rows disappear from the API).
    if mode == Mode::Delete {
        let t = Instant::now();
        while !delete_outcome(api, id).await.ends_with("already_deleted") && t.elapsed() < Duration::from_secs(90) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tl.mark(format!("head Deleted (DELETE answers already_deleted); scope_exists={}", scope(&alloc).exists()));
    } else {
        let _ = api.poll_until_every_row_terminal(id, Duration::from_secs(90)).await;
        tl.mark(format!("every row terminal; scope_exists={}", scope(&alloc).exists()));
    }

    // Observe 8 s with the blocker in place.
    let mut deleting_polls = Vec::new();
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if mode != Mode::Stop {
            deleting_polls.push(delete_outcome(api, id).await);
        }
    }
    tl.mark(format!("8 s with blocker present: scope_exists={} failed_completion_commits={} delete_outcomes={:?}",
        scope(&alloc).exists(), gate.failed_count(), deleting_polls));
    tl.mark(format!("lease_held seen={} lease_released seen={}",
        tl.contains("guest_network.lease_held"), tl.contains("guest_network.lease_released")));

    // Clear the fault.
    std::fs::remove_dir(&blocker).expect("remove blocker");
    tl.mark("blocker removed (transient condition cleared)");

    let released = wait_for(Duration::from_secs(100), || tl.contains("guest_network.lease_released")).await;
    tl.mark(format!("lease_released event observed={released}"));
    let scope_gone = wait_for(Duration::from_secs(60), || !scope(&alloc).exists()).await;
    tl.mark(format!("after clear: lease_released={released} scope_gone={scope_gone} \
        (ms from blocker removal: {:?})", tl.first_ms("guest_network.lease_released")));
    if mode != Mode::Stop {
        tl.mark(format!("head outcome after clear: {}", delete_outcome(api, id).await));
    }
    if mode == Mode::Delete {
        // Baseline: give the 30 s resync passes two more chances, then report what remains.
        tokio::time::sleep(Duration::from_secs(70)).await;
        tl.mark(format!("baseline +70 s after clear: scope_exists={} lease_released_event={}",
            scope(&alloc).exists(), tl.contains("guest_network.lease_released")));
    }
    if mode == Mode::HeldDelete {
        gate.stop_failing();
        tl.mark(format!("completion commits allowed again (refused {} while failing)", gate.failed_count()));
        let _ = wait_for(Duration::from_secs(40), || false).await;
        tl.mark(format!("head outcome after release: {}", delete_outcome(api, id).await));
        let rows = api.try_alloc_status(id).await;
        tl.mark(format!("alloc rows after Deleted: {:?}", rows.map(|r| r.rows.len())));
    }
    tl.dump();
    let _ = world.tear_down().await;
}

#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p1_stop_with_blocker_reclaim_path_alone() {
    run(Mode::Stop).await;
}

#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p1_delete_with_completion_held_head_stays_deleting() {
    run(Mode::HeldDelete).await;
}

#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p1_delete_baseline_current_behaviour() {
    run(Mode::Delete).await;
}
