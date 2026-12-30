//! A host that cannot supply a required confinement control refuses the VM workload and never
//! starts its hypervisor unconfined (S-VM-51, ADR-0082 confinement; `@mandatory:mutation_target`).
//!
//! Driving path (composed system, production boot): the node file -> `run_server` -> `POST
//! /v1/workloads` of a VM workload -> `VmDriver::start` -> `classify_vmm_error`'s
//! `ConfinementUnavailable` arm -> the allocation row. The only replaced ports are the VMM and its
//! beacon (a `SimVmm` armed so `create` fails closed with `ConfinementUnavailable { Landlock }`),
//! the dataplane and the KEK.
//!
//! # Injected at the `Vmm` port, not organic
//!
//! The test envelope runs one kernel, so no Landlock-less host exists in it: a confinement
//! capability is a fixed-kernel property, not something a fixture toggles. The unavailable control
//! is injected at the `Vmm` port. `probe` stays clean, so the node boots and registers the VM
//! driver exactly as in production, and no hypervisor is ever launched.
//!
//! # Why the assertions kill the warn-and-continue mutation
//!
//! A `create` that returned a process instead of the refusal drives the allocation through
//! `Running` (the recorded states reject that). A classification arm collapsed into the
//! unclassified path lands `DriverInternalError` (the reason match rejects that).
//!
//! Fault stimulus: `ConfinementUnavailable(Landlock)` on every `create`. Outcome oracle: the
//! described rows' states over the whole run, and the final row's reason. Evidence tier: layer 3
//! in-process composition, example-only, guest-placed like every VM-fixture test.
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]
#![cfg(feature = "kvm-tests")]

use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::api::AllocStateWire;
use overdrive_core::TransitionReason;
use overdrive_core::traits::driver::ConfinementControl;
use overdrive_sim::SimVmm;
use overdrive_sim::adapters::beacon_io::SimBeaconIo;
use overdrive_testing::overdrive_test;
use overdrive_testing::vm_fixture::VmFixture;
use serial_test::serial;

use super::node::{boot, deploy_job, vm_job};

/// S-VM-51 — a host that cannot supply the Landlock control makes the allocation
/// `Failed / VmConfinementUnavailable` naming that control, and the hypervisor is never started
/// unconfined.
///
/// ```gherkin
/// Given Ana has deployed a VM workload on a host that cannot supply the required confinement
/// When the platform attempts to start the allocation
/// Then the allocation is Failed with TransitionReason::VmConfinementUnavailable naming Landlock
/// And the hypervisor is NEVER started unconfined
/// ```
/// CONTRACT_SHAPE: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn host_that_cannot_confine_refuses_the_workload_and_never_starts_unconfined() {
    let fixture = VmFixture::provision(&overdrive_testing::vm_fixture::default_staging_root())
        .expect("provision the shared VM fixture");
    let tmp = tempfile::Builder::new()
        .prefix("vm-confine-unavail-")
        .tempdir_in(overdrive_testing::vm_fixture::default_staging_root())
        .expect("tempdir on the reflink-capable staging root");
    let node_file = tmp.path().join("node.toml");
    std::fs::write(&node_file, "[node]\nregion = \"eu-west-1\"\n").expect("node file");

    // The Vmm port, bound to a SimVmm that fails create CLOSED because the host cannot supply the
    // Landlock control. A simulated VMM travels with the simulated beacon coupled to it.
    let vmm = SimVmm::new(Arc::new(overdrive_sim::adapters::clock::SimClock::new()));
    vmm.inject_persistent_confinement_unavailable(
        ConfinementControl::Landlock,
        "sim-injected: cloud-hypervisor below the --landlock version floor",
    );
    let beacon = Arc::new(SimBeaconIo::new(vmm.clone()));
    let node = boot(tmp.path(), &node_file, Arc::new(vmm), beacon).await;

    let id = "vm-confine-unavail";
    deploy_job(&node, id, vm_job(id, false, &fixture), "the workload the host will refuse").await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut observed: Vec<AllocStateWire> = Vec::new();
    let row = loop {
        let snapshot = node.describe(id).await;
        if let Some(row) = snapshot.rows.first() {
            if observed.last() != Some(&row.state) {
                observed.push(row.state);
            }
            if row.state == AllocStateWire::Failed {
                break row.clone();
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "workload {id} did not reach Failed within 30s; observed: {observed:?}",
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    };

    // The hypervisor was NEVER started unconfined: fail-closed, not warn-and-continue.
    assert!(
        !observed.contains(&AllocStateWire::Running),
        "a host that cannot confine must NEVER start the hypervisor (fail-closed, not \
         warn-and-continue); the allocation passed through Running: {observed:?}",
    );

    // Failed, not degraded.
    assert_eq!(
        row.state,
        AllocStateWire::Failed,
        "an unconfinable host must Fail the allocation, never start it degraded; observed \
         {observed:?}, reason={:?}",
        row.reason,
    );

    // The cause NAMES the unavailable control, not the unclassified fallback.
    let reason = row.reason.clone().expect("a failed VM allocation must carry a structured reason");
    assert!(
        matches!(
            reason,
            TransitionReason::VmConfinementUnavailable {
                control: ConfinementControl::Landlock,
                ..
            }
        ),
        "the refusal must be VmConfinementUnavailable naming the unavailable control (Landlock), \
         never a generic/unclassified cause: {reason:?}",
    );
    assert!(
        !matches!(reason, TransitionReason::DriverInternalError { .. }),
        "an unavailable confinement control must be named, never demoted to the unclassified \
         driver-internal cause: {reason:?}",
    );

    // The complement terminal is never reached.
    assert_ne!(
        row.state,
        AllocStateWire::Terminated,
        "an unconfinable host must never reach a Terminated/completed terminal",
    );

    node.shutdown().await.expect("clean shutdown");
}
