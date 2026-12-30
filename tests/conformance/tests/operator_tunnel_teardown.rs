//! US-OTT-3 of `operator-tcp-tunnel`: an open tunnel ends with a named cause when the Service
//! stops, the guest resets, or the server shuts down; a guest's orderly close is not a platform
//! fault; nothing is left behind.
//!
//! Tier 3, guest group `cgroup-default` (profile `nested`): the production server in a guest, a
//! real Cloud Hypervisor guest running `tunnel-peer`, and `UpgradeClient` over HTTP/1 upgrade.
//! The bound asserted is the operator-observable one of C6: an open tunnel ends within ten
//! seconds of the Service stop reaching Terminated. The operator-facing text of each ending is
//! the CLI's, pinned in `overdrive-cli`'s tests.
//!
//! **Cause discipline.** The `END` cause is the first terminal event the server's conductor
//! observes (C3 rule 4); the guest-reset case asserts the pinned cause `GuestReset` for a guest
//! kernel crash (C6), the stop case the single cause `AllocationEnded` (DD-3 consequence).
//!
//! Lane: `integration-tests`, `cargo xtask metal run --`.

#![cfg(feature = "integration-tests")]
#![allow(
    clippy::expect_used,
    clippy::missing_panics_doc,
    clippy::unwrap_used,
    reason = "a guest case fails fast with a named precondition, like an integration test"
)]
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::time::{Duration, Instant};

use overdrive_control_plane::api::AllocStateWire;
use overdrive_control_plane::tunnel::wire::TunnelEnd;
use overdrive_system_conformance::guest_lane::{GuestLane, alloc_of, hypervisor_of};
use overdrive_system_conformance::tunnel_client::{
    END_BOUND, Ending, TUNNEL_PORT, deploy_peer, established_with_port, listening_sockets,
    wait_established_equals, wait_listening, within,
};
use overdrive_testing::guest_app::tunnel_peer;
use overdrive_testing::overdrive_test;

const STREAM_BYTES: u64 = 1 << 30;

/// The failure a Service stop that leaves the open tunnel not ended with `AllocationEnded`
/// reports, whichever way it goes wrong (hang, other cause, clean close).
const STOP_NOT_ENDED: &str = "a Service stop did not end the open tunnel with AllocationEnded";

/// US-OTT-3 AC 1 (K3, D7): a Service stop ends an open mid-transfer tunnel within the bound with
/// the single cause `AllocationEnded`. Bytes delivered before the end are an exact prefix of the
/// guest's stream. After the end the universe is back to baseline: no new listener, no
/// established connection to the server beyond the baseline, no VMM.
/// Quint run: `service_stop_mid_transfer`. Tier 3; placement guest `cgroup-default`. Contract
/// shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_the_service_ends_an_open_tunnel_with_the_allocation_ended_cause_within_the_bound()
{
    let lane = GuestLane::boot("tunnel-stop").await;
    let client = lane.upgrade_client();
    let alloc = deploy_peer(&lane, "tunnel-stop").await;
    let port = client.serve_port();
    let listening_before = listening_sockets();
    let established_before = established_with_port(port);

    let mut session = client.connect("tunnel-stop", TUNNEL_PORT, None).await;
    session.send_data(&tunnel_peer::bulk(STREAM_BYTES)).await.expect("send the command");
    let first = session.read_exactly(1024 * 1024).await;
    assert_eq!(first, tunnel_peer::guest_stream("tunnel-stop", first.len()), "bytes flow");

    lane.stop("tunnel-stop").await;
    lane.wait_rows("tunnel-stop", Duration::from_secs(60), "a Terminated allocation", |rows| {
        rows.iter().any(|r| alloc_of(r) == alloc && r.state == AllocStateWire::Terminated)
    })
    .await;
    let terminated_at = Instant::now();

    let (tail, ending) = session.read_until_end(END_BOUND, STOP_NOT_ENDED).await;
    assert!(
        terminated_at.elapsed() <= END_BOUND,
        "ended {:?} after Terminated",
        terminated_at.elapsed()
    );
    assert_eq!(ending, Ending::Ended(TunnelEnd::AllocationEnded), "{STOP_NOT_ENDED}");
    let received = [first.as_slice(), tail.as_slice()].concat();
    assert_eq!(
        received,
        tunnel_peer::guest_stream("tunnel-stop", received.len()),
        "everything the stream carried before the end is an exact prefix of the guest's stream"
    );

    assert!(hypervisor_of(&alloc).is_none(), "no VMM remains");
    assert_eq!(listening_sockets(), listening_before, "no listener was left behind");
    assert_eq!(
        wait_established_equals(port, &established_before, Duration::from_secs(10)).await,
        established_before,
        "no connection to the server was left behind"
    );
    lane.shutdown().await;
}

/// US-OTT-3 AC 1, serve side (D7): a graceful shutdown of the server ends an open tunnel whose
/// operator is reading, with the cause `ServeShutdown`, and the shutdown itself returns within
/// the bound (the tunnel stage never leaves a session live).
/// Quint run: `serve_shutdown_mid_transfer`. Tier 3; placement guest `cgroup-default`. Contract
/// shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutting_down_serve_ends_an_open_tunnel_with_the_serve_shutdown_cause() {
    let lane = GuestLane::boot("tunnel-down").await;
    let client = lane.upgrade_client();
    deploy_peer(&lane, "tunnel-down").await;

    let mut session = client.connect("tunnel-down", TUNNEL_PORT, None).await;
    session.send_data(&tunnel_peer::request("tunnel-down")).await.expect("send the request");
    let _ = session.read_exactly(tunnel_peer::response("tunnel-down").len()).await;

    let started = Instant::now();
    let shutdown = tokio::spawn(async move { lane.shutdown().await });
    let (_, ending) =
        session.read_until_end(END_BOUND, "the open tunnel to end at the server shutdown").await;
    assert_eq!(ending, Ending::Ended(TunnelEnd::ServeShutdown));
    within(END_BOUND, "serve's shutdown returning", async {
        shutdown.await.expect("the shutdown task");
    })
    .await;
    assert!(started.elapsed() <= END_BOUND * 2, "shutdown and end together stay bounded");
}

/// US-OTT-3 / C3 rules 5 and 6: the server shuts down while the operator's side is not being
/// read, so queued data cannot flush within the one-second end deadline. The server drops the
/// connection without an `END`; the server's shutdown still returns within the bound; the
/// operator's side sees the stream end with no `END` once it reads on (never a false
/// `Completed`, never a hang). The CLI's mapping of that ending to `ConnectionLost` is
/// `a_scripted_upgrade_then_drop_maps_to_connection_lost` in `overdrive-cli`.
/// Quint run: `serve_shutdown_client_stalled`. Tier 3; placement guest `cgroup-default`.
/// Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutting_down_serve_with_a_stalled_operator_drops_the_connection_and_reports_connection_lost()
 {
    let lane = GuestLane::boot("tunnel-stall").await;
    let client = lane.upgrade_client();
    deploy_peer(&lane, "tunnel-stall").await;

    let mut session = client.connect("tunnel-stall", TUNNEL_PORT, None).await;
    session.send_data(&tunnel_peer::bulk(STREAM_BYTES)).await.expect("send the command");
    // The stream is deliberately not read: the guest's stream backs up toward the operator.
    tokio::time::sleep(Duration::from_secs(3)).await;

    within(END_BOUND * 2, "serve's shutdown returning although the operator never reads", async {
        lane.shutdown().await;
    })
    .await;

    // Now the operator reads on: the stream ends without an END.
    let (_, ending) =
        session.read_until_end(END_BOUND, "the stream to end once the operator reads on").await;
    assert_eq!(ending, Ending::Dropped, "the connection is dropped with no END frame");
}

/// US-OTT-3 AC 2 (D7, K5): the guest closes first and orderly (it replies and closes). That is a
/// guest-initiated close, not a platform fault: the operator receives the guest's bytes, then the
/// session completes `Completed` once the operator's direction also ended.
/// Quint run: `guest_half_close_first`. Tier 3; placement guest `cgroup-default`. Contract
/// shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_guest_that_closes_first_is_not_reported_as_a_platform_fault() {
    let lane = GuestLane::boot("tunnel-bye").await;
    let client = lane.upgrade_client();
    deploy_peer(&lane, "tunnel-bye").await;

    let mut session = client.connect("tunnel-bye", TUNNEL_PORT, None).await;
    session.send_data(tunnel_peer::CLOSE).await.expect("send the command");
    let bye = session.read_exactly(tunnel_peer::BYE.len()).await;
    assert_eq!(bye, tunnel_peer::BYE);
    session.half_close().await.expect("end the operator's direction");
    let (rest, ending) = session.read_until_end(END_BOUND, "the session to complete").await;
    assert_eq!(
        ending,
        Ending::Ended(TunnelEnd::Completed),
        "the guest's orderly close completes the session"
    );
    assert!(rest.is_empty());
    lane.stop("tunnel-bye").await;
    lane.shutdown().await;
}

/// US-OTT-3 (C6): the guest kernel crashes mid-session. The guest reset ends the VMM and resets
/// the host's vsock flow; the operator's tunnel ends with the cause `GuestReset` (a guest fault
/// named as such), not `Completed` and not `AllocationEnded`, within the bound.
/// Quint run: `guest_reset_mid_transfer`. Tier 3 (real vsock reset on VMM exit,
/// `vhost/vsock.c:721-768 @ v7.0`); placement guest `cgroup-default`. Contract shape:
/// bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_guest_kernel_crash_ends_the_tunnel_with_the_guest_reset_cause() {
    let lane = GuestLane::boot("tunnel-crash").await;
    let client = lane.upgrade_client();
    let alloc = deploy_peer(&lane, "tunnel-crash").await;

    let mut session = client.connect("tunnel-crash", TUNNEL_PORT, None).await;
    session.send_data(tunnel_peer::CRASH).await.expect("send the command");
    let (rest, ending) =
        session.read_until_end(Duration::from_secs(60), "the crashed guest's tunnel to end").await;
    assert_eq!(ending, Ending::Ended(TunnelEnd::GuestReset));
    assert!(rest.is_empty(), "nothing but tunnel bytes on the stream");
    assert!(
        overdrive_testing::vmm_process::wait_process_gone(
            hypervisor_of(&alloc).map_or(0, |(pid, _)| pid),
            Duration::from_secs(30)
        )
        .await,
        "the guest reset ended the VMM"
    );
    lane.stop("tunnel-crash").await;
    lane.shutdown().await;
}

/// US-OTT-3 AC 3: after an ending, nothing is left and a new tunnel works after `workload
/// restart` and the new instance running. Compares the universes (listening sockets, established
/// connections to the server) before the first session and after the ending, then opens a new
/// session against the replacement instance.
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_left_after_an_ending_and_a_new_tunnel_works_after_restart() {
    let lane = GuestLane::boot("tunnel-again").await;
    let client = lane.upgrade_client();
    let alloc = deploy_peer(&lane, "tunnel-again").await;
    let port = client.serve_port();
    let listening_before = listening_sockets();
    let established_before = established_with_port(port);

    let mut session = client.connect("tunnel-again", TUNNEL_PORT, None).await;
    session.send_data(&tunnel_peer::request("tunnel-again")).await.expect("send the request");
    let _ = session.read_exactly(tunnel_peer::response("tunnel-again").len()).await;
    lane.stop("tunnel-again").await;
    let (_, ending) = session.read_until_end(Duration::from_secs(60), STOP_NOT_ENDED).await;
    assert_eq!(ending, Ending::Ended(TunnelEnd::AllocationEnded), "{STOP_NOT_ENDED}");
    assert_eq!(listening_sockets(), listening_before);
    assert_eq!(
        wait_established_equals(port, &established_before, Duration::from_secs(10)).await,
        established_before
    );

    lane.restart("tunnel-again").await;
    let next = lane
        .wait_rows("tunnel-again", Duration::from_secs(120), "a new Running instance", |rows| {
            rows.iter().any(|r| alloc_of(r) != alloc && r.state == AllocStateWire::Running)
        })
        .await
        .iter()
        .find(|r| alloc_of(r) != alloc && r.state == AllocStateWire::Running)
        .map(alloc_of)
        .expect("the new instance");
    wait_listening(&lane, &next, TUNNEL_PORT).await;

    let mut again = client.connect("tunnel-again", TUNNEL_PORT, None).await;
    again.send_data(&tunnel_peer::request("tunnel-again")).await.expect("send the request");
    let reply = again.read_exactly(tunnel_peer::response("tunnel-again").len()).await;
    assert_eq!(reply, tunnel_peer::response("tunnel-again"));
    again.half_close().await.expect("end the operator's direction");
    let (_, ending) = again.read_until_end(END_BOUND, "the new session to complete").await;
    assert_eq!(ending, Ending::Ended(TunnelEnd::Completed));
    lane.stop("tunnel-again").await;
    lane.shutdown().await;
}
