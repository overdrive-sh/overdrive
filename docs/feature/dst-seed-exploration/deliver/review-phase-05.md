# Code review: Quint trace validation through spec bindings (phase 05)

Change: `6baa69a16`, `d3c589015`, `17053c878`, `38ba546ab`, `99ff5acda`, `f09fbad8d` on `main`.
Five lenses (adversarial, subtractive, bug hunter, security, performance), all `sonnet`, code mode,
over the combined patch. Before the round: the full suites of `overdrive-sim`, `overdrive-sim-macros`,
`overdrive-gateway` and `xtask` with `integration-tests` (metal run `fc85ab1f5a8efedfd01285b7`: 1398
passed, 2 skipped), workspace clippy `-D warnings` (run `efacf1d7dbba3949279121ae`) and the touched
crates' doctests (run `d2ea3fe4eca73a5cf5db3c41`) were green.

Disposition key: **fix** (in scope, routed to the owner), **proposal** (adds or removes scope; the
user decides), **declined** (with the reason), **note** (no action).

## Adversarial

| Id | Sev | Finding | Owner | Disposition |
|---|---|---|---|---|
| D1 | MAJOR | No retained evidence of a real `dst --validate-every 1` run: the outputs exist only in agent reports; no test spawns `quint` | orchestrator | fix: re-run on metal after the fix round and retain the run record under `deliver/` |
| D2 | MAJOR | The `SpecSelect`-path checks (M3/M4/M10/M14 through `select = …`) and the multi-line-wrapper refusal have no compile-fail fixture | acceptance designer | proposal (adds tests) |
| D3 | MAJOR | `assert_names_the_shape` accepts any of several generic words, so swapped `NotValidated` reasons between arms still pass | acceptance designer | fix: pin each shape's reason |
| D4 | MINOR | `EffectLog::returned`'s `CreateFailed` arm is dead (`Outcome::of` never yields it); a refused create becomes `unmapped`, so `VmmSpawnFail` never reaches Quint; the comment says the opposite | crafter | fix (with S-2, S-H2) |
| D5 | MINOR | `TimelineWorld::spec_trace` doc says `Some` only when on-spec; now false | crafter | fix |
| D6 | MINOR | Over-cap on-spec volume runs are skipped from the guard walk, bounded by a "minority" check; reason classified by substring | acceptance designer | note: the contract makes an over-cap trace `NotValidated`; the minority bound stops a vacuous pass; the reason is the pinned `&'static str` |
| D7 | MINOR | The derive finds the repository root from the compiling crate's manifest directory; under trybuild with `CARGO_TARGET_DIR` outside the checkout every fixture fails for the wrong reason (same as B-H3) | architect, crafter | fix: resolve the root from the macro crate's own manifest directory; architect corrects the delta sentence |
| D8 | MINOR | Some steps' phase entries carry identical timestamps (batched) | orchestrator | note: raised at `des-verify-integrity`; 05-03 and 05-08 entries were written by the orchestrator (no executing agent with a shell) |
| D9 | MINOR | The QNT511 fixture was recorded on quint 0.33.1; the pinned minimum and the metal host are 0.32.0 | acceptance designer | fix: re-record on metal under 0.32.0 |
| D10 | MINOR | `scenario_of_file` absorbs an unreadable or unparseable replay file with `.ok()?`, silently turning validation off | crafter | fix: typed error |
| D11 | MINOR | Garbled doc comment `failure.rs:117-119` | crafter | fix |
| D12 | MINOR | The planner row narrowing (restarts within `MAXG`) has no user ruling or issue | — | declined: the planner plans a row only while the spec's bounds hold (feature-delta rule 7, pinned and tested); this is the scope the mechanism is defined over, not a scope limitation |

## Subtractive

| Id | Finding | Owner | Disposition |
|---|---|---|---|
| S-1 | `Validation::untraced` and its branch are unreachable: a covered world always returns `Some` | crafter | fix: delete |
| S-2 | Dead `CreateFailed` arm (= D4) | crafter | fix (with D4) |
| S-3 | `Stateless`'s and `GatewayRows::declared`'s `calls() == None` branches are unreachable after M8; delete the test-only `Mixed`/`ViaStateless` and their test | architect, crafter, acceptance designer | fix: `unreachable!`; architect edits the delta sentence |
| S-4 | Binding/coverage assertions duplicated across tiers; `assert_binding_names_*` copied; renderer tests repeat | acceptance designer | fix: one per layer, shared helper |
| S-5 | Decision-label narration (`Q8`, `Q10`, `ruling Q6`, `DESIGN Q7`) in code and spec comments; the pre-move `src/bin` lint test only narrates the move | crafter, quint-modeler, acceptance designer | fix: name the behaviour or ADR; delete the pre-move test |
| S-6 | `spike-scratch/trace-module-chunk-check/` outlived the implementation it validated | orchestrator | fix: delete (`findings-trace-module-import.md` keeps the evidence) |
| S-7 | Repeatable `#[spec(action = …)]` and the empty-enum expansion arms have no producer | — | proposal (narrows the approved grammar) |
| S-8 | The restart handler's report-emptiness checks duplicate the dst closing-report oracle | acceptance designer | declined: the driver's restart must itself be clean for its `restart_owner` mapping to hold; the dst oracle checks a different composition |
| S-H1 | `GatewayRows`'s inside-window refusals may be unreachable from generated or shrunk plans | — | note: reachable from a hand-edited `--replay` schedule; kept |
| S-H2 | `VmmCreateRefused` may occur only in runs that are always `NotValidated` | crafter | fix (with D4): confirm and either make the refusal reach Quint or delete the mapping |

## Bug hunter

| Id | Finding | Owner | Disposition |
|---|---|---|---|
| B-1 | `Composition::restart` hangs when its wait for the closed application times out (`?` skips the clock tick; `join!` keeps waiting on the shutdown) | acceptance designer | fix |
| B-H1 | Two retained closes in one tick, the first ending a Draining generation's last lease, may derive `close_connection` before the eager `retire` row, which the spec refuses | — | note: pre-existing world ordering; no seed observed; the sweep would report a Quint rejection |
| B-H2 | `relative_import_path` with a relative `CARGO_TARGET_DIR` containing `..` | — | note: fails closed (`REFUSED quint`) |
| B-H3 | = D7 | | |
| B-H4 | `GatewayRows::stage` overwrites the gid map on a repeated owner id; the old mapper refused it | crafter | fix: refuse as `NotValidated` |

## Security

No findings. Checked clean: the derive's file resolution, the `.qnt` reader, artifact paths, the `quint` spawn arguments, rendered Quint text, chunk volume, both conformance-lint exemptions and the scan-set widening.

## Performance

| Id | Finding | Owner | Disposition |
|---|---|---|---|
| P-1 | `validation_reserve` counts `NotValidated` traces that spawn nothing (about 5x over-reserve for volume) and ignores the 37-64 s `CpCrash`-then-`Reclaim` chunk | crafter, architect | fix: count only derived runs; the per-binding estimate waits for the cadence measurement (V-3, roadmap 06-01) |
| P-2 | Chunks spawn serially after the sweep, with every worker idle; the probe adds about 6.6 s before the first seed | — | proposal (parallel chunk validation; cadence work, 06-01) |
| P-3 | The 10-runs-per-chunk cap rests on a superlinearity claim no retained measurement shows; the retained fit is 4.2 s fixed + 0.2 s per run | — | proposal (chunk-size spike) |
| P-4 | The trace modules live in the owner spec files, so any wrapper, cap or projection edit re-keys every check of the subsystem (about 1 h of metal per edit for node-local-volume); the validation budget omits it | architect | proposal (trace modules in their own files) |
| P-5 | Every passing covered run deep-copies its recorded steps into the `SpecRun`; only tests read them | — | note: the `recorded` surface is pinned; per-unit cost is microseconds |
| P-H1 | `spawn_test` has no deadline | — | note: raised with P-2 |
| P-H2 | `pending` grows with `--seeds N` | — | note |
| P-H3 | Randomized gateway conformance traces now recompose an owner per restart | — | note: paced by the paused clock |
| — | `vol-live-start` is `ci = true` at 156.6 s, over the two-minute rule (pre-existing) | — | proposal |

## Fix-round review

The review of the fix round found three contract-level errors in the corrections pinned above.

| Id | Error | Resolution |
|---|---|---|
| FR-1 (D7) | The D7 correction anchored the derive's repository root at `env!("CARGO_MANIFEST_DIR")` of the macro crate. That bakes an absolute path into the proc-macro artifact; with a target directory shared across worktrees (the Lima guest target dir; `development.md` § "Stale Lima xtask test artifacts"), the derive can silently read another workspace's specs and `include_bytes!` its paths, which is worse than the loud failure it replaced | The root is the nearest ancestor holding `specs/quint` of the file that contains the `#[derive]` (`proc_macro::Span::local_file()`, stable since Rust 1.88, toolchain 1.95; `library/proc_macro/src/lib.rs:581`). `None` is a compile error naming the cause, never a fallback. Delta § "Derives and their grammar" and the 2026-12-27 decision row corrected |
| FR-2 (S-3) | The S-3 correction made `Stateless`'s `calls() == None` case unreachable. M8 refuses a `derived` variant only when the binding names no `derivation`; an explicit `derivation = Stateless`, or a custom derivation delegating to it, reaches the case, and `unreachable!` would panic inside the dst sweep | `Stateless` returns `NotValidated` for that effect, as first pinned. `GatewayRows::declared` is called only for the three attribute-declared variants (`gateway_application.rs`, `declared` at its three call sites in the effect match), so its `unreachable!` stays |
| FR-3 (S-H2/D4 record) | The note on the remaining `Outcome::Other` / `unmapped` branch was incomplete, and the D4 fix was wrong | (a) `Outcome::Other` / `unmapped` is not only the non-exhaustive landing: it also receives reachable typed driver failures (`VmStartFailure::GuestExitUnreported`, `GuestCommandDispatchFailed`, `KernelNotFound`, `HypervisorAbsent`, an `Err` from start); those traces are `NotValidated` by design. (b) The D4 fix mapped the whole `DriverStartClass::Unclassified { driver: Vm }` class to `CreateFailed`; that class also covers run-dir, scope, clone-link and cleanup failures, and the mapping stopped charging a held-claim refusal to the no-drain oracle. The correct shape keys `CreateFailed` on the VMM double's own observation for that launch (an injected create failure, `Seen::Failed`), computed once and passed to the effect log; a held-claim refusal stays a charged failure. Delta `VolumeEffect::VmmCreateRefused` comment states it; crafter to correct `volume_launch.rs` (the `Unclassified` arm near line 1254) |
