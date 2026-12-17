# ADR-0400 — Pre-push is the per-push DST gate, the CI `dst` job runs the same command on dispatch, and a scheduled nightly job runs a long sweep

## Status

**Accepted** (feature `dst-seed-exploration`, decisions D9 and D10; approved by the user 2026-12-01). Command contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "`cargo dst` command surface". Budget values are set after measurement (wave-decisions V-3).

## Context

DST gates nothing automatically today: `ci.yml` triggers on `workflow_dispatch` only (`ci.yml:50-51`), its `dst` job runs `cargo dst` once, and no lefthook step runs DST. ADR-0006 and KPI K1 hold DST on the critical path under 60 s. GH #402 tracks the absence of an automated per-push CI gate. `nightly.yml` is `workflow_dispatch` only although its header says it runs on schedule, and no workflow in the repository has a `schedule:` trigger; `.claude/rules/testing.md` lists a long-run fault-injection soak (job J) with no job behind it.

`ci.yml` and `nightly.yml` disable automatic triggers because GitHub-hosted runners cannot provide the pinned 7.0 kernel, KVM and vhost-vsock the integration, BPF and perf lanes need. DST needs none of them: the sim runs in process, with no VM, no kernel feature and no root. The reason the schedule is disabled does not apply to a DST job.

## Decision

1. **Per push.** A lefthook pre-push step runs the sweep command (corpus first, then fresh seeds, then the Quint validation of ADR-0401) under a wall budget of about 45 s. It is the per-push gate. The budget keeps K1 (DST under 60 s) and its final value is set after measuring per-seed and per-validation time.
2. **CI.** The `dst` job in `ci.yml` runs the same command with the same budget value, defined once. `ci.yml` stays `workflow_dispatch` only (GH #402), so the job runs when the workflow is dispatched; this decision changes the command, not the trigger.
3. **Nightly.** A new `schedule:` workflow job on `ubuntu-latest` runs the sweep with a budget of about two hours on all available cores, `--twin-every 16`, a sampled Quint validation, and uploads `target/dst/` (summary, output log, failures, retained Quint modules) as artifacts. It is the repository's first scheduled job. `nightly.yml`'s header and `testing.md` job J are corrected to describe it (the sim has no netem).

The nightly runs `bpf-build` first, as the CI `dst` job does. Both jobs install the pinned Quint toolchain (ADR-0402). The jobs build the workspace as every other job does; the tokio cfg is workspace-wide (ADR-0391). The per-push step runs on the Linux host the other pre-push steps use (metal, else Lima), not on a developer's macOS host.

## Alternatives considered

- **Pre-push only, no CI job.** Rejected: pushes made with hooks skipped would go unchecked when the workflow is dispatched.
- **CI only.** Rejected: failures should surface before the push, and the corpus is cheap enough for pre-push.
- **One fixed seed per push.** Rejected: that is today's DST under another name.
- **Keep the nightly `workflow_dispatch` and run it by hand.** Rejected: the long sweep would run when someone remembers.
- **A self-hosted or metal runner for the nightly.** Rejected: nothing in this job needs KVM or the metal box.
- **A longer per-push budget instead of a nightly.** Rejected: breaks K1.

## Consequences

- A failing nightly seed is reproduced locally with `--seed` from the uploaded summary, and its shrunk schedule file is in the artifact for promotion.
- The nightly's cost is hosted-runner minutes for about two hours a day.
- Until GH #402 is resolved, an unhooked push is not gated by CI.
