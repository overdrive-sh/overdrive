//! US-OTT-1 and US-OTT-2 of `operator-tcp-tunnel`: an operator reaches a VM Service's declared
//! listener through the server's tunnel route, the bytes are exact in both directions at once,
//! and the node gains no listener.
//!
//! Tier 3, guest group `cgroup-default` (profile `nested`): the production server in a guest, a
//! real Cloud Hypervisor guest running the `tunnel-peer` listener, and `UpgradeClient` speaking
//! the `overdrive-tunnel/1` frames over HTTP/1 upgrade. End of the operator's input is an
//! explicit `HALF_CLOSE`.
//!
//! **Sizes.** The transfer scenarios move 16 MiB each way: more than 250 times the 64 KiB frame
//! bound, so every buffer on the path fills many times over. The 512 MiB figure of the feature's
//! acceptance criteria is the EDD / `scp` capture size (a point-in-time receipt on a real
//! image); a test that size would be a stress cohort.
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

use std::time::Duration;

use overdrive_control_plane::tunnel::wire::TunnelEnd;
use overdrive_system_conformance::guest_lane::GuestLane;
use overdrive_system_conformance::tunnel_client::{
    END_BOUND, Ending, IO_BOUND, TUNNEL_PORT, conn_lines, deploy_peer, established_with_port,
    listening_sockets, wait_established_equals, within,
};
use overdrive_testing::guest_app::tunnel_peer;
use overdrive_testing::overdrive_test;

const BULK_BYTES: usize = 16 * 1024 * 1024;

/// US-OTT-1 walking skeleton, AC 1/3 (K1, K4, D4): the operator opens a tunnel to a VM Service's
/// declared listener, a request/response pair round-trips byte-exactly (the response is
/// byte-distinct from the request, so it proves the guest-to-operator pipe and is not an echo),
/// the operator's end of input completes the session `Completed`, and the node's set of
/// listening sockets is equal before, during and after: the tunnel creates no listener.
/// Quint run: `client_half_close_first`. Tier 3; placement guest `cgroup-default`. Contract
/// shape: bounded-change (declared mutation set: one guest connection, one operator connection;
/// the listening-socket universe is the unchanged complement).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_operator_reaches_a_vm_service_listener_and_the_node_gains_no_listener() {
    let lane = GuestLane::boot("tunnel-ws").await;
    let client = lane.upgrade_client();
    let alloc = deploy_peer(&lane, "tunnel-ws").await;
    let listening_before = listening_sockets();

    let mut session = client.connect("tunnel-ws", TUNNEL_PORT, None).await;
    session.send_data(&tunnel_peer::request("tunnel-ws")).await.expect("send the request");
    let reply = session.read_exactly(tunnel_peer::response("tunnel-ws").len()).await;
    assert_eq!(reply, tunnel_peer::response("tunnel-ws"), "the guest's reply, byte-exact");
    assert_eq!(
        listening_sockets(),
        listening_before,
        "no listener appears while the session is open (D4)"
    );

    session.half_close().await.expect("end the operator's direction");
    let (rest, ending) = session.read_until_end(END_BOUND, "the session to complete").await;
    assert_eq!(
        ending,
        Ending::Ended(TunnelEnd::Completed),
        "the operator's end of input then the guest's close complete the session"
    );
    assert!(
        rest.is_empty(),
        "the stream carried only the guest's reply: {} more bytes",
        rest.len()
    );
    assert_eq!(listening_sockets(), listening_before, "no listener remains after the session");
    assert!(
        conn_lines(&alloc).iter().any(|l| l.contains("cmd=echo")),
        "the guest listener served the session: {:?}",
        conn_lines(&alloc)
    );
    lane.stop("tunnel-ws").await;
    lane.shutdown().await;
}

/// US-OTT-2 AC 1 (K2, D3): 16 MiB up and a different 16 MiB down, both directions active at
/// once. The download's SHA-256 equals the guest's stream; the guest's trailer reports the
/// upload's byte count and SHA-256, equal to what the operator sent.
/// Quint run: `bulk_both_ways_completes`. Tier 3; placement guest `cgroup-default`. Contract
/// shape: unbounded-preservation (every byte of both streams is preserved in order).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bulk_transfers_in_both_directions_at_once_are_byte_exact() {
    let lane = GuestLane::boot("tunnel-bulk").await;
    let client = lane.upgrade_client();
    deploy_peer(&lane, "tunnel-bulk").await;

    let mut session = client.connect("tunnel-bulk", TUNNEL_PORT, None).await;
    session.send_data(&tunnel_peer::bulk(BULK_BYTES as u64)).await.expect("send the command");
    let (mut writer, mut reader) = session.split();

    let upload = tunnel_peer::client_stream("tunnel-bulk", BULK_BYTES);
    let upload_sha = tunnel_peer::sha256_hex(&upload);
    let uploader = tokio::spawn(async move {
        writer.send_data(&upload).await.expect("write the upload");
        writer.half_close().await.expect("end the operator's direction");
        writer
    });
    let (downloaded, ending) =
        reader.read_until_end(Duration::from_secs(120), "the transfer to end").await;
    assert_eq!(ending, Ending::Ended(TunnelEnd::Completed), "both directions completed");
    let _writer = uploader.await.expect("the upload task");

    assert!(downloaded.len() > BULK_BYTES, "the download holds the stream and the trailer line");
    let (data, trailer) = downloaded.split_at(BULK_BYTES);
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

/// US-OTT-2 AC 2 (D3): the operator's `HALF_CLOSE` completes a guest-side consumer (`cat > file`
/// shape). The consumer's reply (byte count and SHA-256 of everything it read) exists only once
/// the guest saw end of stream: before the half-close the operator receives nothing; after, the
/// reply equals what was sent and the session completes.
/// Quint run: `client_half_close_first`. Tier 3; placement guest `cgroup-default`. Contract
/// shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stdin_end_of_input_half_closes_and_completes_a_guest_side_consumer() {
    let lane = GuestLane::boot("tunnel-sink").await;
    let client = lane.upgrade_client();
    let alloc = deploy_peer(&lane, "tunnel-sink").await;
    let notes = tunnel_peer::client_stream("tunnel-sink", 1024 * 1024 + 7);

    let mut session = client.connect("tunnel-sink", TUNNEL_PORT, None).await;
    session.send_data(tunnel_peer::SINK).await.expect("send the command");
    session.send_data(&notes).await.expect("send the notes");
    assert!(
        session.stays_quiet(Duration::from_secs(2)).await,
        "the consumer replies only after end of stream: the server sends nothing while the \
         operator's direction is open"
    );
    session.half_close().await.expect("end the operator's direction");
    let line = session.read_line().await;
    assert!(
        line.starts_with(tunnel_peer::SINK_DONE_PREFIX.trim_end()),
        "the consumer's reply: {line:?}"
    );
    let (bytes, sha) = tunnel_peer::parse_trailer(&line).expect("a trailer");
    assert_eq!(bytes, notes.len() as u64, "the consumer read every byte (the file is complete)");
    assert_eq!(sha, tunnel_peer::sha256_hex(&notes));
    let (_, ending) = session.read_until_end(END_BOUND, "the session to complete").await;
    assert_eq!(ending, Ending::Ended(TunnelEnd::Completed), "the session completes");
    assert!(
        conn_lines(&alloc).iter().any(|l| l.contains("cmd=sink") && l.contains("end=eof")),
        "the guest saw end of stream: {:?}",
        conn_lines(&alloc)
    );
    lane.stop("tunnel-sink").await;
    lane.shutdown().await;
}

/// US-OTT-2 / A-CLIENT (reverse direction), research V1 early-responder: the guest writes its
/// whole reply at once and then never reads, while the operator keeps writing. The operator's
/// direction cannot drain (the guest is not reading), and the operator must still receive every
/// byte of the reply: one direction blocked does not stall the other. The writer is still blocked
/// when the reply is complete, which proves the scenario was the blocked one.
/// Quint run: `early_responder_no_reader`. Tier 3; placement guest `cgroup-default`. Contract
/// shape: unbounded-preservation.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stdin_that_cannot_drain_does_not_stall_stdout() {
    let lane = GuestLane::boot("tunnel-early").await;
    let client = lane.upgrade_client();
    deploy_peer(&lane, "tunnel-early").await;
    let reply_len = 8 * 1024 * 1024;

    let mut session = client.connect("tunnel-early", TUNNEL_PORT, None).await;
    session.send_data(&tunnel_peer::early(reply_len as u64)).await.expect("send the command");
    let (mut writer, mut reader) = session.split();
    let blocked_writer = tokio::spawn(async move {
        // Far more than every buffer on the path can hold; the guest never reads it.
        let chunk = vec![0x5a_u8; 64 * 1024];
        for _ in 0..4096 {
            if writer.send_data(&chunk).await.is_err() {
                return;
            }
        }
    });

    let got = reader.read_exactly(reply_len).await;
    assert_eq!(got, tunnel_peer::guest_stream("tunnel-early", reply_len), "the reply, byte-exact");
    assert!(
        !blocked_writer.is_finished(),
        "the operator's direction was still blocked: the guest does not read"
    );

    // Release the session: abandon the operator side (the client vanishes).
    blocked_writer.abort();
    drop(reader);
    lane.stop("tunnel-early").await;
    lane.shutdown().await;
}

/// US-OTT-2 / A-CLIENT (forward direction): the server's direction is not read at all while
/// 16 MiB is written to it and the guest streams a reply down. The whole upload must drain
/// regardless (a write of 16 MiB completes only if the server keeps consuming the operator's
/// direction); then reading yields the reply byte-exact and the guest's trailer confirms the
/// upload.
/// Quint run: `bulk_both_ways_completes`. Tier 3; placement guest `cgroup-default`. Contract
/// shape: unbounded-preservation.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stdout_that_is_not_read_does_not_stall_stdin() {
    let lane = GuestLane::boot("tunnel-unread").await;
    let client = lane.upgrade_client();
    deploy_peer(&lane, "tunnel-unread").await;

    let mut session = client.connect("tunnel-unread", TUNNEL_PORT, None).await;
    session.send_data(&tunnel_peer::bulk(BULK_BYTES as u64)).await.expect("send the command");
    let upload = tunnel_peer::client_stream("tunnel-unread", BULK_BYTES);
    // Nothing reads the session while the whole upload is written (bounded by IO_BOUND).
    within(IO_BOUND, "writing the upload while nothing reads the download", async {
        session.send_data(&upload).await.expect("write the upload");
    })
    .await;
    session.half_close().await.expect("end the operator's direction");

    let download = session.read_exactly(BULK_BYTES).await;
    assert_eq!(
        tunnel_peer::sha256_hex(&download),
        tunnel_peer::sha256_hex(&tunnel_peer::guest_stream("tunnel-unread", BULK_BYTES)),
        "the reply that waited for a reader is byte-exact"
    );
    let line = session.read_line().await;
    let (up_bytes, up_sha) = tunnel_peer::parse_trailer(&line).expect("a trailer line");
    assert_eq!(up_bytes, BULK_BYTES as u64);
    assert_eq!(up_sha, tunnel_peer::sha256_hex(&upload));
    let (_, ending) = session.read_until_end(END_BOUND, "the session to complete").await;
    assert_eq!(ending, Ending::Ended(TunnelEnd::Completed));
    lane.stop("tunnel-unread").await;
    lane.shutdown().await;
}

/// US-OTT-2 AC 3: two simultaneous sessions to one Service are independent. Session A stays open
/// and idle after its first exchange; session B runs a complete transfer to `Completed`; A is
/// still open and answers nothing spurious, then completes on its own half-close. The guest
/// served two distinct connections.
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change (two sessions' state
/// is disjoint).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_concurrent_sessions_to_one_service_do_not_interfere() {
    let lane = GuestLane::boot("tunnel-two").await;
    let client = lane.upgrade_client();
    let alloc = deploy_peer(&lane, "tunnel-two").await;

    let mut a = client.connect("tunnel-two", TUNNEL_PORT, None).await;
    a.send_data(&tunnel_peer::request("tunnel-two")).await.expect("send the request");
    let reply = a.read_exactly(tunnel_peer::response("tunnel-two").len()).await;
    assert_eq!(reply, tunnel_peer::response("tunnel-two"));

    let mut b = client.connect("tunnel-two", TUNNEL_PORT, None).await;
    let notes = tunnel_peer::client_stream("tunnel-two", 2 * 1024 * 1024);
    b.send_data(tunnel_peer::SINK).await.expect("send the command");
    b.send_data(&notes).await.expect("send the notes");
    b.half_close().await.expect("end B's direction");
    let line = b.read_line().await;
    assert_eq!(tunnel_peer::parse_trailer(&line).map(|t| t.0), Some(notes.len() as u64));
    let (_, b_ending) = b.read_until_end(END_BOUND, "session B to complete").await;
    assert_eq!(b_ending, Ending::Ended(TunnelEnd::Completed), "session B completes");

    assert!(
        a.stays_quiet(Duration::from_secs(1)).await,
        "session A is still open and undisturbed by B's completion"
    );
    a.half_close().await.expect("end A's direction");
    let (_, a_ending) = a.read_until_end(END_BOUND, "session A to complete").await;
    assert_eq!(a_ending, Ending::Ended(TunnelEnd::Completed), "session A completes on its own");
    assert_eq!(
        conn_lines(&alloc).len(),
        2,
        "the guest served two distinct connections: {:?}",
        conn_lines(&alloc)
    );
    lane.stop("tunnel-two").await;
    lane.shutdown().await;
}

/// Disconnect (design boundary scenario 5): the operator side vanishes mid-session. The server
/// ends the session with no `END`, releases its connection and the guest's flow: the guest sees
/// its connection end, no established connection to the server remains beyond those present
/// before, and a new tunnel afterwards is a fresh working session (never a resume).
/// Quint run: `client_vanishes_mid_dial` (the mid-session shape; a vanish inside the dial's 3 s
/// pairing window is not drivable through the production entry points and is covered by the
/// seeded simulation).
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change (the
/// established-connection universe returns to its prior value).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_vanished_operator_releases_the_session_and_a_new_tunnel_starts_fresh() {
    let lane = GuestLane::boot("tunnel-vanish").await;
    let client = lane.upgrade_client();
    let alloc = deploy_peer(&lane, "tunnel-vanish").await;
    let port = client.serve_port();
    let established_before = established_with_port(port);

    let mut session = client.connect("tunnel-vanish", TUNNEL_PORT, None).await;
    session.send_data(&tunnel_peer::request("tunnel-vanish")).await.expect("send the request");
    let _ = session.read_exactly(tunnel_peer::response("tunnel-vanish").len()).await;
    assert_ne!(
        established_with_port(port),
        established_before,
        "precondition: the open session holds a connection to the server"
    );
    drop(session);

    let still_open =
        wait_established_equals(port, &established_before, Duration::from_secs(10)).await;
    assert_eq!(still_open, established_before, "the vanished operator's connection is gone");
    lane.wait_console(&alloc, Duration::from_secs(10), |c| c.contains("cmd=echo"))
        .await
        .unwrap_or_else(|c| panic!("the guest saw its connection end:\n{c}"));

    let mut again = client.connect("tunnel-vanish", TUNNEL_PORT, None).await;
    again.send_data(&tunnel_peer::request("tunnel-vanish")).await.expect("send the request");
    let reply = again.read_exactly(tunnel_peer::response("tunnel-vanish").len()).await;
    assert_eq!(reply, tunnel_peer::response("tunnel-vanish"), "a new tunnel is a fresh session");
    again.half_close().await.expect("end the operator's direction");
    let (_, ending) = again.read_until_end(END_BOUND, "the fresh session to complete").await;
    assert_eq!(ending, Ending::Ended(TunnelEnd::Completed));
    lane.stop("tunnel-vanish").await;
    lane.shutdown().await;
}
