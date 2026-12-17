// pending-owner-api: ActivationOutcome, GuestActivationFailure, ShimError::GuestActivation,
// Driver::await_end_observed and GuestNetworkProvisioner::await_activation_ready, added by the
// work that bounds `activate_guest_network` (ADR-0380 contracts C-1, C-2, C-5, C-6). The module
// below compiles only once they exist; that work removes the gate on the next line and nothing
// else in this file.
#![cfg(any())]
//! The typed ends of the activation attempt and the precedence of its select
//! (feature `guest-network-activation-bound`, ADR-0380 contracts C-5 and C-6;
//! boundary scenarios "the three failure causes project typed" and "precedence
//! ties").
//!
//! These scenarios call the attempt helper itself, because its typed result is
//! the oracle: the closed `ActivationOutcome` and the `ShimError` variant the
//! caller branches on. A `matches!` on the variant, never on `Display`. The
//! behavioural scenarios in `bound` observe the same ends through the shim's
//! dispatch (rows, driver calls, the clock).
//!
//! # Call shape this file assumes
//!
//! `activate_guest_network(plan, guest_provisioner, guest_network_exec,
//! supersession, driver, handle, clock)`: the three parameters the helper takes
//! today, in their current order, then the supersession signal (C-3, required
//! `&dyn LaunchSupersession`), the driver and the allocation handle (the C-2
//! `await_end_observed` read) and the injected clock (C-4). The design pins
//! these inputs and not their order; if the helper takes them in another
//! order, [`begin`] is the one place that names the call.
//!
//! # Universe (port-exposed)
//!
//! The helper's typed result; the recording driver's stopped and EXEC-release
//! records (the helper itself never stops a VM and never releases EXEC, so
//! both stay empty on every end); the clock's reading.

#![allow(
    clippy::future_not_send,
    clippy::large_futures,
    reason = "the scenarios poll the attempt in place on a current-thread runtime and never move it across threads"
)]

use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use overdrive_core::traits::clock::Clock;
use overdrive_sim::adapters::launch_supersession::SimLaunchSupersession;

use super::*;
use crate::guest_network::GuestNetworkPlan;
use overdrive_testing::placement;

placement!(host_pure);

/// The deadline the design pins (`VM_BOOT_DEADLINE`, C-4).
const ACTIVATION_DEADLINE: Duration = Duration::from_secs(30);

type Attempt<'a> = Pin<Box<dyn Future<Output = Result<ActivationOutcome, ShimError>> + 'a>>;

struct Setup {
    plan: GuestNetworkPlan,
    handle: AllocationHandle,
    supersession: SimLaunchSupersession,
    alloc: AllocationId,
}

/// A leased, provisioned allocation: the state a launch is in when its
/// attempt starts (the Running row exists, the VMM is up).
async fn prepare(fx: &ShimFixture, name: &str) -> Setup {
    let port = ListenPort::new(LISTEN_PORT).expect("non-zero listener port");
    let plan = fx
        .pool
        .assign(alloc_id(name), &[port], fx.flow_ports())
        .expect("the pool admits the lease");
    crate::guest_network::GuestNetworkProvisioner::provision(fx.owner.as_ref(), &plan)
        .await
        .expect("provision registers the CID");
    Setup {
        plan,
        handle: AllocationHandle { alloc: alloc_id(name), pid: Some(4242) },
        supersession: SimLaunchSupersession::new(),
        alloc: alloc_id(name),
    }
}

/// The one place that names the helper's call shape.
fn begin<'a>(fx: &'a ShimFixture, setup: &'a Setup) -> Attempt<'a> {
    Box::pin(activate_guest_network(
        &setup.plan,
        fx.owner.as_ref(),
        Some(fx.state.guest_network_exec.as_ref()),
        &setup.supersession,
        fx.driver.as_ref(),
        &setup.handle,
        fx.state.clock.as_ref(),
    ))
}

/// One poll with no scheduler turn of its own.
async fn poll_once(attempt: &mut Attempt<'_>) -> Poll<Result<ActivationOutcome, ShimError>> {
    std::future::poll_fn(|cx| Poll::Ready(attempt.as_mut().poll(cx))).await
}

/// Polls until the attempt parks (it is still pending after the owner's
/// refusal and a settled scheduler), panicking if it ends first.
async fn until_parked(attempt: &mut Attempt<'_>) {
    for _ in 0..64 {
        if let Poll::Ready(ended) = poll_once(attempt).await {
            panic!("setup: the attempt ended before it parked: {ended:?}");
        }
        tokio::task::yield_now().await;
    }
}

/// Settles an ended attempt and asserts the helper itself stopped no VM and
/// released no EXEC.
fn assert_helper_made_no_driver_effect(fx: &ShimFixture) {
    assert!(fx.driver.stopped.lock().is_empty(), "the helper never stops the VM");
    assert!(fx.driver.exec_released().is_empty(), "the helper never releases EXEC");
}

// ---------------------------------------------------------------------------
// The typed ends
// ---------------------------------------------------------------------------

/// A live session at the attempt's start activates at once.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_live_session_ends_the_attempt_activated_on_its_first_poll() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-typed-live").await;
    let (cid, launch) = fx.lease(&setup.alloc).expect("leased");
    fx.open_control_session(cid, launch).await;
    let mut attempt = begin(&fx, &setup);
    assert!(matches!(poll_once(&mut attempt).await, Poll::Ready(Ok(ActivationOutcome::Activated))));
    assert_eq!(fx.cid_phase(cid).await, Some(CidPhase::Active));
    assert_helper_made_no_driver_effect(&fx);
}

/// A guest that never opens its session ends the attempt at the deadline as
/// `DeadlineWhilePending` naming the allocation.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_session_never_opened_ends_the_attempt_as_a_deadline_while_pending() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-typed-pending").await;
    let mut attempt = begin(&fx, &setup);
    until_parked(&mut attempt).await;
    fx.clock.tick(ACTIVATION_DEADLINE);
    let ended = poll_once(&mut attempt).await;
    assert!(
        matches!(
            &ended,
            Poll::Ready(Err(ShimError::GuestActivation(
                GuestActivationFailure::DeadlineWhilePending { alloc }
            ))) if alloc == &setup.alloc
        ),
        "{ended:?}"
    );
    assert_helper_made_no_driver_effect(&fx);
}

/// A quiescence never lifted ends the attempt at the deadline as
/// `DeadlineWhileQuiesced`.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_quiescence_never_lifted_ends_the_attempt_as_a_deadline_while_quiesced() {
    let fx = ShimFixture::build().await;
    let (hold, _quiescence) = fx.owner.quiesce().await;
    let setup = prepare(&fx, "act-typed-quiesced").await;
    let mut attempt = begin(&fx, &setup);
    until_parked(&mut attempt).await;
    fx.clock.tick(ACTIVATION_DEADLINE);
    let ended = poll_once(&mut attempt).await;
    assert!(
        matches!(
            &ended,
            Poll::Ready(Err(ShimError::GuestActivation(
                GuestActivationFailure::DeadlineWhileQuiesced { alloc }
            ))) if alloc == &setup.alloc
        ),
        "{ended:?}"
    );
    assert_helper_made_no_driver_effect(&fx);
    let _ = fx.owner.restore(hold).await;
}

/// A VMM that ends while the attempt is parked ends it as `VmmExited`,
/// with the clock untouched.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_vmm_that_ends_while_parked_ends_the_attempt_as_vmm_exited() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-typed-vmm").await;
    let mut attempt = begin(&fx, &setup);
    until_parked(&mut attempt).await;
    let before = fx.clock.now();
    fx.driver.raise_vmm_end(&setup.alloc);
    let ended = poll_once(&mut attempt).await;
    assert!(
        matches!(
            &ended,
            Poll::Ready(Err(ShimError::GuestActivation(GuestActivationFailure::VmmExited { alloc })))
                if alloc == &setup.alloc
        ),
        "{ended:?}"
    );
    assert_eq!(fx.clock.now(), before);
    assert_helper_made_no_driver_effect(&fx);
}

/// A launch superseded while parked ends the attempt `Withdrawn`: no error.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_launch_superseded_while_parked_ends_the_attempt_withdrawn() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-typed-withdrawn").await;
    let mut attempt = begin(&fx, &setup);
    until_parked(&mut attempt).await;
    setup.supersession.raise();
    let ended = poll_once(&mut attempt).await;
    assert!(matches!(ended, Poll::Ready(Ok(ActivationOutcome::Withdrawn))), "{ended:?}");
    assert_helper_made_no_driver_effect(&fx);
}

/// An EXEC claim refused at fail-stop ends the attempt `FailStopped`: no error.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_exec_claim_refused_at_fail_stop_ends_the_attempt_fail_stopped() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-typed-failstop").await;
    assert!(
        fx.wiring_supervisor()
            .fail_stop(
                overdrive_core::guest_network::SharedGuestNetworkFailStopCause::RecoveryDeadlineExceeded
            )
            .is_some()
    );
    let mut attempt = begin(&fx, &setup);
    let ended = poll_once(&mut attempt).await;
    assert!(matches!(ended, Poll::Ready(Ok(ActivationOutcome::FailStopped))), "{ended:?}");
    assert_helper_made_no_driver_effect(&fx);
}

/// A Retiring lease's refusal is the owner's typed error, unchanged.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_retiring_lease_ends_the_attempt_with_the_owners_typed_error() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-typed-retiring").await;
    crate::guest_network::GuestNetworkProvisioner::teardown(fx.owner.as_ref(), &setup.plan)
        .await
        .expect("teardown retires the CID");
    let mut attempt = begin(&fx, &setup);
    let ended = poll_once(&mut attempt).await;
    assert!(matches!(ended, Poll::Ready(Err(ShimError::GuestNetwork(_)))), "{ended:?}");
}

// ---------------------------------------------------------------------------
// Precedence ties: every level that is already true resolves on one poll
// ---------------------------------------------------------------------------

/// Supersession, the VMM's end and the deadline all hold at once: the launch
/// is withdrawn, on the first poll.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn supersession_outranks_the_vmm_end_and_the_deadline() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-tie-sup").await;
    let mut attempt = begin(&fx, &setup);
    until_parked(&mut attempt).await;
    setup.supersession.raise();
    fx.driver.raise_vmm_end(&setup.alloc);
    fx.clock.tick(ACTIVATION_DEADLINE);
    let ended = poll_once(&mut attempt).await;
    assert!(matches!(ended, Poll::Ready(Ok(ActivationOutcome::Withdrawn))), "{ended:?}");
}

/// The VMM's end and the deadline hold at once: the end wins.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_vmm_end_outranks_the_deadline() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-tie-vmm").await;
    let mut attempt = begin(&fx, &setup);
    until_parked(&mut attempt).await;
    fx.driver.raise_vmm_end(&setup.alloc);
    fx.clock.tick(ACTIVATION_DEADLINE);
    let ended = poll_once(&mut attempt).await;
    assert!(
        matches!(
            &ended,
            Poll::Ready(Err(ShimError::GuestActivation(GuestActivationFailure::VmmExited { .. })))
        ),
        "{ended:?}"
    );
}

/// The owner turning ready and the deadline holding at once: the deadline
/// names the cause, because the deadline is decided by the clock's reading.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_deadline_outranks_readiness() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-tie-ready").await;
    let (cid, launch) = fx.lease(&setup.alloc).expect("leased");
    let mut attempt = begin(&fx, &setup);
    until_parked(&mut attempt).await;
    fx.clock.tick(ACTIVATION_DEADLINE);
    fx.open_control_session(cid, launch).await;
    let ended = poll_once(&mut attempt).await;
    assert!(
        matches!(
            &ended,
            Poll::Ready(Err(ShimError::GuestActivation(
                GuestActivationFailure::DeadlineWhilePending { .. }
            )))
        ),
        "{ended:?}"
    );
}

/// A VMM that already ended when the attempt reaches its step boundary after a
/// refusal ends it `VmmExited` on the very first poll: no park, no turn.
/// CONTRACT_SHAPE: pure-function.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_vmm_already_ended_at_the_step_boundary_ends_the_attempt_on_its_first_poll() {
    let fx = ShimFixture::build().await;
    let setup = prepare(&fx, "act-tie-boundary").await;
    fx.driver.raise_vmm_end(&setup.alloc);
    let mut attempt = begin(&fx, &setup);
    let ended = poll_once(&mut attempt).await;
    assert!(
        matches!(
            &ended,
            Poll::Ready(Err(ShimError::GuestActivation(GuestActivationFailure::VmmExited { .. })))
        ),
        "{ended:?}"
    );
}
