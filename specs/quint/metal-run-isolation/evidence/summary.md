# Quint evidence — `metal-run-isolation`

Written by `cargo xtask quint check --subsystem metal-run-isolation --record`; do not edit. `cargo xtask quint verify-evidence --subsystem metal-run-isolation` checks it against the specs.

| | |
|---|---|
| Result | 21 of 21 check(s) matched `expect` |
| Run | `64292-1797006314.914`, 2026-12-11T16:25:14.9135104Z → 2026-12-11T16:25:15.227884032Z |
| Jobs | 1 |
| Carried over | 21 check(s) were not re-run by this run: their inputs are unchanged since the run named in their `run_id` in summary.json |
| Git | `29100fbdccfe06bf23926a727d4501bd7dbc5ef6` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-44-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| runner-safety | runner_protocol.qnt | runner_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 32.0 | 0.0 | 32.0 |  |
| runner-owners-reach-command-or-end | runner_protocol.qnt | runner_ok | temporal `OwnersReachCommandOrEnd` | tlc | exhaustive | holds | holds | PASS | 1 | 85.2 | 0.0 | 85.2 |  |
| runner-owners-progress | runner_protocol.qnt | runner_ok | temporal `OwnersEventuallyEnd` | tlc | exhaustive | holds | holds | PASS | 1 | 85.7 | 0.0 | 85.7 |  |
| runner-maintenance-wait-ends | runner_protocol.qnt | runner_ok | temporal `MaintenanceWaitEnds` | tlc | exhaustive | holds | holds | PASS | 1 | 63.4 | 0.0 | 63.4 |  |
| runner-maintenance-progress | runner_protocol.qnt | runner_ok | temporal `MaintenanceEventuallyResolves` | tlc | exhaustive | holds | holds | PASS | 1 | 67.9 | 0.0 | 67.9 |  |
| runner-hazard-no-maintenance-deadline | hazard/runner_hazards.qnt | runner_bugNoMaintDeadline | temporal `MaintenanceWaitEnds` | tlc | exhaustive | violation | violation | PASS | 1 | 10.9 | 0.0 | 10.9 | [traces/runner-hazard-no-maintenance-deadline.txt](traces/runner-hazard-no-maintenance-deadline.txt) [traces/runner-hazard-no-maintenance-deadline.tlc.txt](traces/runner-hazard-no-maintenance-deadline.tlc.txt) |
| runner-hazard-exclusive-ordinary | hazard/runner_hazards.qnt | runner_bugOrdinaryExclusive | invariant `OrdinaryDoesNotBlockOrdinary` | tlc | exhaustive | violation | violation | PASS | 1 | 8.1 | 0.0 | 8.1 | [traces/runner-hazard-exclusive-ordinary.txt](traces/runner-hazard-exclusive-ordinary.txt) [traces/runner-hazard-exclusive-ordinary.tlc.txt](traces/runner-hazard-exclusive-ordinary.tlc.txt) |
| runner-hazard-collect-at-terminal | hazard/runner_hazards.qnt | runner_bugCollectAtTerminal | invariant `NoPrematureCommandCompletion` | tlc | exhaustive | violation | violation | PASS | 1 | 8.1 | 0.0 | 8.1 | [traces/runner-hazard-collect-at-terminal.txt](traces/runner-hazard-collect-at-terminal.txt) [traces/runner-hazard-collect-at-terminal.tlc.txt](traces/runner-hazard-collect-at-terminal.tlc.txt) |
| runner-run-independent-worktrees | runner_protocol.qnt | runner_conf | run `independent_worktrees` | evaluator | run | holds | holds | PASS | 1 | 2.0 | 0.0 | 2.0 |  |
| runner-run-same-checkout-excludes-sync | runner_protocol.qnt | runner_conf | run `same_checkout_excludes_sync` | evaluator | run | holds | holds | PASS | 1 | 2.0 | 0.0 | 2.0 |  |
| runner-run-controller-eof-before-start | runner_protocol.qnt | runner_conf | run `controller_eof_before_start` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| runner-run-controller-loss-after-start | runner_protocol.qnt | runner_conf | run `controller_loss_after_start` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| runner-run-supervisor-loss-is-not-a-result | runner_protocol.qnt | runner_conf | run `supervisor_loss_is_not_a_result` | evaluator | run | holds | holds | PASS | 1 | 2.0 | 0.0 | 2.0 |  |
| runner-run-cleanup-failure-keeps-command | runner_protocol.qnt | runner_conf | run `cleanup_failure_keeps_command` | evaluator | run | holds | holds | PASS | 1 | 2.0 | 0.0 | 2.0 |  |
| runner-run-missing-completion-refuses | runner_protocol.qnt | runner_conf | run `missing_completion_refuses` | evaluator | run | holds | holds | PASS | 1 | 2.0 | 0.0 | 2.0 |  |
| runner-run-maintenance-proceeds-after-terminal | runner_protocol.qnt | runner_conf | run `maintenance_proceeds_after_terminal` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| runner-run-no-sync-mismatch-refuses | runner_protocol.qnt | runner_conf | run `no_sync_mismatch_refuses` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| runner-run-repeat-collection-agrees | runner_protocol.qnt | runner_conf | run `repeat_collection_agrees` | evaluator | run | holds | holds | PASS | 1 | 2.0 | 0.0 | 2.0 |  |
| runner-run-admission-timeout | runner_protocol.qnt | runner_conf | run `admission_timeout` | evaluator | run | holds | holds | PASS | 1 | 2.0 | 0.0 | 2.0 |  |
| runner-run-preflight-aborts-before-start | runner_protocol.qnt | runner_conf | run `preflight_aborts_before_start` | evaluator | run | holds | holds | PASS | 1 | 2.0 | 0.0 | 2.0 |  |
| runner-run-missing-rsync-aborts-before-start | runner_protocol.qnt | runner_conf | run `missing_rsync_aborts_before_start` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |

## Inputs (sha256)

- `checks.toml` `5b84743078096eefa1d0b3308868443df4ace68b0fe9a1996fc9428ccba05285`
- `hazard/runner_hazards.qnt` `3b2867d35f94727feaba22c20b4b9fc5e6d4268096f082693cb546e539324f56`
- `runner_protocol.qnt` `376562390b20d9e28dbed71b086bf124342be2ef80de1fca27c5a7d5374a7895`
