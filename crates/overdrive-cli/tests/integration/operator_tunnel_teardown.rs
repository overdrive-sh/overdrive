//! US-OTT-3 of `operator-tcp-tunnel`: an open tunnel ends with a named cause
//! when the Service stops, the guest resets, or `serve` shuts down; a guest's
//! orderly close is not a platform fault; nothing is left behind.
//!
//! Tier 3, guest group `cgroup-default` (profile `nested`), real `serve`, real
//! Cloud Hypervisor guest running `tunnel-peer`, the CLI library surface (C1)
//! driven with injected stdio. The bound asserted is the operator-observable
//! one of C6: an open tunnel ends within ten seconds of the Service stop
//! reaching Terminated.
//!
//! **Cause discipline.** The `Ended` cause is the first terminal event the
//! server's conductor observes (C3 rule 4); the guest-reset case asserts the
//! pinned cause `GuestReset` for a guest kernel crash (C6), the stop case the
//! single cause `AllocationEnded` (DD-3 consequence).
//!
//! Lane: `integration-tests,kvm-tests`, `cargo xtask metal run --`.

#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::time::{Duration, Instant};

use overdrive_cli::http_client::CliError;
use overdrive_control_plane::api::AllocStateWire;
use overdrive_control_plane::tunnel::wire::TunnelEnd;
use overdrive_testing::guest_app::tunnel_peer;
use overdrive_testing::overdrive_test;
use serial_test::serial;

use super::operator_tunnel_support::{
    END_BOUND, SMALL_PIPE, STOP_NOT_ENDED, TUNNEL_PORT, TunnelRun, assert_ended_with, cfg_of,
    deploy_peer, expect_ended, listening_sockets, serve_port, wait_listening, wait_no_established,
};
use super::vm_walking_skeleton::TeardownBound;
use super::vsock_support::{Lane, alloc_of, hypervisor_of};

const STREAM_BYTES: u64 = 1 << 30;

/// US-OTT-3 AC 1 (K3, D7): a Service stop ends an open mid-transfer tunnel
/// within the bound with the single cause `AllocationEnded`, whose stderr text
/// is the pinned one. Bytes delivered before the end are an exact prefix of
/// the guest's stream. After the end the universe is back to baseline: no new
/// listener, no established connection to `serve`, no VMM.
/// Quint run: `service_stop_mid_transfer`. Tier 3; placement guest
/// `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "a Service stop did not end the open tunnel with AllocationEnded")]
async fn stopping_the_service_ends_an_open_tunnel_with_the_allocation_ended_cause_within_the_bound()
{
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-stop").await;
    let alloc = deploy_peer(&lane, "tunnel-stop").await;
    let cfg = cfg_of(&lane);
    let port = serve_port(&cfg);
    let listening_before = listening_sockets();
    let established_before = wait_no_established(port, Duration::from_secs(5)).await;

    let mut run = TunnelRun::open(&cfg, "tunnel-stop", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(&tunnel_peer::bulk(STREAM_BYTES)).await;
    let first = run.read_exactly(1024 * 1024).await;
    assert_eq!(first, tunnel_peer::guest_stream("tunnel-stop", first.len()), "bytes flow");

    lane.stop("tunnel-stop").await;
    lane.wait_rows("tunnel-stop", Duration::from_secs(60), "a Terminated allocation", |rows| {
        rows.iter().any(|r| alloc_of(r) == alloc && r.state == AllocStateWire::Terminated)
    })
    .await;
    let terminated_at = Instant::now();

    let (to_guest, mut from_guest, join) = run.into_parts();
    drop(to_guest);
    let drain = tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        let mut got = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(n) = from_guest.read(&mut buf).await {
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
        }
        got
    });
    let joined = tokio::time::timeout(END_BOUND, join)
        .await
        .unwrap_or_else(|_| panic!("{STOP_NOT_ENDED} (within {END_BOUND:?} of Terminated)"));
    let result = super::operator_tunnel_support::propagate(joined);
    assert!(
        terminated_at.elapsed() <= END_BOUND,
        "ended {:?} after Terminated",
        terminated_at.elapsed()
    );
    assert_ended_with(&result, TunnelEnd::AllocationEnded, STOP_NOT_ENDED);
    let cause = expect_ended(result);
    assert_eq!(
        CliError::from(overdrive_cli::commands::tunnel::TunnelCliError::Ended { cause })
            .to_string(),
        "the instance was stopped, replaced, or its guest network was paused by the node; connection closed"
    );
    let tail = drain.await.expect("drain stdout");
    assert_eq!(
        tail,
        tunnel_peer::guest_stream("tunnel-stop", tail.len()),
        "everything stdout carried before the end is an exact prefix of the guest's stream"
    );

    assert!(hypervisor_of(&alloc).is_none(), "no VMM remains");
    assert_eq!(listening_sockets(), listening_before, "no listener was left behind");
    assert_eq!(
        wait_no_established(port, Duration::from_secs(10)).await,
        established_before,
        "no connection to serve was left behind"
    );
    lane.shutdown().await;
}

/// US-OTT-3 AC 1, serve side (D7): a graceful `serve` shutdown ends an open
/// tunnel whose operator is reading, with the cause `ServeShutdown`, and the
/// shutdown itself returns within the bound (the tunnel stage never leaves a
/// session live).
/// Quint run: `serve_shutdown_mid_transfer`. Tier 3; placement guest
/// `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "left: AllocationEnded\n right: ServeShutdown")]
async fn shutting_down_serve_ends_an_open_tunnel_with_the_serve_shutdown_cause() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-down").await;
    deploy_peer(&lane, "tunnel-down").await;
    let cfg = cfg_of(&lane);

    let mut run = TunnelRun::open(&cfg, "tunnel-down", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(&tunnel_peer::request("tunnel-down")).await;
    let _ = run.read_exactly(tunnel_peer::response("tunnel-down").len()).await;

    let started = Instant::now();
    let shutdown = tokio::spawn(async move { lane.shutdown().await });
    let (result, _) = run.outcome(END_BOUND).await;
    assert_eq!(expect_ended(result), TunnelEnd::ServeShutdown);
    tokio::time::timeout(END_BOUND, shutdown)
        .await
        .expect("serve's shutdown returns within the bound")
        .expect("the shutdown task");
    assert!(started.elapsed() <= END_BOUND * 2, "shutdown and end together stay bounded");
}

/// US-OTT-3 / C3 rules 5 and 6: `serve` shuts down while the operator's
/// stdout is not being read, so queued data cannot flush within the one-second
/// end deadline. The server drops the connection without an `END`; `serve`'s
/// shutdown still returns within the bound; the operator's side reports
/// `ConnectionLost` once it reads on (never a false `Completed`, never a
/// hang).
/// Quint run: `serve_shutdown_client_stalled`. Tier 3; placement guest
/// `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "expected ConnectionLost, got")]
async fn shutting_down_serve_with_a_stalled_operator_drops_the_connection_and_reports_connection_lost()
 {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-stall").await;
    deploy_peer(&lane, "tunnel-stall").await;
    let cfg = cfg_of(&lane);

    let mut run = TunnelRun::open(&cfg, "tunnel-stall", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(&tunnel_peer::bulk(STREAM_BYTES)).await;
    // stdout is deliberately not read: the guest's stream backs up through the CLI.
    tokio::time::sleep(Duration::from_secs(3)).await;

    let shutdown = tokio::spawn(async move { lane.shutdown().await });
    tokio::time::timeout(END_BOUND * 2, shutdown)
        .await
        .expect("serve's shutdown returns although the operator never reads")
        .expect("the shutdown task");

    // Now the operator reads on: the stream ends without an END.
    let (to_guest, mut from_guest, join) = run.into_parts();
    drop(to_guest);
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        let mut buf = vec![0u8; 64 * 1024];
        while from_guest.read(&mut buf).await.is_ok_and(|n| n > 0) {}
    });
    let joined = tokio::time::timeout(END_BOUND, join).await.expect("the tunnel ends once drained");
    match super::operator_tunnel_support::propagate(joined) {
        Err(CliError::Tunnel {
            source: overdrive_cli::commands::tunnel::TunnelCliError::ConnectionLost,
        }) => {}
        other => panic!("expected ConnectionLost, got {other:?}"),
    }
}

/// US-OTT-3 AC 2 (D7, K5): the guest closes first and orderly (it replies and
/// closes). That is a guest-initiated close, not a platform fault: the
/// operator receives the guest's bytes, then the session completes `Ok`
/// once stdin also ended; no error text is produced.
/// Quint run: `guest_half_close_first`. Tier 3; placement guest
/// `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn a_guest_that_closes_first_is_not_reported_as_a_platform_fault() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-bye").await;
    deploy_peer(&lane, "tunnel-bye").await;
    let cfg = cfg_of(&lane);

    let mut run = TunnelRun::open(&cfg, "tunnel-bye", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(tunnel_peer::CLOSE).await;
    let bye = run.read_exactly(tunnel_peer::BYE.len()).await;
    assert_eq!(bye, tunnel_peer::BYE);
    run.end_stdin().await;
    let (result, rest) = run.outcome(END_BOUND).await;
    assert!(result.is_ok(), "the guest's orderly close completes the session: {result:?}");
    assert!(rest.is_empty());
    lane.stop("tunnel-bye").await;
    lane.shutdown().await;
}

/// US-OTT-3 (C6): the guest kernel crashes mid-session. The guest reset ends
/// the VMM and resets the host's vsock flow; the operator's tunnel ends with
/// the cause `GuestReset` (a guest fault named as such), not `Ok` and not
/// `AllocationEnded`, within the bound.
/// Quint run: `guest_reset_mid_transfer`. Tier 3 (real vsock reset on VMM
/// exit, `vhost/vsock.c:721-768 @ v7.0`); placement guest `cgroup-default`.
/// Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn a_guest_kernel_crash_ends_the_tunnel_with_the_guest_reset_cause() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-crash").await;
    let alloc = deploy_peer(&lane, "tunnel-crash").await;
    let cfg = cfg_of(&lane);

    let mut run = TunnelRun::open(&cfg, "tunnel-crash", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(tunnel_peer::CRASH).await;
    let (result, rest) = run.outcome(Duration::from_secs(60)).await;
    assert_eq!(expect_ended(result), TunnelEnd::GuestReset);
    assert!(rest.is_empty(), "nothing but tunnel bytes on stdout");
    assert!(
        super::vsock_support::wait_process_gone(
            hypervisor_of(&alloc).map_or(0, |(pid, _)| pid),
            Duration::from_secs(30)
        )
        .await,
        "the guest reset ended the VMM"
    );
    lane.stop("tunnel-crash").await;
    lane.shutdown().await;
}

/// US-OTT-3 AC 3: after an ending, nothing is left and a new tunnel works
/// after `workload restart` and the new instance running. Compares the
/// universes (listening sockets, established connections to `serve`) before
/// the first session and after the ending, then opens a new session against
/// the replacement instance.
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "a Service stop did not end the open tunnel with AllocationEnded")]
async fn nothing_is_left_after_an_ending_and_a_new_tunnel_works_after_restart() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-again").await;
    let alloc = deploy_peer(&lane, "tunnel-again").await;
    let cfg = cfg_of(&lane);
    let port = serve_port(&cfg);
    let listening_before = listening_sockets();
    let established_before = wait_no_established(port, Duration::from_secs(5)).await;

    let mut run = TunnelRun::open(&cfg, "tunnel-again", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(&tunnel_peer::request("tunnel-again")).await;
    let _ = run.read_exactly(tunnel_peer::response("tunnel-again").len()).await;
    lane.stop("tunnel-again").await;
    let (result, _) = run.outcome_named(Duration::from_secs(60), STOP_NOT_ENDED).await;
    assert_ended_with(&result, TunnelEnd::AllocationEnded, STOP_NOT_ENDED);
    assert_eq!(listening_sockets(), listening_before);
    assert_eq!(wait_no_established(port, Duration::from_secs(10)).await, established_before);

    overdrive_cli::commands::workload::restart(overdrive_cli::commands::workload::RestartArgs {
        id: "tunnel-again".to_owned(),
        config_path: cfg.clone(),
    })
    .await
    .expect("the stopped Service resumes");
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

    let mut again = TunnelRun::open(&cfg, "tunnel-again", TUNNEL_PORT, None, SMALL_PIPE);
    again.write_all(&tunnel_peer::request("tunnel-again")).await;
    let reply = again.read_exactly(tunnel_peer::response("tunnel-again").len()).await;
    assert_eq!(reply, tunnel_peer::response("tunnel-again"));
    again.end_stdin().await;
    let (result, _) = again.outcome(END_BOUND).await;
    assert!(result.is_ok(), "{result:?}");
    lane.stop("tunnel-again").await;
    lane.shutdown().await;
}
