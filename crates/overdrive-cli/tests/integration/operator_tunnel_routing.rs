//! US-OTT-4 of `operator-tcp-tunnel` on real guests: the tunnel lands on a
//! current Running instance of the named Service and only on a declared port;
//! each failure class says what failed in its own words.
//!
//! Tier 3, guest group `cgroup-default` (profile `nested`): real `serve`, real
//! Cloud Hypervisor guests running `tunnel-peer` (or `idle`), the CLI library
//! surface (C1) driven with injected stdio. The refusals that need no guest
//! (unknown service, non-VM workload, no instance ever Running, the HTTP/1.1
//! upgrade guard) are in `operator_tunnel_refusals.rs`.
//!
//! **Replacement race.** `replaced_between_select_and_dial` (a retire between
//! the row read and the dial) cannot be scheduled through production entry
//! points; the post-restart scenario here proves the observable outcome (the
//! new instance, a different guest boot identity), and the race itself is the
//! seeded simulation's and the owner acceptance test's (DD-6, DD-9).
//!
//! Lane: `integration-tests,kvm-tests`, `cargo xtask metal run --`.

#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]
#![allow(clippy::doc_markdown, reason = "kernel and protocol names in prose")]

use std::collections::BTreeSet;
use std::time::Duration;

use overdrive_control_plane::api::AllocStateWire;
use overdrive_control_plane::tunnel::wire::TunnelEnd;
use overdrive_core::id::AllocationId;
use overdrive_testing::guest_app::{GUEST_PEER_GUEST_PATH, tunnel_peer};
use overdrive_testing::overdrive_test;
use serial_test::serial;

use super::operator_tunnel_support::{
    END_BOUND, RUNNING_BOUND, SMALL_PIPE, STOP_NOT_ENDED, TUNNEL_PORT, TunnelRun,
    assert_ended_with, cfg_of, conn_lines, deploy_peer, deploy_service, expect_ended,
    expect_refused, wait_listening,
};
use super::vm_walking_skeleton::{TeardownBound, write_toml};
use super::vsock_support::{LANE_VM_MEMORY_BYTES, Lane, alloc_of};

/// Opens a tunnel, asks the guest for its boot identity, ends the session.
async fn boot_id(cfg: &std::path::Path, workload: &str, alloc: Option<&AllocationId>) -> String {
    let mut run = TunnelRun::open(cfg, workload, TUNNEL_PORT, alloc, SMALL_PIPE);
    run.write_all(tunnel_peer::BOOT_ID).await;
    let line = run.read_line().await;
    run.end_stdin().await;
    let (result, _) = run.outcome(END_BOUND).await;
    assert!(result.is_ok(), "the boot-identity session completes: {result:?}");
    line.strip_prefix(tunnel_peer::BOOT_ID_REPLY_PREFIX)
        .unwrap_or_else(|| panic!("a boot identity reply: {line:?}"))
        .to_owned()
}

/// US-OTT-4 AC 1 (D8, K7): after `workload restart` replaces the instance,
/// a new tunnel reaches the new instance: the guest's boot identity differs
/// from the first session's, and the old instance is no longer Running.
/// (The tunnel never reaches a stale address: the owner dials by allocation.)
/// Quint run: observable outcome of `replaced_between_select_and_dial`.
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn a_tunnel_after_a_restart_lands_on_the_new_instance() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-roll").await;
    let first = deploy_peer(&lane, "tunnel-roll").await;
    let cfg = cfg_of(&lane);
    let before = boot_id(&cfg, "tunnel-roll", None).await;

    overdrive_cli::commands::workload::restart(overdrive_cli::commands::workload::RestartArgs {
        id: "tunnel-roll".to_owned(),
        config_path: cfg.clone(),
    })
    .await
    .expect("restart the Service");
    let rows = lane
        .wait_rows("tunnel-roll", RUNNING_BOUND, "the replacement Running", |rows| {
            rows.iter().any(|r| alloc_of(r) != first && r.state == AllocStateWire::Running)
                && !rows.iter().any(|r| alloc_of(r) == first && r.state == AllocStateWire::Running)
        })
        .await;
    let second = rows
        .iter()
        .find(|r| alloc_of(r) != first && r.state == AllocStateWire::Running)
        .map(alloc_of)
        .expect("the new instance");
    wait_listening(&lane, &second, TUNNEL_PORT).await;

    let after = boot_id(&cfg, "tunnel-roll", None).await;
    assert_ne!(before, after, "the session is on the new instance: the boot identity changed");
    assert!(
        conn_lines(&second).iter().any(|l| l.contains("cmd=boot-id")),
        "the new instance's guest served the session: {:?}",
        conn_lines(&second)
    );
    lane.stop("tunnel-roll").await;
    lane.shutdown().await;
}

/// US-OTT-4 AC 3 (DD-6, DISCUSS Q5): `--alloc` pins exactly the named
/// instance: pinning the current Running instance reaches the same guest as
/// the unpinned tunnel; after `workload restart`, pinning the replaced
/// allocation (no longer Running) and pinning an allocation that never
/// existed are both refused with `tunnel_alloc_not_running`, naming
/// `overdrive workload describe`; pinning the new instance works and reaches
/// a different guest. (A node never holds two Running instances of one
/// Service: Services cannot share an endpoint, so with several Running
/// instances the deterministic choice is the pure
/// `select_tunnel_allocation`'s proptest, not a guest scenario.)
/// Tier 3; placement guest `cgroup-default`. Contract shape: bounded-change.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "the named allocation is not a Running instance of this workload")]
async fn alloc_pins_one_instance_and_a_replaced_or_unknown_pin_is_refused() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-pin").await;
    let first = deploy_peer(&lane, "tunnel-pin").await;
    let cfg = cfg_of(&lane);
    let unpinned = boot_id(&cfg, "tunnel-pin", None).await;
    let pinned = boot_id(&cfg, "tunnel-pin", Some(&first)).await;
    assert_eq!(unpinned, pinned, "pinning the one Running instance reaches the same guest");

    overdrive_cli::commands::workload::restart(overdrive_cli::commands::workload::RestartArgs {
        id: "tunnel-pin".to_owned(),
        config_path: cfg.clone(),
    })
    .await
    .expect("restart the Service");
    let rows = lane
        .wait_rows("tunnel-pin", RUNNING_BOUND, "the replacement Running", |rows| {
            rows.iter().any(|r| alloc_of(r) != first && r.state == AllocStateWire::Running)
        })
        .await;
    let second = rows
        .iter()
        .find(|r| alloc_of(r) != first && r.state == AllocStateWire::Running)
        .map(alloc_of)
        .expect("the new instance");
    wait_listening(&lane, &second, TUNNEL_PORT).await;

    let never = AllocationId::new("alloc-never-existed-0").expect("a valid allocation id");
    for stale in [&first, &never] {
        let run = TunnelRun::open(&cfg, "tunnel-pin", TUNNEL_PORT, Some(stale), SMALL_PIPE);
        let (result, stdout) = run.outcome(END_BOUND).await;
        let (status, body) = expect_refused(result);
        assert_eq!((status, body.error.as_str()), (409, "tunnel_alloc_not_running"), "{stale}");
        assert!(body.message.contains("overdrive workload describe"), "{}", body.message);
        assert!(stdout.is_empty(), "stdout is empty on a refusal");
    }
    let on_new = boot_id(&cfg, "tunnel-pin", Some(&second)).await;
    assert_ne!(on_new, pinned, "the pin on the new instance reaches a different guest");

    lane.stop("tunnel-pin").await;
    lane.shutdown().await;
}

/// US-OTT-4 AC 2 (D6): a port the Service does not declare is refused,
/// naming the declared ports, and nothing is dialled: the guest listener
/// served no connection, and stdout is empty.
/// Tier 3; placement guest `cgroup-default`. Contract shape: pure-function
/// on the refusal (the guest's connection set is the unchanged complement).
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn an_undeclared_port_is_refused_naming_the_declared_ports_and_nothing_is_dialled() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-ports").await;
    let alloc = deploy_peer(&lane, "tunnel-ports").await;
    let cfg = cfg_of(&lane);
    let conns_before = conn_lines(&alloc);

    let run = TunnelRun::open(&cfg, "tunnel-ports", 5900, None, SMALL_PIPE);
    let (result, stdout) = run.outcome(END_BOUND).await;
    let (status, body) = expect_refused(result);
    assert_eq!((status, body.error.as_str()), (409, "tunnel_port_not_declared"));
    assert!(
        body.message.contains(&TUNNEL_PORT.to_string()),
        "names the declared port: {}",
        body.message
    );
    assert!(stdout.is_empty(), "stdout is empty on a refusal");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(conn_lines(&alloc), conns_before, "the guest saw no connection");
    lane.stop("tunnel-ports").await;
    lane.shutdown().await;
}

/// US-OTT-1 UAT "Service not Running" (D6): a stopped Service is refused
/// naming `overdrive workload restart <id>`; stdout is empty.
/// Tier 3; placement guest `cgroup-default`. Contract shape: pure-function
/// on the refusal.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn a_stopped_service_is_refused_naming_the_restart_verb() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-off").await;
    let alloc = deploy_peer(&lane, "tunnel-off").await;
    lane.stop("tunnel-off").await;
    lane.wait_rows("tunnel-off", Duration::from_secs(60), "Terminated", |rows| {
        rows.iter().any(|r| alloc_of(r) == alloc && r.state == AllocStateWire::Terminated)
    })
    .await;
    let run = TunnelRun::open(&cfg_of(&lane), "tunnel-off", TUNNEL_PORT, None, SMALL_PIPE);
    let (result, stdout) = run.outcome(END_BOUND).await;
    let (status, body) = expect_refused(result);
    assert_eq!((status, body.error.as_str()), (409, "tunnel_no_running_instance"));
    assert!(
        body.message.contains("overdrive workload restart tunnel-off"),
        "names the next step: {}",
        body.message
    );
    assert!(stdout.is_empty());
    lane.shutdown().await;
}

/// US-OTT-1 UAT "Guest listener not accepting" (D6): the Service is Running
/// and declares the port but nothing in the guest listens. The guest's refusal
/// is reported as such, with its own status and message, and stdout is empty.
/// Tier 3; placement guest `cgroup-default`. Contract shape: pure-function
/// on the refusal.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
async fn a_running_guest_that_accepts_nothing_is_reported_as_refused_by_the_guest() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-deaf").await;
    deploy_service(&lane, "tunnel-deaf", 1, &[TUNNEL_PORT], &["idle"]).await;
    lane.running_alloc("tunnel-deaf", RUNNING_BOUND).await;
    let run = TunnelRun::open(&cfg_of(&lane), "tunnel-deaf", TUNNEL_PORT, None, SMALL_PIPE);
    let (result, stdout) = run.outcome(END_BOUND).await;
    let (status, body) = expect_refused(result);
    assert_eq!((status, body.error.as_str()), (502, "tunnel_guest_refused"));
    assert!(stdout.is_empty());
    lane.stop("tunnel-deaf").await;
    lane.shutdown().await;
}

/// US-OTT-1 AC 4, US-OTT-3 AC 4, US-OTT-4 AC 2 (K5): the six failure classes
/// an operator meets each print their own message: unknown service, non-VM
/// workload, undeclared port, no running instance, guest refused, and a
/// session ended by the Service stopping. The six texts are pairwise distinct
/// and stdout is empty for every refusal.
/// Tier 3; placement guest `cgroup-default`. Contract shape: pure-function
/// over the set of messages.
#[overdrive_test(guest = "cgroup-default", profile = "nested")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[serial(cgroup)]
#[should_panic(expected = "a Service stop did not end the open tunnel with AllocationEnded")]
async fn the_six_failure_classes_print_six_distinct_messages() {
    let _bound = TeardownBound::arm();
    let lane = Lane::boot("tunnel-six").await;
    let cfg = cfg_of(&lane);
    let mut texts: BTreeSet<String> = BTreeSet::new();

    // A VM Job (not a Service) for the non-VM refusal.
    let job = format!(
        "[job]\nid = \"six-job\"\n\n[vm]\ncommand = \"{GUEST_PEER_GUEST_PATH}\"\nargs = [\"idle\"]\n\
         kernel = \"{}\"\nrootfs = \"{}\"\n\n[resources]\ncpu = \"500m\"\nmemory = \"{LANE_VM_MEMORY_BYTES}B\"\n",
        lane.kit.kernel_path.display(),
        lane.image.rootfs.display(),
    );
    let spec = write_toml(lane.server_tmp.path(), "six-job.toml", &job);
    overdrive_cli::commands::deploy::deploy(overdrive_cli::commands::deploy::DeployArgs {
        spec,
        config_path: cfg.clone(),
    })
    .await
    .expect("deploy the Job");

    deploy_service(&lane, "six-deaf", 1, &[TUNNEL_PORT], &["idle"]).await;
    lane.running_alloc("six-deaf", RUNNING_BOUND).await;
    deploy_service(&lane, "six-off", 1, &[TUNNEL_PORT], &["idle"]).await;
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
        let run = TunnelRun::open(&cfg, workload, port, None, SMALL_PIPE);
        let (result, stdout) = run.outcome(END_BOUND).await;
        let (_, body) = expect_refused(result);
        assert!(stdout.is_empty(), "stdout is empty on the refusal of {workload}:{port}");
        texts.insert(body.message);
    }

    let alloc = deploy_peer(&lane, "six-live").await;
    let mut live = TunnelRun::open(&cfg, "six-live", TUNNEL_PORT, None, SMALL_PIPE);
    live.write_all(&tunnel_peer::request("six-live")).await;
    let _ = live.read_exactly(tunnel_peer::response("six-live").len()).await;
    lane.stop("six-live").await;
    lane.wait_rows("six-live", Duration::from_secs(60), "Terminated", |rows| {
        rows.iter().any(|r| alloc_of(r) == alloc && r.state == AllocStateWire::Terminated)
    })
    .await;
    let (result, _) = live.outcome_named(END_BOUND, STOP_NOT_ENDED).await;
    assert_ended_with(&result, TunnelEnd::AllocationEnded, STOP_NOT_ENDED);
    let cause = expect_ended(result);
    texts.insert(overdrive_cli::commands::tunnel::TunnelCliError::Ended { cause }.to_string());

    assert_eq!(texts.len(), 6, "six failure classes, six distinct messages: {texts:#?}");
    lane.shutdown().await;
}
