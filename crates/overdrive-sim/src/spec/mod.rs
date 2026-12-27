//! The generic runtime of Quint trace validation (ADR-0401, ADR-0402, ADR-0422).
//!
//! A scenario that has a spec declares, on its effect vocabulary, which spec file it binds to
//! and which spec actions each recorded effect performs (the [`SpecEffect`] derive). The library
//! derives, for each passing run, the spec actions and the projected expectation of every step
//! ([`SpecRun::derive`]); a runner renders them into a Quint module. This module names action
//! and spec-path strings and nothing else of Quint: it spawns nothing and renders no Quint text,
//! and it names no scenario and no spec.

use std::any::Any;
use std::fmt::{self, Debug};
use std::sync::Arc;

pub use overdrive_sim_macros::{SpecEffect, SpecSelect, SpecState};

/// What a [`SpecEffect`] enum binds to, built by `#[derive(SpecEffect)]` from its `#[spec(...)]`
/// attribute with every bound read from the spec at compile time.
#[derive(Debug, PartialEq, Eq)]
pub struct SpecBinding {
    /// The repository-relative path of the `.qnt` file.
    pub file: &'static str,
    /// The spec module that declares the actions.
    pub owner: &'static str,
    /// The module a generated run imports.
    pub trace: &'static str,
    /// The action every run begins with; declared in `trace`, no arguments.
    pub start: &'static str,
    /// The `def` every `expect` calls; declared in `trace`.
    pub projection: &'static str,
    /// The bound on every integer argument of every action.
    pub ordinal: Option<SpecBound>,
    /// The bound on the number of fault-budget actions.
    pub budget: Option<SpecBound>,
    /// Further integer bounds a derivation reads.
    pub bounds: &'static [SpecBound],
}

impl SpecBinding {
    /// The value of the bound `name` among [`Self::bounds`].
    #[must_use]
    pub fn bound(&self, name: &str) -> Option<u64> {
        self.bounds.iter().find(|bound| bound.name == name).map(|bound| bound.value)
    }
}

/// An integer bound named in the spec; `value` is read from the spec at compile time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpecBound {
    /// The `val` of the spec the bound is read from.
    pub name: &'static str,
    /// The `val`'s integer literal.
    pub value: u64,
}

/// Whether an invariant's scenario validates its trace against a spec, and against which binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecCoverage {
    /// The scenario has no spec.
    Uncovered,
    /// The scenario's effect vocabulary binds to this spec.
    Covered(&'static SpecBinding),
}

/// A run the spec cannot validate, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotValidated(pub &'static str);

impl fmt::Display for NotValidated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// One argument of a spec action or of the projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arg {
    /// An integer.
    Int(u64),
    /// A boolean.
    Bool(bool),
    /// A set of integers, rendered ascending.
    Set(Vec<u64>),
}

/// One call of a spec action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionCall {
    /// The spec action (`WlStart`), not its wrapper.
    pub name: &'static str,
    /// The call's arguments.
    pub args: Vec<Arg>,
    /// Whether the call draws on the spec's fault budget.
    pub budget: bool,
}

/// One step of a derived run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedStep {
    /// The step's calls, in order.
    pub actions: Vec<ActionCall>,
    /// The projection's arguments; `None` when the step's state is not compared (a step ending
    /// inside a gateway owner-restart window).
    pub expect: Option<Vec<Arg>>,
}

/// One scenario step: the effects observed while it ran, in observation order, and the state
/// read at its end.
#[derive(Clone, Debug, PartialEq)]
pub struct SpecStep<E: SpecEffect> {
    /// The effects observed during the step.
    pub effects: Vec<E>,
    /// The state read at the end of the step.
    pub state: E::State,
}

/// The steps as recorded, for any effect type.
trait Recorded: Any + Send + Sync {
    fn as_any(&self) -> &dyn Any;
}

impl<T: Any + Send + Sync> Recorded for T {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A scenario's run, derived against its spec binding.
#[derive(Clone)]
pub struct SpecRun {
    binding: &'static SpecBinding,
    steps: Vec<DerivedStep>,
    recorded: Arc<dyn Recorded>,
}

impl SpecRun {
    /// Derive the run of `steps`: one `E::Derivation` is built per run and given the steps in
    /// order; its [`NotValidated`] ends the derivation. Then the binding's bounds apply: an
    /// [`Arg::Int`] above the `ordinal` bound in any call, or more calls drawing on the fault
    /// budget than the `budget` bound, is [`NotValidated`].
    pub fn derive<E: SpecEffect>(steps: Vec<SpecStep<E>>) -> Result<Self, NotValidated> {
        let mut derivation = E::Derivation::default();
        let mut derived = Vec::with_capacity(steps.len());
        for step in &steps {
            derived.push(derivation.step(&step.effects, &step.state)?);
        }
        within_bounds(E::BINDING, &derived)?;
        Ok(Self { binding: E::BINDING, steps: derived, recorded: Arc::new(steps) })
    }

    /// The binding the run was derived against.
    #[must_use]
    pub const fn binding(&self) -> &'static SpecBinding {
        self.binding
    }

    /// The derived steps, in order.
    #[must_use]
    pub fn steps(&self) -> &[DerivedStep] {
        &self.steps
    }

    /// The steps as recorded, for the effect type `E`; `None` when the run was recorded for
    /// another type.
    #[must_use]
    pub fn recorded<E: SpecEffect>(&self) -> Option<&[SpecStep<E>]> {
        let recorded: &dyn Recorded = &*self.recorded;
        recorded.as_any().downcast_ref::<Vec<SpecStep<E>>>().map(Vec::as_slice)
    }
}

fn within_bounds(binding: &SpecBinding, steps: &[DerivedStep]) -> Result<(), NotValidated> {
    let calls = || steps.iter().flat_map(|step| &step.actions);
    if let Some(ordinal) = binding.ordinal {
        let above = calls()
            .flat_map(|call| &call.args)
            .any(|arg| matches!(arg, Arg::Int(value) if *value > ordinal.value));
        if above {
            return Err(NotValidated("an action argument is above the spec's ordinal bound"));
        }
    }
    if let Some(budget) = binding.budget {
        let drawn = calls().filter(|call| call.budget).count();
        if !u64::try_from(drawn).is_ok_and(|drawn| drawn <= budget.value) {
            return Err(NotValidated("the run draws on the fault budget beyond the spec's bound"));
        }
    }
    Ok(())
}

impl Debug for SpecRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpecRun")
            .field("binding", self.binding)
            .field("steps", &self.steps)
            .finish_non_exhaustive()
    }
}

impl PartialEq for SpecRun {
    fn eq(&self, other: &Self) -> bool {
        self.binding == other.binding && self.steps == other.steps
    }
}

impl Eq for SpecRun {}

/// An effect vocabulary bound to a spec; implemented by `#[derive(SpecEffect)]`.
pub trait SpecEffect: Clone + Debug + PartialEq + Send + Sync + 'static {
    /// The state a step reads at its end.
    type State: Clone + Debug + PartialEq + Send + Sync + 'static;
    /// The derivation of a step's actions and expectation.
    type Derivation: ActionDerivation<Self>;
    /// The spec binding.
    const BINDING: &'static SpecBinding;
    /// The calls this variant's `#[spec]` attributes declare, in order; `None` for a `derived`
    /// variant.
    fn calls(&self) -> Option<Vec<ActionCall>>;
}

/// Derives a step's actions and expectation from the effects and state recorded for it.
pub trait ActionDerivation<E: SpecEffect>: Default {
    /// The number of arguments `step` gives `expect`; the derive checks it against the
    /// projection's arity.
    const PROJECTION_ARITY: usize;
    /// The derived step for `effects` and the state read at its end.
    fn step(&mut self, effects: &[E], state: &E::State) -> Result<DerivedStep, NotValidated>;
}

/// The derivation of an effect vocabulary whose every variant declares its calls.
///
/// The step's actions are the [`SpecEffect::calls`] of its effects in order, and `expect` is the
/// state's [`SpecState::args`]. An effect whose `calls()` is `None` (a `derived` variant) cannot
/// reach it: the derive refuses a `derived` variant under this derivation, so that state is
/// unreachable by construction.
#[derive(Default)]
pub struct Stateless;

impl<E: SpecEffect> ActionDerivation<E> for Stateless
where
    E::State: SpecState,
{
    const PROJECTION_ARITY: usize = <E::State as SpecState>::ARITY;

    fn step(&mut self, effects: &[E], state: &E::State) -> Result<DerivedStep, NotValidated> {
        let mut actions = Vec::new();
        for effect in effects {
            let calls = effect.calls().unwrap_or_else(|| {
                unreachable!("the derive refuses a `derived` variant under `Stateless`: {effect:?}")
            });
            actions.extend(calls);
        }
        Ok(DerivedStep { actions, expect: Some(state.args()) })
    }
}

/// A state read as the arguments of the spec's projection; implemented by
/// `#[derive(SpecState)]`.
pub trait SpecState {
    /// The number of arguments.
    const ARITY: usize;
    /// The projection's arguments for this state.
    fn args(&self) -> Vec<Arg>;
}

/// One action of a [`SpecSelect`] variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectedAction {
    /// The spec action.
    pub name: &'static str,
    /// Whether the call draws on the spec's fault budget.
    pub budget: bool,
    /// Whether the call takes no arguments instead of its parent's.
    pub bare: bool,
}

/// A fieldless enum whose variant selects the actions an effect performs; implemented by
/// `#[derive(SpecSelect)]`.
pub trait SpecSelect {
    /// Every action any variant selects.
    const ACTIONS: &'static [SelectedAction];
    /// The actions this variant selects, in order.
    fn selected(&self) -> &'static [SelectedAction];
}

#[cfg(test)]
pub(crate) mod tests;
