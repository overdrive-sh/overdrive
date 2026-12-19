//! The VMM's end carries its observed exit facts (feature `guest-network-activation-bound`,
//! ADR-0380 amendment 2026-12-19; obligations T-17, T-18 and T-19 (b), (d), (e) of
//! `docs/feature/guest-network-activation-bound/distill/test-scenarios.md`).
//!
//! PENDING: every body here names `EndObservation`, `ObservedExit` or
//! `VmGuestExitedBeforeCommand`, which the design pins and no production code defines yet, so the
//! module cannot compile and cannot carry a `should_panic` body. It is gated out as a whole. The
//! bodies below are complete against the pinned shapes but have never been compiled: the first
//! compile is the activating step's. The step that lands `Driver::await_end_observed ->
//! EndObservation` (C-2), `GuestActivationFailure::VmmExited { alloc, end }` and
//! `VmGuestExitedBeforeCommand` (C-6) removes the one gate line below; each test then runs as
//! pending and is proven RED for the semantic reason named on it before any behaviour change.
//!
//! Test support that step adds with the `Driver` return-type change (the double's scripting is
//! DISTILL's to shape; this is its shape, three edits in `RecordingVmDriver`): a field
//! `ends: Mutex<BTreeMap<AllocationId, EndObservation>>`; a method
//! `fn script_end(&self, alloc: &AllocationId, end: EndObservation)` that inserts into it; and
//! `await_end_observed` returning `self.ends.lock().get(&handle.alloc).cloned()
//! .unwrap_or(EndObservation::NotObserved)` where it now returns `()`. An unscripted end resolves
//! `NotObserved` (C-2: "a double has no scripted exit facts").
//!
//! Driven as `exit_facts` is: the production shim, owner, pool and convergence tick, faults at
//! the driver port only. The facts the double resolves are the ones the production `VmDriver`
//! watcher publishes: `Crashed { exit_code: None, signal }` and `oom` for the production shapes;
//! `Crashed { exit_code: Some(n) }` and `CleanExit` only for a hostile guest that sent `EXIT`
//! before EXEC (C-2 trust origin).
// conformance-lint: pending-owner-api EndObservation and ObservedExit (overdrive_core::traits::driver), VmGuestExitedBeforeCommand (transition_reason) and RecordingVmDriver::script_end, added by the DELIVER step that changes Driver::await_end_observed to return EndObservation
#![cfg(any())]

use overdrive_core::aggregate::probe_descriptor::{ProbeDescriptor, ProbeMechanic};
use overdrive_core::observation::{ProbeIdx, ProbeRole};
use overdrive_core::traits::driver::{EndObservation, ExitKind, ObservedExit, OomFacts};
use overdrive_core::transition_reason::{ServiceFailureReason, TerminalCondition};
use overdrive_reconcilers::workload_lifecycle::RESTART_BACKOFF_CEILING;

use super::exit_facts::{declare_job, failed_occurrences, vmm_ends_and_the_launch_fails};
use super::*;
use overdrive_testing::placement;

placement!(host_pure);

const LIMIT_BYTES: u64 = 134_217_728;

fn crashed(exit_code: Option<i32>, signal: Option<i32>, oom: Option<OomFacts>) -> EndObservation {
    EndObservation::Exited(ObservedExit { kind: ExitKind::Crashed { exit_code, signal }, oom })
}

fn clean_exit() -> EndObservation {
    EndObservation::Exited(ObservedExit { kind: ExitKind::CleanExit, oom: None })
}

fn oom_killed(count: u64) -> EndObservation {
    crashed(None, Some(9), Some(OomFacts { limit_bytes: LIMIT_BYTES, oom_kill_count: count }))
}

/// The row a launch ends with when its VMM ends during activation with `end`; asserts what every
/// end shares (Failed, one transition, no EXEC, VM stopped, detail names the activation).
async fn row_after_the_vmm_ends_with(name: &str, end: EndObservation) -> AllocStatusRow {
    let fx = ShimFixture::build().await;
    let mut events = fx.state.lifecycle_events.subscribe();
    let alloc = alloc_id(name);
    fx.driver.script_end(&alloc, end);
    let mut dispatched = dispatch_start(&fx, name);
    until_parked(&fx, &mut dispatched, name).await;
    fx.driver.raise_vmm_end(&alloc);
    let ended = expect_ended(
        &mut dispatched,
        "the activation attempt was still running after the VMM ended",
    )
    .await;
    assert!(ended.is_ok(), "the fail-closed path completes: {ended:?}");
    let row = row_of(&fx, &alloc).await.unwrap_or_else(|| panic!("{name} has no row"));
    assert_eq!(row.state, AllocState::Failed, "a VMM end is a Failed row, never Stopped: {row:?}");
    assert!(
        row.detail.as_deref().is_some_and(|detail| detail.contains("because its VMM ended")),
        "the row's detail names the activation: {:?}",
        row.detail
    );
    assert_eq!(failed_occurrences(&mut events, &alloc), 1, "exactly one row records the end");
    assert!(fx.driver.exec_released().is_empty(), "EXEC is never released after a VMM end");
    assert!(fx.driver.stopped.lock().contains(&alloc), "the VM is stopped");
    row
}

/// T-17, production shapes: the VMM ended and the guest gave no exit report, with and without the
/// hypervisor's own signal. The signal is converted as the exit observer converts it (`u8`,
/// saturating to `u8::MAX`).
/// Semantic RED: the row records `WorkloadNetnsProvisionFailed`, which says the network failed.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "the VMM's end records what the guest reported")]
async fn a_vmm_end_with_no_guest_report_records_the_hypervisors_signal() {
    for (name, signal, expected) in [
        ("act-end-nosig", None, None),
        ("act-end-sig9", Some(9), Some(9)),
        ("act-end-sig300", Some(300), Some(u8::MAX)),
    ] {
        let row = row_after_the_vmm_ends_with(name, crashed(None, signal, None)).await;
        assert!(
            matches!(
                &row.reason,
                Some(TransitionReason::VmGuestExitUnreported { vmm_exit_code: None, vmm_signal })
                    if *vmm_signal == expected
            ),
            "the VMM's end records what the guest reported ({name}): {:?}",
            row.reason
        );
    }
}

/// T-17, hostile guest (reachable only from a guest that sent `EXIT n` before EXEC): the guest did
/// report an exit and no workload ran. Its own chosen status, 0 included, is `guest_exit_code`; a
/// clean exit is a `Failed` row.
/// Semantic RED: the row records `WorkloadNetnsProvisionFailed`.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "a guest's own early exit report is recorded as given")]
async fn a_guest_that_reports_an_exit_before_its_command_is_recorded_as_given() {
    for (name, end, guest_exit_code) in
        [("act-end-exit42", crashed(Some(42), None, None), 42), ("act-end-exit0", clean_exit(), 0)]
    {
        let row = row_after_the_vmm_ends_with(name, end).await;
        assert!(
            matches!(
                &row.reason,
                Some(TransitionReason::VmGuestExitedBeforeCommand { guest_exit_code: code })
                    if *code == guest_exit_code
            ),
            "a guest's own early exit report is recorded as given ({name}): {:?}",
            row.reason
        );
        assert!(row.reason.as_ref().is_some_and(TransitionReason::is_failure));
    }
}

/// T-17, an end the driver cannot describe (double-driven, not production-reachable through the
/// activation wait): no guest report, both facts absent.
/// Semantic RED: the row records `WorkloadNetnsProvisionFailed`.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "an end the driver cannot describe records no facts")]
async fn an_end_the_driver_cannot_describe_records_no_exit_facts() {
    let row = row_after_the_vmm_ends_with("act-end-unobserved", EndObservation::NotObserved).await;
    assert!(
        matches!(
            &row.reason,
            Some(TransitionReason::VmGuestExitUnreported { vmm_exit_code: None, vmm_signal: None })
        ),
        "an end the driver cannot describe records no facts: {:?}",
        row.reason
    );
}

/// T-18: an out-of-memory kill during activation records the host's observation; a zero count and
/// an unobserved read (`oom = None`, the production shape of "no OOM observed") do not.
/// Semantic RED: the row records `WorkloadNetnsProvisionFailed`.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "an out-of-memory kill during activation records the host's observation")]
async fn an_out_of_memory_kill_during_activation_records_the_hosts_observation() {
    let row = row_after_the_vmm_ends_with("act-end-oom", oom_killed(2)).await;
    assert!(
        matches!(
            &row.reason,
            Some(TransitionReason::VmOutOfMemory { limit_bytes: LIMIT_BYTES, oom_kill_count: 2 })
        ),
        "an out-of-memory kill during activation records the host's observation: {:?}",
        row.reason
    );
    for (name, end) in
        [("act-end-oom-none", crashed(None, Some(9), None)), ("act-end-oom-zero", oom_killed(0))]
    {
        let control = row_after_the_vmm_ends_with(name, end).await;
        assert!(
            matches!(
                &control.reason,
                Some(TransitionReason::VmGuestExitUnreported {
                    vmm_exit_code: None,
                    vmm_signal: Some(9)
                })
            ),
            "no observed out-of-memory kill is no out-of-memory reason ({name}): {:?}",
            control.reason
        );
    }
}

/// Every launch of workload `id` (already declared) has its VMM end with `end` during
/// activation, through the production convergence tick, for at most `launches` launches; returns
/// the last launch's allocation and the count of launches.
async fn drive_every_launch_to_a_vmm_end(
    fx: &ShimFixture,
    id: &str,
    end: &EndObservation,
    launches: u32,
) -> (AllocationId, usize) {
    let mut known: Vec<AllocationId> = Vec::new();
    for attempt in 1..=launches {
        fx.clock.tick(PAST_BACKOFF);
        let mut tick = tick_of(fx, id, u64::from(attempt));
        let Some(alloc) = until_launch_waits(fx, &mut tick, &known).await else { break };
        fx.driver.script_end(&alloc, end.clone());
        vmm_ends_and_the_launch_fails(fx, &mut tick, &alloc).await;
        known.push(alloc);
    }
    (known.last().expect("at least one launch").clone(), known.len())
}

async fn declare_service_with_a_startup_probe(fx: &ShimFixture, id: &str) {
    let mut spec = service_spec(id);
    spec.startup_probes = vec![ProbeDescriptor {
        idx: ProbeIdx::new(0),
        role: ProbeRole::Startup,
        mechanic: ProbeMechanic::Tcp { host: "127.0.0.1".to_owned(), port: LISTEN_PORT },
        timeout_seconds: 5,
        interval_seconds: 1,
        max_attempts: 3,
        failure_threshold: None,
        success_threshold: None,
    }];
    let request = SubmitWorkloadRequest { spec: SubmitSpecInput::Service(spec) };
    submit_workload(State(fx.state.clone()), HeaderMap::new(), Json(request))
        .await
        .expect("submit_workload accepts the Service");
}

/// The tick after the launch budget: the reconciler either finalises or launches again; returns
/// the last launch's terminal.
async fn terminal_after_the_budget(
    fx: &ShimFixture,
    id: &str,
    last: &AllocationId,
    launches: u32,
) -> Option<TerminalCondition> {
    fx.clock.tick(PAST_BACKOFF);
    let mut finalising = tick_of(fx, id, u64::from(launches) + 1);
    match poll_for(&mut finalising, SETTLE_TURNS).await {
        Polled::Ended(result) => {
            assert!(result.is_ok(), "the finalising tick succeeds: {result:?}");
        }
        Polled::Running => panic!("the workload was launched past its restart ceiling"),
    }
    row_of(fx, last).await.expect("the last launch's row").terminal
}

/// T-19 (b): a Service with a Startup probe whose VM is out-of-memory killed during every
/// activation is restarted to the ceiling and finalises `ServiceFailed { EarlyExit { None } }`:
/// the final attempt was killed before any startup probe passed, the reading `VmOutOfMemory`
/// already has after activation.
/// Semantic RED: the terminal is `BackoffExhausted`.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(
    expected = "an out-of-memory-killed Service with a startup probe finalises EarlyExit"
)]
async fn a_service_with_a_startup_probe_whose_vm_is_out_of_memory_killed_finalises_early_exit() {
    let fx = ShimFixture::build_registering(true).await;
    let id = "act-facts-svc-oom";
    declare_service_with_a_startup_probe(&fx, id).await;
    let launches = RESTART_BACKOFF_CEILING + 1;
    let (last, launched) = drive_every_launch_to_a_vmm_end(&fx, id, &oom_killed(1), launches).await;
    assert_eq!(launched, usize::try_from(launches).expect("fits"), "successors up to the ceiling");
    let terminal = terminal_after_the_budget(&fx, id, &last, launches).await;
    assert!(
        matches!(
            terminal,
            Some(TerminalCondition::ServiceFailed {
                reason: ServiceFailureReason::EarlyExit { exit_code: None }
            })
        ),
        "an out-of-memory-killed Service with a startup probe finalises EarlyExit: {terminal:?}"
    );
}

/// T-19 (d), Service half: a hostile guest's early `EXIT n` on a Service with a Startup probe
/// restarts to the ceiling and finalises `BackoffExhausted`, not `EarlyExit`: no workload exited.
/// Semantic RED: the last launch's reason is `WorkloadNetnsProvisionFailed` (the terminal alone
/// is `BackoffExhausted` today too, so the recorded reason is the pin).
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "a hostile guest's early exit is recorded as the guest's own report")]
async fn a_service_with_a_startup_probe_whose_guest_reports_an_early_exit_finalises_backoff_exhausted()
 {
    let fx = ShimFixture::build_registering(true).await;
    let id = "act-facts-svc-hostile";
    declare_service_with_a_startup_probe(&fx, id).await;
    let launches = RESTART_BACKOFF_CEILING + 1;
    let (last, _) =
        drive_every_launch_to_a_vmm_end(&fx, id, &crashed(Some(42), None, None), launches).await;
    let terminal = terminal_after_the_budget(&fx, id, &last, launches).await;
    let row = row_of(&fx, &last).await.expect("the last launch's row");
    assert!(
        matches!(
            row.reason,
            Some(TransitionReason::VmGuestExitedBeforeCommand { guest_exit_code: 42 })
        ),
        "a hostile guest's early exit is recorded as the guest's own report: {:?}",
        row.reason
    );
    assert!(
        matches!(
            terminal,
            Some(TerminalCondition::BackoffExhausted { attempts })
                if attempts == RESTART_BACKOFF_CEILING
        ),
        "no workload exited, so the budget ends BackoffExhausted, not EarlyExit: {terminal:?}"
    );
}

/// T-19 (d), Job half, and T-19 (e) during activation: a Job whose guest reports an early `EXIT n`
/// (or `EXIT 0`), or whose VM is out-of-memory killed during activation, is never restarted and
/// finalises `Failed { exit_code: None }`: not the guest's claim, not `Some(0)`.
/// Semantic RED: the terminal is `Failed { exit_code: Some(0) }`.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(
    expected = "a Job whose VMM ended during activation finalises Failed with no exit code"
)]
async fn a_job_whose_guest_reports_an_early_exit_or_is_killed_for_memory_finalises_with_no_exit_code()
 {
    for (id, end) in [
        ("act-facts-job-exit42", crashed(Some(42), None, None)),
        ("act-facts-job-exit0", clean_exit()),
        ("act-facts-job-oom", oom_killed(1)),
    ] {
        let fx = ShimFixture::build_registering(true).await;
        declare_job(&fx, id).await;
        let (alloc, launched) = drive_every_launch_to_a_vmm_end(&fx, id, &end, 1).await;
        assert_eq!(launched, 1, "setup: the Job launched once");
        let terminal = terminal_after_the_budget(&fx, id, &alloc, 1).await;
        assert_eq!(fx.driver.started().len(), 1, "a Job is never restarted ({id})");
        assert!(
            matches!(terminal, Some(TerminalCondition::Failed { exit_code: None })),
            "a Job whose VMM ended during activation finalises Failed with no exit code ({id}): \
             {terminal:?}"
        );
    }
}
