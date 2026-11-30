//! US-OTT-1 and US-OTT-2 of `operator-tcp-tunnel`: an operator reaches a VM
//! Service's declared listener through `commands::tunnel::tunnel`, the bytes
//! are exact in both directions at once, and the node gains no listener.
//!
//! Tier 3, guest group `cgroup-default` (profile `nested`): a real
//! `overdrive serve` (host dataplane, real guest-flow owner), a real
//! Cloud Hypervisor guest running the `tunnel-peer` listener, and the CLI
//! library surface (C1) driven with injected stdio.
//!
//! **Sizes.** The transfer scenarios move 16 MiB each way: more than 250
//! times the 64 KiB frame bound and the 64 KiB stdio pipes, so every buffer
//! on the path fills many times over. The 512 MiB figure of the feature's
//! acceptance criteria is the EDD / `scp` capture size (a point-in-time
//! receipt on a real image); a test that size would be a stress cohort.
//!
//! **Pending marker.** Each test carries its complete body and
//! `#[should_panic(expected = ...)]` with the failure the body produces
//! today: the scaffolded client panics `RED scaffold: operator tunnel client
//! is not implemented` where the body first calls it. The crafter removes the
//! marker and runs the body.
//!
//! Lane: `integration-tests,kvm-tests`, `cargo xtask metal run --`.

#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::time::Duration;

use overdrive_testing::guest_app::tunnel_peer;
use overdrive_testing::overdrive_test;
use serial_test::serial;

use super::operator_tunnel_support::{
    END_BOUND, IO_BOUND, SMALL_PIPE, TUNNEL_PORT, TunnelRun, cfg_of, conn_lines, deploy_peer,
    listening_sockets, propagate, serve_port, wait_no_established,
};
use super::vm_walking_skeleton::TeardownBound;
use super::vsock_support::Lane;

const BULK_BYTES: usize = 16 * 1024 * 1024;

/// US-OTT-1 walking skeleton, AC 1/3 (K1, K4, D4): the operator opens a
/// tunnel to a VM Service's declared listener, a request/response pair
/// round-trips byte-exactly (the response is byte-distinct from the request,
/// so it proves the guest-to-operator pipe and is not an echo), stdin end of
/// input completes the session `Ok`, and the node's set of listening sockets
/// is equal before, during and after: the tunnel creates no listener.
/// Quint run: `client_half_close_first`. Tier 3; placement guest
/// `cgroup-default`. Contract shape: bounded-change (declared mutation set:
/// one guest connection, one operator connection; the listening-socket
/// universe is the unchanged complement).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "RED scaffold")]
async fn an_operator_reaches_a_vm_service_listener_and_the_node_gains_no_listener() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-ws").await;
    let alloc = deploy_peer(&lane, "tunnel-ws").await;
    let cfg = cfg_of(&lane);
    let listening_before = listening_sockets();

    let mut run = TunnelRun::open(&cfg, "tunnel-ws", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(&tunnel_peer::request("tunnel-ws")).await;
    let reply = run.read_exactly(tunnel_peer::response("tunnel-ws").len()).await;
    assert_eq!(reply, tunnel_peer::response("tunnel-ws"), "the guest's reply, byte-exact");
    assert_eq!(
        listening_sockets(),
        listening_before,
        "no listener appears while the session is open (D4)"
    );

    run.end_stdin().await;
    let (result, rest) = run.outcome(END_BOUND).await;
    assert!(result.is_ok(), "stdin end then the guest's close complete the session: {result:?}");
    assert!(rest.is_empty(), "stdout carried only the guest's reply: {} more bytes", rest.len());
    assert_eq!(listening_sockets(), listening_before, "no listener remains after the session");
    assert!(
        conn_lines(&alloc).iter().any(|l| l.contains("cmd=echo")),
        "the guest listener served the session: {:?}",
        conn_lines(&alloc)
    );
    lane.stop("tunnel-ws").await;
    lane.shutdown().await;
}

/// US-OTT-2 AC 1 (K2, D3): 16 MiB up and a different 16 MiB down, both
/// directions active at once through 64 KiB stdio pipes. The download's
/// SHA-256 equals the guest's stream; the guest's trailer reports the
/// upload's byte count and SHA-256, equal to what the operator sent.
/// Quint run: `bulk_both_ways_completes`. Tier 3; placement guest
/// `cgroup-default`. Contract shape: unbounded-preservation (every byte of
/// both streams is preserved in order).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "RED scaffold")]
async fn bulk_transfers_in_both_directions_at_once_are_byte_exact() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-bulk").await;
    deploy_peer(&lane, "tunnel-bulk").await;
    let cfg = cfg_of(&lane);

    let mut run = TunnelRun::open(&cfg, "tunnel-bulk", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(&tunnel_peer::bulk(BULK_BYTES as u64)).await;
    let (mut to_guest, mut from_guest, join) = run.into_parts();

    let upload = tunnel_peer::client_stream("tunnel-bulk", BULK_BYTES);
    let upload_sha = tunnel_peer::sha256_hex(&upload);
    let uploader = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt as _;
        to_guest.write_all(&upload).await.expect("write the upload");
        to_guest.shutdown().await.expect("end stdin");
    });
    let downloader = tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        let mut all = Vec::new();
        from_guest.read_to_end(&mut all).await.expect("read stdout to its end");
        all
    });

    let result = tokio::time::timeout(Duration::from_secs(120), join)
        .await
        .expect("the transfer ends within its bound");
    let result = propagate(result);
    assert!(result.is_ok(), "both directions completed: {result:?}");
    uploader.await.expect("the upload task");
    let downloaded = downloader.await.expect("the download task");

    assert!(downloaded.len() > BULK_BYTES, "the download holds the stream and the trailer line");
    let (data, trailer) = downloaded.split_at(BULK_BYTES);
    assert_eq!(
        data.len(),
        BULK_BYTES,
        "the download is exactly the requested length before the trailer"
    );
    assert_eq!(
        tunnel_peer::sha256_hex(data),
        tunnel_peer::sha256_hex(&tunnel_peer::guest_stream("tunnel-bulk", BULK_BYTES)),
        "the download is the guest's stream, byte-exact"
    );
    let trailer = String::from_utf8_lossy(trailer);
    let (up_bytes, up_sha) = tunnel_peer::parse_trailer(&trailer)
        .unwrap_or_else(|| panic!("a trailer line: {trailer:?}"));
    assert_eq!(up_bytes, BULK_BYTES as u64, "the guest received every uploaded byte");
    assert_eq!(up_sha, upload_sha, "the guest received the upload, byte-exact");

    lane.stop("tunnel-bulk").await;
    lane.shutdown().await;
}

/// US-OTT-2 AC 2 (D3): stdin end of input is a half-close that completes a
/// guest-side consumer (`cat > file` shape). The consumer's reply (byte count
/// and SHA-256 of everything it read) exists only once the guest saw end of
/// stream: before stdin ends the operator receives nothing; after, the reply
/// equals what was sent and the session completes.
/// Quint run: `client_half_close_first`. Tier 3; placement guest
/// `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "RED scaffold")]
async fn stdin_end_of_input_half_closes_and_completes_a_guest_side_consumer() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-sink").await;
    let alloc = deploy_peer(&lane, "tunnel-sink").await;
    let cfg = cfg_of(&lane);
    let notes = tunnel_peer::client_stream("tunnel-sink", 1024 * 1024 + 7);

    let mut run = TunnelRun::open(&cfg, "tunnel-sink", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(tunnel_peer::SINK).await;
    run.write_all(&notes).await;
    assert!(
        run.stdout_stays_quiet(Duration::from_secs(2)).await,
        "the consumer replies only after end of stream: stdout is quiet while stdin is open"
    );
    run.end_stdin().await;
    let line = run.read_line().await;
    assert!(
        line.starts_with(tunnel_peer::SINK_DONE_PREFIX.trim_end()),
        "the consumer's reply: {line:?}"
    );
    let (bytes, sha) = tunnel_peer::parse_trailer(&line).expect("a trailer");
    assert_eq!(bytes, notes.len() as u64, "the consumer read every byte (the file is complete)");
    assert_eq!(sha, tunnel_peer::sha256_hex(&notes));
    let (result, _) = run.outcome(END_BOUND).await;
    assert!(result.is_ok(), "the session completes: {result:?}");
    assert!(
        conn_lines(&alloc).iter().any(|l| l.contains("cmd=sink") && l.contains("end=eof")),
        "the guest saw end of stream: {:?}",
        conn_lines(&alloc)
    );
    lane.stop("tunnel-sink").await;
    lane.shutdown().await;
}

/// US-OTT-2 / A-CLIENT (reverse direction), research V1 early-responder:
/// the guest writes its whole reply at once and then never reads, while the
/// operator keeps writing stdin. stdin cannot drain (the guest is not
/// reading), and stdout must still receive every byte of the reply: one
/// direction blocked does not stall the other. The writer is still blocked
/// when the reply is complete, which proves the scenario was the blocked one.
/// Quint run: `early_responder_no_reader`. Tier 3; placement guest
/// `cgroup-default`. Contract shape: unbounded-preservation.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "RED scaffold")]
async fn a_stdin_that_cannot_drain_does_not_stall_stdout() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-early").await;
    deploy_peer(&lane, "tunnel-early").await;
    let cfg = cfg_of(&lane);
    let reply_len = 8 * 1024 * 1024;

    let mut run = TunnelRun::open(&cfg, "tunnel-early", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(&tunnel_peer::early(reply_len as u64)).await;
    let (mut to_guest, mut from_guest, join) = run.into_parts();
    let writer = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt as _;
        // Far more than every buffer on the path can hold; the guest never reads it.
        let chunk = vec![0x5a_u8; 64 * 1024];
        for _ in 0..4096 {
            if to_guest.write_all(&chunk).await.is_err() {
                return;
            }
        }
    });

    let mut got = vec![0u8; reply_len];
    let read = {
        use tokio::io::AsyncReadExt as _;
        tokio::time::timeout(IO_BOUND, from_guest.read_exact(&mut got))
            .await
            .expect("stdout receives the whole reply while stdin is blocked")
    };
    if let Err(e) = read {
        // The tunnel ended first: its own result (or panic) is the failure.
        let result = propagate(join.await);
        panic!(
            "stdout ended before the reply was complete ({e}); the tunnel ended with {result:?}"
        );
    }
    assert_eq!(got, tunnel_peer::guest_stream("tunnel-early", reply_len), "the reply, byte-exact");
    assert!(!writer.is_finished(), "stdin was still blocked: the guest does not read");

    // Release the session: abandon the operator side (the client vanishes).
    writer.abort();
    join.abort();
    lane.stop("tunnel-early").await;
    lane.shutdown().await;
}

/// US-OTT-2 / A-CLIENT (forward direction): stdout is not read at all while
/// 16 MiB is written to stdin and the guest streams a reply down. The whole
/// upload must drain through the CLI regardless (a write of 16 MiB into a
/// 64 KiB stdin pipe completes only if the CLI keeps consuming stdin); then
/// reading stdout yields the reply byte-exact and the guest's trailer
/// confirms the upload.
/// Quint run: `bulk_both_ways_completes`. Tier 3; placement guest
/// `cgroup-default`. Contract shape: unbounded-preservation.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "RED scaffold")]
async fn a_stdout_that_is_not_read_does_not_stall_stdin() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-unread").await;
    deploy_peer(&lane, "tunnel-unread").await;
    let cfg = cfg_of(&lane);

    let mut run = TunnelRun::open(&cfg, "tunnel-unread", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(&tunnel_peer::bulk(BULK_BYTES as u64)).await;
    let upload = tunnel_peer::client_stream("tunnel-unread", BULK_BYTES);
    // Nothing reads stdout while the whole upload is written (bounded by IO_BOUND per call).
    run.write_all(&upload).await;
    run.end_stdin().await;

    let download = run.read_exactly(BULK_BYTES).await;
    assert_eq!(
        tunnel_peer::sha256_hex(&download),
        tunnel_peer::sha256_hex(&tunnel_peer::guest_stream("tunnel-unread", BULK_BYTES)),
        "the reply that waited for a reader is byte-exact"
    );
    let line = run.read_line().await;
    let (up_bytes, up_sha) = tunnel_peer::parse_trailer(&line).expect("a trailer line");
    assert_eq!(up_bytes, BULK_BYTES as u64);
    assert_eq!(up_sha, tunnel_peer::sha256_hex(&upload));
    let (result, _) = run.outcome(END_BOUND).await;
    assert!(result.is_ok(), "{result:?}");
    lane.stop("tunnel-unread").await;
    lane.shutdown().await;
}

/// US-OTT-2 AC 3: two simultaneous sessions to one Service are independent.
/// Session A stays open and idle after its first exchange; session B runs a
/// complete transfer to `Ok`; A is still open and answers nothing spurious,
/// then completes on its own stdin end. The guest served two distinct
/// connections.
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change
/// (two sessions' state is disjoint).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "RED scaffold")]
async fn two_concurrent_sessions_to_one_service_do_not_interfere() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-two").await;
    let alloc = deploy_peer(&lane, "tunnel-two").await;
    let cfg = cfg_of(&lane);

    let mut a = TunnelRun::open(&cfg, "tunnel-two", TUNNEL_PORT, None, SMALL_PIPE);
    a.write_all(&tunnel_peer::request("tunnel-two")).await;
    let reply = a.read_exactly(tunnel_peer::response("tunnel-two").len()).await;
    assert_eq!(reply, tunnel_peer::response("tunnel-two"));

    let mut b = TunnelRun::open(&cfg, "tunnel-two", TUNNEL_PORT, None, SMALL_PIPE);
    let notes = tunnel_peer::client_stream("tunnel-two", 2 * 1024 * 1024);
    b.write_all(tunnel_peer::SINK).await;
    b.write_all(&notes).await;
    b.end_stdin().await;
    let line = b.read_line().await;
    assert_eq!(tunnel_peer::parse_trailer(&line).map(|t| t.0), Some(notes.len() as u64));
    let (b_result, _) = b.outcome(END_BOUND).await;
    assert!(b_result.is_ok(), "session B completes: {b_result:?}");

    assert!(
        a.stdout_stays_quiet(Duration::from_secs(1)).await,
        "session A is still open and undisturbed by B's completion"
    );
    a.end_stdin().await;
    let (a_result, _) = a.outcome(END_BOUND).await;
    assert!(a_result.is_ok(), "session A completes on its own stdin end: {a_result:?}");
    assert_eq!(
        conn_lines(&alloc).len(),
        2,
        "the guest served two distinct connections: {:?}",
        conn_lines(&alloc)
    );
    lane.stop("tunnel-two").await;
    lane.shutdown().await;
}

/// Disconnect (design boundary scenario 5): the operator side vanishes
/// mid-session. The server ends the session with no `END`, releases its
/// connection and the guest's flow: the guest sees its connection end, no
/// established connection to `serve` remains, and a new tunnel afterwards is a
/// fresh working session (never a resume).
/// Quint run: `client_vanishes_mid_dial` (the mid-session shape; a vanish
/// inside the dial's 3 s pairing window is not drivable through the
/// production entry points and is covered by the seeded simulation).
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change
/// (the established-connection universe returns to its prior value).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "RED scaffold")]
async fn a_vanished_operator_releases_the_session_and_a_new_tunnel_starts_fresh() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-vanish").await;
    let alloc = deploy_peer(&lane, "tunnel-vanish").await;
    let cfg = cfg_of(&lane);
    let port = serve_port(&cfg);
    let established_before = wait_no_established(port, Duration::from_secs(5)).await;

    let mut run = TunnelRun::open(&cfg, "tunnel-vanish", TUNNEL_PORT, None, SMALL_PIPE);
    run.write_all(&tunnel_peer::request("tunnel-vanish")).await;
    let _ = run.read_exactly(tunnel_peer::response("tunnel-vanish").len()).await;
    let (_, _, join) = run.into_parts();
    join.abort();

    let still_open = wait_no_established(port, Duration::from_secs(10)).await;
    assert_eq!(still_open, established_before, "the vanished operator's connection is gone");
    lane.wait_console(&alloc, Duration::from_secs(10), |c| c.contains("cmd=echo"))
        .await
        .unwrap_or_else(|c| panic!("the guest saw its connection end:\n{c}"));

    let mut again = TunnelRun::open(&cfg, "tunnel-vanish", TUNNEL_PORT, None, SMALL_PIPE);
    again.write_all(&tunnel_peer::request("tunnel-vanish")).await;
    let reply = again.read_exactly(tunnel_peer::response("tunnel-vanish").len()).await;
    assert_eq!(reply, tunnel_peer::response("tunnel-vanish"), "a new tunnel is a fresh session");
    again.end_stdin().await;
    let (result, _) = again.outcome(END_BOUND).await;
    assert!(result.is_ok(), "{result:?}");
    lane.stop("tunnel-vanish").await;
    lane.shutdown().await;
}
