//! Erasing a workload's volume with `--volumes`: the refusal without the flag,
//! the ordered teardown (allocations end, then the pool zeroes and removes the
//! volume, then the workload reads deleted), a redeploy refused meanwhile and
//! attaching a new empty volume afterwards, never another workload's volume,
//! reclaim never overlapping a live or launching allocation (including across a
//! control-plane crash), a held claim retried with pacing, and a node with no
//! volume pool. The honest-state and crash-at-each-stage schedules for the
//! volume are the conformance driver's (`quint_wd_randomized` and the named
//! runs), not hand-rolled explorers here.
//!
//! Tier 1: production composition (`Node`), injected clock advanced by the
//! test. The node launches through the **production `VmDriver`** over a `SimVmm`
//! and a Sim volume pool, composed as the conformance driver composes it: the
//! driver ensures the volume, waits for its claim (the lane's supersession ending
//! the wait) and starts the VMM, which holds the kernel claim while it lives; a
//! simulated guest answers each launch's READY over the Sim beacon. Every state
//! is reached through the public routes, the simulated machine's scripting (a
//! held `terminate`, a parked `create`, a VMM crash) and the Sim pool's public
//! fault hooks; no volume, claim, row or head is seeded by hand.
//!
//! Oracles read the pool through `VolumeFacts::presence` (the read-only
//! accessor the feature-delta pins for the conformance projection) and a
//! call-recording port wrapper in test code (`PoolEvent`). Preconditions
//! before the delete is accepted never read `presence`, so a pending test
//! stops at the assertion named in its `expected`.
//!
//! The pool reaches the Deleting branch's hydration (`VolumeFacts`) and the
//! `ReclaimWorkloadVolume` executor through `BootAdapters.volume_pool`, a
//! `SimVolumePoolProbe` over the same `SimVolumeBacking` the launch path uses,
//! as production supplies `LvmVolumePoolProbe` (feature-delta § "Composition of
//! the volume pool into the deletion path").

use overdrive_core::aggregate::lineage::{LifecyclePhase, WorkloadRevisionBody};
use overdrive_core::aggregate::{DriverInput, VmVolumeInput};
use overdrive_core::api::submit::SubmitSpecInput;
use overdrive_core::id::{AllocationId, WorkloadId};
use overdrive_core::traits::observation_store::AllocState;
use overdrive_core::traits::volume_backing::VolumePresence;
use overdrive_testing::overdrive_test;
use serde_json::Value;
use tempfile::TempDir;

use super::support::{
    ERASING_VOLUME, MAX_TICKS, Node, PoolEvent, VolumeNode, VolumePoolFixture,
    assert_delete_accepted, assert_same_universe, service_spec,
};

const ID: &str = "herdr-box";
const OTHER: &str = "scratch-pad";
const PARKED: &str = "scratch-parked";
const SIZE: &str = "40GiB";
const POOL_GIB: u64 = 400;

fn wid(id: &str) -> WorkloadId {
    WorkloadId::new(id).expect("a valid workload id")
}

fn erasing() -> String {
    ERASING_VOLUME.to_owned()
}

async fn boot_with_pool(dir: &TempDir) -> Node {
    Node::boot_with_volumes(dir, VolumeNode::Pool(VolumePoolFixture::with_capacity_gib(POOL_GIB)))
        .await
}

fn pool(node: &Node) -> &VolumePoolFixture {
    node.volumes.pool()
}

async fn deploy_running_volume_job(node: &Node, id: &str) {
    let reply = node.submit_vm_with_volume(id, SIZE).await;
    assert!(reply.ok(), "submit {id}: {}", reply.raw);
    node.tick_until(&format!("{id} is Running"), || async { node.running_count(id).await == 1 })
        .await;
}

/// The VMM of `id`'s one Running allocation dies (a crash): the allocation
/// ends and the lifecycle places a replacement.
async fn crash_the_running_allocation(node: &Node, id: &str) -> AllocationId {
    let running = node
        .alloc_rows(id)
        .await
        .into_iter()
        .find(|row| row.state == AllocState::Running)
        .expect("a Running allocation")
        .alloc_id;
    node.machine().crash(&running);
    running
}

/// A Service declaring a volume (a Service is replaced after a crash or a
/// restart; a Job runs once).
async fn deploy_running_volume_service(node: &Node, id: &str) {
    let spec = match service_spec(id, 8080) {
        SubmitSpecInput::Service(mut service) => {
            let DriverInput::Vm(vm) = &mut service.driver;
            vm.volume = Some(VmVolumeInput { size: SIZE.to_owned() });
            SubmitSpecInput::Service(service)
        }
        other => other,
    };
    let reply = node.submit(spec).await;
    assert!(reply.ok(), "submit {id}: {}", reply.raw);
    node.tick_until(&format!("{id} is Running"), || async { node.running_count(id).await == 1 })
        .await;
}

async fn nothing_live(node: &Node, id: &str) -> bool {
    node.alloc_rows(id).await.iter().all(|row| {
        !matches!(row.state, AllocState::Pending | AllocState::Running | AllocState::Draining)
    })
}

/// How many consecutive ticks nothing may be live before the launch counts as ended for good.
const STEADY_TICKS: usize = 20;

/// Tick until no allocation of `id` is live on [`STEADY_TICKS`] consecutive ticks.
///
/// One tick with nothing live is not an end: a superseded launch leaves a gap before a workload
/// that is still declared is launched again, and a wait that accepted the gap would race it.
async fn tick_until_steadily_nothing_live(node: &Node, id: &str, label: &str) {
    let quiet = std::sync::atomic::AtomicUsize::new(0);
    node.tick_until(label, || async {
        let run = if nothing_live(node, id).await {
            quiet.load(std::sync::atomic::Ordering::Relaxed) + 1
        } else {
            0
        };
        quiet.store(run, std::sync::atomic::Ordering::Relaxed);
        run >= STEADY_TICKS
    })
    .await;
}

async fn assert_nothing_live(node: &Node, id: &str, what: &str) {
    let rows = node.alloc_rows(id).await;
    assert!(
        nothing_live(node, id).await,
        "{what}: no allocation of {id} may be left Pending, Running or Draining: {rows:?}"
    );
}

async fn present(node: &Node, id: &str) -> VolumePresence {
    pool(node).presence(id).await
}

fn assert_refused_while_deleting(reply: &super::support::Reply, what: &str) {
    super::support::assert_workload_deleting(reply, ID, what, None);
}

/// Tick until `id` reads deleted, checking at every tick that it never reads
/// deleted while its volume is still present or an allocation is live.
async fn tick_until_deleted_honestly(node: &Node, id: &str, context: &str) {
    for _ in 0..MAX_TICKS * 3 {
        node.tick().await;
        if check_volume_honest_state(node, id, context).await {
            return;
        }
    }
    panic!("{context}: {id} did not read deleted within {} ticks", MAX_TICKS * 3);
}

/// The honest-state check at one observation point: describe never reads deleted
/// ahead of the head, a reclaim was never called while an allocation was live, and a
/// workload that reads deleted holds no volume and no allocation. Answers whether
/// the workload read deleted at this observation.
async fn check_volume_honest_state(node: &Node, id: &str, context: &str) -> bool {
    // Describe is read first and the head second: the completion lands between two reads,
    // so a describe that reads deleted must find the head already Deleted (a head only moves
    // forward), while the converse is a harmless race and not asserted.
    let reads_deleted = node.lifecycle_state(id).await.as_deref() == Some("deleted");
    let head_deleted = node
        .head(id)
        .await
        .is_some_and(|head| matches!(head.phase, LifecyclePhase::Deleted { .. }));
    assert!(
        head_deleted || !reads_deleted,
        "describe reads {id} deleted while its head is not Deleted ({context})"
    );
    if pool(node).reclaim_calls(id) > 0 {
        assert!(
            nothing_live(node, id).await,
            "reclaim was called for {id} while one of its allocations was live: {:?} ({context})",
            node.alloc_rows(id).await
        );
    }
    if reads_deleted {
        assert_eq!(
            present(node, id).await,
            VolumePresence::Absent,
            "{id} reads deleted while its volume is still present ({context})"
        );
        assert_nothing_live(node, id, context).await;
    }
    reads_deleted
}

/// Outcome anchor: OUT-WD-VOLUME-REFUSAL (K6)
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a Running VM workload that declares a 40 GiB volume
/// When the operator deletes it without `--volumes`
/// Then the delete is refused 409 `volume_requires_flag`, the message names
///      `--volumes`, and nothing changes: the head stays Declared, the
///      allocation keeps running, the volume is still present, and no stored
///      key or row differs.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_without_the_flag_is_refused_naming_the_flag_and_changes_nothing() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, ID).await;
    let before = node.universe().await;

    let refused = node.delete(ID, false).await;
    assert!(
        refused.status == 409 && refused.error_code() == Some("volume_requires_flag"),
        "a delete without --volumes of a workload that declares a volume must be refused 409 volume_requires_flag (a_delete_without_the_flag_is_refused_naming_the_flag_and_changes_nothing): status {} body {}",
        refused.status,
        refused.raw
    );
    assert!(
        refused.message().contains("--volumes"),
        "the refusal must name the --volumes flag: {}",
        refused.message()
    );
    node.settle(10).await;

    assert_same_universe(&before, &node.universe().await, "after the refused delete");
    let head = node.head(ID).await.expect("the workload keeps its head");
    assert!(matches!(head.phase, LifecyclePhase::Declared), "the head stays Declared");
    assert_eq!(node.lifecycle_state(ID).await.as_deref(), Some("declared"));
    assert_eq!(node.running_count(ID).await, 1, "the allocation keeps running");
    assert_eq!(present(&node, ID).await, VolumePresence::Present, "the volume is untouched");
    assert_eq!(pool(&node).reclaim_calls(ID), 0, "no reclaim was attempted");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-VOLUME-FLAG-NOOP
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running VM workload without a volume and a neighbouring workload
///   with an attached volume
/// When the operator deletes the first with `--volumes`
/// Then it is deleted as without the flag, the pool is never asked to reclaim
///      anything, and the neighbour's volume and allocation are untouched.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_flag_on_a_volume_less_workload_deletes_it_and_touches_no_other_volume() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, OTHER).await;
    node.deploy_running_job(ID).await;
    let before = node.universe().await;
    let created_before = pool(&node).sim().volumes_created();

    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(
        &accepted,
        "the_flag_on_a_volume_less_workload_deletes_it_and_touches_no_other_volume",
    );
    node.tick_until_deleted(ID).await;

    assert_eq!(pool(&node).reclaim_calls(ID), 0, "a volume-less workload is never reclaimed");
    assert_eq!(pool(&node).reclaim_calls(OTHER), 0, "the neighbour's volume is never reclaimed");
    assert_eq!(pool(&node).sim().volumes_created(), created_before);
    assert_eq!(present(&node, OTHER).await, VolumePresence::Present);
    assert_eq!(node.running_count(OTHER).await, 1, "the neighbour keeps running");
    assert_same_universe(
        &before.without_workload(ID),
        &node.universe().await.without_workload(ID),
        "everything but the deleted workload",
    );
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-VOLUME-ERASED-BEFORE-DELETED (E1)
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running VM workload with a 40 GiB volume
/// When the operator deletes it with `--volumes`
/// Then describe shows `deleting` with the volume-erasing stage remaining, a
///      same-id deploy meanwhile is refused 409 `workload_deleting` naming the
///      volume, the workload reads deleted only once the pool reports the
///      volume absent, and the id then deploys as a first deploy and gets a new
///      volume (the old one is not attached).
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workload_is_reported_deleted_only_after_the_pool_reports_its_volume_absent() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, ID).await;

    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(
        &accepted,
        "a_workload_is_reported_deleted_only_after_the_pool_reports_its_volume_absent",
    );
    assert_eq!(
        accepted.body.get("volumes").and_then(Value::as_bool),
        Some(true),
        "the accepted delete records that the volume is erased too: {}",
        accepted.raw
    );
    let lifecycle = node.lifecycle(ID).await.expect("describe answers with a lifecycle");
    assert_eq!(lifecycle.get("state").and_then(Value::as_str), Some("deleting"));
    assert!(
        super::support::remaining_of(&lifecycle).contains(&erasing()),
        "describe lists the volume-erasing stage as remaining while the volume is present: {lifecycle}"
    );

    let redeploy = node.submit_vm_with_volume(ID, SIZE).await;
    assert_refused_while_deleting(&redeploy, "a same-id deploy");
    assert!(
        redeploy.message().contains(ERASING_VOLUME),
        "the refusal lists `erasing_volume` among the remaining stages: {}",
        redeploy.message()
    );

    tick_until_deleted_honestly(&node, ID, "happy path").await;
    assert!(pool(&node).reclaim_calls(ID) >= 1, "the pool was asked to reclaim the volume");
    assert!(
        !pool(&node).vmm_opened_after_reclaim_started(ID),
        "no VMM opened the volume after the reclaim started"
    );

    let ensured_before = pool(&node)
        .events()
        .iter()
        .filter(|event| matches!(event, PoolEvent::Ensured(workload) if workload == ID))
        .count();
    deploy_running_volume_job(&node, ID).await;
    assert_eq!(
        pool(&node).sim().volumes_created(),
        2,
        "the redeploy created a new volume; the erased one was not attached"
    );
    assert_eq!(
        pool(&node)
            .events()
            .iter()
            .filter(|event| matches!(event, PoolEvent::Ensured(workload) if workload == ID))
            .count(),
        ensured_before + 1,
        "the redeploy's launch ensured its volume once"
    );
    assert_eq!(present(&node, ID).await, VolumePresence::Present);
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-VOLUME-NEVER-OTHERS
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a deleted-to-be workload with a volume, a neighbour with an attached
///   volume (Running) and another workload with a detached volume (stopped)
/// When the operator deletes the first with `--volumes` and the pool erases it
/// Then at every tick the neighbours' volumes are present, the pool is asked to
///      reclaim only the deleted workload's volume, and the attached neighbour
///      keeps running.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn erasing_a_volume_never_touches_another_workloads_attached_or_detached_volume() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, OTHER).await;
    deploy_running_volume_job(&node, PARKED).await;
    node.stop_until_terminated(PARKED).await;
    deploy_running_volume_job(&node, ID).await;
    let created_before = pool(&node).sim().volumes_created();

    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(
        &accepted,
        "erasing_a_volume_never_touches_another_workloads_attached_or_detached_volume",
    );
    for _ in 0..MAX_TICKS * 3 {
        node.tick().await;
        for neighbour in [OTHER, PARKED] {
            assert_eq!(
                present(&node, neighbour).await,
                VolumePresence::Present,
                "{neighbour}'s volume must stay present while {ID}'s is erased"
            );
            assert_eq!(pool(&node).reclaim_calls(neighbour), 0, "{neighbour} is never reclaimed");
        }
        if node.lifecycle_state(ID).await.as_deref() == Some("deleted") {
            break;
        }
    }
    assert_eq!(node.lifecycle_state(ID).await.as_deref(), Some("deleted"));
    assert!(
        pool(&node).reclaim_calls(ID) >= 1,
        "the pool was asked to reclaim the deleted workload's volume"
    );
    assert_eq!(pool(&node).sim().volumes_created(), created_before);
    assert_eq!(node.running_count(OTHER).await, 1, "the attached neighbour keeps running");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-RECLAIM-NEEDS-NO-LIVE-ALLOCATION (E3)
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a Running VM workload with a volume whose allocation the worker cannot
///   end yet (stops fail)
/// When the operator deletes it with `--volumes`
/// Then for as long as the allocation is live the pool is never asked to
///      reclaim, and once the worker ends it the volume is erased and the
///      workload reads deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reclaim_is_never_called_while_an_allocation_is_still_live() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, ID).await;
    node.hold_allocation_stops();

    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(&accepted, "reclaim_is_never_called_while_an_allocation_is_still_live");
    for _ in 0..100 {
        node.tick().await;
        assert_eq!(
            pool(&node).reclaim_calls(ID),
            0,
            "reclaim must not be called while the allocation is Running: {:?}",
            node.alloc_rows(ID).await
        );
        assert_eq!(node.lifecycle_state(ID).await.as_deref(), Some("deleting"));
    }
    node.release_allocation_stops();
    tick_until_deleted_honestly(&node, ID, "after the worker ended the allocation").await;
    assert!(pool(&node).reclaim_calls(ID) >= 1, "the volume was erased once nothing was live");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-RECLAIM-NEVER-OVERLAPS-LAUNCH (E3)
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a delete accepted while a launch has passed the volume-claim check and
///   not yet started its VMM (the driver's start is held after the claim was
///   free), and the control plane then crashes
/// When it boots again over the same state
/// Then boot reclamation ends the lost launch before the first tick, no VMM
///      opens the volume once a reclaim has started, the reclaim is only called
///      with nothing live, and the delete completes with the volume erased.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_while_a_launch_passes_the_claim_check_never_lets_a_vmm_overlap_the_reclaim() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_service(&node, ID).await;
    let park = node.machine().park_next_launch();
    crash_the_running_allocation(&node, ID).await;
    node.tick_until("the replacement launch has passed the claim check", || async {
        park.has_entered()
    })
    .await;
    assert!(
        node.alloc_rows(ID).await.iter().any(|row| row.state == AllocState::Pending),
        "harness precondition: the in-flight launch is a Pending row"
    );

    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(
        &accepted,
        "a_crash_while_a_launch_passes_the_claim_check_never_lets_a_vmm_overlap_the_reclaim",
    );
    let rebooted = node.reboot_after_crash_keeping_volumes(&dir).await;
    assert!(
        rebooted.alloc_rows(ID).await.iter().all(|row| row.state != AllocState::Pending),
        "boot reclamation must end the lost launch's Pending row before the first tick"
    );
    tick_until_deleted_honestly(&rebooted, ID, "after the crash").await;

    assert!(
        !pool(&rebooted).vmm_opened_after_reclaim_started(ID),
        "no VMM may open a volume once a reclaim has started: {:?}",
        pool(&rebooted).events()
    );
    assert!(pool(&rebooted).reclaim_calls(ID) >= 1, "the volume was erased");
    rebooted.shutdown().await;
}

/// Outcome anchor: OUT-WD-DELETE-DURING-CLAIM-WAIT
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a Running workload with a volume whose claim another opener holds (it
///   outlives the VMM), the VMM crashed, and the replacement launch waiting for
///   that claim (a Pending row)
/// When the operator deletes it with `--volumes`
/// Then the launch is superseded without ever opening the volume, nothing is
///      left Pending, the erase waits while the claim is held (the workload
///      stays deleting with the volume-erasing stage remaining), and once the
///      claim clears the volume is erased and the workload reads deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_during_a_volume_claim_wait_supersedes_the_launch_and_erases_the_volume() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_service(&node, ID).await;
    // The claim outlives its holder: the dead VMM's undrained claim.
    pool(&node).sim().drain(&wid(ID));
    pool(&node).sim().hold_claim(&wid(ID));
    crash_the_running_allocation(&node, ID).await;
    node.tick_until("the launch is waiting for the volume claim", || async {
        node.alloc_rows(ID).await.iter().any(|row| row.state == AllocState::Pending)
    })
    .await;
    let opened_before = pool(&node)
        .events()
        .iter()
        .filter(|event| matches!(event, PoolEvent::VmmOpened(_)))
        .count();

    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(
        &accepted,
        "a_delete_during_a_volume_claim_wait_supersedes_the_launch_and_erases_the_volume",
    );
    tick_until_steadily_nothing_live(&node, ID, "the launch was superseded").await;
    node.settle(50).await;
    assert_eq!(
        node.lifecycle_state(ID).await.as_deref(),
        Some("deleting"),
        "the erase waits while another opener holds the volume's claim"
    );
    let lifecycle = node.lifecycle(ID).await.expect("describe answers with a lifecycle");
    assert!(
        super::support::remaining_of(&lifecycle).contains(&erasing()),
        "the volume-erasing stage stays remaining while the claim is held: {lifecycle}"
    );

    pool(&node).sim().drain(&wid(ID));
    tick_until_deleted_honestly(&node, ID, "after the claim cleared").await;
    let opened_after = pool(&node)
        .events()
        .iter()
        .filter(|event| matches!(event, PoolEvent::VmmOpened(_)))
        .count();
    assert_eq!(opened_after, opened_before, "the superseded launch never opened the volume");
    assert!(!pool(&node).vmm_opened_after_reclaim_started(ID));
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-VOLUME-HELD-BY-OTHER-OPENER
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a stopped workload with a volume whose claim another opener holds (a
///   dead VMM's undrained claim)
/// When the operator deletes it with `--volumes`
/// Then the pool refuses the reclaim as held, the workload stays deleting at
///      the volume-erasing stage, the reclaim is retried with pacing (more than
///      once over a long span, never at tick cadence), and once the claim
///      clears the volume is erased and the workload reads deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_claim_keeps_the_erase_stage_and_the_reclaim_is_retried_with_pacing() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, ID).await;
    node.stop_until_terminated(ID).await;
    pool(&node).sim().hold_claim(&wid(ID));

    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(
        &accepted,
        "a_held_claim_keeps_the_erase_stage_and_the_reclaim_is_retried_with_pacing",
    );
    let span = 1_200;
    node.settle(span).await;
    let attempts = pool(&node).reclaim_calls(ID);
    assert!(
        attempts >= 2,
        "a held claim is retried: {attempts} reclaim attempts over {span} ticks"
    );
    assert!(
        attempts * 3 < span,
        "retries are paced, not tick cadence: {attempts} reclaim attempts over {span} ticks"
    );
    assert_eq!(node.lifecycle_state(ID).await.as_deref(), Some("deleting"));
    assert!(
        super::support::remaining_of(&node.lifecycle(ID).await.expect("lifecycle"))
            .contains(&erasing()),
        "the volume-erasing stage stays remaining"
    );
    assert_eq!(present(&node, ID).await, VolumePresence::Present, "nothing was erased while held");

    pool(&node).sim().drain(&wid(ID));
    tick_until_deleted_honestly(&node, ID, "after the claim cleared").await;
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-VOLUMES-REQUEST-SURVIVES-RESTART (D11, R5)
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a delete with `--volumes` accepted and `serve` going down before the
///   VM ended
/// When `serve` boots again over the same state
/// Then the recorded deletion revision still says the volume is erased too, and
///      the delete finishes, volume included, without the verb being repeated.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_volumes_request_survives_a_serve_restart_with_the_deletion_revision() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, ID).await;
    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(
        &accepted,
        "the_volumes_request_survives_a_serve_restart_with_the_deletion_revision",
    );
    assert!(deletion_requested_volumes(&node).await, "the accepted request records volumes=true");

    let rebooted = node.reboot_frozen_keeping_volumes(&dir).await;
    assert!(
        deletion_requested_volumes(&rebooted).await,
        "the deletion revision still records volumes=true after the restart"
    );
    tick_until_deleted_honestly(&rebooted, ID, "after the restart").await;
    assert!(pool(&rebooted).reclaim_calls(ID) >= 1, "the volume was erased without a second verb");
    rebooted.shutdown().await;
}

async fn deletion_requested_volumes(node: &Node) -> bool {
    node.revisions(ID)
        .await
        .into_iter()
        .rev()
        .find_map(|(_, revision)| match revision.body {
            WorkloadRevisionBody::DeletionRequested { request, .. } => Some(request.volumes),
            WorkloadRevisionBody::Declared { .. } => None,
        })
        .expect("a DeletionRequested revision is stored")
}

/// Outcome anchor: OUT-WD-NO-ERASE-WITHOUT-REQUEST (R5)
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a workload with a volume whose delete without `--volumes` was refused,
///   stopped, and `serve` restarted
/// When time passes (a resync period and more)
/// Then its volume is never reclaimed and stays present, and its head is
///      Declared.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workload_refused_without_the_flag_keeps_its_volume_across_a_restart() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, ID).await;
    let refused = node.delete(ID, false).await;
    assert!(
        refused.status == 409 && refused.error_code() == Some("volume_requires_flag"),
        "a delete without --volumes must be refused 409 volume_requires_flag (a_workload_refused_without_the_flag_keeps_its_volume_across_a_restart): status {} body {}",
        refused.status,
        refused.raw
    );
    node.stop_until_terminated(ID).await;

    let rebooted = node.reboot_frozen_keeping_volumes(&dir).await;
    rebooted.settle(700).await;
    assert_eq!(pool(&rebooted).reclaim_calls(ID), 0, "no volume is erased without the request");
    assert_eq!(present(&rebooted, ID).await, VolumePresence::Present);
    let head = rebooted.head(ID).await.expect("head");
    assert!(matches!(head.phase, LifecyclePhase::Declared));
    rebooted.shutdown().await;
}

/// Outcome anchor: OUT-WD-NO-ERASE-WITHOUT-REQUEST (R5)
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a volume left in the pool by a workload whose declaration is gone from
///   this data directory (a fresh data directory over the same pool)
/// When the node boots and runs through more than a resync period
/// Then nothing is ever reclaimed and the volume stays.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_data_directory_restart_over_a_volume_with_no_declared_workload_erases_nothing() {
    let first_dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&first_dir).await;
    deploy_running_volume_job(&node, ID).await;
    node.stop_until_terminated(ID).await;
    let next = node.volumes.next_process();
    node.shutdown_frozen().await;

    let second_dir = TempDir::new().expect("tempdir");
    let fresh = Node::boot_with_volumes(&second_dir, next).await;
    fresh.settle(700).await;
    assert!(fresh.head(ID).await.is_none(), "the fresh data directory declares no workload");
    assert_eq!(pool(&fresh).reclaim_calls(ID), 0, "an orphaned volume is never erased on its own");
    assert!(pool(&fresh).has_device_node(ID).await, "the volume is still there");
    assert_eq!(pool(&fresh).sim().volumes_created(), 1);
    fresh.shutdown().await;
}

/// Outcome anchor: OUT-WD-NO-POOL-STAYS-DELETING
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a node with no volume pool, a workload that declares a volume (its
///   launches fail for lack of a pool) and a volume-less workload
/// When the operator deletes both with `--volumes`
/// Then the volume-less workload is deleted, and the other stays deleting at
///      the volume-erasing stage for as long as the node has no pool: it is
///      never reported deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_without_a_volume_pool_never_completes_a_volumes_delete() {
    let dir = TempDir::new().expect("tempdir");
    let node = Node::boot_with_volumes(&dir, VolumeNode::NoPool).await;
    let submitted = node.submit_vm_with_volume(ID, SIZE).await;
    assert!(submitted.ok(), "submit {ID}: {}", submitted.raw);
    node.deploy_running_job(OTHER).await;
    node.settle(20).await;

    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(
        &accepted,
        "a_node_without_a_volume_pool_never_completes_a_volumes_delete",
    );
    let plain = node.delete(OTHER, true).await;
    assert_delete_accepted(&plain, "a_node_without_a_volume_pool_never_completes_a_volumes_delete");
    node.tick_until_deleted(OTHER).await;

    node.settle(900).await;
    assert_eq!(
        node.lifecycle_state(ID).await.as_deref(),
        Some("deleting"),
        "a delete that cannot see its volume is never reported deleted"
    );
    assert!(
        super::support::remaining_of(&node.lifecycle(ID).await.expect("lifecycle"))
            .contains(&erasing()),
        "the volume-erasing stage stays remaining on a node with no pool"
    );
    assert!(nothing_live(&node, ID).await, "the allocations themselves ended");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-VOLUME-KEPT-BY-STOP (guard)
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a Running VM workload with a volume
/// When the operator stops it
/// Then its volume is never reclaimed: the device stays, no second volume is
///      created and the pool is never asked to reclaim.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_a_volume_workload_keeps_its_volume() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, ID).await;
    node.stop_until_terminated(ID).await;
    node.settle(700).await;

    assert!(pool(&node).has_device_node(ID).await, "a stopped workload keeps its volume");
    assert_eq!(pool(&node).sim().volumes_created(), 1, "no second volume was created");
    assert_eq!(pool(&node).reclaim_calls(ID), 0, "a stop never reclaims");
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-VOLUME-KEPT-BY-RESTART (guard)
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a Running VM Service with a volume
/// When the operator restarts it
/// Then the replacement allocation launches against the same volume: no second
///      volume is created and the pool is never asked to reclaim.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restarting_a_volume_workload_launches_against_the_same_volume() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_service(&node, ID).await;
    let first = node.alloc_rows(ID).await.into_iter().next().expect("an allocation").alloc_id;

    let restarted = node.restart(ID).await;
    assert!(restarted.ok(), "restart {ID}: {}", restarted.raw);
    node.tick_until("a replacement allocation is Running", || async {
        node.alloc_rows(ID)
            .await
            .iter()
            .any(|row| row.state == AllocState::Running && row.alloc_id != first)
    })
    .await;

    assert_eq!(pool(&node).sim().volumes_created(), 1, "no second volume was created");
    assert_eq!(pool(&node).reclaim_calls(ID), 0, "a restart never reclaims");
    assert!(pool(&node).has_device_node(ID).await);
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-VOLUME-KEPT-BY-REDEPLOY (guard)
/// CONTRACT_SHAPE: unbounded-preservation.
///
/// Given a Running VM workload with a volume
/// When the operator deploys the identical spec again
/// Then the deploy changes nothing: the same volume stays attached to the one
///      Running allocation and none is created or reclaimed.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plain_redeploy_of_a_declared_volume_workload_keeps_the_same_volume() {
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    deploy_running_volume_job(&node, ID).await;
    let before = node.universe().await;

    let again = node.submit_vm_with_volume(ID, SIZE).await;
    assert!(again.ok(), "an identical redeploy is accepted: {}", again.raw);
    node.settle(30).await;

    assert_same_universe(&before, &node.universe().await, "after an identical redeploy");
    assert_eq!(pool(&node).sim().volumes_created(), 1, "no second volume was created");
    assert_eq!(pool(&node).reclaim_calls(ID), 0);
    assert_eq!(node.running_count(ID).await, 1);
    node.shutdown().await;
}

/// A volume workload whose delete with `--volumes` is accepted and stays at the
/// erase stage because the volume's kernel claim is held: stopped (nothing
/// live), claim held, delete accepted.
async fn held_at_the_erase_stage(node: &Node, test: &str) {
    deploy_running_volume_job(node, ID).await;
    node.stop_until_terminated(ID).await;
    pool(node).sim().hold_claim(&wid(ID));
    let accepted = node.delete(ID, true).await;
    assert_delete_accepted(&accepted, test);
}

/// Outcome anchor: OUT-WD-REMAINING-ERASING-VOLUME
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a stopped VM workload with a volume whose delete with `--volumes` is
///   accepted and sits at the erase stage (the volume's claim is held)
/// When the operator describes it, deploys it again and opens a tunnel to it
/// Then describe reports it deleting with `erasing_volume` as the one stage
///      remaining, and the deploy and the tunnel are each refused 409
///      `workload_deleting` naming `erasing_volume` as the one stage remaining
///      (never `none`), until the claim clears and the workload reads deleted.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_at_the_erase_stage_lists_it_in_describe_and_in_every_refusal() {
    let test = "a_delete_at_the_erase_stage_lists_it_in_describe_and_in_every_refusal";
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    held_at_the_erase_stage(&node, test).await;
    node.settle(20).await;

    let lifecycle = node.lifecycle(ID).await.expect("describe answers with a lifecycle");
    assert_eq!(lifecycle.get("state").and_then(Value::as_str), Some("deleting"));
    assert_eq!(
        super::support::remaining_of(&lifecycle),
        vec![erasing()],
        "describe lists the erase stage, and only it, while the volume is present: {lifecycle}"
    );

    let redeploy = node.submit_vm_with_volume(ID, SIZE).await;
    super::support::assert_workload_deleting(
        &redeploy,
        ID,
        "a same-id deploy",
        Some(&[ERASING_VOLUME]),
    );
    let tunnel = node.tunnel(ID).await;
    super::support::assert_workload_deleting(&tunnel, ID, "a tunnel", Some(&[ERASING_VOLUME]));

    pool(&node).sim().drain(&wid(ID));
    tick_until_deleted_honestly(&node, ID, test).await;
    node.shutdown().await;
}

/// Outcome anchor: OUT-WD-REMAINING-HYDRATE-FAILURE
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a stopped VM workload whose delete with `--volumes` is accepted and
///   sits at the erase stage, and the pool's report then failing
/// When the operator describes it and deploys it again
/// Then both answer 500 `internal`: a report that cannot be read is never
///      rendered as an empty `remaining` (only completion left), and the
///      deploy is not refused as `workload_deleting` with `none`; once the
///      report reads again describe lists `erasing_volume`.
#[overdrive_test(guest = "cgroup-default")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pool_report_that_cannot_be_read_answers_500_never_an_empty_remaining() {
    let test = "a_pool_report_that_cannot_be_read_answers_500_never_an_empty_remaining";
    let dir = TempDir::new().expect("tempdir");
    let node = boot_with_pool(&dir).await;
    held_at_the_erase_stage(&node, test).await;
    node.settle(20).await;

    pool(&node).fail_reports(true);
    let described = node.describe_lifecycle(ID).await;
    assert_eq!(
        described.status, 500,
        "describe cannot know what remains and says so: {}",
        described.raw
    );
    assert_eq!(described.error_code(), Some("internal"), "{}", described.raw);
    let redeploy = node.submit_vm_with_volume(ID, SIZE).await;
    assert_eq!(
        redeploy.status, 500,
        "the refusal cannot name what remains and answers 500: {}",
        redeploy.raw
    );
    assert_eq!(redeploy.error_code(), Some("internal"), "{}", redeploy.raw);

    pool(&node).fail_reports(false);
    let lifecycle = node.lifecycle(ID).await.expect("describe answers once the report reads");
    assert_eq!(super::support::remaining_of(&lifecycle), vec![erasing()], "{lifecycle}");

    pool(&node).sim().drain(&wid(ID));
    tick_until_deleted_honestly(&node, ID, test).await;
    node.shutdown().await;
}
