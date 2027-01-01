//! The host's stop mark and the guest's typed exit report on a real `VmDriver` (feature
//! `restart-history-across-replacement`, D18, X-1; ADR-0441, ADR-0444; feature-delta section 3.4c
//! "The host fact that gates the guest's claim", Gate G-5): the mark is recorded before the
//! `SHUTDOWN` write, the watcher samples it when it reads the `EXIT` line, a guest's claim over a
//! host that never stopped is carried as observed (the join voids it), an out-of-domain line is read
//! as no report, and the OOM observation is `NotRead` for a guest-reported exit.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. The body is complete against the pinned shapes and is
//! not declared in `tests/acceptance.rs`: it needs `ExitEvent.report`, `ExitEvent.host_stop` and
//! `ExitEvent.oom: OomObservation` (the in-place layout change of `ExitEvent`), the guest wire
//! `EXIT <exited|signaled> <n> <none|term|kill>` and the stop's own event. The fixtures are those of
//! `vm_driver_stop_event.rs` (`started`, `Started`, `yields`), made `pub(super)` at activation. The
//! activating step moves this file up one directory, adds its `mod` line and runs it RED first.
//!
//! CONTRACT_SHAPE: bounded-change. Universe: the one allocation's exit event and the guest's
//! control-channel lines.

#![allow(clippy::doc_markdown, clippy::expect_used)]

use std::time::Duration;

use overdrive_core::traits::driver::{Driver, ExitKind};
use overdrive_core::traits::exit_report::{
    ExitReport, OomObservation, ShutdownMark, StopDelivery,
};
use tempfile::TempDir;

use super::vm_driver_stop_event::{Started, started, yields};

/// Given a VM whose guest answers the host's `SHUTDOWN` with `EXIT exited 0 term`
/// When the driver stops it
/// Then the one event reports the guest's claim `TermDelivered`, the host's mark `Attempted`
/// (recorded before the write the guest answered), and no OOM read.
#[tokio::test]
async fn a_stop_the_guest_answered_carries_an_attempted_mark_and_the_guests_claim() {
    let tmp = TempDir::new().expect("tempdir");
    let Started { driver, handle, mut guest, .. } = started(&tmp, "stop-mark-honest").await;
    let mut exits = driver.take_exit_receiver().expect("the exit receiver is taken once");
    driver.release_for_exit_emission(&handle).await;

    let stop = {
        let driver = driver.clone();
        let handle = handle.clone();
        tokio::spawn(async move { driver.stop(&handle).await })
    };
    let mut lines = Vec::new();
    while let Some(line) = guest.next_line().await {
        let shutdown = line == "SHUTDOWN";
        lines.push(line);
        if shutdown {
            guest.write("EXIT exited 0 term");
            break;
        }
    }
    assert!(lines.iter().any(|l| l == "SHUTDOWN"), "the host wrote SHUTDOWN, saw {lines:?}");
    stop.await.expect("stop joins").expect("the stop lands");

    let event = tokio::time::timeout(Duration::from_secs(1), exits.recv())
        .await
        .expect("the stop's exit is reported")
        .expect("an event");
    assert_eq!(event.report, ExitReport::GuestReported { stop: StopDelivery::TermDelivered });
    assert_eq!(event.host_stop.shutdown, ShutdownMark::Attempted);
    assert_eq!(event.kind, ExitKind::CleanExit);
    assert_eq!(event.oom, OomObservation::NotRead, "a guest-reported exit reads no OOM facts");
}

/// Given a VM whose guest reports `EXIT exited 0 term` though the host never asked it to stop
/// When the report is read
/// Then the event carries the claim as observed with a `NotAttempted` mark: the join, not the driver,
/// voids it.
#[tokio::test]
async fn a_claim_over_a_host_that_never_stopped_carries_a_not_attempted_mark() {
    let tmp = TempDir::new().expect("tempdir");
    let Started { driver, handle, guest, .. } = started(&tmp, "stop-mark-forged").await;
    let mut exits = driver.take_exit_receiver().expect("the exit receiver is taken once");
    driver.release_for_exit_emission(&handle).await;

    guest.write("EXIT exited 0 term");
    yields().await;
    let event = tokio::time::timeout(Duration::from_secs(1), exits.recv())
        .await
        .expect("the exit is reported")
        .expect("an event");
    assert_eq!(event.report, ExitReport::GuestReported { stop: StopDelivery::TermDelivered });
    assert_eq!(event.host_stop.shutdown, ShutdownMark::NotAttempted);
    assert!(!event.host_stop.terminate_sent);
}

/// Given a VM whose guest writes an out-of-domain exit line (signal 0, signal 65, code 256)
/// When the line is read
/// Then it is a malformed control line: the exit is read from the VMM's own end (`VmmOnly`).
#[tokio::test]
async fn an_out_of_domain_exit_line_is_read_as_no_report() {
    for (name, line) in [
        ("stop-mark-sig0", "EXIT signaled 0 none"),
        ("stop-mark-sig65", "EXIT signaled 65 none"),
        ("stop-mark-code256", "EXIT exited 256 none"),
    ] {
        let tmp = TempDir::new().expect("tempdir");
        let Started { driver, vmm, handle, guest, .. } = started(&tmp, name).await;
        let mut exits = driver.take_exit_receiver().expect("the exit receiver is taken once");
        driver.release_for_exit_emission(&handle).await;

        guest.write(line);
        yields().await;
        assert!(vmm.kill(handle.pid.expect("the handle names the VMM")), "{name}: the VMM is killed");
        let event = tokio::time::timeout(Duration::from_secs(1), exits.recv())
            .await
            .unwrap_or_else(|_| panic!("{name}: the exit is reported"))
            .expect("an event");
        assert_eq!(event.report, ExitReport::VmmOnly, "{name}: `{line}` read as a report");
    }
}
