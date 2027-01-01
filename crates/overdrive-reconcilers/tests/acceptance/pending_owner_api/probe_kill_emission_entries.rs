//! The probe-kill pacing entry of `ServiceLifecycle`'s View (restart-history-across-replacement D12,
//! ADR-0438; feature-delta sections 3.4b and 3.7.6; Gate G-4): one entry per allocation, keyed by the
//! cause (`Kill(StoppedBy)` with the planned action's stopper), holding the emission count and the
//! instant of the last emission; a newer probe row does not reset it; a cause that changes replaces
//! it; an entry is dropped when no kill is planned.
//!
//! CONTRACT_SHAPE: pure-function. Owner path: `ServiceLifecycleReconciler::new().reconcile`, the pure
//! surface. Oracle: the next View's `probe_kill_emissions`. Tier 1, default lane, layer 1.
//!
//! PENDING OWNER API, COMPILED-AT-ACTIVATION. Not declared in `tests/acceptance.rs`: it names
//! `ServiceLifecycleView::probe_kill_emissions: BTreeMap<AllocationId, (ProbeEmissionKind,
//! PacedEmission)>` (a new `pub` field, feature-delta section 3.4b) and `ProbeEmissionKind` (`pub` in
//! `overdrive_reconcilers::service_lifecycle`, section 3.7.6). The helpers are those of
//! `probe_kill_pacing.rs`, which this file reads through `super` once it sits beside it; the
//! activating step moves this file up one directory, adds its `mod` line and runs it RED first.

#![allow(clippy::doc_markdown, clippy::expect_used, clippy::missing_panics_doc)]

use overdrive_core::transition_reason::StoppedBy;
use overdrive_reconcilers::service_lifecycle::{ProbeEmissionKind, ServiceLifecycleView};
use overdrive_reconcilers::workload_lifecycle::PacedEmission;

use super::probe_kill_pacing::{evaluate, liveness_crossed, millis, startup_crossed};

fn entry(view: &ServiceLifecycleView, alloc: &str) -> Option<(ProbeEmissionKind, PacedEmission)> {
    view.probe_kill_emissions
        .get(&overdrive_core::id::AllocationId::new(alloc).expect("id"))
        .copied()
}

/// Given a liveness verdict that holds
/// When the kill is emitted at t=10 s, held back at t=10.5 s and a newer probe row arrives
/// Then the entry is `(Kill(LivenessProbe), attempts 1, 10 s)` throughout: a newer row resets nothing.
#[test]
fn the_entry_names_the_cause_and_the_first_emission_and_survives_a_newer_row() {
    let expected = (
        ProbeEmissionKind::Kill(StoppedBy::LivenessProbe),
        PacedEmission { attempts: 1, last_attempt_at: millis(10_000) },
    );
    let (_, view) =
        evaluate(&liveness_crossed("svc-0", 1), &ServiceLifecycleView::default(), 10_000);
    assert_eq!(entry(&view, "svc-0"), Some(expected), "the first emission is recorded");

    let (held, view) = evaluate(&liveness_crossed("svc-0", 2), &view, 10_500);
    assert!(held.is_empty() || !held.iter().any(|a| format!("{a:?}").contains("StopAllocation")));
    assert_eq!(entry(&view, "svc-0"), Some(expected), "a newer row reset the backoff");
}

/// Given a startup kill emitted at t=61 s
/// When the startup verdict lapses and a liveness verdict is crossed at t=61.1 s
/// Then the first emission of the changed cause is immediate and the entry becomes its own.
#[test]
fn a_changed_cause_replaces_the_entry_and_emits_immediately() {
    let (_, view) =
        evaluate(&startup_crossed("svc-0", 1), &ServiceLifecycleView::default(), 61_000);
    assert_eq!(
        entry(&view, "svc-0").map(|(kind, _)| kind),
        Some(ProbeEmissionKind::Kill(StoppedBy::StartupProbe))
    );

    let (actions, view) = evaluate(&liveness_crossed("svc-0", 2), &view, 61_100);

    assert!(
        actions.iter().any(|a| format!("{a:?}").contains("LivenessProbe")),
        "the changed cause emits at once: {actions:?}"
    );
    assert_eq!(
        entry(&view, "svc-0"),
        Some((
            ProbeEmissionKind::Kill(StoppedBy::LivenessProbe),
            PacedEmission { attempts: 1, last_attempt_at: millis(61_100) }
        ))
    );
}

/// Given an entry and a verdict that recovers
/// Then the next View holds no entry: the entries are exactly the allocations planned a kill.
#[test]
fn the_entry_is_dropped_when_no_kill_is_planned() {
    let (_, view) =
        evaluate(&liveness_crossed("svc-0", 1), &ServiceLifecycleView::default(), 10_000);
    assert!(entry(&view, "svc-0").is_some());

    let recovered = super::probe_kill_pacing::evaluate(
        &overdrive_reconcilers::service_lifecycle::ServiceLifecycleState::default(),
        &view,
        10_200,
    );

    assert!(recovered.1.probe_kill_emissions.is_empty(), "a dropped verdict left its entry");
}
