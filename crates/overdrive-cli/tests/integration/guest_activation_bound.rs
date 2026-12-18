//! A hung guest's activation attempt ends in bounded time, and a stop or a node shutdown
//! supersedes it (feature `guest-network-activation-bound`, ADR-0380; boundary scenario "a stop
//! during a hung guest" and the restored clean-shutdown assertion of
//! `nested_virtualization_restart`).
//!
//! Driving path (composed system, production boot): `serve --node-config` -> `overdrive deploy`
//! of a plain VM workload -> the allocation reaches Running (the VMM booted and the guest reported
//! READY) and its activation then waits, because a simulated guest never opens the guest-network
//! control session (the reachable "hung guest, VMM up" state) -> the operator's `workload stop`, or
//! the node's shutdown. The only replaced ports are the VMM (a `SimVmm` whose guest dials READY, a
//! decorator at the `Vmm` port as `nested_virtualization_restart` uses), the dataplane and the KEK.
//! The workload arrives through `deploy`; nothing is seeded.
//!
//! Fault stimulus: a guest that never opens its control session; the operator's stop; the node's
//! shutdown. Outcome oracle: the allocation's described state (Terminated after the stop, within
//! a bound far shorter than the activation deadline) and the completion of `ServeHandle::shutdown`
//! within its bound. Evidence tier: layer 3 in-process composition, example-only, guest-placed
//! like every VM-fixture test. Contract shape: bounded-change.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]
#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]

use std::time::Duration;

use overdrive_cli::commands::deploy::{StopArgs, stop};
use overdrive_cli::commands::workload::{DescribeArgs, describe};
use overdrive_control_plane::api::AllocStateWire;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::VmFixture;
use serial_test::serial;

use super::nested_virtualization_restart::{boot, deploy_job, recording_vmm, vm_job};

/// The activation deadline the design pins (`VM_BOOT_DEADLINE`, ADR-0380 C-4). A stop that takes
/// effect within a fraction of it took effect at the supersession, not at the deadline.
const ACTIVATION_DEADLINE: Duration = Duration::from_secs(30);

/// How long after the activation began waiting a supersession must have taken effect. The
/// activation began waiting no later than `HungGuestNode::waiting_since`, so the deadline path
/// cannot complete before `waiting_since + ACTIVATION_DEADLINE`; meeting this window, which is half
/// of that, is only possible through the supersession.
const SUPERSEDED_WITHIN: Duration = Duration::from_secs(ACTIVATION_DEADLINE.as_secs() / 2);

/// A node whose one plain VM workload is Running with its activation waiting on a guest that never
/// opens its control session.
struct HungGuestNode {
    serve: overdrive_cli::commands::serve::ServeHandle,
    tmp: tempfile::TempDir,
    /// When the allocation was first observed Running with its VMM created. The activation began
    /// waiting at or before this instant, so its deadline expires no earlier than
    /// `waiting_since + ACTIVATION_DEADLINE`.
    waiting_since: tokio::time::Instant,
}

impl HungGuestNode {
    fn config_path(&self) -> std::path::PathBuf {
        self.tmp.path().join("conf").join(".overdrive").join("config")
    }

    async fn state_of(&self, id: &str) -> Vec<AllocStateWire> {
        describe(DescribeArgs { id: id.to_owned(), config_path: self.config_path() })
            .await
            .expect("describe")
            .snapshot
            .rows
            .iter()
            .map(|row| row.state)
            .collect()
    }
}

async fn node_with_a_waiting_activation(id: &str, fixture: &VmFixture) -> HungGuestNode {
    let tmp = tempfile::Builder::new()
        .prefix("act-bound-")
        .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
        .expect("tempdir on the staging root");
    for dir in ["data", "conf"] {
        std::fs::create_dir_all(tmp.path().join(dir)).expect("dir");
    }
    let node_file = tmp.path().join("node.toml");
    std::fs::write(&node_file, "[node]\nregion = \"eu-west-1\"\n").expect("node file");
    let (vmm, beacon, created) = recording_vmm(true);
    let serve = boot(tmp.path(), &node_file, vmm, beacon).await;
    deploy_job(tmp.path(), id, &vm_job(id, false, fixture), "a plain workload must be admitted")
        .await;
    let mut node = HungGuestNode { serve, tmp, waiting_since: tokio::time::Instant::now() };
    let reached = tokio::time::Instant::now() + Duration::from_secs(60);
    while !(created.lock().expect("created").iter().len() > 0
        && node.state_of(id).await.contains(&AllocStateWire::Running))
    {
        assert!(
            tokio::time::Instant::now() < reached,
            "setup: {id} never reached Running with its VMM created"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    node.waiting_since = tokio::time::Instant::now();
    node
}

/// The restored clean-shutdown assertion of `nested_virtualization_restart`: a node whose guest
/// never opens its control session shuts down cleanly, because the node's shutdown supersedes the
/// waiting activation: it completes within half the activation deadline of the activation's start,
/// which the deadline path cannot meet.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn a_node_shutdown_during_a_hung_guest_activation_completes_cleanly() {
    let fixture = VmFixture::provision(&overdrive_testing::vm_fixture::default_staging_root())
        .expect("fixture");
    let node = node_with_a_waiting_activation("hung-shutdown", &fixture).await;
    let ended =
        tokio::time::timeout_at(node.waiting_since + SUPERSEDED_WITHIN, node.serve.shutdown())
            .await;
    let shutdown = ended.unwrap_or_else(|_| {
        panic!(
            "the node's shutdown did not supersede the waiting activation within \
             {SUPERSEDED_WITHIN:?} of its start"
        )
    });
    shutdown.expect("clean shutdown");
}

/// A stop issued while a hung guest's activation waits takes effect at the supersession, not at
/// the deadline: the allocation is Terminated well before the activation deadline would have
/// passed.
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn a_stop_during_a_hung_guest_activation_takes_effect_before_the_deadline() {
    let fixture = VmFixture::provision(&overdrive_testing::vm_fixture::default_staging_root())
        .expect("fixture");
    let id = "hung-stop";
    let node = node_with_a_waiting_activation(id, &fixture).await;
    stop(StopArgs { id: id.to_owned(), config_path: node.config_path() })
        .await
        .expect("the operator's stop is recorded");

    let bound = node.waiting_since + SUPERSEDED_WITHIN;
    loop {
        let states = node.state_of(id).await;
        if !states.is_empty() && states.iter().all(|state| *state == AllocStateWire::Terminated) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < bound,
            "the stop did not take effect before the activation deadline: {states:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = node.serve.shutdown().await;
}
