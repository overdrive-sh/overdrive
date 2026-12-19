//! The typed end of a VMM that ended carries the facts the end read resolved with (feature
//! `guest-network-activation-bound`, ADR-0380 amendment 2026-12-19, C-2 and C-6; obligation T-17,
//! typed half, of `docs/feature/guest-network-activation-bound/distill/test-scenarios.md`).
//!
//! Not RED today: the shim already carries whatever the end read resolves with into
//! `VmmExited { alloc, end }`, so this is a regression lock on that carrying, green before and
//! after the activating step. The scripting is `RecordingVmDriver::script_end`.

use overdrive_core::traits::driver::{EndObservation, ExitKind, ObservedExit};
use overdrive_testing::placement;

use super::*;

placement!(host_pure);

/// The facts the end read resolved with are the ones the typed end carries, compared by
/// `matches!` on the variant and by equality on its payload, never by `Display`; with no scripted
/// facts the end is `NotObserved`.
/// Green today (the shim passes the resolved value through); locks it.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_vmm_that_ends_while_parked_carries_its_exit_facts_in_the_typed_end() {
    let scripted = EndObservation::Exited(ObservedExit {
        kind: ExitKind::Crashed { exit_code: None, signal: Some(9) },
        oom: None,
    });
    for (name, script, expected) in [
        ("act-typed-vmm-facts", Some(scripted.clone()), scripted),
        ("act-typed-vmm-unscripted", None, EndObservation::NotObserved),
    ] {
        let fx = ShimFixture::build().await;
        let setup = prepare(&fx, name).await;
        if let Some(end) = script {
            fx.driver.script_end(&setup.alloc, end);
        }
        let mut attempt = begin(&fx, &setup);
        until_parked(&mut attempt).await;
        fx.driver.raise_vmm_end(&setup.alloc);
        let ended = poll_once(&mut attempt).await;
        assert!(
            matches!(
                &ended,
                Poll::Ready(Err(ShimError::GuestActivation(
                    GuestActivationFailure::VmmExited { alloc, end }
                ))) if alloc == &setup.alloc && end == &expected
            ),
            "{name}: {ended:?}"
        );
        assert_helper_made_no_driver_effect(&fx);
    }
}
