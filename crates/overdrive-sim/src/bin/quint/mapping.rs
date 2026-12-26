//! Effect-to-action mapping: raw effects recorded in a `SpecTrace` become the Quint actions of
//! the owner's spec (reference table: `docs/feature/dst-seed-exploration/spike/
//! findings-quint-composed.md` § "Reference: effect to action mapping").
//!
//! SCAFFOLD: true — DISTILL for `dst-seed-exploration`. `map_volume`, `map_gateway` and the
//! `Mapped*` shapes are crate-private, chosen by DISTILL (ADR-0401).

use overdrive_sim::{GatewayStep, VolumeStep};

/// One mapped scenario step: the spec actions in order (empty for a state-only step) and the
/// boolean Quint expression over the projected state, evaluated after the actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedStep {
    /// Spec action expressions, e.g. `WlStart(1)`.
    pub(crate) actions: Vec<String>,
    /// The `expect` expression; only projected variables and `Safety` appear in it.
    pub(crate) expect: String,
}

/// A whole mapped trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedTrace {
    /// The chain before the first step: `init.then(Declare)` (volume) or `init` (gateway).
    pub(crate) prelude: &'static str,
    /// The steps, in order.
    pub(crate) steps: Vec<MappedStep>,
    /// Allocations launched in this trace (volume): `NA = max(6, launches)`.
    pub(crate) launches: usize,
    /// Fault-budget actions in this trace (volume): `VmmSigkill`, `DeviceSlow`, `LaunchCmdFail`,
    /// `CpCrash`, `NodeReboot`. Zero for the gateway.
    pub(crate) faults: usize,
}

/// An effect with no enabled spec action. Never mapped to a stutter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappingError {
    /// Index of the step holding the effect.
    pub(crate) step: usize,
    /// Debug rendering of the unmapped effect.
    pub(crate) effect: String,
}

/// Map a `node_volume` trace.
pub fn map_volume(steps: &[VolumeStep]) -> Result<MappedTrace, MappingError> {
    let _ = steps;
    panic!("RED scaffold: map_volume is not implemented (ADR-0401)")
}

/// Map a `gateway_application` trace; generations are numbered 1.. by first appearance.
pub fn map_gateway(steps: &[GatewayStep]) -> Result<MappedTrace, MappingError> {
    let _ = steps;
    panic!("RED scaffold: map_gateway is not implemented (ADR-0401)")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use overdrive_sim::{
        ApplicationStatusRead, ClaimRead, GatewayEffect, LaunchClaim, StartOutcome, VolumeEffect,
    };

    use super::*;

    fn declared() -> VolumeStep {
        VolumeStep { effects: vec![VolumeEffect::Declared], claim: ClaimRead::Free }
    }

    fn step(effects: Vec<VolumeEffect>, claim: ClaimRead) -> VolumeStep {
        VolumeStep { effects, claim }
    }

    /// The actions the mapper gives the one step that follows `Declared`.
    fn volume_actions(effects: Vec<VolumeEffect>) -> Vec<String> {
        let mapped = map_volume(&[declared(), step(effects, ClaimRead::Free)])
            .expect("the effects map to spec actions");
        mapped.steps.last().expect("a second step").actions.clone()
    }

    fn actions(expected: &[&str]) -> Vec<String> {
        expected.iter().map(|action| (*action).to_owned()).collect()
    }

    /// Contract: a volume trace starts `init.then(Declare)`, and the projected state is the
    /// volume's active flag and whether the claim is held. Owner path: `VolumeBacking::
    /// claim_state` read at the end of each step. Oracle: the prelude and the `expect` text
    /// for each claim read. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_volume is not implemented")]
    fn a_volume_trace_starts_declared_and_projects_active_and_claim() {
        let mapped = map_volume(&[
            declared(),
            step(vec![], ClaimRead::NotFound),
            step(vec![], ClaimRead::Held),
        ])
        .expect("a declare-only trace maps");

        assert_eq!(mapped.prelude, "init.then(Declare)");
        assert_eq!(mapped.steps[0].actions, Vec::<String>::new(), "Declared is in the prelude");
        assert_eq!(
            mapped.steps[0].expect,
            "st.active == true and (st.claim != 0) == false and Safety"
        );
        assert_eq!(
            mapped.steps[1].expect,
            "st.active == false and (st.claim != 0) == false and Safety"
        );
        assert_eq!(
            mapped.steps[2].expect,
            "st.active == true and (st.claim != 0) == true and Safety"
        );
    }

    /// Contract: each launch effect maps to the spec action the reference table names. Oracle:
    /// the action list per effect list. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_volume is not implemented")]
    fn volume_launch_effects_map_to_the_reference_table_actions() {
        use VolumeEffect::{
            ClaimDrained, ClaimObserved, ControlPlaneRestarted, EnsureActivated, EnsureCreated,
            GuestReady, LaunchBegun, NodeRebooted, OrphanReclaimed, StartReturned,
            VmmCreateAccepted, VmmCreateRefused, VmmKilled,
        };
        let held_dead = ClaimObserved { alloc: 1, claim: LaunchClaim::HeldDead };
        let cases: Vec<(Vec<VolumeEffect>, Vec<String>)> = vec![
            (vec![LaunchBegun { alloc: 1 }], actions(&["WlStart(1)"])),
            (
                vec![EnsureCreated { alloc: 1 }, EnsureActivated { alloc: 1 }],
                actions(&["LaunchEnsureCreate(1)", "LaunchEnsureActivate(1)"]),
            ),
            (vec![EnsureCreated { alloc: 1 }], actions(&["LaunchEnsureCreate(1)"])),
            (
                vec![ClaimObserved { alloc: 1, claim: LaunchClaim::Free }],
                actions(&["LaunchCheck(1)"]),
            ),
            (
                vec![ClaimObserved { alloc: 1, claim: LaunchClaim::HeldLive }],
                actions(&["LaunchPoll(1)"]),
            ),
            (vec![held_dead.clone()], actions(&[])),
            (vec![VmmCreateAccepted { alloc: 1 }], actions(&["VmmSpawn(1)"])),
            (vec![VmmCreateRefused { alloc: 1 }], actions(&["VmmSpawnFail(1)"])),
            (vec![GuestReady { alloc: 1 }], actions(&["GuestReady(1)"])),
            (
                vec![held_dead, StartReturned { alloc: 1, outcome: StartOutcome::HeldVolume }],
                actions(&["DeviceSlow", "LaunchPoll(1)", "LaunchPoll(1)", "LaunchHeldFail(1)"]),
            ),
            (
                vec![StartReturned { alloc: 1, outcome: StartOutcome::VolumeUnavailable }],
                actions(&["LaunchUnavailable(1)"]),
            ),
            (
                vec![StartReturned { alloc: 1, outcome: StartOutcome::CommandFailed }],
                actions(&["LaunchCmdFail(1)"]),
            ),
            (
                vec![StartReturned { alloc: 1, outcome: StartOutcome::BootDeadlineExceeded }],
                actions(&["BootDeadline(1)"]),
            ),
            (vec![VmmKilled { alloc: 1 }], actions(&["VmmSigkill(1)"])),
            (
                vec![ClaimDrained, ClaimObserved { alloc: 2, claim: LaunchClaim::Free }],
                actions(&["Drain", "LaunchCheck(2)"]),
            ),
            (vec![ControlPlaneRestarted], actions(&["CpCrash"])),
            (vec![OrphanReclaimed { alloc: 1 }], actions(&["Reclaim(1)"])),
            (vec![NodeRebooted], actions(&["NodeReboot"])),
        ];

        for (effects, expected) in cases {
            let described = format!("{effects:?}");
            assert_eq!(volume_actions(effects), expected, "effects {described}");
        }
    }

    /// Contract: an effect with no enabled spec action is an error, never a stutter. Oracle:
    /// the error names the step and the effect. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_volume is not implemented")]
    fn an_activate_without_its_create_is_an_unmapped_effect() {
        let outcome = map_volume(&[
            declared(),
            step(vec![VolumeEffect::EnsureActivated { alloc: 1 }], ClaimRead::Free),
        ]);

        let error = outcome.expect_err("a lone activate has no spec action");
        assert_eq!(error.step, 1, "the error names the step holding the effect");
        assert!(
            error.effect.contains("EnsureActivated"),
            "the error names the effect; got {:?}",
            error.effect
        );
    }

    /// Contract: the instance parameters of a trace follow its launches and its fault-budget
    /// actions (`NA = max(6, launches)`, `FB` = the five fault-budget actions). Oracle: the
    /// counts. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_volume is not implemented")]
    fn a_volume_trace_counts_its_launches_and_fault_budget_actions() {
        use VolumeEffect::{
            ControlPlaneRestarted, LaunchBegun, NodeRebooted, StartReturned, VmmKilled,
        };
        let mapped = map_volume(&[
            declared(),
            step(vec![LaunchBegun { alloc: 1 }], ClaimRead::Held),
            step(vec![VmmKilled { alloc: 1 }], ClaimRead::Held),
            step(vec![LaunchBegun { alloc: 2 }], ClaimRead::Held),
            step(vec![ControlPlaneRestarted], ClaimRead::Held),
            step(vec![NodeRebooted], ClaimRead::Free),
            step(
                vec![StartReturned { alloc: 2, outcome: StartOutcome::CommandFailed }],
                ClaimRead::Free,
            ),
        ])
        .expect("the trace maps");

        assert_eq!(mapped.launches, 2, "two allocations were launched");
        assert_eq!(
            mapped.faults, 4,
            "VmmSigkill, CpCrash, NodeReboot and LaunchCmdFail each draw on the fault budget"
        );
    }

    fn status(
        staged: Option<u64>,
        current: Option<u64>,
        draining: &[u64],
    ) -> ApplicationStatusRead {
        ApplicationStatusRead { staged, current, draining: draining.to_vec() }
    }

    /// An accepted status row the owner published.
    fn published(staged: Option<u64>, current: Option<u64>, draining: &[u64]) -> GatewayEffect {
        GatewayEffect::StatusPublished(status(staged, current, draining))
    }

    fn gateway_step(effects: Vec<GatewayEffect>, end: ApplicationStatusRead) -> GatewayStep {
        GatewayStep { effects, status: end }
    }

    fn gateway_actions(steps: &[GatewayStep]) -> Vec<Vec<String>> {
        map_gateway(steps)
            .expect("the effects map to spec actions")
            .steps
            .into_iter()
            .map(|mapped| mapped.actions)
            .collect()
    }

    /// Contract: a gateway trace starts at `init`; generation ids are numbered by the order in
    /// which the owner's rows stage them, and the projected state is the current and draining
    /// generation sets as those numbers (`staged` is read for the derivation and not compared).
    /// Oracle: the prelude and the `expect` text. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn a_gateway_trace_starts_at_init_and_numbers_generations_by_the_order_the_owner_staged_them() {
        let mapped = map_gateway(&[
            gateway_step(vec![], status(None, None, &[])),
            gateway_step(
                vec![GatewayEffect::RouteDeclared, published(Some(907), None, &[])],
                status(Some(907), None, &[]),
            ),
            gateway_step(vec![published(None, Some(907), &[])], status(None, Some(907), &[])),
            gateway_step(
                vec![published(Some(911), Some(907), &[])],
                status(Some(911), Some(907), &[]),
            ),
            gateway_step(vec![published(None, Some(911), &[907])], status(None, Some(911), &[907])),
        ])
        .expect("the trace maps");

        assert_eq!(mapped.prelude, "init");
        assert_eq!(
            mapped.steps[0].expect,
            "st.current.map(o => o.gid) == Set() and st.draining.map(o => o.gid) == Set() and Safety"
        );
        assert_eq!(
            mapped.steps[2].expect,
            "st.current.map(o => o.gid) == Set(1) and st.draining.map(o => o.gid) == Set() and Safety"
        );
        assert_eq!(
            mapped.steps[4].expect,
            "st.current.map(o => o.gid) == Set(2) and st.draining.map(o => o.gid) == Set(1) and Safety"
        );
    }

    /// Contract: each gateway effect and each difference between consecutive published rows maps
    /// to the spec action the effect-to-action table names (feature-delta § "Effect to action"):
    /// a new staged id is `stage`, a staged id that becomes current is a true `probe_result`, a
    /// draining id that leaves the next row is `retire`. Oracle: the action list per step.
    /// Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn gateway_effects_and_published_row_differences_map_to_the_effect_to_action_table() {
        let steps = [
            gateway_step(vec![], status(None, None, &[])),
            gateway_step(
                vec![GatewayEffect::RouteDeclared, published(Some(907), None, &[])],
                status(Some(907), None, &[]),
            ),
            gateway_step(vec![published(None, Some(907), &[])], status(None, Some(907), &[])),
            gateway_step(vec![GatewayEffect::ConnectionOpened], status(None, Some(907), &[])),
            gateway_step(
                vec![published(Some(911), Some(907), &[])],
                status(Some(911), Some(907), &[]),
            ),
            gateway_step(vec![published(None, Some(911), &[907])], status(None, Some(911), &[907])),
            gateway_step(
                vec![GatewayEffect::ConnectionClosed { generation: 907 }],
                status(None, Some(911), &[907]),
            ),
            gateway_step(vec![published(None, Some(911), &[])], status(None, Some(911), &[])),
            gateway_step(vec![GatewayEffect::GatewayRestarted], status(None, Some(911), &[])),
            gateway_step(vec![GatewayEffect::RouteWithdrawn], status(None, Some(911), &[])),
        ];

        let actions = gateway_actions(&steps);

        assert_eq!(actions[0], Vec::<String>::new(), "the composed observation is state-only");
        assert_eq!(actions[1], vec!["route_declare", "stage"]);
        assert_eq!(actions[2], vec!["probe_result(1, true)"]);
        assert_eq!(actions[3], vec!["open_connection"]);
        assert_eq!(actions[4], vec!["stage"]);
        assert_eq!(actions[5], vec!["probe_result(2, true)"]);
        assert_eq!(actions[6], vec!["close_connection(1)"]);
        assert_eq!(actions[7], vec!["retire(1)"]);
        assert_eq!(actions[8], Vec::<String>::new(), "a restart is a state-only step");
        assert_eq!(actions[9], vec!["route_withdraw"]);
    }

    /// Contract: a staged id that clears without being promoted, with no Route withdrawn and no
    /// restart since the stage, is the spec's failed `probe_result` (a rejected promotion lands
    /// here too). The failure is read from the rows; no effect says it. Oracle: the action text.
    /// Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn a_staged_generation_that_clears_without_promotion_is_a_failed_probe_result() {
        let actions = gateway_actions(&[
            gateway_step(vec![], status(None, None, &[])),
            gateway_step(
                vec![GatewayEffect::RouteDeclared, published(Some(907), None, &[])],
                status(Some(907), None, &[]),
            ),
            gateway_step(vec![published(None, None, &[])], status(None, None, &[])),
        ]);

        assert_eq!(actions[2], vec!["probe_result(1, false)"]);
    }

    /// Contract: a staged id that clears in the row that follows a withdrawn Route is part of
    /// `route_withdraw` and has no result of its own. Oracle: the action text. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn a_staged_generation_cleared_by_a_withdrawn_route_has_no_probe_result() {
        let actions = gateway_actions(&[
            gateway_step(vec![], status(None, None, &[])),
            gateway_step(
                vec![GatewayEffect::RouteDeclared, published(Some(907), None, &[])],
                status(Some(907), None, &[]),
            ),
            gateway_step(
                vec![GatewayEffect::RouteWithdrawn, published(None, None, &[])],
                status(None, None, &[]),
            ),
        ]);

        assert_eq!(actions[2], vec!["route_withdraw"]);
    }

    /// Contract: a staged id replaced by another staged id has no result (supersession): the
    /// second row is a `stage` and nothing for the first id; the token numbering continues. Oracle:
    /// the action text. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn a_superseded_staged_generation_has_no_probe_result_and_the_numbering_continues() {
        let actions = gateway_actions(&[
            gateway_step(vec![], status(None, None, &[])),
            gateway_step(
                vec![GatewayEffect::RouteDeclared, published(Some(907), None, &[])],
                status(Some(907), None, &[]),
            ),
            gateway_step(vec![published(Some(911), None, &[])], status(Some(911), None, &[])),
            gateway_step(vec![published(None, Some(911), &[])], status(None, Some(911), &[])),
        ]);

        assert_eq!(actions[2], vec!["stage"], "no result for the superseded generation");
        assert_eq!(actions[3], vec!["probe_result(2, true)"]);
    }

    /// Contract: a row sequence the derivation cannot classify (a Current id that was never
    /// staged) is an error naming the step and the effect; it is never mapped to a stutter or a
    /// guessed `stage`. Oracle: the error. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn a_current_generation_that_was_never_staged_is_an_unclassifiable_sequence() {
        let outcome = map_gateway(&[
            gateway_step(vec![], status(None, None, &[])),
            gateway_step(
                vec![GatewayEffect::RouteDeclared, published(None, Some(907), &[])],
                status(None, Some(907), &[]),
            ),
        ]);

        let error = outcome.expect_err("a Current id with no stage before it cannot be classified");
        assert_eq!(error.step, 1, "the error names the step holding the row");
        assert!(
            error.effect.contains("StatusPublished"),
            "the error names the row; got {:?}",
            error.effect
        );
    }

    /// Contract: a derivation that stages more than `MAXG` = 4 times is outside the spec instance
    /// and is an error at the fifth stage, never a truncated trace. Oracle: the error. Tier 1.
    /// `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn a_fifth_stage_exceeds_the_specs_generation_bound() {
        let mut steps = vec![
            gateway_step(vec![], status(None, None, &[])),
            gateway_step(
                vec![GatewayEffect::RouteDeclared, published(Some(901), None, &[])],
                status(Some(901), None, &[]),
            ),
        ];
        for id in 902..=905 {
            steps.push(gateway_step(
                vec![published(Some(id), None, &[])],
                status(Some(id), None, &[]),
            ));
        }

        let error = map_gateway(&steps).expect_err("five stages exceed MAXG = 4");

        assert_eq!(error.step, 5, "the fifth stage is the step that exceeds the bound");
        assert!(error.effect.contains("StatusPublished"), "got {:?}", error.effect);
    }

    /// Contract: a start that returned a boot-deadline failure is one `BootDeadline` action and
    /// draws on no fault budget: it takes the VMM down itself, so no `VmmKilled` accompanies it.
    /// Oracle: the action text and the fault count. Tier 1. `CONTRACT_SHAPE`: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_volume is not implemented")]
    fn a_boot_deadline_start_is_one_action_and_draws_no_fault_budget() {
        let mapped = map_volume(&[
            declared(),
            step(vec![VolumeEffect::LaunchBegun { alloc: 1 }], ClaimRead::Held),
            step(vec![VolumeEffect::VmmCreateAccepted { alloc: 1 }], ClaimRead::Held),
            step(
                vec![VolumeEffect::StartReturned {
                    alloc: 1,
                    outcome: StartOutcome::BootDeadlineExceeded,
                }],
                ClaimRead::Held,
            ),
        ])
        .expect("a boot-deadline start is on-spec");

        assert_eq!(mapped.steps[3].actions, vec!["BootDeadline(1)"]);
        assert_eq!(mapped.faults, 0, "BootDeadline is not one of the five fault-budget actions");
    }
}
