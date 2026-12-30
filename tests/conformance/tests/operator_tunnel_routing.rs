//! US-OTT-4 of `operator-tcp-tunnel` on real guests: the tunnel lands on a current Running
//! instance of the named Service and only on a declared port; each failure class says what failed
//! in its own words.
//!
//! Tier 3, guest group `cgroup-default` (profile `nested`): the production server in a guest,
//! real Cloud Hypervisor guests running `tunnel-peer` (or `idle`), and the server's tunnel route
//! driven over HTTP/1 upgrade by `UpgradeClient` (the CLI's own stdin-to-frame translation is
//! tested in `overdrive-cli`). A refusal never opens a session, so there is no stream to check
//! for emptiness: the refusal is the whole answer.
//!
//! **Replacement race.** `replaced_between_select_and_dial` (a retire between the row read and
//! the dial) cannot be scheduled through production entry points; the post-restart scenario here
//! proves the observable outcome (the new instance, a different guest boot identity), and the
//! race itself is the seeded simulation's and the owner acceptance test's.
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

use std::collections::BTreeSet;
use std::time::Duration;

use overdrive_control_plane::api::AllocStateWire;
use overdrive_control_plane::tunnel::wire::TunnelEnd;
use overdrive_core::id::AllocationId;
use overdrive_system_conformance::guest_lane::{GuestLane, alloc_of};
use overdrive_system_conformance::tunnel_client::{
    END_BOUND, Ending, RUNNING_BOUND, TUNNEL_PORT, UpgradeClient, conn_lines, deploy_peer,
    wait_listening,
};
use overdrive_testing::guest_app::tunnel_peer;
use overdrive_testing::overdrive_test;

/// Opens a tunnel, asks the guest for its boot identity, ends the session.
async fn boot_id(client: &UpgradeClient, workload: &str, alloc: Option<&AllocationId>) -> String {
    let mut session = client.connect(workload, TUNNEL_PORT, alloc).await;
    session.send_data(tunnel_peer::BOOT_ID).await.expect("ask for the boot identity");
    let line = session.read_line().await;
    session.half_close().await.expect("end the operator's direction");
    let (rest, ending) =
        session.read_until_end(END_BOUND, "the boot-identity session to end").await;
    assert_eq!(ending, Ending::Ended(TunnelEnd::Completed), "the boot-identity session completes");
    assert!(rest.is_empty(), "nothing follows the boot identity: {} bytes", rest.len());
    line.strip_prefix(tunnel_peer::BOOT_ID_REPLY_PREFIX)
        .unwrap_or_else(|| panic!("a boot identity reply: {line:?}"))
        .to_owned()
}

/// The allocation of `id` that is Running and is not `old`, once the restart has replaced it and
/// `old` is no longer Running.
async fn replacement_of(lane: &GuestLane, id: &str, old: &AllocationId) -> AllocationId {
    let rows = lane
        .wait_rows(id, RUNNING_BOUND, "the replacement Running", |rows| {
            rows.iter().any(|r| alloc_of(r) != *old && r.state == AllocStateWire::Running)
                && !rows.iter().any(|r| alloc_of(r) == *old && r.state == AllocStateWire::Running)
        })
        .await;
    rows.iter()
        .find(|r| alloc_of(r) != *old && r.state == AllocStateWire::Running)
        .map(alloc_of)
        .expect("the new instance")
}

/// US-OTT-4 AC 1 (D8, K7): after `workload restart` replaces the instance, a new tunnel reaches
/// the new instance: the guest's boot identity differs from the first session's, and the old
/// instance is no longer Running. (The tunnel never reaches a stale address: the owner dials by
/// allocation.)
/// Quint run: observable outcome of `replaced_between_select_and_dial`.
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tunnel_after_a_restart_lands_on_the_new_instance() {
    let lane = GuestLane::boot("tunnel-roll").await;
    let client = lane.upgrade_client();
    let first = deploy_peer(&lane, "tunnel-roll").await;
    let before = boot_id(&client, "tunnel-roll", None).await;

    lane.restart("tunnel-roll").await;
    let second = replacement_of(&lane, "tunnel-roll", &first).await;
    wait_listening(&lane, &second, TUNNEL_PORT).await;

    let after = boot_id(&client, "tunnel-roll", None).await;
    assert_ne!(before, after, "the session is on the new instance: the boot identity changed");
    assert!(
        conn_lines(&second).iter().any(|l| l.contains("cmd=boot-id")),
        "the new instance's guest served the session: {:?}",
        conn_lines(&second)
    );
    lane.stop("tunnel-roll").await;
    lane.shutdown().await;
}

/// US-OTT-4 AC 3 (DD-6, DISCUSS Q5): `--alloc` pins exactly the named instance: pinning the
/// current Running instance reaches the same guest as the unpinned tunnel; after `workload
/// restart`, pinning the replaced allocation (no longer Running) and pinning an allocation that
/// never existed are both refused with `tunnel_alloc_not_running`, naming `overdrive workload
/// describe`; pinning the new instance works and reaches a different guest. (A node never holds
/// two Running instances of one Service: Services cannot share an endpoint, so with several
/// Running instances the deterministic choice is the pure `select_tunnel_allocation`'s proptest,
/// not a guest scenario.)
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn alloc_pins_one_instance_and_a_replaced_or_unknown_pin_is_refused() {
    let lane = GuestLane::boot("tunnel-pin").await;
    let client = lane.upgrade_client();
    let first = deploy_peer(&lane, "tunnel-pin").await;
    let unpinned = boot_id(&client, "tunnel-pin", None).await;
    let pinned = boot_id(&client, "tunnel-pin", Some(&first)).await;
    assert_eq!(unpinned, pinned, "pinning the one Running instance reaches the same guest");

    lane.restart("tunnel-pin").await;
    let second = replacement_of(&lane, "tunnel-pin", &first).await;
    wait_listening(&lane, &second, TUNNEL_PORT).await;

    let never = AllocationId::new("alloc-never-existed-0").expect("a valid allocation id");
    for stale in [&first, &never] {
        let refusal = client
            .open("tunnel-pin", TUNNEL_PORT, Some(stale))
            .await
            .expect_err("a pin on a replaced or unknown allocation is refused");
        assert_eq!(
            (refusal.status, refusal.body.error.as_str()),
            (409, "tunnel_alloc_not_running"),
            "{stale}"
        );
        assert!(
            refusal.body.message.contains("overdrive workload describe"),
            "{}",
            refusal.body.message
        );
    }
    let on_new = boot_id(&client, "tunnel-pin", Some(&second)).await;
    assert_ne!(on_new, pinned, "the pin on the new instance reaches a different guest");

    lane.stop("tunnel-pin").await;
    lane.shutdown().await;
}

/// US-OTT-4 AC 2 (D6): a port the Service does not declare is refused, naming the declared
/// ports, and nothing is dialled: the guest listener served no connection.
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change (the refusal; the
/// guest's connection set is the unchanged complement).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undeclared_port_is_refused_naming_the_declared_ports_and_nothing_is_dialled() {
    let lane = GuestLane::boot("tunnel-ports").await;
    let client = lane.upgrade_client();
    let alloc = deploy_peer(&lane, "tunnel-ports").await;
    let conns_before = conn_lines(&alloc);

    let refusal =
        client.open("tunnel-ports", 5900, None).await.expect_err("an undeclared port is refused");
    assert_eq!((refusal.status, refusal.body.error.as_str()), (409, "tunnel_port_not_declared"));
    assert!(
        refusal.body.message.contains(&TUNNEL_PORT.to_string()),
        "names the declared port: {}",
        refusal.body.message
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(conn_lines(&alloc), conns_before, "the guest saw no connection");
    lane.stop("tunnel-ports").await;
    lane.shutdown().await;
}

/// US-OTT-1 UAT "Service not Running" (D6): a stopped Service is refused naming `overdrive
/// workload restart <id>`.
/// Tier 3; placement guest `cgroup-default`. Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_service_is_refused_naming_the_restart_verb() {
    let lane = GuestLane::boot("tunnel-off").await;
    let client = lane.upgrade_client();
    let alloc = deploy_peer(&lane, "tunnel-off").await;
    lane.stop("tunnel-off").await;
    lane.wait_rows("tunnel-off", Duration::from_secs(60), "Terminated", |rows| {
        rows.iter().any(|r| alloc_of(r) == alloc && r.state == AllocStateWire::Terminated)
    })
    .await;
    let refusal =
        client.open("tunnel-off", TUNNEL_PORT, None).await.expect_err("a stopped Service refuses");
    assert_eq!((refusal.status, refusal.body.error.as_str()), (409, "tunnel_no_running_instance"));
    assert!(
        refusal.body.message.contains("overdrive workload restart tunnel-off"),
        "names the next step: {}",
        refusal.body.message
    );
    lane.shutdown().await;
}

/// US-OTT-1 UAT "Guest listener not accepting" (D6): the Service is Running and declares the port
/// but nothing in the guest listens. The guest's refusal is reported as such, with its own status
/// and message.
/// Tier 3; placement guest `cgroup-default`. Contract shape: pure-function on the refusal.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_guest_that_accepts_nothing_is_reported_as_refused_by_the_guest() {
    let lane = GuestLane::boot("tunnel-deaf").await;
    let client = lane.upgrade_client();
    lane.deploy_service("tunnel-deaf", &[TUNNEL_PORT], &["idle"]).await;
    lane.running_alloc("tunnel-deaf", RUNNING_BOUND).await;
    let refusal = client
        .open("tunnel-deaf", TUNNEL_PORT, None)
        .await
        .expect_err("a guest that accepts nothing is reported as refused");
    assert_eq!((refusal.status, refusal.body.error.as_str()), (502, "tunnel_guest_refused"));
    lane.stop("tunnel-deaf").await;
    lane.shutdown().await;
}

/// US-OTT-1 AC 4, US-OTT-3 AC 4, US-OTT-4 AC 2 (K5): the failure classes an operator meets each
/// get their own server message: unknown service, non-VM workload, undeclared port, no running
/// instance and guest refused are five refusals with pairwise distinct bodies; the sixth class,
/// a session ended by the Service stopping, ends the open tunnel with `AllocationEnded`. (The
/// operator-facing text of each class is the CLI's, pinned in `overdrive-cli`'s tests.)
/// Tier 3; placement guest `cgroup-default`. Contract shape: pure-function over the set of
/// messages.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_six_failure_classes_print_six_distinct_messages() {
    let lane = GuestLane::boot("tunnel-six").await;
    let client = lane.upgrade_client();
    let mut texts: BTreeSet<String> = BTreeSet::new();

    // A VM Job (not a Service) for the non-VM refusal.
    lane.deploy_job("six-job", &["idle"]).await;

    lane.deploy_service("six-deaf", &[TUNNEL_PORT], &["idle"]).await;
    lane.running_alloc("six-deaf", RUNNING_BOUND).await;
    lane.deploy_service("six-off", &[TUNNEL_PORT], &["idle"]).await;
    lane.running_alloc("six-off", RUNNING_BOUND).await;
    lane.stop("six-off").await;
    lane.wait_rows("six-off", Duration::from_secs(60), "Terminated", |rows| {
        rows.iter().all(|r| r.state == AllocStateWire::Terminated)
    })
    .await;

    for (workload, port) in [
        ("six-missing", TUNNEL_PORT),
        ("six-job", TUNNEL_PORT),
        ("six-deaf", 5900),
        ("six-off", TUNNEL_PORT),
        ("six-deaf", TUNNEL_PORT),
    ] {
        let refusal = client
            .open(workload, port, None)
            .await
            .expect_err("each of the five classes is refused before any tunnel");
        texts.insert(refusal.body.message);
    }
    assert_eq!(texts.len(), 5, "five refusal classes, five distinct bodies: {texts:#?}");

    let alloc = deploy_peer(&lane, "six-live").await;
    let mut live = client.connect("six-live", TUNNEL_PORT, None).await;
    live.send_data(&tunnel_peer::request("six-live")).await.expect("send the request");
    let reply = live.read_exactly(tunnel_peer::response("six-live").len()).await;
    assert_eq!(reply, tunnel_peer::response("six-live"), "the guest's reply, byte-exact");
    lane.stop("six-live").await;
    lane.wait_rows("six-live", Duration::from_secs(60), "Terminated", |rows| {
        rows.iter().any(|r| alloc_of(r) == alloc && r.state == AllocStateWire::Terminated)
    })
    .await;
    let (_, ending) = live
        .read_until_end(END_BOUND, "a Service stop ending the open tunnel with AllocationEnded")
        .await;
    assert_eq!(
        ending,
        Ending::Ended(TunnelEnd::AllocationEnded),
        "a Service stop did not end the open tunnel with AllocationEnded"
    );
    lane.shutdown().await;
}
