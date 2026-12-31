# RCA: probe-count and restart-authority conformance drivers out of sync with their specs

Date: 2026-12-31. Investigated at `HEAD` of `marcus-sa/nw-bugfix-servicelifecycle-view`, which contains
`6b1319a99` and `90e2abd48`.

## Symptom

- `quint_probe_count` fails every test: the trace has no `probe_count::A` variable.
- `quint_restart_authority` fails: a trace `Att` record has no `acted` field.
- `cargo xtask conformance-lint` (run at this HEAD) reports **four** `unknown-quint-run` violations:

| Driver | Line | Run named | State in spec |
|---|---|---|---|
| `quint_probe_count.rs` | 409 | `ReReadAfterFailedStopDoesNotReTerminate` | replaced by `ReReadOfCrossedRowWhileRunningStaysOwed` |
| `quint_probe_count.rs` | 422 | `FailedStopRetriedOnNextRow` | deleted |
| `quint_restart_authority.rs` | 1105 | `failed_startup_stop_is_retried_on_next_row` | replaced by `failed_startup_stop_is_retried_while_owed` |
| `quint_restart_authority.rs` | 1138 | `control_plane_restart_keeps_acted_run` | deleted |

The spec also declares one run no driver pins: `ReReadOfCrossedRowWhileRunningStaysOwed`.

## 5 Whys

**Why 1: why do the drivers fail?** The drivers project state fields and name runs that the specs no
longer contain. `probe_count.qnt` dropped `var A`, and `restart_authority.qnt` dropped `Att.acted` and
`Ghost.emitCount`. Both specs renamed or deleted the runs that asserted on those fields. quint-connect
deserialises each trace state into the driver's `State`, so the missing `A` / `acted` fails every test,
including the runs that did not change.

**Why 2: why did the specs drop them?** The feature `restart-history-across-replacement` adopted
ruling 12, D12 (ADR-0438, accepted 2026-12-30). It deletes the act-once View markers
`ServiceLifecycleView::liveness_last_acted_run` and `startup_last_acted_run` and replaces them with paced
re-emission (`probe_kill_emissions`). The specs model that design: "owed is a function of the latest stored
row ... no act-once marker". `design.md` requires this: "When the design changes, the spec changes in the
same revision."

**Why 3: why does production disagree?** D12 is not delivered. Both markers are still live
(`crates/overdrive-reconcilers/src/service_lifecycle.rs:409`, `:1090`, `:1095`), and the drivers read
them (`quint_probe_count.rs:286-291`, `probe_count_fixture.rs:639`, `quint_restart_authority.rs:883-885`).
The feature-delta schedules the driver edits as dependents of the marker deletion, to be "deleted or
rewritten with them, in the same commit" (`feature-delta.md:308`, `:653`). That is DELIVER work. The spec
moved to the target design in DESIGN, and the code and drivers stay on the current design until DELIVER.

**Why 4: why does a DESIGN-time spec edit break a live lane?** `specs/quint/<subsystem>/` has two roles.
In DESIGN it is the design's current proposal. It is also the oracle that live drivers replay in place
("One spec, one oracle ... never copy or fork the spec", `testing.md`). The rules order each role on its
own but say nothing about the handover between them. Nothing requires a spec edit that removes a variable,
field or run a live driver reads to also mark that driver pending in the same commit. `design.md` says the
spec changes with the design. `testing.md` says a driver whose owner has not caught up is pending
(`#[should_panic(expected = …)]`). The pending marker was never applied, because nobody owns that step at
DESIGN time.

**Why 5: why did no gate stop it?** `conformance-lint` runs in pre-push and CI. Trunk steps push with
`git push --no-verify` (`development.md` § "Land every step on main"), and spec-only commits do not run
the conformance lane. `quint typecheck` / `check --record` validate the spec against `checks.toml` only,
not against the drivers that name its runs. So the lint failure and the driver failures reached `main`
silently.

### Root causes

1. **RC-1 (direct):** the spec was edited for an accepted but undelivered decision, and the drivers that
   replay it were left without a pending marker.
2. **RC-2 (process gap):** no rule or gate links a spec edit to the live drivers that read it. Spec commits
   bypass `conformance-lint` because steps push with `--no-verify`.

Backward check: undoing either root cause, by keeping the drivers pending in the same commit or by
linting spec changes, would have kept `main` green with the spec at the target design.

## Proposed fix

### Now: restore a green lane; owner is the acceptance designer (drivers are test code)

Apply only the driver edits the feature-delta already names, and mark the drivers pending against D12.

1. **Remove the four `#[quint_test]`s for runs the spec no longer declares** (`quint_probe_count.rs:409`,
   `:422`; `quint_restart_authority.rs:1105`, `:1138`). Their subject, the marker, is being deleted
   (`feature-delta.md:650-653`).
2. **Drop the marker from both `State` projections.** Remove `A` from `ProbeCountState` and its
   `from_driver` read (`quint_probe_count.rs:235-295`) and from `probe_count_fixture.rs:639`. Remove `acted`
   from the restart-authority `Att` projection (`quint_restart_authority.rs:740`, `:808`, `:883-895`).
   Production keeps the markers until D12. The projection just stops reading them.
3. **Pin the new run:** add a `#[quint_test]` for `ReReadOfCrossedRowWhileRunningStaysOwed`. The delta names
   this run as covering the liveness side of D12.
4. **Mark every test that now diverges as pending:**
   `#[should_panic(expected = "<the semantic RED observed>")]`. While the markers exist, production stops
   once per row, but the spec re-plans a crossed row at every look. Expected divergers:
   - the new run from item 3;
   - `failed_startup_stop_is_retried_while_owed` and `late_pass_after_failed_stop_reaches_stable`;
   - both `#[quint_run]`s.

   Take each `expected` string from a real run on metal. Do not guess it.
5. **Re-run** `cargo xtask conformance-lint` (expect zero violations) and
   `cargo xtask metal run -- cargo nextest run -p overdrive-control-plane --features integration-tests -E 'test(quint_probe_count) | test(quint_restart_authority)'`.

The D12 DELIVER step later removes the `should_panic` markers when it deletes the View markers and adds the
clock advance the delta requires (`feature-delta.md:652`). That cycle (pending, then RED, then GREEN) is the
normal one.

**Rejected: revert the specs on `main` to the marker shape until DELIVER.** The spec would then contradict
the accepted ruling 12, which breaks `design.md` § "the spec states the design's current decisions". It
would also need a second spec edit later. The pending marker already exists for exactly this gap.

### Later: process gap (RC-2). A proposal for the user to decide, not to apply

- **Option A:** the rule in `design.md`'s "How results feed the design" says a spec edit that removes or
  renames a variable, field or run read by a live driver marks that driver pending in the same commit.
  Cost: one rule paragraph. It closes RC-1 by discipline only.
- **Option B:** add A's rule, plus `quint typecheck` (or `quint check --record`) runs the
  `unknown-quint-run` check of `conformance-lint` over the subsystem's drivers. Cost: about 50 lines in xtask
  and a few seconds per spec run. It catches the run-name half mechanically on the command DESIGN already
  runs. It does not catch a removed variable, which only a driver run catches.
- **Option C:** a cheaper alternative. Run `cargo xtask conformance-lint` explicitly before any
  `--no-verify` push that touches `specs/quint/**`. It is fast and syntactic.

I recommend B (with A's rule text): it is the only option that fails mechanically where the drift is
introduced.

## Resolution (2026-12-31)

- **Gate (B):** `cargo xtask quint typecheck` and `check` run `unknown-quint-run` over the drivers of the
  subsystems they check (`conformance_lint::unknown_runs_under`). `.claude/rules/design.md` § "How results
  feed the design" carries the rule.
- **Drivers.** The sweep the new gate forced also found a third stale driver, `quint_hook_ownership.rs`,
  whose spec D13/D16 had changed the same way. All three follow the "Now" fix:
  - stale runs removed;
  - marker fields dropped from the projections;
  - new runs pinned;
  - each test that diverges because production predates D12/D13 marked
    `#[should_panic(expected = "State invariant failed")]`.

  Each diff was inspected on metal and shows the design gap:
  - **probe-count:** the spec stops the allocation on the re-look, production does not;
  - **restart-authority:** the re-emitted startup stop does not land;
  - **hook-ownership:** the stop arm writes the row and fires the hook.

  The probe-count driver now holds the `SimObservationStore` arbiter directly, so the lint sees its
  marked arbiter reads. The hook-ownership `StopEffects` runs production's `StopAllocation` dispatch to
  completion and does not park it.
