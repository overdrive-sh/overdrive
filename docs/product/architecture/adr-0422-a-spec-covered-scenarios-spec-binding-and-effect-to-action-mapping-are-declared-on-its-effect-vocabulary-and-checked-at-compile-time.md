# ADR-0422 — A spec-covered scenario's spec binding and effect-to-action mapping are declared on its effect vocabulary and checked at compile time

## Status

**Accepted** (feature `dst-seed-exploration`; user approval 2026-12-26, wave decision Q9: "spec-bound DST scenarios, declared in the code and checked by the compiler", option B, with each scenario's effect vocabulary placed next to the world that records it). The trace module's shape (one wrapper action per mapped spec action) is wave decision Q10, user approval 2026-12-26 (Decision 5, option A). Contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Quint trace validation". Evidence: `docs/feature/dst-seed-exploration/spike/findings-trace-module-import.md`. Supersedes clauses of ADR-0401 and ADR-0402 (§ "Supersedes" below). Depends on ADR-0401 and ADR-0402.

## Context

ADR-0401 validates the trace of a spec-covered DST scenario against its Quint spec. The scenario records raw effects; something must say which spec action each effect performs, which spec file and modules the generated run imports, and which state the run compares. ADR-0401 and ADR-0402 put all of that in the `dst` binary ("the library names no action and no spec path"), so that no code a nextest test links can reach Quint.

The binary-side table was implemented (ADR-0401, ADR-0402 are on main) and shows its cost. The vocabulary lives in the library and its mapping in another crate target, so the two drift apart without any compile error: a renamed spec action, a wrong arity or a new effect variant surfaces only as a Quint typecheck error or a rejected trace in a sweep, far from the line that is wrong. The gateway restart (Q8) added an effect and a spec action and touched both places. What ADR-0402 has to prevent is a test reaching the `quint` spawn; an action name or a spec path in the library spawns nothing.

## Decision

The spec binding of a spec-covered scenario and the mapping from each of its recorded effects to the spec actions it performs are declared in the library, by attributes on the scenario's effect vocabulary, which is defined in the module of the world that records it. A derive reads the spec file at compile time and refuses to compile when the binding names a module, action, projection or bound the spec does not declare, when an action is called with the wrong number of arguments, or when an effect variant declares no mapping. The library derives, for each passing run, the spec actions and the projected expectation of every step; the `dst` binary renders that derived run into a Quint module and runs it (ADR-0402).

A generated run reaches the spec only through the spec's trace module, and a Quint import is not transitive: a module that imports the trace module sees the trace module's own definitions and none of the spec's actions or state. The trace module therefore declares, beside the spec's instance, one wrapper action per spec action that a recorded effect maps to (`t_<Name>`, the same parameters, a body that is the call of `<Name>`), a start action `start_trace` and the projection. The macro checks that each bound action's wrapper exists with the action's arity and calls it; the renderer emits wrapper names. The trace module's instance fixes the volume allocation and fault-budget bounds at 6 and 6, measured against the traces the scenarios produce; a trace over a bound is not validated.

Where an effect's actions depend on earlier effects (the gateway's published status rows, ADR-0401), the binding names a derivation type that implements the sequence rule in code beside the world; the compile-time checks cover everything that is static.

The spawn, the chunk renderer, the verdict parser and the startup probe stay in the `dst` binary only. The library names action and spec-path strings; it spawns nothing and renders no Quint text.

## Alternatives considered

- **Keep the mapping in the `dst` binary (the status quo of ADR-0401 and ADR-0402).** Rejected: the vocabulary and its mapping sit in different crate targets, action names are strings checked only when Quint runs, and every new effect needs a coordinated edit in two places that nothing keeps in step. The property it protected (no test reaches the spawn) does not need it.
- **Link-time registration of bindings (a `linkme`-style distributed slice).** Rejected: it collects bindings but checks nothing against the spec, cannot require that every variant is mapped, and depends on linker-section behaviour for no gain over a trait constant.
- **Records in an ELF section read by the `dst` binary (the placement-record mechanism of `#[overdrive_test]`).** Rejected: the binary already links the library, so a section is a second encoding of what a trait constant states directly, and a section is read at run time, so it checks nothing at compile time.
- **New model actions in the spec, one per recorded effect, so the library records effect names only.** Rejected: it changes the model specs and their conformance drivers for the sake of a test harness, adds model-check cost, and cannot express the gateway's numbering, which is computed from the sequence of rows and which a spec action cannot derive. The trace-module wrappers above are not this: they add no action to the model, no invariant and no check, and each only calls an existing action.
- **A chunk that imports the trace module and reaches the spec through it.** Rejected: it does not compile into anything usable. Imports are not transitive, so `import <trace>.*` shows the trace module's own definitions only (quint 0.32.0 and 0.33.1). The re-export forms do not repair it: `export node_volume.*` exposes the uninstantiated module (QNT500), and `import node_volume(...) as nv` with `export nv.*` fails (the spike's other variants are listed in the findings). Only definitions written inside the trace module are visible, which is what the wrappers are.
- **The chunk instantiates the spec itself, binding every constant by name.** Rejected: the renderer must then name every constant of every spec, which moves the instance parameters from the spec into the `dst` binary and reverses the placement ADR-0422 exists to establish (each spec owns its instance and projection).
- **quint-connect.** Not applicable: it generates traces from the spec and replays them against the implementation, so it cannot accept a trace recorded from a scenario (the reason ADR-0401 uses generated modules).
- **A data file (TOML) mapping effects to actions, read by the `dst` binary.** Rejected: unchecked until run time and a third place to edit.

## Consequences

- A spec edit that removes or re-arities an action the library binds fails the build of `overdrive-sim`, naming the action and the file. A spec edit that adds an action requires no Rust change.
- Reading the spec at compile time needs a proc-macro crate, `overdrive-sim-macros` (class `adapter-sim`), and recompiles `overdrive-sim` when a bound spec file changes. The spec scanner is lexical: it recognises declarations, not Quint's grammar, so a construct it cannot read is refused and never guessed.
- The library carries spec-path literals (the `file` of each binding). `cargo xtask conformance-lint` exempts exactly that literal for `spec-without-quint-connect`, and still scans `crates/*/bin/**`; the exemption of the `dst` binary target is unchanged in kind (user ruling, Q9 decision 4).
- The instance parameters of the generated run move into the spec's directory: each bound spec has a trace module in its own file (`vol_trace`, `app_trace`; Amendment 2026-12-27) that fixes its instance, wraps the actions the library maps to, and defines the start action and the projection the run compares. The volume instance fixes the allocation and fault-budget bounds at 6 and 6, measured by a spike (159 volume traces: largest allocation ordinal 4, most fault-budget actions 6); a trace over a cap is not validated (Q9 decision 3, Q10). Raising the allocation cap lengthens only the one run that holds a control-plane crash followed by a reclaim (40.5 s at 6, 125.5 s at 12). The spec-side contract is in the feature-delta.
- A spec edit that renames an action or changes its arity needs its wrapper edited in the same change; the build of `overdrive-sim` fails otherwise (the wrapper check). A wrapper per mapped action is a second declaration of each name in the spec; the compile-time check is what keeps the two in step.
- Every compile-time rejection has a compile-fail fixture (Q9 decision 5); the probe canary no longer names an action or a projection (Q9 decision 4).
- The library derives a run for every passing covered scenario whether or not validation is on; the cost is one pass over the recorded steps with no I/O.
- Scenarios without a spec are unchanged (GH #413).

## Amendment 2026-12-27 (user approval, phase-05 review Decision 5)

The decision was implemented (roadmap steps 05-03 to 05-08) with each trace module written inside its owner spec file (`vol_trace` in `node_volume.qnt`, `app_trace` in `gateway_application.qnt`). That placement is changed; the rest of the decision stands.

**Changed.** Each trace module lives in a file of its own in the spec's subsystem directory (`specs/quint/node-local-volume/vol_trace.qnt`, `specs/quint/public-ingress-gateway/app_trace.qnt`), which imports the owner spec by one relative `import <owner>(…).* from "./<owner>"`. `#[spec(file = …)]` names the trace file; the derive reads the owner file from that import, so the binding names no second path. The Decision and Consequences above that say a spec "carries" or "has" a trace module read as "has a trace module beside it".

**Why.** A model check's input key covers its spec and the specs that spec imports. With the trace module inside the owner file, every wrapper, cap or projection edit re-keyed every model check of the subsystem (about one hour of metal to re-record node-local-volume). In its own file the trace module is typechecked (`cargo xtask quint typecheck` covers every `.qnt`) and belongs to no check, so editing it re-keys nothing. The spike showed a separate-file trace module imports and runs (`spike/findings-trace-module-import.md`).

**Alternative rejected: a second binding key (`owner_file`) beside `file`.** It states twice what the trace file's import already states, and lets the two disagree; reading the import makes that disagreement unrepresentable and leaves `SpecBinding` and the renderer unchanged.

**Alternative rejected: keep the trace module in the owner file.** The cost above is paid on every edit, and the owner file is the model's artifact, which the trace (a test-harness adapter) should not re-key.

Exact contract: feature-delta § "Spec-side contract" and § "What the derives read from the spec".

## Supersedes

ADR-0401, Decision, first bullet, second half: "the `dst` binary maps effects to spec actions" is superseded: the library derives the actions from the mapping declared on the vocabulary. Decision, boot-deadline bullet, last two sentences ("The generated module instantiates the spec with its boot-deadline parameter enabled. The spec is unchanged"): the spec's `vol_trace` instance enables it. Decision, gateway bullet, "the `dst` binary derives the spec's stage, probe-result, withdraw and retire actions and their numbering from consecutive rows": the derivation type named in the gateway binding does. Consequences, "a drift in the spec's constant list fails typecheck loudly": the spec's own typecheck and the build of the names the library binds.

ADR-0402, Decision, first paragraph: "the spec paths, the effect-to-action mapping" no longer live "only in modules compiled into the `dst` binary target"; the spawn, the chunk renderer and the verdict parser still do. Decision, lint-scope bullet: extended, not replaced, by the exemption and scan scope in the feature-delta.
