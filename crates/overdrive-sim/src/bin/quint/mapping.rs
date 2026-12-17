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
pub(crate) struct MappedStep {
    /// Spec action expressions, e.g. `WlStart(1)`.
    pub(crate) actions: Vec<String>,
    /// The `expect` expression; only projected variables and `Safety` appear in it.
    pub(crate) expect: String,
}

/// A whole mapped trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MappedTrace {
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
pub(crate) struct MappingError {
    /// Index of the step holding the effect.
    pub(crate) step: usize,
    /// Debug rendering of the unmapped effect.
    pub(crate) effect: String,
}

/// Map a `node_volume` trace.
pub(crate) fn map_volume(steps: &[VolumeStep]) -> Result<MappedTrace, MappingError> {
    let _ = steps;
    panic!("RED scaffold: map_volume is not implemented (ADR-0401)")
}

/// Map a `gateway_application` trace; generations are numbered 1.. by first appearance.
pub(crate) fn map_gateway(steps: &[GatewayStep]) -> Result<MappedTrace, MappingError> {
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
    /// for each claim read. Tier 1. CONTRACT_SHAPE: pure-function.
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
    /// the action list per effect list. Tier 1. CONTRACT_SHAPE: pure-function.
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
    /// the error names the step and the effect. Tier 1. CONTRACT_SHAPE: pure-function.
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
    /// counts. Tier 1. CONTRACT_SHAPE: pure-function.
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

    fn gateway_step(
        effects: Vec<GatewayEffect>,
        current: Option<u64>,
        draining: &[u64],
    ) -> GatewayStep {
        GatewayStep {
            effects,
            status: ApplicationStatusRead { current, draining: draining.to_vec() },
        }
    }

    fn gateway_actions(steps: &[GatewayStep]) -> Vec<Vec<String>> {
        map_gateway(steps)
            .expect("the effects map to spec actions")
            .steps
            .into_iter()
            .map(|mapped| mapped.actions)
            .collect()
    }

    /// Contract: a gateway trace starts at `init`; generations are numbered by first appearance
    /// and the projected state is the current and draining generation sets. Oracle: the prelude
    /// and the `expect` text. Tier 1. CONTRACT_SHAPE: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn a_gateway_trace_starts_at_init_and_numbers_generations_by_first_appearance() {
        let mapped = map_gateway(&[
            gateway_step(vec![], None, &[]),
            gateway_step(vec![GatewayEffect::RouteDeclared], Some(907), &[]),
            gateway_step(vec![], Some(911), &[907]),
        ])
        .expect("the trace maps");

        assert_eq!(mapped.prelude, "init");
        assert_eq!(
            mapped.steps[0].expect,
            "st.current.map(o => o.gid) == Set() and st.draining.map(o => o.gid) == Set() and Safety"
        );
        assert_eq!(
            mapped.steps[1].expect,
            "st.current.map(o => o.gid) == Set(1) and st.draining.map(o => o.gid) == Set() and Safety"
        );
        assert_eq!(
            mapped.steps[2].expect,
            "st.current.map(o => o.gid) == Set(2) and st.draining.map(o => o.gid) == Set(1) and Safety"
        );
    }

    /// Contract: each gateway effect and each status difference maps to the spec action the
    /// reference table names. Oracle: the action list per step. Tier 1.
    /// CONTRACT_SHAPE: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn gateway_effects_and_status_differences_map_to_the_reference_table_actions() {
        let steps = [
            gateway_step(vec![], None, &[]),
            gateway_step(vec![GatewayEffect::RouteDeclared], None, &[]),
            // a generation appears directly as Current in one status read: stage, then probe
            gateway_step(vec![], Some(907), &[]),
            gateway_step(vec![GatewayEffect::ConnectionOpened], Some(907), &[]),
            // the next generation takes over; the old one drains
            gateway_step(vec![], Some(911), &[907]),
            gateway_step(
                vec![GatewayEffect::ConnectionClosed { generation: 907 }],
                Some(911),
                &[907],
            ),
            // the draining generation disappears
            gateway_step(vec![], Some(911), &[]),
            gateway_step(vec![GatewayEffect::GatewayRestarted], Some(911), &[]),
            gateway_step(vec![GatewayEffect::RouteWithdrawn], Some(911), &[]),
        ];

        let actions = gateway_actions(&steps);

        assert_eq!(actions[0], Vec::<String>::new(), "the composed observation is state-only");
        assert_eq!(actions[1], vec!["route_declare"]);
        assert_eq!(actions[2], vec!["stage", "probe_result(1, true)"]);
        assert_eq!(actions[3], vec!["open_connection"]);
        assert_eq!(actions[4], vec!["stage", "probe_result(2, true)"]);
        assert_eq!(actions[5], vec!["close_connection(1)"]);
        assert_eq!(actions[6], vec!["retire(1)"]);
        assert_eq!(actions[7], Vec::<String>::new(), "a restart is a state-only step");
        assert_eq!(actions[8], vec!["route_withdraw"]);
    }

    /// Contract: a released connect probe is the spec's successful `probe_result`. Oracle: the
    /// action text. Tier 1. CONTRACT_SHAPE: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn a_released_probe_maps_to_a_true_probe_result() {
        let actions = gateway_actions(&[
            gateway_step(vec![], None, &[]),
            gateway_step(vec![GatewayEffect::ProbeReleased { token: 1 }], None, &[]),
        ]);

        assert_eq!(actions[1], vec!["probe_result(1, true)"]);
    }

    /// Contract: a failed connect probe is the spec's failed `probe_result`. Oracle: the action
    /// text. Tier 1. CONTRACT_SHAPE: pure-function.
    #[test]
    #[should_panic(expected = "RED scaffold: map_gateway is not implemented")]
    fn a_failed_probe_maps_to_a_false_probe_result() {
        let actions = gateway_actions(&[
            gateway_step(vec![], None, &[]),
            gateway_step(vec![GatewayEffect::ProbeFailed { token: 3 }], None, &[]),
        ]);

        assert_eq!(actions[1], vec!["probe_result(3, false)"]);
    }
}
