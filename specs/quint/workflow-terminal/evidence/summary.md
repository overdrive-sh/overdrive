# Quint evidence — `workflow-terminal`

Written by `cargo xtask quint check --subsystem workflow-terminal --record`; do not edit. `cargo xtask quint verify-evidence --subsystem workflow-terminal` checks it against the specs.

| | |
|---|---|
| Result | 14 of 14 check(s) matched `expect` |
| Run | `2485402-1797523913.549`, 2026-12-17T16:11:53.548550912Z → 2026-12-17T16:12:04.161971968Z |
| Jobs | 64 |
| Git | `be147bdd6568265e1cb0e0a4c6f655f6acb68fb9` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| wt-safety-tlc | workflow_terminal.qnt | wt_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 8.8 | 0.0 | 8.8 |  |
| wt-live-published | workflow_terminal.qnt | wt_ok | temporal `EventuallyPublished` | tlc | exhaustive | holds | holds | PASS | 1 | 8.8 | 0.0 | 8.8 |  |
| wt-hazard-publish-before-append | hazard/workflow_terminal_hazards.qnt | wt_bugPublishBeforeAppend | invariant `I_PUBLISHED_TERMINAL_NEVER_CHANGES` | tlc | exhaustive | violation | violation | PASS | 1 | 9.9 | 0.0 | 9.9 | [traces/wt-hazard-publish-before-append.txt](traces/wt-hazard-publish-before-append.txt) [traces/wt-hazard-publish-before-append.tlc.txt](traces/wt-hazard-publish-before-append.tlc.txt) |
| wt-hazard-infra-terminal | hazard/workflow_terminal_hazards.qnt | wt_bugInfraTerminal | invariant `I_NO_INFRA_TERMINAL` | tlc | exhaustive | violation | violation | PASS | 1 | 9.6 | 0.0 | 9.6 | [traces/wt-hazard-infra-terminal.txt](traces/wt-hazard-infra-terminal.txt) [traces/wt-hazard-infra-terminal.tlc.txt](traces/wt-hazard-infra-terminal.tlc.txt) |
| wt-hazard-stale-load-before-claim | hazard/workflow_terminal_hazards.qnt | wt_bugStaleLoadBeforeClaim | invariant `I_ONE_TERMINAL_ENTRY` | tlc | exhaustive | violation | violation | PASS | 1 | 10.1 | 0.0 | 10.1 | [traces/wt-hazard-stale-load-before-claim.txt](traces/wt-hazard-stale-load-before-claim.txt) [traces/wt-hazard-stale-load-before-claim.tlc.txt](traces/wt-hazard-stale-load-before-claim.tlc.txt) |
| wt-run-happy-path-publishes-after-durable-terminal | workflow_terminal.qnt | wt_conf | run `happy_path_publishes_after_durable_terminal` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| wt-run-failed-terminal-append-then-restart-keeps-the-terminal | workflow_terminal.qnt | wt_conf | run `failed_terminal_append_then_restart_keeps_the_terminal` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| wt-run-failed-terminal-append-retried-after-heal-publishes-the-same-status | workflow_terminal.qnt | wt_conf | run `failed_terminal_append_retried_after_heal_publishes_the_same_status` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| wt-run-crash-between-append-and-row-write-republishes-from-journal | workflow_terminal.qnt | wt_conf | run `crash_between_append_and_row_write_republishes_from_journal` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| wt-run-terminal-in-journal-is-never-redriven | workflow_terminal.qnt | wt_conf | run `terminal_in_journal_is_never_redriven` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| wt-run-step-append-failure-parks-the-body-and-retries-in-place | workflow_terminal.qnt | wt_conf | run `step_append_failure_parks_the_body_and_retries_in_place` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| wt-run-duplicate-start-while-the-claim-is-held-is-a-noop | workflow_terminal.qnt | wt_conf | run `duplicate_start_while_the_claim_is_held_is_a_noop` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| wt-hazard-retry-not-idempotent | hazard/workflow_terminal_hazards.qnt | wt_bugRetryNotIdempotent | invariant `I_ONE_TERMINAL_ENTRY` | tlc | exhaustive | violation | violation | PASS | 1 | 10.1 | 0.0 | 10.1 | [traces/wt-hazard-retry-not-idempotent.txt](traces/wt-hazard-retry-not-idempotent.txt) [traces/wt-hazard-retry-not-idempotent.tlc.txt](traces/wt-hazard-retry-not-idempotent.tlc.txt) |
| wt-run-failed-terminal-append-that-committed-is-idempotent-on-retry | workflow_terminal.qnt | wt_conf | run `failed_terminal_append_that_committed_is_idempotent_on_retry` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |

## Inputs (sha256)

- `checks.toml` `31c4dc962f22bafa7ae9745bdc9443a65dd66b6b4bbf37807af70583dcaabb2d`
- `hazard/workflow_terminal_hazards.qnt` `72b7f968b81f946fbcb5ae2f6e479e3fa96a74522ff071aaf8a5f2a80a9165b9`
- `workflow_terminal.qnt` `8cdb38d789c7bb0bdc5e9e0cbbdbe97f4ca6d3e181a1bda2f92fbdf873988a70`
