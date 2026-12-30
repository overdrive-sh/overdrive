# Documentation and blog review — cli-tests-own-cli-surface

Reviewer: `nw-documentarist-reviewer` (independent of the writer), two rounds.

Artifact reviewed: `website/content/blog/tests-live-with-what-they-prove.mdx`, with
`docs/evolution/2026-12-30-cli-tests-own-cli-surface.md` checked for factual accuracy.

## Round 1 — CHANGES_REQUESTED

Seven blocking findings:

- **B1.** The off-list server-booting files were described wrongly.
- **B2.** The 174 and 28 counts were wrong.
- **B3.** The drop count was overstated. The approved D1–D34 included five reversed drops and two narrowed ones.
- **B4.** The volume tests sent an explicit empty startup-probe list. They did not omit it.
- **B5.** Terms of art were used before they were introduced.
- **B6.** Process labels appeared in reader-facing prose.
- **B7.** The allocation-id claim had no source.

The reviewer confirmed the two claims the writer could not check: the scripted 400 field and 201 status, and the startup probes.

## Round 2 — CHANGES_REQUESTED (residual B5 only)

Every figure was confirmed against the sources:

- 174 rows: the 36 files plus the 2 off-list server-booting files.
- 28 A7 rows.
- 29 net drops: 26 assertions and 3 whole tests.
- The package test counts.
- The O-wall, 544 s → 605 s.

Remaining blocker: "reconciler", "reclamation" and "CID" were used without definition.

## Resolution

The writer defined all three terms at first use. The writer also took the round-2 non-blocking items:

- scoped the green claim;
- grounded the stimulus-withheld sentence in `distill/red-classification.md`, including its gaps;
- replaced generic quantifiers with inventory counts;
- rephrased the contributors line.

Website gates after the final edit: `bun run typecheck`, `bun run lint`, `bun run build` and `bun run test:blog` all exit 0.

Verdict: approved after the residual fix. The round-2 reviewer verified every other item, and the residual fix adds only three definitional clauses.

## Docs pages

No page under `website/content/docs/` needed a change. The only mention, `how-to/run-verification-on-metal.mdx:108` (`-p overdrive-cli --features integration-tests,kvm-tests`), is still valid. `overdrive-cli` keeps `kvm-tests = []` as a no-op for exactly that command form. No docs page describes where CLI tests live. The feature changes no operator-visible behaviour, so it has no EDD expectation.
