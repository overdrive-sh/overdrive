//! The real VMM's end carries its facts (feature `guest-network-activation-bound`, ADR-0380
//! amendment 2026-12-19, obligations T-14 and T-14b of
//! `docs/feature/guest-network-activation-bound/distill/test-scenarios.md`): the end read over a
//! real hypervisor resolves with the facts the driver's watcher classified while the exit gate is
//! closed, and the exit event follows only when the gate is released.
//!
//! The fixture (`start_real_vm`) is shared with the parent module.
//!
//! Evidence tier: layer 3, example-only, guest-placed (never `native_launcher`).

use super::*;
use overdrive_core::traits::driver::{EndObservation, ExitKind};

/// A real hypervisor killed with SIGKILL while the exit-event gate is closed resolves the end read
/// with the facts the driver's own watcher classified: `Crashed { exit_code: None, signal:
/// Some(SIGKILL) }` (no guest report exists before EXEC, so the signal is the hypervisor's own),
/// no out-of-memory observation, with no `ExitEvent` emitted and `status()` unchanged. The exit
/// event for the allocation follows once the gate is released.
/// CONTRACT_SHAPE: pure-function.
#[overdrive_testing::overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial_test::serial(cgroup)]
async fn the_end_of_a_real_vmm_carries_the_kill_that_ended_it_while_the_exit_gate_is_still_closed()
{
    const SIGKILL: i32 = 9;
    let fixture = VmFixture::provision(&default_staging_root()).expect("fixture");
    let vm = start_real_vm(&fixture, "end-observed-facts").await;
    let mut exits = vm.driver.take_exit_receiver().expect("the exit receiver is taken once");
    let status_before = vm.driver.status(&vm.handle).await.expect("status");

    let reader = {
        let driver = vm.driver.clone();
        let handle = vm.handle.clone();
        tokio::spawn(async move { driver.await_end_observed(&handle).await })
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!reader.is_finished(), "the VMM is up: its end is unresolved");

    let pid = vm.handle.pid.expect("the handle names the VMM");
    let killed = std::process::Command::new("kill")
        .arg("-KILL")
        .arg(pid.to_string())
        .status()
        .expect("kill");
    assert!(killed.success(), "kill -KILL {pid} must succeed");
    let end = tokio::time::timeout(Duration::from_secs(30), reader)
        .await
        .expect("the end read resolves while the exit gate is closed")
        .expect("the read joins");
    assert!(
        matches!(
            &end,
            EndObservation::Exited(facts)
                if facts.kind == ExitKind::Crashed { exit_code: None, signal: Some(SIGKILL) }
                    && facts.oom.is_none()
        ),
        "the end read carries the kill that ended the VMM: {end:?}"
    );
    assert!(
        matches!(exits.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty)),
        "no ExitEvent is emitted before the gate is released"
    );
    assert_eq!(
        vm.driver.status(&vm.handle).await.expect("status"),
        status_before,
        "the end read does not change status()"
    );

    vm.driver.release_for_exit_emission(&vm.handle).await;
    let event = tokio::time::timeout(Duration::from_secs(30), exits.recv())
        .await
        .expect("the exit event follows the gate's release")
        .expect("an exit event");
    assert_eq!(event.alloc, vm.handle.alloc);
}
