//! Effect-to-action mapping of the gateway: raw effects recorded in a `SpecTrace` become the Quint
//! actions of the owner's spec (reference table: `docs/feature/dst-seed-exploration/spike/
//! findings-quint-composed.md` § "Reference: effect to action mapping"). The gateway stays on this
//! path until it is bound to its spec; the volume vocabulary derives its own runs in the library
//! (ADR-0422).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use overdrive_sim::{ApplicationStatusRead, GatewayEffect, GatewayStep};

/// The spec's bound on application generation ids (`MAXG`, `gateway_application.qnt`).
const MAX_GENERATIONS: usize = 4;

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
    /// The chain before the first step: `init`.
    pub(crate) prelude: &'static str,
    /// The steps, in order.
    pub(crate) steps: Vec<MappedStep>,
}

/// Why a trace did not map, and what that means for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappingErrorKind {
    /// The derivation cannot classify the rows, or the trace is outside the spec instance: the
    /// trace is not validated, and is never reported as a Quint rejection.
    NotValidated(&'static str),
}

/// A trace that did not map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappingError {
    /// Index of the step holding the effect.
    pub(crate) step: usize,
    /// Debug rendering of the effect the mapping stopped at.
    pub(crate) effect: String,
    /// What the failure means for the trace.
    pub(crate) kind: MappingErrorKind,
}

impl MappingError {
    fn not_validated(step: usize, effect: &impl fmt::Debug, reason: &'static str) -> Self {
        Self { step, effect: format!("{effect:?}"), kind: MappingErrorKind::NotValidated(reason) }
    }
}

impl fmt::Display for MappingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            MappingErrorKind::NotValidated(reason) => {
                write!(formatter, "step {}: {reason}: {}", self.step, self.effect)
            }
        }
    }
}

/// What the gateway derivation has seen so far: the previous published row, the token counter
/// and the owner generation id of every stage (tokens and gids are one numbering).
struct GatewayMapper {
    previous: ApplicationStatusRead,
    gids: BTreeMap<u64, usize>,
    stages: usize,
    /// A `RouteWithdrawn` was recorded and the row it publishes has not been read yet (the owner
    /// may publish it after the step that recorded the withdrawal).
    withdrawn: bool,
    /// An owner restart was recorded since the staged candidate was staged.
    restarted_since_stage: bool,
}

impl GatewayMapper {
    const fn new() -> Self {
        Self {
            previous: ApplicationStatusRead { staged: None, current: None, draining: Vec::new() },
            gids: BTreeMap::new(),
            stages: 0,
            withdrawn: false,
            restarted_since_stage: false,
        }
    }

    fn gid_of(&self, id: u64, step: usize, row: &GatewayEffect) -> Result<usize, MappingError> {
        self.gids.get(&id).copied().ok_or_else(|| {
            MappingError::not_validated(step, row, "a generation id the derivation never staged")
        })
    }

    /// The actions of one published row, from its difference with the previous row.
    fn map_row(
        &mut self,
        step: usize,
        row: &ApplicationStatusRead,
        effect: &GatewayEffect,
        actions: &mut Vec<String>,
    ) -> Result<(), MappingError> {
        let previous = std::mem::replace(&mut self.previous, row.clone());
        // A Draining generation the next row no longer lists is retired. The spec disables every
        // other action while one is pending, so a retire leads the row's actions.
        for id in previous.draining.iter().filter(|id| !row.draining.contains(id)) {
            actions.push(format!("retire({})", self.gid_of(*id, step, effect)?));
        }
        let promoted = row.current.filter(|id| previous.current != Some(*id));
        if let Some(staged) = previous.staged.filter(|id| row.staged != Some(*id)) {
            self.resolve_staged(step, staged, promoted, row, effect, actions)?;
        } else if promoted.is_some() {
            return Err(MappingError::not_validated(
                step,
                effect,
                "a Current generation that was not the staged one",
            ));
        }
        if let Some(staged) = row.staged.filter(|id| previous.staged != Some(*id)) {
            self.stage(step, staged, effect, actions)?;
        }
        let vanished = previous.current.is_some() && row.current.is_none();
        if vanished && !self.withdrawn {
            return Err(MappingError::not_validated(
                step,
                effect,
                "a Current generation that cleared with no withdrawn Route",
            ));
        }
        // The first row after a withdrawn Route is the row the withdrawal published.
        self.withdrawn = false;
        Ok(())
    }

    /// The staged candidate `staged` left the staged slot: promoted, superseded, withdrawn with
    /// its Route, or failed.
    fn resolve_staged(
        &self,
        step: usize,
        staged: u64,
        promoted: Option<u64>,
        row: &ApplicationStatusRead,
        effect: &GatewayEffect,
        actions: &mut Vec<String>,
    ) -> Result<(), MappingError> {
        let token = self.gid_of(staged, step, effect)?;
        if promoted == Some(staged) {
            actions.push(format!("probe_result({token}, true)"));
        } else if promoted.is_some() {
            return Err(MappingError::not_validated(
                step,
                effect,
                "a Current generation that was not the staged one",
            ));
        } else if row.staged.is_some() || self.withdrawn {
            // Superseded by another candidate, or cleared with its Route: no result of its own.
        } else if self.restarted_since_stage {
            return Err(MappingError::not_validated(
                step,
                effect,
                "a staged generation cleared after an owner restart, which neither the spec nor \
                 the owner pins",
            ));
        } else {
            actions.push(format!("probe_result({token}, false)"));
        }
        Ok(())
    }

    fn stage(
        &mut self,
        step: usize,
        id: u64,
        effect: &GatewayEffect,
        actions: &mut Vec<String>,
    ) -> Result<(), MappingError> {
        if self.stages >= MAX_GENERATIONS {
            return Err(MappingError::not_validated(
                step,
                effect,
                "more stages than the spec's generation bound",
            ));
        }
        self.stages += 1;
        if self.gids.insert(id, self.stages).is_some() {
            return Err(MappingError::not_validated(step, effect, "a generation id staged twice"));
        }
        self.restarted_since_stage = false;
        actions.push("stage".to_owned());
        Ok(())
    }

    fn map_effect(
        &mut self,
        step: usize,
        effect: &GatewayEffect,
        actions: &mut Vec<String>,
    ) -> Result<(), MappingError> {
        match effect {
            GatewayEffect::RouteDeclared => {
                self.withdrawn = false;
                actions.push("route_declare".to_owned());
            }
            GatewayEffect::RouteWithdrawn => {
                self.withdrawn = true;
                actions.push("route_withdraw".to_owned());
            }
            GatewayEffect::StatusPublished(row) => self.map_row(step, row, effect, actions)?,
            GatewayEffect::ConnectionOpened => actions.push("open_connection".to_owned()),
            GatewayEffect::ConnectionClosed { generation } => {
                let gid = self.gid_of(*generation, step, effect)?;
                actions.push(format!("close_connection({gid})"));
            }
            GatewayEffect::GatewayRestarted => {
                self.restarted_since_stage |= self.previous.staged.is_some();
            }
        }
        Ok(())
    }

    /// The projected state: the Current and Draining generations as gids.
    fn expect(&self, step: usize, status: &ApplicationStatusRead) -> Result<String, MappingError> {
        let gids = |ids: &[u64]| -> Result<String, MappingError> {
            let mut mapped = BTreeSet::new();
            for id in ids {
                let gid = self.gids.get(id).copied().ok_or_else(|| {
                    MappingError::not_validated(
                        step,
                        status,
                        "a generation id the derivation never staged",
                    )
                })?;
                mapped.insert(gid);
            }
            let joined: Vec<String> = mapped.iter().map(ToString::to_string).collect();
            Ok(format!("Set({})", joined.join(", ")))
        };
        let current = gids(status.current.as_slice())?;
        let draining = gids(&status.draining)?;
        Ok(format!(
            "st.current.map(o => o.gid) == {current} and st.draining.map(o => o.gid) == \
             {draining} and Safety"
        ))
    }
}

/// Map a `gateway_application` trace; generations are numbered 1.. by the order the owner's
/// published rows stage them.
pub fn map_gateway(steps: &[GatewayStep]) -> Result<MappedTrace, MappingError> {
    let mut gateway = GatewayMapper::new();
    let mut trace_steps = Vec::with_capacity(steps.len());
    for (index, step) in steps.iter().enumerate() {
        let mut actions = Vec::with_capacity(step.effects.len());
        for effect in &step.effects {
            gateway.map_effect(index, effect, &mut actions)?;
        }
        trace_steps.push(MappedStep { actions, expect: gateway.expect(index, &step.status)? });
    }
    Ok(MappedTrace { prelude: "init", steps: trace_steps })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use overdrive_sim::{ApplicationStatusRead, GatewayEffect};

    use super::*;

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
}
