//! The real VMM's end carries its facts (feature `guest-network-activation-bound`, ADR-0380
//! amendment 2026-12-19, obligation T-14b of
//! `docs/feature/guest-network-activation-bound/distill/test-scenarios.md`): the T-14 test with the
//! value the end read resolved with asserted.
//!
//! PENDING: `Driver::await_end_observed` resolves `NotObserved` for a real VMM until the watcher
//! publishes facts (C-2), so the test is marked `should_panic` with the assertion that fails today
//! and the activating step removes that line. The fixture (`start_real_vm`) is shared with the T-14
//! test in the parent module. When activated, this test supersedes T-14 (its assertions are a
//! strict superset), which the activating step deletes.
//!
//! Evidence tier: layer 3, example-only, guest-placed (never `native_launcher`).

use super::*;
use overdrive_core::traits::driver::{EndObservation, ExitKind};

/// A real hypervisor killed with SIGKILL while the exit-event gate is closed resolves the end read
/// with the facts the driver's own watcher classified: `Crashed { exit_code: None, signal:
/// Some(SIGKILL) }` (no guest report exists before EXEC, so the signal is the hypervisor's own),
/// no out-of-memory observation, with no `ExitEvent` emitted and `status()` unchanged.
/// Semantic RED: the read resolves `NotObserved`, which fails the facts match.
/// CONTRACT_SHAPE: pure-function.
#[overdrive_testing::overdrive_test(guest = "cgroup-default", profile = "nested-launch")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial_test::serial(cgroup)]
#[should_panic(expected = "the end read carries the kill that ended the VMM")]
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
}
