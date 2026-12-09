# Quint evidence — `metal-run-isolation`

Written by `cargo xtask quint check --subsystem metal-run-isolation --record`; do not edit. `cargo xtask quint verify-evidence --subsystem metal-run-isolation` checks it against the specs.

| | |
|---|---|
| Result | 21 of 21 check(s) matched `expect` |
| Run | `3739657-1796818615.311`, 2026-12-09T12:16:55.310999296Z → 2026-12-09T12:18:28.62362624Z |
| Jobs | 16 |
| Git | `2c8031abcaffef4d6ebc8afdc943a9bf5d70e3e9` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-44-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| runner-safety | runner_protocol.qnt | runner_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 39.0 | 0.0 | 39.0 |  |
| runner-owners-reach-command-or-end | runner_protocol.qnt | runner_ok | temporal `OwnersReachCommandOrEnd` | tlc | exhaustive | holds | holds | PASS | 1 | 75.0 | 0.0 | 75.0 |  |
| runner-owners-progress | runner_protocol.qnt | runner_ok | temporal `OwnersEventuallyEnd` | tlc | exhaustive | holds | holds | PASS | 1 | 76.7 | 0.0 | 76.7 |  |
| runner-maintenance-wait-ends | runner_protocol.qnt | runner_ok | temporal `MaintenanceWaitEnds` | tlc | exhaustive | holds | holds | PASS | 1 | 58.3 | 0.0 | 58.3 |  |
| runner-maintenance-progress | runner_protocol.qnt | runner_ok | temporal `MaintenanceEventuallyResolves` | tlc | exhaustive | holds | holds | PASS | 1 | 53.9 | 0.0 | 53.9 |  |
| runner-hazard-no-maintenance-deadline | hazard/runner_hazards.qnt | runner_bugNoMaintDeadline | temporal `MaintenanceWaitEnds` | tlc | exhaustive | violation | violation | PASS | 1 | 11.6 | 0.0 | 11.6 | [traces/runner-hazard-no-maintenance-deadline.txt](traces/runner-hazard-no-maintenance-deadline.txt) [traces/runner-hazard-no-maintenance-deadline.tlc.txt](traces/runner-hazard-no-maintenance-deadline.tlc.txt) |
| runner-hazard-exclusive-ordinary | hazard/runner_hazards.qnt | runner_bugOrdinaryExclusive | invariant `OrdinaryDoesNotBlockOrdinary` | tlc | exhaustive | violation | violation | PASS | 1 | 8.1 | 0.0 | 8.1 | [traces/runner-hazard-exclusive-ordinary.txt](traces/runner-hazard-exclusive-ordinary.txt) [traces/runner-hazard-exclusive-ordinary.tlc.txt](traces/runner-hazard-exclusive-ordinary.tlc.txt) |
| runner-hazard-collect-at-terminal | hazard/runner_hazards.qnt | runner_bugCollectAtTerminal | invariant `NoPrematureCommandCompletion` | tlc | exhaustive | violation | violation | PASS | 1 | 8.6 | 0.0 | 8.6 | [traces/runner-hazard-collect-at-terminal.txt](traces/runner-hazard-collect-at-terminal.txt) [traces/runner-hazard-collect-at-terminal.tlc.txt](traces/runner-hazard-collect-at-terminal.tlc.txt) |
| runner-run-independent-worktrees | runner_protocol.qnt | runner_conf | run `independent_worktrees` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| runner-run-same-checkout-excludes-sync | runner_protocol.qnt | runner_conf | run `same_checkout_excludes_sync` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| runner-run-controller-eof-before-start | runner_protocol.qnt | runner_conf | run `controller_eof_before_start` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| runner-run-controller-loss-after-start | runner_protocol.qnt | runner_conf | run `controller_loss_after_start` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| runner-run-supervisor-loss-is-not-a-result | runner_protocol.qnt | runner_conf | run `supervisor_loss_is_not_a_result` | evaluator | run | holds | holds | PASS | 1 | 2.5 | 0.0 | 2.5 |  |
| runner-run-cleanup-failure-keeps-command | runner_protocol.qnt | runner_conf | run `cleanup_failure_keeps_command` | evaluator | run | holds | holds | PASS | 1 | 2.5 | 0.0 | 2.5 |  |
| runner-run-missing-completion-refuses | runner_protocol.qnt | runner_conf | run `missing_completion_refuses` | evaluator | run | holds | holds | PASS | 1 | 2.5 | 0.0 | 2.5 |  |
| runner-run-maintenance-waits-for-stop | runner_protocol.qnt | runner_conf | run `maintenance_waits_for_stop` | evaluator | run | holds | holds | PASS | 1 | 2.5 | 0.0 | 2.5 |  |
| runner-run-no-sync-mismatch-refuses | runner_protocol.qnt | runner_conf | run `no_sync_mismatch_refuses` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| runner-run-repeat-collection-agrees | runner_protocol.qnt | runner_conf | run `repeat_collection_agrees` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| runner-run-admission-timeout | runner_protocol.qnt | runner_conf | run `admission_timeout` | evaluator | run | holds | holds | PASS | 1 | 2.5 | 0.0 | 2.5 |  |
| runner-run-preflight-aborts-before-start | runner_protocol.qnt | runner_conf | run `preflight_aborts_before_start` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| runner-run-missing-rsync-aborts-before-start | runner_protocol.qnt | runner_conf | run `missing_rsync_aborts_before_start` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |

## Inputs (sha256)

- `checks.toml` `3d7e9f50cd6243cd77cfed3fc3acc1e42373d3b7b1a0097b24be599d3ad59dca`
- `hazard/runner_hazards.qnt` `3b2867d35f94727feaba22c20b4b9fc5e6d4268096f082693cb546e539324f56`
- `runner_protocol.qnt` `5a0cbec29c6c1ec48bcc8d23cc36fd661184e486ccffbc98f593bc86c252c665`
