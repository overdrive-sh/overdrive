//! A VMM that ends while the activation waits records what ended it (feature
//! `guest-network-activation-bound`, ADR-0380 amendment 2026-12-19: C-2, C-6, D4, D4.5, D4.6;
//! obligations T-17 and T-19 of
//! `docs/feature/guest-network-activation-bound/distill/test-scenarios.md`).
//!
//! The half of the obligations that needs no new type: the reason the failed launch records when
//! the VMM ended with no scripted exit facts (the `NotObserved` row of C-6), and the lifecycle
//! consumers of that row per workload kind, driven through the production convergence tick and
//! the production shim. The half that names `EndObservation`, `ObservedExit` or
//! `VmGuestExitedBeforeCommand` is in `exit_facts_pending_api`.
//!
//! Driven through the production operator handlers, the production `workload-lifecycle`
//! reconciler through the production convergence tick, the production action shim, owner and
//! pool. Faults enter at driven ports only: the VMM's end at the driver port, time at the
//! injected `SimClock`.
//!
//! # Universe (port-exposed)
//!
//! The allocation's status row (state, reason, detail, terminal); the lifecycle bus's Failed
//! occurrences; the recording driver's started, stopped and EXEC-release records; the clock's
//! reading.

use overdrive_core::aggregate::{DriverInput, JobSpecInput, ResourcesInput, VmInput};
use overdrive_core::transition_reason::TerminalCondition;
use overdrive_reconcilers::workload_lifecycle::RESTART_BACKOFF_CEILING;

use super::*;
use overdrive_testing::placement;

placement!(host_pure);

fn vm_input() -> VmInput {
    VmInput {
        volume: None,
        command: "/sbin/init".to_owned(),
        args: vec![],
        kernel: "/kernel".to_owned(),
        rootfs: "/rootfs".to_owned(),
        nested_virtualization: false,
    }
}

pub(super) fn job_spec(id: &str) -> JobSpecInput {
    JobSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(134_217_728),
        },
        driver: DriverInput::Vm(vm_input()),
    }
}

/// The operator declares a Job through the real handler.
pub(super) async fn declare_job(fx: &ShimFixture, id: &str) {
    let request = SubmitWorkloadRequest { spec: SubmitSpecInput::Job(job_spec(id)) };
    submit_workload(State(fx.state.clone()), HeaderMap::new(), Json(request))
        .await
        .expect("submit_workload accepts the Job");
}

/// Polls the launch's tick until it ends; the launch of `alloc` has its VMM end first.
pub(super) async fn vmm_ends_and_the_launch_fails(
    fx: &ShimFixture,
    tick: &mut Boxed<'_, Result<(), ConvergenceError>>,
    alloc: &AllocationId,
) {
    fx.driver.raise_vmm_end(alloc);
    let ended = match poll_for(tick, SETTLE_TURNS).await {
        Polled::Ended(result) => result,
        Polled::Running => panic!("the launch of {alloc} was still waiting after its VMM ended"),
    };
    assert!(ended.is_ok(), "the fail-closed path completes: {ended:?}");
}

/// Failed occurrences of `alloc` the lifecycle bus delivered.
pub(super) fn failed_occurrences(
    events: &mut tokio::sync::broadcast::Receiver<LifecycleEvent>,
    alloc: &AllocationId,
) -> usize {
    let mut failed = 0;
    while let Ok(event) = events.try_recv() {
        if &event.alloc_id == alloc && event.to == AllocStateWire::Failed {
            failed += 1;
        }
    }
    failed
}

/// A VMM that ends while the activation waits and has no exit facts the driver can describe
/// (the driver double scripts none) records `VmGuestExitUnreported` with both facts absent: the
/// hypervisor ended and the guest gave no exit report. The row's detail names the activation;
/// exactly one row transition records the end; the command is never released.
///
/// Pending (D4.5): today the row is `WorkloadNetnsProvisionFailed`, which says the network
/// failed. Supersedes `bound::a_vmm_that_ends_while_the_activation_waits_fails_the_launch_at_once`,
/// whose reason assertion the delivering step replaces.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "the end of the VMM during activation records VmGuestExitUnreported")]
async fn a_vmm_that_ends_while_the_activation_waits_records_that_the_guest_gave_no_exit_report() {
    let fx = ShimFixture::build().await;
    let mut events = fx.state.lifecycle_events.subscribe();
    let name = "act-facts-no-report";
    let alloc = alloc_id(name);
    let mut dispatched = dispatch_start(&fx, name);
    until_parked(&fx, &mut dispatched, name).await;
    let before = fx.clock.now();

    fx.driver.raise_vmm_end(&alloc);
    let ended = expect_ended(
        &mut dispatched,
        "the activation attempt was still running after the VMM ended",
    )
    .await;
    assert!(ended.is_ok(), "the fail-closed path completes: {ended:?}");
    assert_eq!(fx.clock.now(), before, "the end was observed, not timed out");

    let row = row_of(&fx, &alloc).await.unwrap_or_else(|| panic!("{name} has no row"));
    assert_eq!(row.state, AllocState::Failed, "{name} ends Failed: {row:?}");
    assert!(
        matches!(
            &row.reason,
            Some(TransitionReason::VmGuestExitUnreported { vmm_exit_code: None, vmm_signal: None })
        ),
        "the end of the VMM during activation records VmGuestExitUnreported with no exit code and \
         no signal: {:?}",
        row.reason
    );
    assert!(
        row.detail.as_deref().is_some_and(|detail| detail.contains("because its VMM ended")),
        "the row's detail names the activation and its cause: {:?}",
        row.detail
    );
    assert_eq!(failed_occurrences(&mut events, &alloc), 1, "exactly one row records the end");
    assert!(fx.driver.exec_released().is_empty(), "EXEC is never released after a VMM end");
    assert!(fx.driver.stopped.lock().contains(&alloc), "the VM is stopped");
}

/// A Job whose VMM ends during every activation is never restarted and finalises
/// `Failed { exit_code: None }`: no workload ran, so no exit code exists, and the terminal never
/// carries the fabricated `Some(0)`.
///
/// Driven through the operator handler, the production convergence tick and the shim, not a
/// seeded row (T-19 (a)). Pending (D4.5): today the row is `WorkloadNetnsProvisionFailed`, which
/// falls through to `Failed { exit_code: Some(0) }`.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(
    expected = "a Job whose VMM ended during activation finalises Failed with no exit code"
)]
async fn a_job_whose_vmm_ends_during_activation_is_not_restarted_and_finalises_with_no_exit_code() {
    let fx = ShimFixture::build_registering(true).await;
    let id = "act-facts-job";
    declare_job(&fx, id).await;
    let mut tick = tick_of(&fx, id, 1);
    let alloc = until_launch_waits(&fx, &mut tick, &[])
        .await
        .expect("setup: the Job's launch waits for its session");
    vmm_ends_and_the_launch_fails(&fx, &mut tick, &alloc).await;
    assert_eq!(
        row_of(&fx, &alloc).await.map(|row| row.state),
        Some(AllocState::Failed),
        "setup: the launch ended Failed"
    );

    fx.clock.tick(PAST_BACKOFF);
    let mut finalising = tick_of(&fx, id, 2);
    match poll_for(&mut finalising, SETTLE_TURNS).await {
        Polled::Ended(result) => {
            assert!(result.is_ok(), "the finalising tick succeeds: {result:?}");
        }
        Polled::Running => panic!("a Job whose launch failed was launched again"),
    }
    assert_eq!(fx.driver.started().len(), 1, "a Job is never restarted: one launch only");
    let row = row_of(&fx, &alloc).await.expect("the Job's allocation row");
    assert!(
        matches!(row.terminal, Some(TerminalCondition::Failed { exit_code: None })),
        "a Job whose VMM ended during activation finalises Failed with no exit code: {:?}",
        row.terminal
    );
}

/// A Service without a Startup probe whose VMM ends during every activation is restarted up to
/// `RESTART_BACKOFF_CEILING` times (one successor per unit of budget) and then finalises `BackoffExhausted`: the restart path reads
/// no reason, and the user required proof that the budget still ends this way (T-19 (c)).
///
/// Green today and after the reason changes: a regression lock, not a pending test.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_service_without_a_startup_probe_whose_vmm_keeps_ending_exhausts_its_restart_budget() {
    let fx = ShimFixture::build_registering(true).await;
    let id = "act-facts-svc";
    declare(&fx, id).await;
    let mut known: Vec<AllocationId> = Vec::new();
    // The first launch plus one successor per unit of the restart budget.
    let launches = RESTART_BACKOFF_CEILING + 1;
    for attempt in 1..=launches {
        fx.clock.tick(PAST_BACKOFF);
        let mut tick = tick_of(&fx, id, u64::from(attempt));
        let alloc = until_launch_waits(&fx, &mut tick, &known)
            .await
            .unwrap_or_else(|| panic!("setup: attempt {attempt} did not launch"));
        vmm_ends_and_the_launch_fails(&fx, &mut tick, &alloc).await;
        known.push(alloc);
    }
    assert_eq!(
        fx.driver.started().len(),
        usize::try_from(launches).expect("the launch count fits usize"),
        "the Service was launched once, then once per successor up to the ceiling"
    );

    fx.clock.tick(PAST_BACKOFF);
    let mut finalising = tick_of(&fx, id, u64::from(launches) + 1);
    match poll_for(&mut finalising, SETTLE_TURNS).await {
        Polled::Ended(result) => {
            assert!(result.is_ok(), "the finalising tick succeeds: {result:?}");
        }
        Polled::Running => panic!("the Service was launched past its restart ceiling"),
    }
    let last = known.last().expect("at least one attempt");
    let row = row_of(&fx, last).await.expect("the last attempt's row");
    assert!(
        matches!(
            row.terminal,
            Some(TerminalCondition::BackoffExhausted { attempts }) if attempts == RESTART_BACKOFF_CEILING
        ),
        "the restart budget ends in BackoffExhausted: {:?}",
        row.terminal
    );
}
