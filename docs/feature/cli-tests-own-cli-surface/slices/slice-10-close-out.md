# Slice 10: Close-out (the one slice that does not shrink the allowlist)

## Goal
The rule stands on its own and the guidance stops describing a transition. Story: US-CTO-7. Allowlist 0 → 0 (the slice deletes the empty list). It is separate so slice 09 is not larger; it cannot precede 09.

## IN
- `xtask/src/placement_lint.rs`, if OQ-8 option (b) is approved: delete `CLI_SERVER_BOOT_ALLOWLIST`, its doc comment and the stale rule, drop the `allowlist` parameter, delete the three allowlist-only unit tests, rewrite the two tests that pass an allowlist as a prop, keep `the_workspace_cli_tests_hold_to_the_rule` with no allowlist. If option (a), keep an empty const and fix the stale comment at `:192`.
- Update the module doc (`:22-27`) and the remedy strings that cite "GH #428".
- `crates/overdrive-cli/CLAUDE.md`: § "Test scope" loses the legacy sentence; § "Endpoint resolution" → "Tests" names the one scripted-control-plane helper (OQ-2) and no server.
- `.claude/rules/testing.md`: `:53` and `:2133` carry the rule without a transition.
- Final accounting: the table mapping every baseline test to its destination, committed.

## OUT
- New lint rules; changes to the lint's detection of cross-module reach (OQ-6 option b).

## Learning hypothesis
Confirms: with the allowlist gone, `placement-lint` alone prevents the next agent from copying the pattern. Disproves if: the lint misses a boot path that a CLI test reaches (then OQ-6 option b returns to the user).

## Acceptance criteria
- [ ] AC10.1 `placement-lint` reports 0 `cli-test-starts-server` and 0 stale findings; `the_workspace_cli_tests_hold_to_the_rule` passes.
- [ ] AC10.2 `grep -rn "428" crates/overdrive-cli xtask/src/placement_lint.rs .claude/rules` finds no pending-migration language.
- [ ] AC10.3 The accounting table shows tests lost 0 against the baseline `nextest list`.
- [ ] AC10.4 `xtask` unit tests for `placement_lint` pass on the host lane.

## Driving ports
`cargo xtask placement-lint`.

## Dependencies
Slice 09; OQ-8.

## Estimate
0.5 day.

## Demonstrable in one session
Add a throwaway CLI test that calls `run_server`; `placement-lint` fails with the remedy text; remove it.
