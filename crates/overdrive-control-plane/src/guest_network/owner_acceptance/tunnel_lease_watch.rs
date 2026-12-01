//! Operator TCP tunnel — the owner's lease-phase fact, `watch_lease`
//! (feature-delta C4 `GuestAllocationDial::watch_lease` and
//! `AllocationLeaseWatch`, DD-10; Quint assumption A-LEASEWATCH, G-2).
//!
//! The fact is a projection of the owner's existing lease phase: an Admitted
//! lease is Active, a Retiring, released, absent or never granted lease is
//! not, and an unbound or dropped owner reads ended. It is monotone per
//! allocation, it wakes with no stream call pending (its reason to exist:
//! the owner's abort wakes only a call pending inside the stream), and a
//! watch outlives the stream and the session.
//!
//! Driven through the owner's own driving ports, as the action shim's stop
//! path drives them: `GuestAddressPool::retire` is C6 step 1 (the lease
//! Active to Retiring), `provision`/`activate`/`teardown` and
//! `GuestAddressPool::release` the rest. No body writes owner state.
//!
//! `watch_lease` is a scaffold, so every body here is pending: it keeps its
//! full executable body and is marked `#[should_panic(expected = "RED
//! scaffold")]`, the project's stable prefix. The first call into the
//! scaffold ends the body, so what follows it is not exercised until the
//! implementing step removes the marker (`.claude/rules/testing.md` § "RED
//! acceptance scaffolds and activation"). Tier 1, default lane.

use std::sync::Arc;
use std::time::Duration;

use overdrive_core::guest_transport::dial::{AllocationLeaseWatch, GuestAllocationDial};
use overdrive_core::guest_transport::wire::ControlMessage;
use overdrive_core::id::AllocationId;
use overdrive_core::net::ListenPort;

use super::support::{Composition, Lease};
use crate::guest_network::{GuestConnKey, GuestNetworkProvisioner as _};
use crate::guest_network_composition::OwnerDial;

use overdrive_testing::placement;

placement!(host_pure);

const PORT: u16 = 8080;
/// Long enough that an `ended()` that is going to resolve has resolved (paused
/// time advances when every task is idle), short enough to be a bounded wait.
const NOT_ENDED_WITHIN: Duration = Duration::from_secs(30);

async fn serving(seed: u64, name: &str) -> (Composition, Lease, GuestConnKey) {
    let c = Composition::booted(seed).await;
    let (lease, session) = c.active_lease(name, &[PORT]).await;
    (c, lease, session)
}

fn watch_of(c: &Composition, alloc: &AllocationId) -> AllocationLeaseWatch {
    c.owner.watch_lease(alloc)
}

/// `true` when `ended()` resolves within `NOT_ENDED_WITHIN` of paused time.
async fn resolves(watch: &AllocationLeaseWatch) -> bool {
    tokio::time::timeout(NOT_ENDED_WITHIN, watch.ended()).await.is_ok()
}

/// DD-10 / C4 / G-2 / Quint `service_stop_idle_session`, A-LEASEWATCH: the
/// watch wakes when the allocation's lease is retired although no stream call
/// is pending: the tunnel's stream is paired and idle (nothing reads or
/// writes), so only the lease fact can tell the session its allocation ended.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn retiring_the_lease_wakes_the_watch_with_no_stream_call_pending() {
    let (c, lease, session) = serving(1_000, "watch-idle").await;
    let watch = watch_of(&c, &lease.alloc);
    assert!(!watch.is_ended(), "an Active lease reads not ended");

    // A paired, idle stream: the operator's tunnel with nothing in flight.
    let owner = Arc::clone(&c.owner);
    let alloc = lease.alloc.clone();
    let dial = tokio::spawn(async move {
        owner.dial_allocation(&alloc, ListenPort::new(PORT).expect("port")).await
    });
    c.settle().await;
    c.guest_sends(session, ControlMessage::Paired { flow: c.dial_flow(0) });
    c.settle().await;
    let _idle_stream = dial.await.expect("the dial task ran").expect("the dial pairs");

    let waiting = {
        let watch = watch.clone();
        tokio::spawn(async move { watch.ended().await })
    };
    c.settle().await;
    assert!(!waiting.is_finished(), "ended() stays pending while the lease is Active");

    assert!(c.pool.retire(&lease.alloc), "the stop path's step 1: Active to Retiring");
    c.settle().await;
    assert!(waiting.is_finished(), "ended() resolves on the retire alone, no teardown yet");
    assert!(watch.is_ended());
}

/// C4 monotone: once the watch reads ended it stays ended through the rest of
/// the stop path (teardown, release) and for a later clone; an allocation id
/// is never re-leased, so nothing makes it Active again.
///
/// Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn the_watch_stays_ended_through_teardown_and_release() {
    let (c, lease, _session) = serving(1_001, "watch-monotone").await;
    let watch = watch_of(&c, &lease.alloc);
    assert!(!watch.is_ended());

    assert!(c.pool.retire(&lease.alloc));
    assert!(watch.is_ended(), "Retiring is not Active");
    c.owner.teardown(&lease.plan).await.expect("teardown");
    c.settle().await;
    assert!(watch.is_ended(), "teardown does not revive it");
    c.pool.release(&lease.alloc);
    c.settle().await;
    assert!(watch.is_ended(), "release does not revive it");
    assert!(watch_of(&c, &lease.alloc).is_ended(), "a later watch reads ended at once");
    assert!(watch.clone().is_ended(), "a clone reads the same fact");
    assert!(resolves(&watch).await, "ended() resolves at once once ended");
}

/// C4 edge cases: an allocation whose lease is already Retiring, released
/// (absent) or never granted reads ended at the moment the watch is taken, and
/// `ended()` resolves immediately.
///
/// Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_lease_already_retired_released_or_never_granted_reads_ended_at_once() {
    let (c, retiring, _s1) = serving(1_002, "watch-retiring").await;
    let (released, _s2) = c.active_lease("watch-released", &[PORT]).await;
    assert!(c.pool.retire(&retiring.alloc));
    assert!(c.pool.retire(&released.alloc));
    c.owner.teardown(&released.plan).await.expect("teardown");
    c.pool.release(&released.alloc);
    c.settle().await;
    let never = AllocationId::new("watch-never-granted").expect("allocation id");

    for (label, alloc) in
        [("retiring", &retiring.alloc), ("released", &released.alloc), ("never granted", &never)]
    {
        let watch = watch_of(&c, alloc);
        assert!(watch.is_ended(), "{label}: ended at the moment the watch is taken");
        assert!(resolves(&watch).await, "{label}: ended() resolves at once");
    }
}

/// C4: an unbound owner dial (before the boot composes the owner) and a dial
/// whose owner was dropped serve no allocation, so their watch reads ended.
///
/// Contract shape: unbounded-preservation. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn an_unbound_or_dropped_owner_dial_reads_ended() {
    let alloc = AllocationId::new("watch-unbound").expect("allocation id");

    let unbound = OwnerDial::unbound();
    let watch = unbound.watch_lease(&alloc);
    assert!(watch.is_ended(), "no owner is bound");
    assert!(resolves(&watch).await);

    let c = Composition::booted(1_003).await;
    let (lease, _session) = c.active_lease("watch-dropped", &[PORT]).await;
    let bound = OwnerDial::unbound();
    bound.bind(&c.owner);
    let watch = bound.watch_lease(&lease.alloc);
    assert!(!watch.is_ended(), "the bound owner serves the Active lease");
    drop(c);
    assert!(watch.is_ended(), "the owner is dropped");
    assert!(resolves(&watch).await);
}

/// C4 keyed by allocation: retiring a sibling allocation's lease does not end
/// this allocation's watch, and `ended()` stays pending; retiring its own does.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_sibling_allocations_retire_does_not_end_the_watch() {
    let (c, mine, _s1) = serving(1_004, "watch-mine").await;
    let (sibling, _s2) = c.active_lease("watch-sibling", &[PORT]).await;
    let watch = watch_of(&c, &mine.alloc);

    assert!(c.pool.retire(&sibling.alloc));
    c.owner.teardown(&sibling.plan).await.expect("teardown");
    c.pool.release(&sibling.alloc);
    c.settle().await;
    assert!(!watch.is_ended(), "the sibling's retire is not this allocation's end");
    assert!(!resolves(&watch).await, "ended() stays pending");

    assert!(c.pool.retire(&mine.alloc));
    c.settle().await;
    assert!(watch.is_ended(), "its own retire ends it");
}

/// C4: a watch outlives the stream and the session: the tunnel's stream is
/// dropped (the session ended) and the control session's guest closes, yet
/// the watch of the still-Active lease reads not ended, and still ends on the
/// retire.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
#[should_panic(expected = "RED scaffold")]
async fn a_watch_outlives_the_stream_that_was_dialled_after_it() {
    let (c, lease, session) = serving(1_005, "watch-outlives").await;
    let watch = watch_of(&c, &lease.alloc);

    let owner = Arc::clone(&c.owner);
    let alloc = lease.alloc.clone();
    let dial = tokio::spawn(async move {
        owner.dial_allocation(&alloc, ListenPort::new(PORT).expect("port")).await
    });
    c.settle().await;
    c.guest_sends(session, ControlMessage::Paired { flow: c.dial_flow(0) });
    c.settle().await;
    let stream = dial.await.expect("the dial task ran").expect("the dial pairs");
    drop(stream);
    c.settle().await;
    assert!(!watch.is_ended(), "the stream's end does not end the lease fact");

    assert!(c.pool.retire(&lease.alloc));
    assert!(watch.is_ended());
}
