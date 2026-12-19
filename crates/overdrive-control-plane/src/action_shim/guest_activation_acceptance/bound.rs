//! The activation attempt of a launched guest ends in bounded time
//! (feature `guest-network-activation-bound`, ADR-0380, contract C-5).
//!
//! Before this feature the shim's `activate_guest_network` retried a refused
//! `activate` with `yield_now` and no bound: a guest that never opens its
//! control session, or a quiescence never lifted, held the allocation's
//! convergence lane forever, and a stop or node shutdown stalled behind it.
//! The attempt now ends on the first of: the session is live (it activates),
//! the VMM ends, the launch is superseded, or a deadline of
//! [`ACTIVATION_DEADLINE`] from the attempt's start.
//!
//! Driven through the production action shim over the production guest-flow
//! owner (`HostSharedGuestNetworkOwner` over `SimGuestFlowIo`), the production
//! pool, the production EXEC gate wiring and, for the supersession scenarios,
//! the production operator handlers and the production convergence tick that
//! opens the allocation's lane. Faults enter at driven ports only: the guest's
//! control session (the seam), the VMM's end (the driver port), time (the
//! injected `SimClock`). The operator's stop enters through the real
//! `stop_workload` handler, which raises the lane's supersession signal.
//!
//! # Universe (port-exposed)
//!
//! The dispatch or tick result; the allocation's status row (state, reason);
//! the recording driver's started, stopped, running-hook and EXEC-release
//! records; the owner's QPROJ-3 `flow_observation()` (CID phase, session); the
//! pool's QPROJ-2 `lease_observation()`; the lifecycle bus occurrences; the
//! count of owner `activate` calls at the provisioner port.
//!
//! Every attempt that does not end today does not hang the test: it is polled
//! a bounded number of scheduler turns, so a missing bound fails the
//! scenario on its stated assertion.

#![allow(
    clippy::future_not_send,
    clippy::large_futures,
    reason = "the scenarios poll the attempt in place on a current-thread runtime and never move it across threads"
)]

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Poll;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use overdrive_core::api::submit::{ListenerInput, ServiceSpecInput, SubmitSpecInput};
use overdrive_core::reconcilers::{ReconcilerName, TargetResource};
use overdrive_core::traits::clock::Clock;
use overdrive_core::traits::vmm::VM_BOOT_DEADLINE as ACTIVATION_DEADLINE;

use super::*;
use crate::action_shim::LifecycleEvent;
use crate::api::SubmitWorkloadRequest;
use crate::guest_network::{ForwardingActivation, GuestNetworkPlan, GuestNetworkProvisioner};
use crate::handlers::{restart_workload, stop_workload, submit_workload};
use crate::reconciler_runtime::{
    ConvergenceError, run_convergence_tick_with_guest_network_provisioner_for_test,
};
use overdrive_testing::placement;

placement!(host_pure);

/// Scheduler turns a scenario grants an attempt to reach its next park or end.
const SETTLE_TURNS: usize = 1_000;
/// The `SimClock` step before each later tick: past every restart backoff.
const PAST_BACKOFF: Duration = Duration::from_secs(3_600);

/// What a bounded poll of a future found.
#[derive(Debug)]
enum Polled<T> {
    /// The future ended with this value.
    Ended(T),
    /// It is still running after the bound.
    Running,
}

/// One scheduler turn. The shim's store writes run on the blocking pool, so
/// the turn also gives that thread real time to finish; the runtime's clock is
/// paused and does not.
async fn turn() {
    tokio::task::yield_now().await;
    std::thread::sleep(Duration::from_micros(200));
}

type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// One poll of `fut`, with no scheduler turn of its own.
async fn poll_once<T>(fut: &mut Boxed<'_, T>) -> Poll<T> {
    std::future::poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx))).await
}

/// Polls `fut` for at most `turns` scheduler turns.
async fn poll_for<T>(fut: &mut Boxed<'_, T>, turns: usize) -> Polled<T> {
    for _ in 0..turns {
        if let Poll::Ready(value) = poll_once(fut).await {
            return Polled::Ended(value);
        }
        turn().await;
    }
    Polled::Running
}

/// Dispatches `action` through the shim with `provisioner` as the guest-network
/// port (the production owner, optionally behind a recording decorator).
fn dispatch_via<'a>(
    fx: &'a ShimFixture,
    provisioner: &'a dyn GuestNetworkProvisioner,
    action: Action,
) -> Boxed<'a, Result<(), ShimError>> {
    Box::pin(async move {
        dispatch_with_guest_network_provisioner_for_test(
            vec![action],
            &fx.state,
            &ShimFixture::tick(),
            provisioner,
        )
        .await
    })
}

fn dispatch_start<'a>(fx: &'a ShimFixture, name: &str) -> Boxed<'a, Result<(), ShimError>> {
    dispatch_via(fx, fx.owner.as_ref(), start(name))
}

/// A pending activation: the launch is leased and started and its guest has no
/// control session, with no EXEC released. Panics (naming the setup) when the
/// dispatch ends first.
async fn until_parked(
    fx: &ShimFixture,
    dispatched: &mut Boxed<'_, Result<(), ShimError>>,
    name: &str,
) -> (GuestCid, LaunchToken) {
    let alloc = alloc_id(name);
    for _ in 0..SETTLE_TURNS {
        if let Poll::Ready(ended) = poll_once(dispatched).await {
            panic!("setup: the start of {name} ended before it reached its activation: {ended:?}");
        }
        if let Some((cid, launch)) = fx.lease(&alloc) {
            let started = fx.driver.started().iter().any(|spec| spec.alloc == alloc);
            let observed = fx.owner.flow_observation().await;
            let pending = observed
                .cids
                .get(&cid)
                .is_some_and(|cid| cid.phase == CidPhase::Provisioned && cid.session.is_none());
            if started && pending && !fx.driver.exec_released().contains(&alloc) {
                // The attempt's deadline is fixed from the clock when the shim
                // begins it. Give it the turns to begin and ask the owner, with
                // the clock still, so no scenario advances time before the
                // attempt's start.
                assert!(
                    matches!(poll_for(dispatched, SETTLE_TURNS).await, Polled::Running),
                    "setup: the attempt of {name} ended before it parked"
                );
                return (cid, launch);
            }
        }
        turn().await;
    }
    panic!("setup: the start of {name} never reached a pending activation");
}

async fn row_of(fx: &ShimFixture, alloc: &AllocationId) -> Option<AllocStatusRow> {
    fx.state.obs.alloc_status_row(alloc).await.expect("the observation store reads its row")
}

/// The allocation ended Failed at the activation stage of the guest network.
async fn assert_failed_at_activation(fx: &ShimFixture, alloc: &AllocationId) {
    let row = row_of(fx, alloc).await.unwrap_or_else(|| panic!("{alloc} has no row"));
    assert_eq!(row.state, AllocState::Failed, "{alloc} ends Failed: {row:?}");
    assert!(
        matches!(
            &row.reason,
            Some(TransitionReason::WorkloadNetnsProvisionFailed { stage, .. })
                if stage == "guest_network_activate"
        ),
        "{alloc}'s failure names the guest-network activation stage: {:?}",
        row.reason
    );
}

/// Ends the attempt the scenario holds: advances nothing, polls the dispatch.
async fn expect_ended(
    dispatched: &mut Boxed<'_, Result<(), ShimError>>,
    still_running: &str,
) -> Result<(), ShimError> {
    match poll_for(dispatched, SETTLE_TURNS).await {
        Polled::Ended(result) => result,
        Polled::Running => panic!("{still_running}"),
    }
}

const STILL_AFTER_DEADLINE: &str = "the activation attempt was still running after its deadline";

// ---------------------------------------------------------------------------
// The deadline: a guest that never opens its session, quiescence never lifted
// ---------------------------------------------------------------------------

/// A guest that never opens its control session fails the launch at the
/// deadline, measured from the attempt's start.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a launched guest that has no control session. When time passes to one
/// instant before the deadline, then the attempt is still waiting and the
/// allocation is not failed. When the deadline passes, then the launch ends
/// Failed at the guest-network activation stage, the command was never
/// released, the driver stopped the VM, and the lane is free.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_guest_that_never_opens_its_session_fails_the_launch_at_the_deadline() {
    let fx = ShimFixture::build().await;
    let name = "act-bound-pending";
    let mut dispatched = dispatch_start(&fx, name);
    until_parked(&fx, &mut dispatched, name).await;

    fx.clock.tick(ACTIVATION_DEADLINE.saturating_sub(Duration::from_secs(1)));
    assert!(
        matches!(poll_for(&mut dispatched, SETTLE_TURNS).await, Polled::Running),
        "the attempt waits until its deadline"
    );
    assert_ne!(
        row_of(&fx, &alloc_id(name)).await.map(|row| row.state),
        Some(AllocState::Failed),
        "no failure before the deadline"
    );

    fx.clock.tick(Duration::from_secs(1));
    let ended = expect_ended(&mut dispatched, STILL_AFTER_DEADLINE).await;
    assert!(ended.is_ok(), "the fail-closed path completes: {ended:?}");
    assert_failed_at_activation(&fx, &alloc_id(name)).await;
    assert!(fx.driver.exec_released().is_empty(), "EXEC is never released for a failed launch");
    assert!(fx.driver.stopped.lock().contains(&alloc_id(name)), "the VM is stopped");
    assert!(fx.driver.running_hooks().is_empty(), "the launch never registered as running");
}

/// A quiescence that is never lifted fails the launch at the deadline.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given node forwarding is quiesced and the guest's session is live. When the
/// deadline passes with the quiescence still held, then the launch ends Failed
/// at the guest-network activation stage and the command was never released.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_quiescence_that_is_never_lifted_fails_the_launch_at_the_deadline() {
    let fx = ShimFixture::build().await;
    let (hold, _quiescence) = fx.owner.quiesce().await;
    let name = "act-bound-quiesced";
    let mut dispatched = dispatch_start(&fx, name);
    let (cid, launch) = until_parked(&fx, &mut dispatched, name).await;
    fx.open_control_session(cid, launch).await;
    assert!(
        matches!(poll_for(&mut dispatched, SETTLE_TURNS).await, Polled::Running),
        "a live session does not end an attempt while quiesced"
    );

    fx.clock.tick(ACTIVATION_DEADLINE);
    let ended = expect_ended(&mut dispatched, STILL_AFTER_DEADLINE).await;
    assert!(ended.is_ok(), "the fail-closed path completes: {ended:?}");
    assert_failed_at_activation(&fx, &alloc_id(name)).await;
    assert!(fx.driver.exec_released().is_empty(), "EXEC is never released while quiesced");
    let _ = fx.owner.restore(hold).await;
}

/// A session that opens before the deadline activates the launch: no failure,
/// the command is released exactly once.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_session_that_opens_within_the_bound_activates_the_launch() {
    let fx = ShimFixture::build().await;
    let name = "act-bound-late-session";
    let mut dispatched = dispatch_start(&fx, name);
    let (cid, launch) = until_parked(&fx, &mut dispatched, name).await;

    fx.clock.tick(ACTIVATION_DEADLINE.saturating_sub(Duration::from_secs(1)));
    fx.open_control_session(cid, launch).await;
    let ended =
        expect_ended(&mut dispatched, "the attempt did not end once the session opened").await;
    assert!(ended.is_ok(), "the start completes once activated: {ended:?}");
    assert_eq!(fx.cid_phase(cid).await, Some(CidPhase::Active));
    assert_eq!(fx.driver.exec_released(), vec![alloc_id(name)], "EXEC released exactly once");
    assert_eq!(row_of(&fx, &alloc_id(name)).await.map(|row| row.state), Some(AllocState::Running));
}

/// A quiescence lifted before the deadline activates the launch.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_quiescence_lifted_within_the_bound_activates_the_launch() {
    let fx = ShimFixture::build().await;
    let (hold, _quiescence) = fx.owner.quiesce().await;
    let name = "act-bound-lifted";
    let mut dispatched = dispatch_start(&fx, name);
    let (cid, launch) = until_parked(&fx, &mut dispatched, name).await;
    fx.open_control_session(cid, launch).await;

    fx.clock.tick(ACTIVATION_DEADLINE.saturating_sub(Duration::from_secs(1)));
    let restored = fx.owner.restore(hold).await;
    assert_eq!(restored, Ok(crate::guest_network::ForwardingRestore::Reopened));
    let ended =
        expect_ended(&mut dispatched, "the attempt did not end once quiescence lifted").await;
    assert!(ended.is_ok(), "the start completes once activated: {ended:?}");
    assert_eq!(fx.cid_phase(cid).await, Some(CidPhase::Active));
    assert_eq!(fx.driver.exec_released(), vec![alloc_id(name)], "EXEC released exactly once");
}

// ---------------------------------------------------------------------------
// The VMM ends while the activation waits
// ---------------------------------------------------------------------------

/// A VMM that ends while the activation waits fails the launch at once, long
/// before the deadline.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a launched guest whose attempt is waiting for a session. When the VMM
/// ends, with no time passing, then the launch ends Failed at the
/// guest-network activation stage, the command was never released, and the
/// clock never moved.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_vmm_that_ends_while_the_activation_waits_fails_the_launch_at_once() {
    let fx = ShimFixture::build().await;
    let name = "act-bound-vmm-end";
    let mut dispatched = dispatch_start(&fx, name);
    until_parked(&fx, &mut dispatched, name).await;
    let before = fx.clock.now();

    fx.driver.raise_vmm_end(&alloc_id(name));
    let ended = expect_ended(
        &mut dispatched,
        "the activation attempt was still running after the VMM ended",
    )
    .await;
    assert!(ended.is_ok(), "the fail-closed path completes: {ended:?}");
    assert_eq!(fx.clock.now(), before, "the end was observed, not timed out");
    assert_failed_at_activation(&fx, &alloc_id(name)).await;
    assert!(fx.driver.exec_released().is_empty(), "EXEC is never released after a VMM end");
    assert!(fx.driver.stopped.lock().contains(&alloc_id(name)), "the VM is stopped");
    let row = row_of(&fx, &alloc_id(name)).await.unwrap_or_else(|| panic!("{name} has no row"));
    assert!(
        matches!(
            &row.reason,
            Some(TransitionReason::WorkloadNetnsProvisionFailed { detail, .. })
                if detail.contains("because its VMM ended")
        ),
        "the failure names the VMM end as its cause: {:?}",
        row.reason
    );
}

// ---------------------------------------------------------------------------
// Re-park without spinning; the deadline instant is fixed at the attempt's start
// ---------------------------------------------------------------------------

/// The owner as the shim's guest-network port, counting each `activate` call
/// and able to hold the next call that finds the guest's session live, so a
/// scenario can change the owner's state between the shim's wake and its
/// `activate`.
struct CountingOwner {
    inner: Arc<HostSharedGuestNetworkOwner>,
    activates: AtomicUsize,
    held_at_gate: AtomicUsize,
    gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
}

impl CountingOwner {
    fn new(inner: Arc<HostSharedGuestNetworkOwner>) -> Self {
        Self {
            inner,
            activates: AtomicUsize::new(0),
            held_at_gate: AtomicUsize::new(0),
            gate: Mutex::new(None),
        }
    }

    fn activates(&self) -> usize {
        self.activates.load(Ordering::SeqCst)
    }

    /// Hold the next `activate` that is called while the CID's session is live.
    fn hold_next_activate_with_a_live_session(&self) -> Arc<tokio::sync::Notify> {
        let gate = Arc::new(tokio::sync::Notify::new());
        *self.gate.lock() = Some(Arc::clone(&gate));
        gate
    }

    fn held(&self) -> usize {
        self.held_at_gate.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl GuestNetworkProvisioner for CountingOwner {
    async fn provision(&self, plan: &GuestNetworkPlan) -> crate::guest_network::Result<()> {
        self.inner.provision(plan).await
    }

    async fn activate(
        &self,
        plan: &GuestNetworkPlan,
    ) -> crate::guest_network::Result<ForwardingActivation> {
        self.activates.fetch_add(1, Ordering::SeqCst);
        let live = self
            .inner
            .flow_observation()
            .await
            .cids
            .get(&plan.assignment().cid())
            .is_some_and(|cid| cid.session.is_some());
        let gate = if live { self.gate.lock().take() } else { None };
        if let Some(gate) = gate {
            self.held_at_gate.fetch_add(1, Ordering::SeqCst);
            gate.notified().await;
        }
        self.inner.activate(plan).await
    }

    async fn teardown(&self, plan: &GuestNetworkPlan) -> crate::guest_network::Result<()> {
        self.inner.teardown(plan).await
    }

    async fn await_activation_ready(&self, plan: &GuestNetworkPlan) {
        self.inner.await_activation_ready(plan).await;
    }
}

/// A session lost between the shim's wake and its `activate` parks the attempt
/// again: no spin, and the deadline stays at the attempt's start plus the bound.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given an attempt waiting for a session at time 0, and the guest's session
/// opens at time 10 s, and the session is lost before the shim's `activate`
/// answers. Then the owner is asked again only when its state changes (the
/// count of `activate` calls stays within the count of owner state changes
/// plus one, however many scheduler turns pass), and the attempt still ends at
/// 30 s from its start, not 30 s from the re-park.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_session_lost_between_the_wake_and_the_activate_parks_the_attempt_again() {
    let fx = ShimFixture::build().await;
    let owner = CountingOwner::new(Arc::clone(&fx.owner));
    let name = "act-bound-reparks";
    let mut dispatched = dispatch_via(&fx, &owner, start(name));
    let (cid, launch) = until_parked(&fx, &mut dispatched, name).await;
    let key = GuestConnKey {
        listener: fx.flow_ports().control(),
        peer_cid: cid,
        peer_port: VsockPort::new(49_100),
    };

    fx.clock.tick(Duration::from_secs(10));
    let release = owner.hold_next_activate_with_a_live_session();
    fx.open_control_session(cid, launch).await;
    for _ in 0..SETTLE_TURNS {
        if owner.held() == 1 {
            break;
        }
        assert!(
            matches!(poll_once(&mut dispatched).await, Poll::Pending),
            "setup: the attempt ended on a session that was about to be lost"
        );
        turn().await;
    }
    assert_eq!(owner.held(), 1, "setup: the shim reached activate with the session live");

    fx.io.end_connection(key, crate::guest_network::flow_io::sim::SimPeerEnd::Eof);
    fx.io.settled().await;
    assert!(
        fx.owner.flow_observation().await.cids.get(&cid).is_some_and(|cid| cid.session.is_none()),
        "setup: the session is lost before activate answers"
    );
    release.notify_one();

    // Two owner state changes happened (the session opened, the session was
    // lost): the owner may be asked once at the start, once on the wake, and
    // no more.
    let _ = poll_for(&mut dispatched, SETTLE_TURNS).await;
    let settled = owner.activates();
    let later = poll_for(&mut dispatched, SETTLE_TURNS).await;
    assert!(matches!(later, Polled::Running), "the attempt waits again: {later:?}");
    assert_eq!(
        owner.activates(),
        settled,
        "the shim called the owner's activate again with no owner state change"
    );
    assert!(settled <= 3, "owner calls {settled} exceed the owner's state changes (2) plus one");

    // The deadline was fixed at time 0: 20 s more is 30 s from the start.
    fx.clock.tick(ACTIVATION_DEADLINE.saturating_sub(Duration::from_secs(10)));
    let ended = expect_ended(&mut dispatched, STILL_AFTER_DEADLINE).await;
    assert!(ended.is_ok(), "the fail-closed path completes: {ended:?}");
    assert_failed_at_activation(&fx, &alloc_id(name)).await;
}

// ---------------------------------------------------------------------------
// Late readiness after the attempt ended changes nothing
// ---------------------------------------------------------------------------

/// A guest that opens its session after its attempt ended at the deadline
/// changes nothing: the launch stays Failed and the command is never released.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_session_that_opens_after_the_attempt_ended_changes_nothing() {
    let fx = ShimFixture::build().await;
    let owner = CountingOwner::new(Arc::clone(&fx.owner));
    let name = "act-bound-late";
    let mut dispatched = dispatch_via(&fx, &owner, start(name));
    let (cid, launch) = until_parked(&fx, &mut dispatched, name).await;

    fx.clock.tick(ACTIVATION_DEADLINE);
    let ended = expect_ended(&mut dispatched, STILL_AFTER_DEADLINE).await;
    assert!(ended.is_ok(), "the fail-closed path completes: {ended:?}");
    let calls = owner.activates();

    fx.open_control_session(cid, launch).await;
    for _ in 0..64 {
        turn().await;
    }
    assert_failed_at_activation(&fx, &alloc_id(name)).await;
    assert!(fx.driver.exec_released().is_empty(), "no EXEC is released after the attempt ended");
    assert_eq!(owner.activates(), calls, "no activation follows the end of the attempt");
}

// ---------------------------------------------------------------------------
// Other allocations are unaffected by one attempt's end
// ---------------------------------------------------------------------------

/// One launch's failed attempt leaves another allocation's activation, command
/// release and row exactly as they were.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given allocation A is Active with its command released, and allocation B's
/// guest never opens a session. When B's attempt ends at the deadline, then B
/// is Failed and A's CID is still Active, A's command was released exactly once
/// (not again), and A's row is still Running.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_end_of_one_attempt_leaves_another_allocation_unchanged() {
    let fx = ShimFixture::build().await;
    let healthy = "act-bound-healthy";
    fx.started(healthy).await;
    let (healthy_cid, _) = fx.lease(&alloc_id(healthy)).expect("the healthy launch is leased");
    let released_before = fx.driver.exec_released();
    assert_eq!(released_before, vec![alloc_id(healthy)]);

    let hung = "act-bound-hung";
    let mut dispatched = dispatch_start(&fx, hung);
    until_parked(&fx, &mut dispatched, hung).await;
    fx.clock.tick(ACTIVATION_DEADLINE);
    let ended = expect_ended(&mut dispatched, STILL_AFTER_DEADLINE).await;
    assert!(ended.is_ok(), "the fail-closed path completes: {ended:?}");
    assert_failed_at_activation(&fx, &alloc_id(hung)).await;

    assert_eq!(fx.cid_phase(healthy_cid).await, Some(CidPhase::Active));
    assert_eq!(fx.driver.exec_released(), released_before, "no EXEC release for another launch");
    assert_eq!(
        row_of(&fx, &alloc_id(healthy)).await.map(|row| row.state),
        Some(AllocState::Running)
    );
    assert!(
        !fx.driver.stopped.lock().contains(&alloc_id(healthy)),
        "the healthy VM is not stopped"
    );
}

// ---------------------------------------------------------------------------
// No lost wake: readiness reached before the deadline never ends as a Deadline
// ---------------------------------------------------------------------------

/// SplitMix64: the seeded schedule of the no-lost-wake scenario.
fn next(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *seed;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// An attempt whose session opens before the deadline, at any instant of a
/// seeded schedule, ends Activated: the readiness is never lost between the
/// shim's last refusal and its park.
/// CONTRACT_SHAPE: bounded-change.
///
/// For seeds 0..16: the guest's session opens after a seeded number of
/// scheduler turns and a seeded advance of the clock strictly before the
/// deadline. Then the launch is Active with its command released once; it is
/// never failed at the deadline. The seed is printed on failure.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_session_opened_before_the_deadline_is_never_lost_to_the_deadline() {
    for seed0 in 0_u64..16 {
        let mut seed = seed0;
        let fx = ShimFixture::build().await;
        let name = format!("act-bound-seeded-{seed0}");
        let mut dispatched = dispatch_start(&fx, &name);
        let (cid, launch) = until_parked(&fx, &mut dispatched, &name).await;

        let turns = usize::try_from(next(&mut seed) % 40).expect("small");
        let advance = Duration::from_millis(next(&mut seed) % 29_000);
        let _ = poll_for(&mut dispatched, turns).await;
        fx.clock.tick(advance);
        fx.open_control_session(cid, launch).await;
        let ended = match poll_for(&mut dispatched, SETTLE_TURNS).await {
            Polled::Ended(result) => result,
            Polled::Running => panic!(
                "seed={seed0}: the attempt never ended after the session opened at {advance:?}"
            ),
        };
        assert!(ended.is_ok(), "seed={seed0}: {ended:?}");
        assert_eq!(fx.cid_phase(cid).await, Some(CidPhase::Active), "seed={seed0}");
        assert_eq!(fx.driver.exec_released(), vec![alloc_id(&name)], "seed={seed0}");
    }
}

// ---------------------------------------------------------------------------
// A stop (supersession) ends the attempt without a failure
// ---------------------------------------------------------------------------

fn service_spec(id: &str) -> ServiceSpecInput {
    ServiceSpecInput {
        id: id.to_owned(),
        replicas: 1,
        resources: overdrive_core::aggregate::ResourcesInput {
            cpu: CpuQuantity::from_millis(100),
            memory: ByteSize::new(134_217_728),
        },
        driver: overdrive_core::aggregate::DriverInput::Vm(overdrive_core::aggregate::VmInput {
            volume: None,
            command: "/sbin/init".to_owned(),
            args: vec![],
            kernel: "/kernel".to_owned(),
            rootfs: "/rootfs".to_owned(),
            nested_virtualization: false,
        }),
        listeners: vec![ListenerInput { port: LISTEN_PORT, protocol: "tcp".to_owned() }],
        startup_probes: vec![],
        readiness_probes: vec![],
        liveness_probes: vec![],
    }
}

/// The operator declares a Service through the real handler.
async fn declare(fx: &ShimFixture, id: &str) {
    let request = SubmitWorkloadRequest { spec: SubmitSpecInput::Service(service_spec(id)) };
    submit_workload(State(fx.state.clone()), HeaderMap::new(), Json(request))
        .await
        .expect("submit_workload accepts it");
}

async fn operator_stops(fx: &ShimFixture, id: &str) {
    let _outcome = stop_workload(State(fx.state.clone()), Path(id.to_owned()))
        .await
        .expect("stop_workload records the stop");
}

async fn operator_restarts(fx: &ShimFixture, id: &str) {
    let _outcome = restart_workload(State(fx.state.clone()), Path(id.to_owned()))
        .await
        .expect("restart_workload records the restart");
}

/// One production convergence tick of workload `id` (it opens the workload's
/// lane, hydrates, runs `workload-lifecycle` and the real shim).
fn tick_of<'a>(
    fx: &'a ShimFixture,
    id: &str,
    tick_n: u64,
) -> Boxed<'a, Result<(), ConvergenceError>> {
    let target = TargetResource::new(&format!("workload/{id}")).expect("a valid target");
    let reconciler = ReconcilerName::new("workload-lifecycle").expect("a reconciler name");
    let now = fx.clock.now();
    Box::pin(async move {
        run_convergence_tick_with_guest_network_provisioner_for_test(
            &fx.state,
            &reconciler,
            &target,
            now,
            tick_n,
            now + Duration::from_secs(1),
            fx.owner.as_ref(),
        )
        .await
    })
}

/// Polls `tick` until a launch other than `known` is leased, started and
/// waiting for its session, and returns it. Panics (naming the setup) when the
/// tick ends first.
async fn until_launch_waits(
    fx: &ShimFixture,
    tick: &mut Boxed<'_, Result<(), ConvergenceError>>,
    known: &[AllocationId],
) -> Option<AllocationId> {
    for _ in 0..SETTLE_TURNS {
        if let Poll::Ready(_ended) = poll_once(tick).await {
            return None;
        }
        let started = fx.driver.started();
        if let Some(spec) = started.iter().find(|spec| !known.contains(&spec.alloc))
            && let Some((cid, _)) = fx.lease(&spec.alloc)
        {
            let observed = fx.owner.flow_observation().await;
            let pending = observed
                .cids
                .get(&cid)
                .is_some_and(|cid| cid.phase == CidPhase::Provisioned && cid.session.is_none());
            if pending && !fx.driver.exec_released().contains(&spec.alloc) {
                return Some(spec.alloc.clone());
            }
        }
        turn().await;
    }
    panic!("setup: no launch reached a pending activation within {SETTLE_TURNS} scheduler turns");
}

/// The Running transitions of `alloc` the lifecycle bus delivered.
fn running_occurrences(
    events: &mut tokio::sync::broadcast::Receiver<LifecycleEvent>,
    alloc: &AllocationId,
) -> usize {
    let mut running = 0;
    while let Ok(event) = events.try_recv() {
        if &event.alloc_id == alloc && event.to == AllocStateWire::Running {
            running += 1;
        }
    }
    running
}

/// A stop that arrives while the first launch waits for its session ends the
/// attempt without a failure: the launch stays Running, its command is not
/// released, live subscribers are told it was Running, and the queued stop
/// then tears it down.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given a workload whose guest never opens its control session and whose
/// launch is waiting. When the operator stops the workload, then the launch's
/// tick returns Ok at once (no failed row, no EXEC release, no running hook),
/// the lifecycle bus carries the launch's Running transition once, and the
/// next tick (the queued stop) ends the allocation Terminated.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_stop_during_the_wait_withdraws_the_first_launch_and_the_stop_proceeds() {
    let fx = ShimFixture::build_registering(true).await;
    let mut events = fx.state.lifecycle_events.subscribe();
    let id = "act-bound-stop-start";
    declare(&fx, id).await;
    let mut tick = tick_of(&fx, id, 1);
    let alloc = until_launch_waits(&fx, &mut tick, &[])
        .await
        .expect("setup: the first launch waits for its session");

    operator_stops(&fx, id).await;
    let ended = match poll_for(&mut tick, SETTLE_TURNS).await {
        Polled::Ended(result) => result,
        Polled::Running => panic!("the launch was still waiting after the stop superseded it"),
    };
    assert!(ended.is_ok(), "a withdrawn launch is not an error: {ended:?}");

    let row = row_of(&fx, &alloc).await.expect("the Running row was written before the wait");
    assert_eq!(row.state, AllocState::Running, "no failure row for a withdrawn launch: {row:?}");
    assert!(fx.driver.exec_released().is_empty(), "EXEC is not released for a withdrawn launch");
    assert!(fx.driver.running_hooks().is_empty(), "the launch is not registered as running");
    assert_eq!(
        running_occurrences(&mut events, &alloc),
        1,
        "live subscribers are told the launch was Running"
    );

    fx.clock.tick(PAST_BACKOFF);
    let stopped = tick_of(&fx, id, 2).await;
    assert!(stopped.is_ok(), "the queued stop proceeds: {stopped:?}");
    assert_eq!(
        row_of(&fx, &alloc).await.map(|row| row.state),
        Some(AllocState::Terminated),
        "the queued stop tears the launch down"
    );
    assert!(fx.driver.stopped.lock().contains(&alloc), "the driver stopped the VM");
}

/// Starts workload `id` and opens its guest's session, so its first launch is
/// Active and Running; returns the allocation.
async fn launched_and_active(fx: &ShimFixture, id: &str) -> AllocationId {
    declare(fx, id).await;
    let mut tick = tick_of(fx, id, 1);
    let alloc = until_launch_waits(fx, &mut tick, &[])
        .await
        .expect("setup: the first launch waits for its session");
    let (cid, launch) = fx.lease(&alloc).expect("the launch is leased");
    fx.open_control_session(cid, launch).await;
    match poll_for(&mut tick, SETTLE_TURNS).await {
        Polled::Ended(result) => result.expect("setup: the first launch activates"),
        Polled::Running => panic!("setup: the first launch did not activate"),
    }
    alloc
}

/// How many times the driver was asked to stop `alloc`.
fn stops_of(fx: &ShimFixture, alloc: &AllocationId) -> usize {
    fx.driver.stopped.lock().iter().filter(|stopped| *stopped == alloc).count()
}

/// Runs ticks of `id` until a restart successor (an allocation other than
/// `predecessor`) waits for its session; returns the successor, its tick and
/// the count of the predecessor's stops recorded just before that tick began
/// (the evaluation that ended the predecessor is an earlier tick).
async fn successor_waits<'a>(
    fx: &'a ShimFixture,
    id: &str,
    predecessor: &AllocationId,
) -> (AllocationId, Boxed<'a, Result<(), ConvergenceError>>, usize) {
    for tick_n in 2..6 {
        fx.clock.tick(PAST_BACKOFF);
        let stops_before = stops_of(fx, predecessor);
        let mut tick = tick_of(fx, id, tick_n);
        if let Some(successor) =
            until_launch_waits(fx, &mut tick, std::slice::from_ref(predecessor)).await
        {
            return (successor, tick, stops_before);
        }
    }
    panic!("setup: no restart successor reached a pending activation");
}

/// A stop that arrives while a restart's successor waits for its session
/// withdraws the successor without a failure and still cleans up the
/// predecessor.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given an Active workload that the operator restarts, whose successor's
/// guest never opens a session. When the operator stops the workload, then the
/// successor's tick returns Ok (no failure row, no EXEC release), the
/// predecessor's VM was stopped (the exact-old cleanup of the superseded
/// launch ran), and the lifecycle bus carries the successor's Running
/// transition once.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_stop_during_the_wait_withdraws_the_restart_successor_and_cleans_up_the_predecessor() {
    let fx = ShimFixture::build_registering(true).await;
    let mut events = fx.state.lifecycle_events.subscribe();
    let id = "act-bound-stop-restart";
    let predecessor = launched_and_active(&fx, id).await;
    let released_before = fx.driver.exec_released();
    operator_restarts(&fx, id).await;
    let (successor, mut tick, stops_before) = successor_waits(&fx, id, &predecessor).await;

    operator_stops(&fx, id).await;
    let ended = match poll_for(&mut tick, SETTLE_TURNS).await {
        Polled::Ended(result) => result,
        Polled::Running => panic!("the successor was still waiting after the stop superseded it"),
    };
    assert!(ended.is_ok(), "a withdrawn successor is not an error: {ended:?}");

    let row = row_of(&fx, &successor).await.expect("the successor's Running row exists");
    assert_eq!(row.state, AllocState::Running, "no failure row for a withdrawn launch: {row:?}");
    assert_eq!(fx.driver.exec_released(), released_before, "no EXEC for the successor");
    assert_eq!(
        stops_of(&fx, &predecessor),
        stops_before + 1,
        "the exact-old predecessor cleanup ran for the superseded successor"
    );
    assert_eq!(
        running_occurrences(&mut events, &successor),
        1,
        "live subscribers are told the successor was Running"
    );
}

/// At fail-stop the attempt ends without a failure row and without a Running
/// announcement, and at the restart site the abandon-to-shutdown stays: the
/// predecessor is not cleaned up by the successor's launch.
/// CONTRACT_SHAPE: bounded-change.
///
/// Given an Active workload that the operator restarts after the node's EXEC
/// gate fail-stopped. Then the successor's tick returns Ok, no failure row is
/// written, the successor's launch asks the driver to stop the predecessor no
/// more than the evaluation that ended it did, and no Running transition of
/// the successor is published.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_fail_stop_during_a_restart_abandons_the_successor_to_shutdown() {
    let fx = ShimFixture::build_registering(true).await;
    let mut events = fx.state.lifecycle_events.subscribe();
    let id = "act-bound-failstop";
    let predecessor = launched_and_active(&fx, id).await;
    operator_restarts(&fx, id).await;
    let request = fx.wiring_supervisor().fail_stop(
        overdrive_core::guest_network::SharedGuestNetworkFailStopCause::RecoveryDeadlineExceeded,
    );
    assert!(request.is_some(), "setup: the gate enters fail-stop");

    let mut found = None;
    for tick_n in 2..6 {
        fx.clock.tick(PAST_BACKOFF);
        let stops_before = stops_of(&fx, &predecessor);
        let mut tick = tick_of(&fx, id, tick_n);
        let ended = poll_for(&mut tick, SETTLE_TURNS).await;
        assert!(matches!(ended, Polled::Ended(Ok(()))), "the tick ends Ok at fail-stop: {ended:?}");
        let successor = fx
            .driver
            .started()
            .iter()
            .map(|spec| spec.alloc.clone())
            .find(|alloc| alloc != &predecessor);
        if let Some(successor) = successor {
            found = Some((successor, stops_before));
            break;
        }
    }
    let (successor, stops_before) = found.expect("setup: the restart launched a successor");
    let row = row_of(&fx, &successor).await.expect("the successor's Running row exists");
    assert_ne!(row.state, AllocState::Failed, "no failure row at fail-stop: {row:?}");
    assert_eq!(
        stops_of(&fx, &predecessor),
        stops_before,
        "the predecessor is abandoned to shutdown, not cleaned up by the successor's launch"
    );
    assert_eq!(
        running_occurrences(&mut events, &successor),
        0,
        "nothing is announced at fail-stop"
    );
}

/// What the VMM's end records (feature `guest-network-activation-bound`, ADR-0380 amendment
/// 2026-12-19): the reasons and consumers that name no new type.
mod exit_facts;

/// The VMM's end carries its observed exit facts (pending the types the design pins).
mod exit_facts_pending_api;
