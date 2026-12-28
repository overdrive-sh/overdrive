# ADR-0400 — No per-push DST run: a scheduled nightly job explores and replays the corpus, and the CI `dst` job runs a bounded sweep on dispatch

## Status

**Accepted** (feature `dst-seed-exploration`, decisions D9 and D10; approved by the user 2026-12-01; the per-push clause is replaced by Decision 13, approved by the user 2026-12-27, recorded in `docs/feature/dst-seed-exploration/design/wave-decisions.md`). Command contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "`cargo dst` command surface". `--validate-every` is 1 for both jobs (Decision 15, 2026-12-27). Both jobs size exploration by seed count (Decision 21, user-approved 2026-12-28).

## Context

DST gates nothing automatically today: `ci.yml` triggers on `workflow_dispatch` only (`ci.yml:50-51`), its `dst` job runs `cargo dst` once, and no lefthook step runs DST. GH #402 tracks the absence of an automated per-push CI gate. `nightly.yml` is `workflow_dispatch` only although its header says it runs on schedule, and no workflow in the repository has a `schedule:` trigger; `.claude/rules/testing.md` lists a long-run soak (job J) with no job behind it.

`ci.yml` and `nightly.yml` disable automatic triggers because GitHub-hosted runners cannot provide the pinned 7.0 kernel, KVM and vhost-vsock the integration, BPF and perf lanes need. DST needs none of them: the sim runs in process, with no VM, no kernel feature and no root. The reason the schedule is disabled does not apply to a DST job.

The user pushes between every commit, so a blocking pre-push DST step would gate every commit. Exploration is a search over seeds, and its value comes from volume (thousands of seeds, Quint validation of the sampled traces), not from a short run before each push. Established practice separates the two. Antithesis documents that most customers run nightly (several hours on main) and some also run shorter per-commit tests as asynchronous CI jobs, never as blocking steps. FoundationDB runs nightly-scale simulation on a farm (Joshua) and reproduces any failure by seed replay; neither blocks a push on simulation.

## Decision

1. **No per-push DST run.** `lefthook.yml` has no DST step. A bug the nightly finds is fixed with an ordinary regression test in the owning crate's suite, which pre-push already runs (`cargo nextest run --workspace --features integration-tests`); its schedule file stays in the corpus as the nightly's replay input (ADR-0398).
2. **CI.** The `dst` job in `ci.yml` runs `cargo run -p overdrive-sim --bin dst -- --seeds 32 --validate-every 1`: the corpus in full, then 32 fresh seeds, every trace validated. 32 is the sensitivity threshold (ADR-0396), so the sweep always evaluates the sensitivity gate whatever the runner's speed. `ci.yml` stays `workflow_dispatch` only (GH #402); this decision changes the command, not the trigger, and the job is not a per-push gate.
3. **Nightly.** A new `schedule:` workflow job on `ubuntu-latest` runs `cargo run -p overdrive-sim --bin dst -- --seeds 5000 --jobs <all cores> --twin-every 16 --validate-every 1` and uploads `target/dst/` (summary, output log, failures, retained Quint modules) as artifacts. It does all the exploration and replays the corpus, which always runs in full. It is the repository's first scheduled job. 5000 is the starting value of N: it is a workflow value, not a binary constant, set from the wall time the first scheduled run reports, and it stays well inside the job's 170-minute timeout. A count explores the same amount on any runner, so nights are comparable; each invocation draws a fresh sweep root seed from OS entropy, so a count still explores new seeds every night. If N is too large for the runner, the failure is loud: the job timeout. The binary has no wall-clock bound and no deadline, so a hung `quint test` runs to the job timeout and `output.log`, uploaded with `if: always()`, shows where it stuck. `nightly.yml`'s header and `testing.md` job J describe it (the sim has no netem).

The nightly runs `bpf-build` first, as the CI `dst` job does. Both jobs install the pinned Quint toolchain (ADR-0402). The jobs build the workspace as every other job does; the tokio cfg is workspace-wide (ADR-0391).

## Alternatives considered

- **A blocking lefthook pre-push step with a wall budget.** Rejected: it gates every commit, because the user pushes between every commit; neither Antithesis nor FoundationDB blocks a push on simulation. A budget short enough to be tolerable cannot validate a `CpCrash`-then-`Reclaim` trace.
- **An asynchronous per-push CI job.** Rejected: `ci.yml` is dispatch-only (GH #402) and the nightly already runs a far larger sweep daily.
- **CI only, with no nightly.** Rejected: dispatch-only CI runs when someone remembers.
- **A wall-clock budget (`--budget DUR`) for the nightly or the CI job.** Rejected: the amount explored then depends on runner speed and on validation cost, so nights are not comparable, and the dependence forces a cost reserve, a validation deadline, a "not validated: budget exhausted" outcome and a rule for killing work in flight. For the CI job it could also run fewer than 32 seeds and skip the sensitivity gate. A count explores the same amount anywhere and fails loudly at the job timeout.
- **Keep the nightly `workflow_dispatch` and run it by hand.** Rejected: the long sweep would run when someone remembers.
- **A self-hosted or metal runner for the nightly.** Rejected: nothing in this job needs KVM or the metal box.

## Consequences

- A failing nightly seed is reproduced locally with `--seed` from the uploaded summary, and its shrunk schedule file is in the artifact for promotion.
- A DST-found defect reaches `main` before the nightly finds it; the next day's run finds it and its regression test then guards it in every push.
- The nightly's cost is hosted-runner minutes for the wall time N seeds take; N is tuned from the first scheduled run's reported wall time.
- No DST wall-clock KPI exists: the nightly and the CI job are each bounded by their seed count, and the nightly's job timeout is the backstop (brief § 11).
- Until GH #402 is resolved, the dispatch-only CI job gates no push.
