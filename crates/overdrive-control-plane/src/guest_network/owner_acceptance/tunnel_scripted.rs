//! Operator TCP tunnel, server side end to end against a scripted guest
//! (feature `operator-tcp-tunnel`, C2, C3, C5, C6; US-OTT-1, US-OTT-2,
//! US-OTT-3; Quint runs `bulk_both_ways_completes`, `client_half_close_first`,
//! `guest_half_close_first`, `guest_reset_mid_transfer`, `service_stop_mid_transfer`,
//! `serve_shutdown_mid_transfer`, `early_responder_no_reader`,
//! `replaced_between_select_and_dial`). Tier 1, default lane.
//!
//! The production `GET /v1/workloads/{id}/tunnel` route, handler, supervisor
//! and `AppState` are composed as `run_server` composes them; the one driven
//! port under test, the by-allocation guest dial, is `SimSharedGuestNetworkOwner`
//! (`SimGuestStreamDial` scripting API). The operator is the wire client of
//! [`super::tunnel_harness`]: real HTTP/1.1 upgrade over an in-memory
//! connection and the pub frame codec. The test reads and drives the guest
//! through the `SimDial` handle (what the host sent, its half-close, reply
//! bytes, half-close, reset, the owner's abort); no production effect is
//! installed by the test.
//!
//! Each test runs the same body over several seeds and prints the seed it is
//! on, so a failure names the seed to replay (`.claude/rules/testing.md`
//! § "Seeding and reproducibility"); payload sizes derive from the seed.
//!
//! Every test runs unmarked: the route, handler and supervisor are implemented.
//! A panic in the server's connection task is re-raised where the body first
//! needs the response.

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use overdrive_core::guest_transport::dial::{GuestAllocationDial, GuestDialError, GuestStreamEnd};
use overdrive_core::guest_transport::wire::ControlMessage;
use overdrive_core::id::AllocationId;
use overdrive_core::net::ListenPort;
use overdrive_core::traits::GuestAttachmentLease;
use overdrive_core::traits::observation_store::AllocState;
use overdrive_sim::adapters::guest_network::SimSharedGuestNetworkOwner;
use overdrive_sim::adapters::guest_stream_dial::{SimDial, SimDialScript};

use super::tunnel_harness::{Seen, WireClient};
use super::tunnel_route::{BOX, Fixture, PORT, fixture, seed_row, seed_running, seed_service};
use crate::guest_network::GuestNetworkProvisioner as _;
use crate::tunnel::session::TUNNEL_END_WRITE_DEADLINE;
use crate::tunnel::wire::{TunnelEnd, TunnelFrame};

use overdrive_testing::placement;

placement!(host_pure);

const SEEDS: [u64; 3] = [7, 2024, 31_337];
const NAME: &str = "scripted-instance";

struct World {
    f: Fixture,
    sim: Arc<SimSharedGuestNetworkOwner>,
    alloc: AllocationId,
    port: ListenPort,
}

impl World {
    /// The production composition with one Running Service instance whose
    /// guest is scripted to accept and keep its direction open.
    async fn new(seed: u64) -> Self {
        eprintln!("tunnel scripted-guest seed={seed}");
        let mut f = fixture(seed).await;
        seed_service(&f, BOX, &[PORT]).await;
        let alloc = AllocationId::new(NAME).expect("allocation id");
        seed_row(&f, &alloc, BOX, AllocState::Running, 1, Some(Ipv4Addr::new(10, 250, 0, 2))).await;
        let sim = Arc::new(SimSharedGuestNetworkOwner::default());
        f.state.guest_alloc_dial = Arc::clone(&sim) as Arc<dyn GuestAllocationDial>;
        let port = ListenPort::new(PORT).expect("port");
        sim.allocation_dial().script_allocation(
            &alloc,
            port,
            SimDialScript::AcceptOpen { reply: Vec::new() },
        );
        Self { f, sim, alloc, port }
    }

    /// The operator opens a tunnel and the guest accepts: the established
    /// client and the guest's handle on the connection.
    async fn established(&self) -> (WireClient, SimDial) {
        let mut client = WireClient::request(&self.f.state, BOX, PORT, None).await;
        self.f.c.settle().await;
        client.raise_server_panic().await;
        assert_eq!(client.status(), Some(101), "the guest paired, so the route upgrades");
        let guest = self
            .sim
            .allocation_dial()
            .dials_of_allocation(&self.alloc, self.port)
            .pop()
            .expect("the route dialled the selected instance");
        (client, guest)
    }

    /// The operator read `END` and closes its connection, as the CLI does
    /// (C1): the server's lingering read meets EOF and the permit drops.
    async fn closes(&self, client: WireClient) {
        client.vanish();
        self.f.c.settle().await;
    }

    /// Every frame the server has sent so far, in order, until nothing more is ready.
    async fn frames(&self, client: &mut WireClient) -> Vec<TunnelFrame> {
        let mut out = Vec::new();
        loop {
            self.f.c.settle().await;
            match client.try_frame() {
                Seen::Frame(frame) => out.push(frame),
                Seen::Eof | Seen::Nothing => return out,
            }
        }
    }
}

/// A payload whose length and bytes derive from the seed.
fn payload(seed: u64, base: usize) -> Vec<u8> {
    let len = base + usize::try_from(seed % 4_001).expect("small");
    (0..len).map(|i| u8::try_from((i as u64).wrapping_mul(seed) % 251).expect("byte")).collect()
}

fn data_of(frames: &[TunnelFrame]) -> Vec<u8> {
    frames
        .iter()
        .filter_map(|frame| match frame {
            TunnelFrame::Data(bytes) => Some(bytes.to_vec()),
            TunnelFrame::HalfClose | TunnelFrame::End(_) => None,
        })
        .flatten()
        .collect()
}

fn last_end(frames: &[TunnelFrame]) -> Option<TunnelEnd> {
    match frames.last() {
        Some(TunnelFrame::End(cause)) => Some(*cause),
        _ => None,
    }
}

/// US-OTT-2 / C3 rules 1-4 / Quint `bulk_both_ways_completes`,
/// `client_half_close_first`: bytes cross in both directions; the operator's
/// half-close reaches the guest as one half-close after all its bytes; the
/// guest's reply, then its half-close, reach the operator as `DATA` then
/// `HALF_CLOSE`; the session ends `END(Completed)` and releases everything.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn bytes_cross_both_ways_the_half_close_is_relayed_and_the_session_completes() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        assert_eq!(w.f.state.tunnels.live_count(), 1);

        let up = payload(seed, 9_000);
        for chunk in up.chunks(4_096) {
            client.send_data(chunk).await;
        }
        client.send(&TunnelFrame::HalfClose).await;
        w.f.c.settle().await;
        assert_eq!(guest.written(), up, "every operator byte reached the guest, in order");
        assert!(guest.host_half_closed(), "the operator's half-close reached the guest once");

        let down = payload(seed.wrapping_add(1), 9_000);
        assert!(guest.guest_send(&down));
        assert!(guest.guest_end(GuestStreamEnd::HalfClose));
        let frames = w.frames(&mut client).await;
        assert_eq!(data_of(&frames), down, "every guest byte reached the operator, in order");
        assert!(frames.contains(&TunnelFrame::HalfClose));
        assert_eq!(last_end(&frames), Some(TunnelEnd::Completed));
        assert!(
            guest.host_closed(),
            "both halves are dropped at END: the guest receives the close"
        );
        assert_eq!(
            w.f.state.tunnels.live_count(),
            1,
            "the permit is held through the lingering close until the operator closes"
        );
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0, "the permit is released");
    }
}

/// US-OTT-2 / DD-4 / Quint `early_responder_no_reader`: a guest that answers
/// at once and never reads still gets its whole reply to the operator, who
/// has sent bytes that the guest never consumed; the reply is not held behind
/// the operator's unread direction.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_early_responder_that_never_reads_still_delivers_its_whole_reply() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        let reply = payload(seed, 262_144);
        assert!(guest.guest_send(&reply));
        assert!(guest.guest_end(GuestStreamEnd::HalfClose));
        client.send_data(&payload(seed, 2_000)).await;
        let frames = w.frames(&mut client).await;
        assert_eq!(
            data_of(&frames),
            reply,
            "the reply arrives while the operator's data sits unread"
        );
        assert!(frames.contains(&TunnelFrame::HalfClose));
        client.send(&TunnelFrame::HalfClose).await;
        let rest = w.frames(&mut client).await;
        assert_eq!(last_end(&rest), Some(TunnelEnd::Completed));
    }
}

/// US-OTT-3 / C3 rule 4, 5 / Quint `guest_reset_mid_transfer`: a guest reset
/// after queued reply bytes flushes the bytes, then ends `END(GuestReset)`
/// and never `Completed`.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_guest_reset_flushes_the_queued_reply_then_ends_with_the_guest_reset_cause() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        let tail = payload(seed, 3_000);
        assert!(guest.guest_send(&tail));
        assert!(guest.guest_end(GuestStreamEnd::Abort));
        let frames = w.frames(&mut client).await;
        assert_eq!(data_of(&frames), tail, "the bytes queued before the reset are flushed first");
        assert_eq!(last_end(&frames), Some(TunnelEnd::GuestReset));
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0);
    }
}

/// C3 rules 4, 5: a guest failure seen while relaying the operator's bytes
/// still lets the reply queued in the guest's read half reach the operator
/// before `END(GuestReset)`.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_guest_write_failure_still_flushes_the_queued_reply_before_the_end() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        let tail = payload(seed, 3_000);
        assert!(guest.guest_send(&tail));
        assert!(guest.guest_end(GuestStreamEnd::Abort));
        client.send_data(&payload(seed, 500)).await;
        let frames = w.frames(&mut client).await;
        assert_eq!(data_of(&frames), tail, "the queued reply is flushed before END");
        assert_eq!(last_end(&frames), Some(TunnelEnd::GuestReset));
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0);
    }
}

/// C3 rules 3, 4: EOF on the operator's connection after its `HALF_CLOSE` ends
/// only the operator-to-guest direction; the guest's reply still arrives and
/// the session completes.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn operator_eof_after_half_close_leaves_the_guest_reply_flowing() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        client.send(&TunnelFrame::HalfClose).await;
        client.finish_sending().await;
        w.f.c.settle().await;
        assert_eq!(w.f.state.tunnels.live_count(), 1, "the session outlives the operator's EOF");
        let down = payload(seed, 2_000);
        assert!(guest.guest_send(&down));
        assert!(guest.guest_end(GuestStreamEnd::HalfClose));
        let frames = w.frames(&mut client).await;
        assert_eq!(data_of(&frames), down);
        assert_eq!(last_end(&frames), Some(TunnelEnd::Completed));
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0);
    }
}

/// US-OTT-3 / C6 / Quint `service_stop_mid_transfer`: the owner ending the
/// stream (a Service stop or replacement) ends the session `END(AllocationEnded)`
/// and releases the permit and the guest connection.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_owner_ending_the_stream_ends_the_session_with_the_allocation_ended_cause() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        client.send_data(&payload(seed, 500)).await;
        guest.owner_abort();
        let frames = w.frames(&mut client).await;
        assert_eq!(last_end(&frames), Some(TunnelEnd::AllocationEnded));
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0);
        assert!(guest.host_closed());
    }
}

/// US-OTT-3 / C5 / C6 / Quint `serve_shutdown_mid_transfer`: `serve`
/// shutting down ends a live session `END(ServeShutdown)`, the supervisor's
/// `shutdown` returns with no session live, and a request after it is refused
/// `Unavailable` (503) with no dial.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn serve_shutdown_ends_a_live_session_with_the_serve_shutdown_cause() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        let dials_before = w.sim.allocation_dial().dial_count();
        let tunnels = Arc::clone(&w.f.state.tunnels);
        let draining = tokio::spawn(async move { tunnels.shutdown().await });
        let frames = w.frames(&mut client).await;
        assert_eq!(
            w.f.state.tunnels.live_count(),
            1,
            "the stage waits while the session lingers on the operator's open connection"
        );
        w.closes(client).await;
        draining.await.expect("shutdown does not panic");
        assert_eq!(last_end(&frames), Some(TunnelEnd::ServeShutdown));
        assert_eq!(w.f.state.tunnels.live_count(), 0, "shutdown returns with no session live");
        assert!(guest.host_closed());

        let mut late = WireClient::request(&w.f.state, BOX, PORT, None).await;
        w.f.c.settle().await;
        assert_eq!(late.status(), Some(503));
        assert_eq!(late.refusal().expect("a typed refusal").error, "tunnel_unavailable");
        assert_eq!(
            w.sim.allocation_dial().dial_count(),
            dials_before,
            "a refused request dials nothing"
        );
    }
}

/// US-OTT-4 / boundary 2 / Quint `replaced_between_select_and_dial`: the
/// instance the handler selected stops serving while its dial is in flight;
/// the owner answers `NotServing`, the request is refused `InstanceNotServing`
/// (409) before any `101`, and no permit is left.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_instance_replaced_between_selection_and_dial_is_refused_not_served() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        w.sim.allocation_dial().script_allocation(&w.alloc, w.port, SimDialScript::Pending);
        let mut client = WireClient::request(&w.f.state, BOX, PORT, None).await;
        w.f.c.settle().await;
        client.raise_server_panic().await;
        assert_eq!(w.f.state.tunnels.live_count(), 1, "the session is admitted before the dial");
        assert_eq!(client.status(), None, "no response while the dial is in flight");

        assert!(w.sim.allocation_dial().answer_pending_allocation(
            &w.alloc,
            w.port,
            SimDialScript::Refuse(GuestDialError::NotServing),
        ));
        w.f.c.settle().await;
        assert_eq!(client.status(), Some(409));
        assert_eq!(client.refusal().expect("a typed refusal").error, "tunnel_instance_not_serving");
        assert_eq!(w.f.state.tunnels.live_count(), 0);
    }
}

/// US-OTT-3 / C6 / C7 `serve` shutdown ordering: the `tunnels` stage of
/// `ServerHandle::shutdown` runs `TunnelSupervisor::shutdown()` before the
/// guest-flow owner stops, so a live session ends `END(ServeShutdown)` while
/// its allocation's lease is still Active, and the session's own release,
/// not the owner's teardown of the lease, frees the flow slot.
///
/// A `ServerHandle` is built only by `boot_server`, whose composition needs
/// the `integration-tests` rig and no accessor reaches its `AppState`, so the
/// default lane drives the stage's own call, `AppState::tunnels.shutdown()`,
/// over the production owner and a scripted guest control session; the
/// stage's position ahead of the owner stop in `ServerHandle::shutdown` is
/// the step that adds the stage, and the through-`serve` form is the CLI
/// guest-lane test `shutting_down_serve_ends_an_open_tunnel_with_the_serve_shutdown_cause`.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_tunnels_stage_ends_a_live_session_before_the_owner_tears_its_lease_down() {
    for seed in SEEDS {
        eprintln!("tunnel serve-shutdown ordering seed={seed}");
        let f = fixture(seed).await;
        seed_service(&f, BOX, &[PORT]).await;
        let (lease, session) = f.c.active_lease("tunnel-shutdown", &[PORT]).await;
        seed_running(&f, &lease, BOX, 1).await;

        // The operator opens the tunnel; the scripted guest pairs the dial.
        let mut client = WireClient::request(&f.state, BOX, PORT, None).await;
        f.c.settle().await;
        client.raise_server_panic().await;
        let dials = f.c.io.dials();
        let flow =
            dials.first().and_then(|d| d.request).expect("the route dialled the guest").flow();
        f.c.guest_sends(session, ControlMessage::Paired { flow });
        f.c.settle().await;
        assert_eq!(client.status(), Some(101), "the guest paired, so the route upgrades");
        assert_eq!(f.state.tunnels.live_count(), 1);
        assert_eq!(f.c.observe().await.cids[&lease.cid].held_flows, 1);

        // The `tunnels` stage: the supervisor's shutdown, owner still serving.
        let tunnels = Arc::clone(&f.state.tunnels);
        let stage = tokio::spawn(async move { tunnels.shutdown().await });
        let mut frames = Vec::new();
        loop {
            f.c.settle().await;
            match client.try_frame() {
                Seen::Frame(frame) => frames.push(frame),
                Seen::Eof | Seen::Nothing => break,
            }
        }
        // The CLI closes its connection when it reads END; the stage waits for it.
        client.vanish();
        f.c.settle().await;
        stage.await.expect("the tunnels stage does not panic");
        assert_eq!(
            last_end(&frames),
            Some(TunnelEnd::ServeShutdown),
            "ended by the stage, not the owner"
        );
        assert_eq!(f.state.tunnels.live_count(), 0, "the stage returns with no session live");
        let leases = f.c.pool.lease_observation().leases;
        assert!(
            matches!(
                leases.get(&lease.alloc).map(crate::guest_network::GuestLeaseView::state),
                Some(GuestAttachmentLease::Admitted)
            ),
            "the owner has not yet torn the lease down when the stage returns"
        );
        assert_eq!(
            f.c.observe().await.cids[&lease.cid].held_flows,
            0,
            "the session's own release freed the slot before the owner stops"
        );

        // The owner stops only after the stage.
        assert!(f.c.pool.retire(&lease.alloc));
        f.c.owner.teardown(&lease.plan).await.expect("the owner tears the lease down");
        f.c.settle().await;
        // The owner's teardown removed the CID's entry: no entry means no held flows.
        assert_eq!(
            f.c.observe().await.cids.get(&lease.cid).map_or(0, |cid| cid.held_flows),
            0,
            "nothing is held once the owner has torn the lease down"
        );
    }
}

// ---------------------------------------------------------------------------
// DD-10 / DD-11: the end cause comes from the owner's lease fact
// ---------------------------------------------------------------------------
//
// A Service stop retires the allocation's lease first (C6 step 1), then the
// guest reacts to the stop (half-close, reset), then the owner aborts what is
// still pending. These tests play that order through the sim guest's handle
// (`SimGuestStreamDial::retire_allocation_lease`, then the guest events, then
// `SimDial::owner_abort` where the stop path issues it). The conductor must
// select on the lease watch even when no stream call is pending, and sample
// it on any guest terminal event (C3 rule 4).

/// The operator-observable bound of an ending (C6): the conductor's one `END`
/// deadline from its first observation of the terminal event.
const WITHIN_THE_BOUND: Duration = TUNNEL_END_WRITE_DEADLINE;

/// US-OTT-3 / C3 rule 4 / C6 / DD-10, DD-11 / Quint `service_stop_idle_session`:
/// an idle session, the guest having half-closed on the stop's SHUTDOWN and no
/// stream call pending, ends `END(AllocationEnded)` on the lease fact alone,
/// within the bound; it is never `Completed` and never left open.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_idle_session_ends_allocation_ended_when_its_lease_is_retired() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        let reply = payload(seed, 1_000);
        assert!(guest.guest_send(&reply));
        let before = w.frames(&mut client).await;
        assert_eq!(data_of(&before), reply, "the reply reached the operator before the stop");
        assert_eq!(last_end(&before), None, "the session is live and idle");

        w.sim.allocation_dial().retire_allocation_lease(&w.alloc);
        assert!(guest.guest_end(GuestStreamEnd::HalfClose), "the guest half-closes on SHUTDOWN");
        w.f.c.advance(WITHIN_THE_BOUND).await;
        let after = w.frames(&mut client).await;
        assert_eq!(
            last_end(&after),
            Some(TunnelEnd::AllocationEnded),
            "an idle session ends AllocationEnded on the lease fact alone (got {after:?})"
        );
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0, "the permit is released");
        assert!(guest.host_closed(), "both halves are dropped");
    }
}

/// US-OTT-3 / C3 rule 4 / DD-10 / Quint `service_stop_idle_session`: a session
/// with no guest event at all (the guest has not reacted to the stop yet) ends
/// `END(AllocationEnded)` as soon as the lease is retired, within the bound.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_retired_lease_ends_the_session_with_no_guest_event_at_all() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        w.sim.allocation_dial().retire_allocation_lease(&w.alloc);
        w.f.c.advance(WITHIN_THE_BOUND).await;
        let frames = w.frames(&mut client).await;
        assert_eq!(
            last_end(&frames),
            Some(TunnelEnd::AllocationEnded),
            "a retired lease ends the session with no guest event (got {frames:?})"
        );
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0);
        assert!(guest.host_closed());
    }
}

/// US-OTT-3 / C3 rule 4 / C6 / DD-10, DD-11 / Quint `service_stop_mid_transfer`:
/// a guest reset the stop causes arrives with the lease already retired; the
/// queued reply is flushed, then the cause is `AllocationEnded`, never
/// `GuestReset`.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_guest_reset_after_the_lease_retired_ends_allocation_ended_not_guest_reset() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        client.send_data(&payload(seed, 500)).await;
        let tail = payload(seed, 3_000);
        assert!(guest.guest_send(&tail));
        w.sim.allocation_dial().retire_allocation_lease(&w.alloc);
        assert!(guest.guest_end(GuestStreamEnd::Abort));
        let frames = w.frames(&mut client).await;
        assert_eq!(data_of(&frames), tail, "the queued reply is flushed before END");
        assert_eq!(
            last_end(&frames),
            Some(TunnelEnd::AllocationEnded),
            "a reset after the retire is AllocationEnded, not GuestReset (got {:?})",
            last_end(&frames)
        );
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0);
    }
}

/// C3 rule 4 / DD-10: both directions half-closed would be `Completed`, but the
/// lease was non-Active at the conductor's first observation, so the cause is
/// `AllocationEnded`: `Completed` is sent only with the lease Active.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn both_directions_closed_after_the_lease_retired_is_not_completed() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        w.sim.allocation_dial().retire_allocation_lease(&w.alloc);
        client.send(&TunnelFrame::HalfClose).await;
        assert!(guest.guest_end(GuestStreamEnd::HalfClose));
        let frames = w.frames(&mut client).await;
        assert_eq!(
            last_end(&frames),
            Some(TunnelEnd::AllocationEnded),
            "both halves closed after the retire is AllocationEnded, not Completed (got {:?})",
            last_end(&frames)
        );
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0);
    }
}

/// C3 rule 4 / DD-10, the lease fact is keyed by allocation: with the lease
/// still Active (a sibling allocation retired, not this one) a guest reset
/// stays `END(GuestReset)`: a guest crash is a platform fault, not a stop.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_guest_reset_with_the_lease_still_active_stays_guest_reset() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        let sibling = AllocationId::new("scripted-sibling").expect("allocation id");
        w.sim.allocation_dial().retire_allocation_lease(&sibling);
        let tail = payload(seed, 2_000);
        assert!(guest.guest_send(&tail));
        assert!(guest.guest_end(GuestStreamEnd::Abort));
        let frames = w.frames(&mut client).await;
        assert_eq!(data_of(&frames), tail);
        assert_eq!(last_end(&frames), Some(TunnelEnd::GuestReset));
    }
}

/// C3 rule 4 / DD-10: with the lease still Active (a sibling retired) a clean
/// guest close, after the operator's own half-close, is `END(Completed)`.
///
/// Contract shape: bounded-change. Tier 1.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_clean_guest_close_with_the_lease_still_active_stays_completed() {
    for seed in SEEDS {
        let w = World::new(seed).await;
        let (mut client, guest) = w.established().await;
        let sibling = AllocationId::new("scripted-sibling").expect("allocation id");
        w.sim.allocation_dial().retire_allocation_lease(&sibling);
        client.send(&TunnelFrame::HalfClose).await;
        assert!(guest.guest_end(GuestStreamEnd::HalfClose));
        let frames = w.frames(&mut client).await;
        assert_eq!(last_end(&frames), Some(TunnelEnd::Completed));
        w.closes(client).await;
        assert_eq!(w.f.state.tunnels.live_count(), 0);
    }
}
