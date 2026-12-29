# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 22 of 22 check(s) matched `expect` |
| Run | `423954-1798576417.437`, 2026-12-29T20:33:37.437008128Z → 2026-12-29T20:45:12.596300288Z |
| Jobs | 64 |
| Git | `b8b17109abde46840b90a0c51f768468bac065db` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 694.7 | 0.0 | 694.7 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 15.6 | 0.0 | 15.6 |  |
| th-live-pending-ended | termination_history.qnt | th_live | temporal `L_PENDING_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 14.8 | 0.0 | 14.8 |  |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 16.8 | 0.0 | 16.8 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 16.3 | 0.0 | 16.3 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 16.6 | 0.0 | 16.6 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-complete-before-retire | hazard/termination_history_hazards.qnt | th_bugCompleteBeforeRetire | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 16.3 | 0.0 | 16.3 | [traces/th-hazard-complete-before-retire.txt](traces/th-hazard-complete-before-retire.txt) [traces/th-hazard-complete-before-retire.tlc.txt](traces/th-hazard-complete-before-retire.tlc.txt) |
| th-hazard-mint-over-pending | hazard/termination_history_hazards.qnt | th_bugMintOverPending | invariant `LowerAllocationsEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 16.3 | 0.0 | 16.3 | [traces/th-hazard-mint-over-pending.txt](traces/th-hazard-mint-over-pending.txt) [traces/th-hazard-mint-over-pending.tlc.txt](traces/th-hazard-mint-over-pending.tlc.txt) |
| th-hazard-late-write-creates | hazard/termination_history_hazards.qnt | th_bugLateWriteCreates | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 16.6 | 0.0 | 16.6 | [traces/th-hazard-late-write-creates.txt](traces/th-hazard-late-write-creates.txt) [traces/th-hazard-late-write-creates.tlc.txt](traces/th-hazard-late-write-creates.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| th-run-operator-restart-recorded | termination_history.qnt | th_conf_main | run `OperatorRestartRecorded` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| th-run-platform-reclamation-recorded | termination_history.qnt | th_conf_main | run `PlatformReclamationRecorded` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| th-run-probe-kill-recorded | termination_history.qnt | th_conf_main | run `ProbeKillRecorded` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| th-run-count-survives-row-retirement-while-deleting | termination_history.qnt | th_conf_main | run `CountSurvivesRowRetirementWhileDeleting` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| th-run-late-write-after-retirement-is-no-op | termination_history.qnt | th_conf_main | run `LateWriteAfterRetirementIsNoOp` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| th-run-dispatch-err-after-pending-ended-before-successor | termination_history.qnt | th_conf_main | run `DispatchErrAfterPendingEndedBeforeSuccessor` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |

## Inputs (sha256)

- `checks.toml` `0c32e55d79ac98cc1ff866c095ee8eb12ef32b402237ab5fb968aba134b76709`
- `hazard/termination_history_hazards.qnt` `49055857203ab232122b4ef9009b5a51df14a3f4526c02dd77de4813c2bd518d`
- `termination_history.qnt` `c2974bbd8ff84aa410e620173675c9f52df65a249e4ca1975e062c9efa48b5e4`
