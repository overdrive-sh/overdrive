//! Operator TCP tunnel — session admission and drain (feature-delta C5, C6).
//!
//! Story: US-OTT-3 (serve shutdown ends open tunnels and leaves nothing
//! behind). Boundary scenarios 4 and 5 at the supervisor: a request after
//! shutdown began is refused `Unavailable`, never admitted; a released permit
//! leaves no live session. Quint runs: `shutdown_cancels_dial_in_flight`
//! (admission closed), `serve_shutdown_mid_transfer` (drain). Tier 1, default
//! lane.
//!
//! The supervisor is a scaffold, so every scenario is pending via
//! `#[should_panic]` with the scaffold message of the first supervisor call it
//! makes. The cancel signal a session observes is internal to the handler
//! composition (no pinned accessor on `SessionPermit`), so cancellation of an
//! in-flight dial and of pumps is asserted with the handler in the owner
//! acceptance module, not here.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::doc_markdown)]

use std::sync::Arc;
use std::time::Duration;

use overdrive_control_plane::tunnel::{SessionPermit, TunnelRefusal, TunnelSupervisor};
use overdrive_core::traits::clock::Clock;
use overdrive_sim::adapters::clock::SimClock;
use proptest::collection::vec;
use proptest::prelude::*;

use overdrive_testing::placement;

placement!(host_pure);

fn supervisor() -> TunnelSupervisor {
    TunnelSupervisor::new(Arc::new(SimClock::new()) as Arc<dyn Clock>)
}

fn admit(supervisor: &TunnelSupervisor) -> SessionPermit {
    supervisor.admit().expect("an open supervisor admits")
}

/// US-OTT-3: a session is live from `admit` until its permit drops; dropping
/// one permit leaves the others live.
///
/// Boundary scenario: 5. Contract shape: bounded-change. Tier 1.
#[test]
#[should_panic(expected = "RED scaffold")]
fn a_session_is_live_from_admission_until_its_permit_drops() {
    let supervisor = supervisor();
    let first = admit(&supervisor);
    let second = admit(&supervisor);
    assert_eq!(supervisor.live_count(), 2);
    drop(first);
    assert_eq!(supervisor.live_count(), 1);
    drop(second);
    assert_eq!(supervisor.live_count(), 0);
}

/// US-OTT-3 edge: a supervisor nothing was admitted to has no live session.
///
/// Contract shape: pure-function. Tier 1.
#[test]
#[should_panic(expected = "RED scaffold")]
fn a_new_supervisor_has_no_live_session() {
    assert_eq!(supervisor().live_count(), 0);
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 8, max_shrink_iters: 0, failure_persistence: None, ..ProptestConfig::default()
    })]

    /// US-OTT-3: permits released in any order leave exactly the unreleased
    /// ones live (each permit releases once, never twice).
    ///
    /// Contract shape: bounded-change. Tier 1.
    #[test]
    #[should_panic(expected = "RED scaffold")]
    fn live_count_equals_the_permits_not_yet_dropped(
        order in vec(any::<bool>(), 1..16),
    ) {
        let supervisor = supervisor();
        let mut held: Vec<SessionPermit> = order.iter().map(|_| admit(&supervisor)).collect();
        prop_assert_eq!(supervisor.live_count(), held.len());
        for release_front in order {
            if release_front {
                drop(held.remove(0));
            } else {
                let _released = held.pop();
            }
            prop_assert_eq!(supervisor.live_count(), held.len());
        }
        prop_assert_eq!(supervisor.live_count(), 0);
    }
}

/// US-OTT-3 / boundary scenario 4: with no session live, `shutdown` returns
/// and closes admission: a request after it is `Unavailable`, not admitted.
///
/// Quint run: shutdown_cancels_dial_in_flight. Contract shape: bounded-change.
#[tokio::test(start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn shutdown_with_no_session_returns_and_refuses_later_admission() {
    let supervisor = supervisor();
    supervisor.shutdown().await;
    assert!(matches!(supervisor.admit(), Err(TunnelRefusal::Unavailable)));
    assert_eq!(supervisor.live_count(), 0);
}

/// US-OTT-3 (`DrainProgress`): `shutdown` does not return while a session is
/// live, and returns once the last permit drops; there is no timeout.
///
/// Quint run: serve_shutdown_mid_transfer. Contract shape: unbounded-preservation.
#[tokio::test(start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn shutdown_waits_for_the_last_live_session_and_no_longer() {
    let supervisor = Arc::new(supervisor());
    let permit = admit(&supervisor);
    let draining = {
        let supervisor = Arc::clone(&supervisor);
        tokio::spawn(async move { supervisor.shutdown().await })
    };
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(!draining.is_finished(), "a live session holds the drain open");
    drop(permit);
    draining.await.expect("shutdown does not panic");
    assert_eq!(supervisor.live_count(), 0);
}

/// US-OTT-3 / boundary scenario 4 (late success after close): once shutdown
/// has begun, a request is refused `Unavailable` even while an earlier
/// session is still draining, and the refused request leaves no live
/// session behind.
///
/// Quint run: shutdown_cancels_dial_in_flight. Contract shape: unbounded-preservation.
#[tokio::test(start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn admission_is_closed_the_moment_shutdown_begins() {
    let supervisor = Arc::new(supervisor());
    let permit = admit(&supervisor);
    let draining = {
        let supervisor = Arc::clone(&supervisor);
        tokio::spawn(async move { supervisor.shutdown().await })
    };
    tokio::task::yield_now().await;
    assert!(matches!(supervisor.admit(), Err(TunnelRefusal::Unavailable)));
    assert_eq!(supervisor.live_count(), 1, "only the earlier session is live");
    drop(permit);
    draining.await.expect("shutdown does not panic");
}

/// US-OTT-3 edge: a second `shutdown` (a repeated stop) also returns once no
/// session is live; neither call hangs.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_repeated_shutdown_returns_too() {
    let supervisor = supervisor();
    supervisor.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), supervisor.shutdown())
        .await
        .expect("a second shutdown does not hang");
}
