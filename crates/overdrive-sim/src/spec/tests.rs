//! `SpecRun::derive`, `Stateless` and `SpecRun::recorded`, exercised through
//! test-local effect types that use the derives against the real volume spec
//! (`node_volume.qnt`, trace module `vol_trace` in `vol_trace.qnt`). A bound is read from the
//! binding, never restated, so a deliberate cap change in the spec does not
//! break these tests.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::indexing_slicing)]

use std::cell::Cell;

use super::*;

/// The projection state of `vol_projects(active, held)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecState)]
enum Claim {
    #[spec(args(false, false))]
    NotFound,
    #[spec(args(true, false))]
    Free,
    #[spec(args(true, true))]
    Held,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecSelect)]
enum Seen {
    #[spec(then("LaunchCheck"))]
    Free,
    #[spec(then("LaunchPoll"))]
    HeldLive,
    #[spec(none)]
    HeldDead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecSelect)]
enum Ended {
    #[spec(none)]
    Finished,
    #[spec(
        then("DeviceSlow", budget, bare),
        then("LaunchPoll"),
        then("LaunchPoll"),
        then("LaunchHeldFail")
    )]
    HeldVolume,
    #[spec(then("LaunchCmdFail", budget))]
    CommandFailed,
}

/// Default derivation (`Stateless`): every variant declares its calls.
#[derive(Clone, Debug, PartialEq, SpecEffect)]
#[spec(
    file = "specs/quint/node-local-volume/vol_trace.qnt",
    owner = "node_volume",
    trace = "vol_trace",
    start = "start_trace",
    projection = "vol_projects",
    state = Claim,
    ordinal(bound = "TRACE_NA"),
    budget(bound = "TRACE_FB")
)]
enum Vol {
    #[spec(action = "Declare")]
    Declared,
    #[spec(action = "WlStart", args(alloc))]
    Begun { alloc: u32 },
    #[spec(action = "VmmSigkill", args(alloc), budget)]
    Killed { alloc: u32 },
    #[spec(action = "CpCrash", budget)]
    Crashed,
    #[spec(select = claim, args(alloc))]
    ClaimObserved { alloc: u32, claim: Seen },
    #[spec(select = outcome, args(alloc))]
    StartReturned { alloc: u32, outcome: Ended },
}

thread_local! {
    /// How many times `Counting::step` ran on this thread.
    static STEP_CALLS: Cell<usize> = const { Cell::new(0) };
}

/// A derivation that numbers the steps it is given and refuses a step holding `Refuse`.
#[derive(Default)]
struct Counting {
    seen: u64,
}

#[derive(Clone, Debug, PartialEq, SpecEffect)]
#[spec(
    file = "specs/quint/node-local-volume/vol_trace.qnt",
    owner = "node_volume",
    trace = "vol_trace",
    start = "start_trace",
    projection = "vol_projects",
    state = Claim,
    derivation = Counting,
    ordinal(bound = "TRACE_NA"),
    budget(bound = "TRACE_FB")
)]
enum Scripted {
    #[spec(action = "Declare")]
    Declared,
    #[spec(action = "WlStart", args(alloc))]
    Begun { alloc: u32 },
    #[spec(derived)]
    Refuse,
}

impl ActionDerivation<Scripted> for Counting {
    const PROJECTION_ARITY: usize = 2;

    fn step(&mut self, effects: &[Scripted], _state: &Claim) -> Result<DerivedStep, NotValidated> {
        STEP_CALLS.with(|calls| calls.set(calls.get() + 1));
        self.seen += 1;
        if effects.iter().any(|e| matches!(e, Scripted::Refuse)) {
            return Err(NotValidated("refused step"));
        }
        let actions = effects
            .iter()
            .flat_map(|e| e.calls().expect("every non-refused variant declares calls"))
            .collect();
        Ok(DerivedStep { actions, expect: Some(vec![Arg::Int(self.seen), Arg::Bool(false)]) })
    }
}

/// An effect type with a `derived` variant whose derivation delegates to `Stateless`.
#[derive(Default)]
struct ViaStateless;

#[derive(Clone, Debug, PartialEq, SpecEffect)]
#[spec(
    file = "specs/quint/node-local-volume/vol_trace.qnt",
    owner = "node_volume",
    trace = "vol_trace",
    start = "start_trace",
    projection = "vol_projects",
    state = Claim,
    derivation = ViaStateless
)]
enum Mixed {
    #[spec(action = "Declare")]
    Declared,
    #[spec(derived)]
    Owned,
}

impl ActionDerivation<Mixed> for ViaStateless {
    const PROJECTION_ARITY: usize = <Stateless as ActionDerivation<Mixed>>::PROJECTION_ARITY;

    fn step(&mut self, effects: &[Mixed], state: &Claim) -> Result<DerivedStep, NotValidated> {
        Stateless.step(effects, state)
    }
}

/// Asserts a binding's `file` is the trace file `<stem>.qnt` under the spec directory `directory`
/// and exists in the repository: the path is walked as components so no spec-path literal
/// appears. Shared by the vocabularies' binding tests, which cannot each carry a copy.
pub fn assert_binding_names_trace_file(file: &str, directory: &str, stem: &str, context: &str) {
    let path = std::path::Path::new(file);
    assert_eq!(
        path.file_stem(),
        Some(std::ffi::OsStr::new(stem)),
        "{context}: the binding names the {stem} trace file"
    );
    assert_eq!(
        path.extension(),
        Some(std::ffi::OsStr::new("qnt")),
        "{context}: the binding names a Quint module"
    );
    let parent = path
        .parent()
        .and_then(std::path::Path::file_name)
        .unwrap_or_else(|| panic!("{context}: the binding has a parent directory"));
    assert_eq!(parent, directory, "{context}: the spec directory");
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest
        .ancestors()
        .find(|dir| dir.join("specs").join("quint").is_dir())
        .unwrap_or_else(|| panic!("{context}: no ancestor of the crate holds the spec tree"));
    assert!(root.join(path).is_file(), "{context}: {file} resolves under {}", root.display());
}

fn call(name: &'static str, args: Vec<Arg>, budget: bool) -> ActionCall {
    ActionCall { name, args, budget }
}

fn ordinal_cap() -> u64 {
    Vol::BINDING.ordinal.expect("the volume binding declares an ordinal bound").value
}

fn budget_cap() -> u64 {
    Vol::BINDING.budget.expect("the volume binding declares a budget bound").value
}

fn vol_step(effects: Vec<Vol>) -> SpecStep<Vol> {
    SpecStep { effects, state: Claim::Free }
}

#[test]
fn derive_builds_one_derivation_per_run_and_applies_it_to_the_steps_in_order() {
    let steps = vec![
        SpecStep { effects: vec![Scripted::Declared], state: Claim::NotFound },
        SpecStep {
            effects: vec![Scripted::Begun { alloc: 1 }, Scripted::Begun { alloc: 2 }],
            state: Claim::Free,
        },
        SpecStep { effects: vec![], state: Claim::Held },
    ];
    let run = SpecRun::derive(steps).expect("a valid run");

    assert_eq!(run.binding(), Scripted::BINDING);
    let expects: Vec<_> = run.steps().iter().map(|s| s.expect.clone()).collect();
    assert_eq!(
        expects,
        vec![
            Some(vec![Arg::Int(1), Arg::Bool(false)]),
            Some(vec![Arg::Int(2), Arg::Bool(false)]),
            Some(vec![Arg::Int(3), Arg::Bool(false)]),
        ],
        "one derivation sees the steps in order"
    );
    assert_eq!(run.steps()[0].actions, vec![call("Declare", vec![], false)]);
    assert_eq!(
        run.steps()[1].actions,
        vec![call("WlStart", vec![Arg::Int(1)], false), call("WlStart", vec![Arg::Int(2)], false)]
    );
    assert!(run.steps()[2].actions.is_empty());

    // A second run starts from a fresh derivation: the numbering restarts.
    let again = SpecRun::derive(vec![SpecStep {
        effects: vec![Scripted::Declared],
        state: Claim::NotFound,
    }])
    .expect("a valid run");
    assert_eq!(again.steps()[0].expect, Some(vec![Arg::Int(1), Arg::Bool(false)]));
}

#[test]
fn derive_passes_a_derivation_refusal_through_and_ends_the_derivation() {
    STEP_CALLS.with(|calls| calls.set(0));
    let steps = vec![
        SpecStep { effects: vec![Scripted::Declared], state: Claim::NotFound },
        SpecStep { effects: vec![Scripted::Refuse], state: Claim::NotFound },
        SpecStep { effects: vec![Scripted::Declared], state: Claim::NotFound },
        SpecStep { effects: vec![Scripted::Declared], state: Claim::NotFound },
    ];

    let result = SpecRun::derive(steps);

    assert_eq!(result, Err(NotValidated("refused step")), "the derivation's own reason, unwrapped");
    assert_eq!(
        STEP_CALLS.with(Cell::get),
        2,
        "the steps after the refusal are never given to the derivation"
    );
}

#[test]
fn derive_is_not_validated_for_an_integer_argument_above_the_ordinal_bound() {
    let cap = ordinal_cap();
    let at_bound = u32::try_from(cap).expect("the ordinal cap fits u32");

    let accepted = SpecRun::derive(vec![
        vol_step(vec![Vol::Declared]),
        vol_step(vec![Vol::Begun { alloc: at_bound }]),
    ]);
    assert!(accepted.is_ok(), "an argument exactly at the bound is accepted: {accepted:?}");

    let refused = SpecRun::derive(vec![
        vol_step(vec![Vol::Declared]),
        vol_step(vec![Vol::Begun { alloc: 1 }]),
        vol_step(vec![Vol::Killed { alloc: at_bound + 1 }]),
    ]);
    assert!(
        matches!(refused, Err(NotValidated(_))),
        "an argument above the bound in a later step is not validated: {refused:?}"
    );
}

#[test]
fn derive_is_not_validated_for_more_budget_calls_than_the_budget_bound() {
    let cap = usize::try_from(budget_cap()).expect("the budget cap fits usize");

    let at_bound: Vec<_> = (0..cap).map(|_| vol_step(vec![Vol::Killed { alloc: 1 }])).collect();
    assert!(SpecRun::derive(at_bound).is_ok(), "exactly the bound's many budget calls is accepted");

    let over_bound: Vec<_> = (0..=cap).map(|_| vol_step(vec![Vol::Killed { alloc: 1 }])).collect();
    assert!(
        matches!(SpecRun::derive(over_bound), Err(NotValidated(_))),
        "one budget call more than the bound is not validated"
    );

    // The count is over the run, whichever steps and actions the calls come from.
    let mut split: Vec<_> = (0..cap).map(|_| vol_step(vec![Vol::Killed { alloc: 1 }])).collect();
    split.push(vol_step(vec![Vol::Crashed]));
    assert!(
        matches!(SpecRun::derive(split), Err(NotValidated(_))),
        "budget calls of different actions in different steps are counted together"
    );

    // Calls that do not draw on the budget are not counted.
    let unbudgeted: Vec<_> = (0..=cap)
        .map(|_| vol_step(vec![Vol::Declared, Vol::Begun { alloc: 1 }]))
        .chain((0..cap).map(|_| vol_step(vec![Vol::Killed { alloc: 1 }])))
        .collect();
    assert!(SpecRun::derive(unbudgeted).is_ok(), "only calls with `budget` set are counted");
}

#[test]
fn recorded_returns_the_steps_for_the_effect_type_and_none_for_another() {
    let steps = || {
        vec![
            SpecStep { effects: vec![Vol::Declared], state: Claim::NotFound },
            SpecStep { effects: vec![Vol::Begun { alloc: 1 }, Vol::Crashed], state: Claim::Held },
        ]
    };
    let run = SpecRun::derive(steps()).expect("a valid run");

    let recorded = run.recorded::<Vol>().expect("recorded for the type it was derived from");
    let given = steps();
    assert_eq!(recorded.len(), given.len());
    for (got, want) in recorded.iter().zip(&given) {
        assert_eq!(got.effects, want.effects);
        assert_eq!(got.state, want.state);
    }
    assert!(run.recorded::<Scripted>().is_none(), "another effect type has no recorded steps here");
}

#[test]
fn stateless_maps_the_effects_calls_in_order_and_expects_the_state_args() {
    let run = SpecRun::derive(vec![
        SpecStep {
            effects: vec![Vol::Declared, Vol::Begun { alloc: 2 }, Vol::Killed { alloc: 2 }],
            state: Claim::Held,
        },
        SpecStep { effects: vec![], state: Claim::NotFound },
    ])
    .expect("a valid run");

    assert_eq!(
        run.steps()[0],
        DerivedStep {
            actions: vec![
                call("Declare", vec![], false),
                call("WlStart", vec![Arg::Int(2)], false),
                call("VmmSigkill", vec![Arg::Int(2)], true),
            ],
            expect: Some(vec![Arg::Bool(true), Arg::Bool(true)]),
        }
    );
    assert_eq!(
        run.steps()[1],
        DerivedStep { actions: vec![], expect: Some(vec![Arg::Bool(false), Arg::Bool(false)]) },
        "a step with no effect still expects its state"
    );
}

#[test]
fn stateless_is_not_validated_for_an_effect_whose_calls_is_none() {
    let positive =
        SpecRun::derive(vec![SpecStep { effects: vec![Mixed::Declared], state: Claim::Free }]);
    assert!(positive.is_ok(), "{positive:?}");

    let derived = SpecRun::derive(vec![SpecStep {
        effects: vec![Mixed::Declared, Mixed::Owned],
        state: Claim::Free,
    }]);
    assert!(matches!(derived, Err(NotValidated(_))), "{derived:?}");
}

#[test]
fn calls_of_a_select_variant_are_the_selected_actions_with_the_parents_args() {
    let check = Vol::ClaimObserved { alloc: 3, claim: Seen::Free };
    assert_eq!(check.calls(), Some(vec![call("LaunchCheck", vec![Arg::Int(3)], false)]));
    let poll = Vol::ClaimObserved { alloc: 3, claim: Seen::HeldLive };
    assert_eq!(poll.calls(), Some(vec![call("LaunchPoll", vec![Arg::Int(3)], false)]));
    let dead = Vol::ClaimObserved { alloc: 3, claim: Seen::HeldDead };
    assert_eq!(dead.calls(), Some(vec![]), "`none` performs no action");

    let finished = Vol::StartReturned { alloc: 3, outcome: Ended::Finished };
    assert_eq!(finished.calls(), Some(vec![]));
    let held = Vol::StartReturned { alloc: 3, outcome: Ended::HeldVolume };
    assert_eq!(
        held.calls(),
        Some(vec![
            call("DeviceSlow", vec![], true),
            call("LaunchPoll", vec![Arg::Int(3)], false),
            call("LaunchPoll", vec![Arg::Int(3)], false),
            call("LaunchHeldFail", vec![Arg::Int(3)], false),
        ]),
        "`bare` drops the parent's args; `budget` is per action; actions keep their order"
    );
    let failed = Vol::StartReturned { alloc: 3, outcome: Ended::CommandFailed };
    assert_eq!(failed.calls(), Some(vec![call("LaunchCmdFail", vec![Arg::Int(3)], true)]));

    assert_eq!(Scripted::Refuse.calls(), None, "a `derived` variant declares no calls");
}
