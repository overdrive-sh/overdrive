//! `explains`, the pure predicate "the stop's own exit" (feature `restart-history-across-replacement`,
//! D15, D18; ADR-0441, ADR-0444; feature-delta section 3.4c, Gate G-5): the nine combinations of the
//! guest's claim and the host's `shutdown` mark, the `VmmOnly` mark cases and each row of the
//! report / kind / OOM table, asserted over a generated range against a closed-form oracle that
//! restates the delta's tables and reads no status number.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. The body is complete against the pinned shapes and is
//! not declared in `tests/acceptance.rs`: it needs `ExitEvent.report`, `ExitEvent.host_stop` and
//! `ExitEvent.oom: OomObservation` (the in-place layout change of `ExitEvent`, D13, D18) and the
//! function `overdrive_core::traits::exit_report::explains(&ExitEvent) -> bool`. The delta writes
//! `explains(event)` and pins no module or borrow shape: this body reads it as a free function in
//! the module that holds the other D18 types, over a borrowed event. The activating step moves this
//! file up one directory, adds its `mod` line and runs it RED first.
//!
//! CONTRACT_SHAPE: pure-function (proptest). Evidence tier: Tier 1, layer 1, default lane.

#![allow(clippy::doc_markdown)]

use overdrive_core::id::AllocationId;
use overdrive_core::traits::driver::{ExitEvent, ExitKind, OomFacts};
use overdrive_core::traits::exit_report::{
    ExitReport, HostStop, OomObservation, OomReadFailure, ShutdownMark, StopDelivery, explains,
};
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

fn config() -> ProptestConfig {
    ProptestConfig { failure_persistence: None, ..ProptestConfig::default() }
}

fn event(report: ExitReport, host_stop: HostStop, kind: ExitKind, oom: OomObservation) -> ExitEvent {
    ExitEvent {
        alloc: AllocationId::new("alloc-a").expect("alloc"),
        kind,
        stderr_tail: None,
        report,
        host_stop,
        oom,
    }
}

const SHUTDOWNS: [ShutdownMark; 3] =
    [ShutdownMark::NotAttempted, ShutdownMark::Attempted, ShutdownMark::Failed];
const CLAIMS: [StopDelivery; 3] =
    [StopDelivery::NotDelivered, StopDelivery::TermDelivered, StopDelivery::KillDelivered];

fn shutdown() -> impl Strategy<Value = ShutdownMark> {
    prop::sample::select(SHUTDOWNS.to_vec())
}

fn claim() -> impl Strategy<Value = StopDelivery> {
    prop::sample::select(CLAIMS.to_vec())
}

/// A kind of the range production can produce: a clean exit, a nonzero voluntary exit (any code in
/// `1..=255`) and a signal death (any signal in `1..=64`).
fn kind() -> impl Strategy<Value = ExitKind> {
    prop_oneof![
        Just(ExitKind::CleanExit),
        (1i32..=255).prop_map(|n| ExitKind::Crashed { exit_code: Some(n), signal: None }),
        (1i32..=64).prop_map(|s| ExitKind::Crashed { exit_code: None, signal: Some(s) }),
    ]
}

fn oom() -> impl Strategy<Value = OomObservation> {
    prop_oneof![
        Just(OomObservation::NotRead),
        Just(OomObservation::Clear),
        Just(OomObservation::Killed(OomFacts { limit_bytes: 1 << 30, oom_kill_count: 1 })),
        prop::sample::select(vec![
            OomReadFailure::ScopeGone,
            OomReadFailure::Denied,
            OomReadFailure::Malformed,
            OomReadFailure::TimedOut,
            OomReadFailure::Io,
        ])
        .prop_map(|failure| OomObservation::Unreadable { failure }),
    ]
}

/// The delta's tables, restated. The host's mark is read first: a delivery claim counts only over
/// `Attempted`. No status number decides anything except through the typed `kind`.
fn oracle(report: ExitReport, host: HostStop, kind: &ExitKind, oom: OomObservation) -> bool {
    match report {
        ExitReport::GuestReported { stop } => {
            let effective = match (stop, host.shutdown) {
                (StopDelivery::NotDelivered, _) => StopDelivery::NotDelivered,
                (delivered, ShutdownMark::Attempted) => delivered,
                (_, ShutdownMark::NotAttempted | ShutdownMark::Failed) => StopDelivery::NotDelivered,
            };
            if effective == StopDelivery::NotDelivered || oom != OomObservation::NotRead {
                return false;
            }
            match kind {
                ExitKind::CleanExit => true,
                ExitKind::Crashed { exit_code: Some(_), signal: None } => true,
                ExitKind::Crashed { exit_code: None, signal: Some(15) } => true,
                ExitKind::Crashed { exit_code: None, signal: Some(9) } => {
                    effective == StopDelivery::KillDelivered
                }
                ExitKind::Crashed { .. } => false,
            }
        }
        ExitReport::VmmOnly => {
            host.terminate_sent
                && oom == OomObservation::Clear
                && matches!(kind, ExitKind::Crashed { exit_code: None, signal: Some(15 | 9) })
        }
    }
}

proptest! {
    #![proptest_config(config())]

    /// Over a generated range of guest-reported events, `explains` equals the tables: a delivery
    /// claim over `NotAttempted` or `Failed` never explains, `NotDelivered` never explains, SIGKILL
    /// is explained only by a `KillDelivered` claim, any voluntary code is explained after delivery.
    #[test]
    fn a_guest_reported_exit_is_explained_exactly_as_the_tables_say(
        stop in claim(), mark in shutdown(), terminate_sent in any::<bool>(), kind in kind()
    ) {
        let host = HostStop { shutdown: mark, terminate_sent };
        let report = ExitReport::GuestReported { stop };
        let got = explains(&event(report, host, kind.clone(), OomObservation::NotRead));
        prop_assert_eq!(
            got,
            oracle(report, host, &kind, OomObservation::NotRead),
            "claim {:?} mark {:?} kind {:?}", stop, mark, kind
        );
    }

    /// A `VmmOnly` exit is explained only when the host sent its terminate signal, the OOM read
    /// was `Clear` and the VMM's own end is a SIGTERM or SIGKILL death.
    #[test]
    fn a_vmm_only_exit_is_explained_exactly_as_the_tables_say(
        mark in shutdown(), terminate_sent in any::<bool>(), kind in kind(), oom in oom()
    ) {
        let host = HostStop { shutdown: mark, terminate_sent };
        let got = explains(&event(ExitReport::VmmOnly, host, kind.clone(), oom));
        prop_assert_eq!(
            got,
            oracle(ExitReport::VmmOnly, host, &kind, oom),
            "terminate_sent {} kind {:?} oom {:?}", terminate_sent, kind, oom
        );
    }

    /// A claim of delivery over a `shutdown` mark that is not `Attempted` never explains, whatever
    /// the kind: the host's own fact is read first.
    #[test]
    fn a_delivery_claim_over_an_unattempted_or_failed_shutdown_never_explains(
        delivered in prop::sample::select(vec![StopDelivery::TermDelivered, StopDelivery::KillDelivered]),
        mark in prop::sample::select(vec![ShutdownMark::NotAttempted, ShutdownMark::Failed]),
        terminate_sent in any::<bool>(), kind in kind()
    ) {
        let host = HostStop { shutdown: mark, terminate_sent };
        let ev = event(ExitReport::GuestReported { stop: delivered }, host, kind, OomObservation::NotRead);
        prop_assert!(!explains(&ev));
    }

    /// A `VmmOnly` exit with `terminate_sent` false never explains, over every kind, mark and read.
    #[test]
    fn a_vmm_only_exit_without_a_terminate_signal_never_explains(
        mark in shutdown(), kind in kind(), oom in oom()
    ) {
        let host = HostStop { shutdown: mark, terminate_sent: false };
        prop_assert!(!explains(&event(ExitReport::VmmOnly, host, kind, oom)));
    }
}

/// The named rows of Gate G-5: the status number never decides.
#[test]
fn the_status_number_never_decides_an_exit_of_the_named_rows() {
    let attempted = HostStop { shutdown: ShutdownMark::Attempted, terminate_sent: true };
    let code = |n| ExitKind::Crashed { exit_code: Some(n), signal: None };
    let signal = |s| ExitKind::Crashed { exit_code: None, signal: Some(s) };
    let guest = |stop| ExitReport::GuestReported { stop };
    let one = |report, kind| explains(&event(report, attempted, kind, OomObservation::NotRead));

    // `Exited(137)` and `Exited(143)` with `NotDelivered` are crashes, the exit's own.
    assert!(!one(guest(StopDelivery::NotDelivered), code(137)), "Exited(137) NotDelivered");
    assert!(!one(guest(StopDelivery::NotDelivered), code(143)), "Exited(143) NotDelivered");
    // `Signaled(9)` with `TermDelivered` is a crash; with `KillDelivered` it is the escalation.
    assert!(!one(guest(StopDelivery::TermDelivered), signal(9)), "Signaled(9) TermDelivered");
    assert!(one(guest(StopDelivery::KillDelivered), signal(9)), "Signaled(9) KillDelivered");
    // `Signaled(15)` and a clean exit with `TermDelivered` are explained.
    assert!(one(guest(StopDelivery::TermDelivered), signal(15)));
    assert!(one(guest(StopDelivery::TermDelivered), ExitKind::CleanExit));
    // `Signaled(11)` with `TermDelivered` is a crash during a stop.
    assert!(!one(guest(StopDelivery::TermDelivered), signal(11)));
    // `Exited(1)` with `TermDelivered` follows R19: the stop's class.
    assert!(one(guest(StopDelivery::TermDelivered), code(1)));
    // A force-killed VMM: explained on a `Clear` read, a crash on `Killed` and on `Unreadable`.
    let vmm = |oom| explains(&event(ExitReport::VmmOnly, attempted, signal(9), oom));
    assert!(vmm(OomObservation::Clear));
    assert!(!vmm(OomObservation::Killed(OomFacts { limit_bytes: 1, oom_kill_count: 1 })));
    assert!(!vmm(OomObservation::Unreadable { failure: OomReadFailure::ScopeGone }));
}
