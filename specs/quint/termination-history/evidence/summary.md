# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 31 of 31 check(s) matched `expect` |
| Run | `2694100-1798671480.449`, 2026-12-30T22:58:00.448895744Z → 2026-12-30T22:59:23.838960384Z |
| Jobs | 64 |
| Git | `37770a178c59717dbf0c0f3fdea06ae4462d2a99` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 82.9 | 0.0 | 82.9 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 27.0 | 0.0 | 27.0 |  |
| th-live-pending-ended | termination_history.qnt | th_live | temporal `L_PENDING_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 24.6 | 0.0 | 24.6 |  |
| th-live-lost-ended | termination_history.qnt | th_live | temporal `L_LOST_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 25.6 | 0.0 | 25.6 |  |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 31.1 | 0.0 | 31.1 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 32.1 | 0.0 | 32.1 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 31.8 | 0.0 | 31.8 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-delete-before-transaction | hazard/termination_history_hazards.qnt | th_bugDeleteBeforeTransaction | invariant `ExactCount` | tlc | exhaustive | violation | violation | PASS | 1 | 31.8 | 0.0 | 31.8 | [traces/th-hazard-delete-before-transaction.txt](traces/th-hazard-delete-before-transaction.txt) [traces/th-hazard-delete-before-transaction.tlc.txt](traces/th-hazard-delete-before-transaction.tlc.txt) |
| th-hazard-refusal-counted-as-termination | hazard/termination_history_hazards.qnt | th_bugRefusalCountedAsTermination | invariant `RefusalsOutsideTerminations` | tlc | exhaustive | violation | violation | PASS | 1 | 31.3 | 0.0 | 31.3 | [traces/th-hazard-refusal-counted-as-termination.txt](traces/th-hazard-refusal-counted-as-termination.txt) [traces/th-hazard-refusal-counted-as-termination.tlc.txt](traces/th-hazard-refusal-counted-as-termination.tlc.txt) |
| th-hazard-mint-over-pending | hazard/termination_history_hazards.qnt | th_bugMintOverPending | invariant `LowerAllocationsEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 32.1 | 0.0 | 32.1 | [traces/th-hazard-mint-over-pending.txt](traces/th-hazard-mint-over-pending.txt) [traces/th-hazard-mint-over-pending.tlc.txt](traces/th-hazard-mint-over-pending.tlc.txt) |
| th-hazard-visible-from-physical | hazard/termination_history_hazards.qnt | th_bugVisibleFromPhysical | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 32.6 | 0.0 | 32.6 | [traces/th-hazard-visible-from-physical.txt](traces/th-hazard-visible-from-physical.txt) [traces/th-hazard-visible-from-physical.tlc.txt](traces/th-hazard-visible-from-physical.tlc.txt) |
| th-hazard-no-lost-execution-end | hazard/termination_history_hazards.qnt | th_bugNoLostExecutionEnd | temporal `L_LOST_ENDED` | tlc | exhaustive | violation | violation | PASS | 1 | 33.9 | 0.0 | 33.9 | [traces/th-hazard-no-lost-execution-end.txt](traces/th-hazard-no-lost-execution-end.txt) [traces/th-hazard-no-lost-execution-end.tlc.txt](traces/th-hazard-no-lost-execution-end.tlc.txt) |
| th-hazard-reclaim-ignores-recorded-end | hazard/termination_history_hazards.qnt | th_bugReclaimIgnoresRecordedEnd | invariant `RecordedEndIsTheStoppers` | tlc | exhaustive | violation | violation | PASS | 1 | 31.8 | 0.0 | 31.8 | [traces/th-hazard-reclaim-ignores-recorded-end.txt](traces/th-hazard-reclaim-ignores-recorded-end.txt) [traces/th-hazard-reclaim-ignores-recorded-end.tlc.txt](traces/th-hazard-reclaim-ignores-recorded-end.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 6.7 | 0.0 | 6.7 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 7.3 | 0.0 | 7.3 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 7.0 | 0.0 | 7.0 |  |
| th-run-non-exit-sources-recorded | termination_history.qnt | th_conf_main | run `NonExitSourcesRecorded` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 6.7 | 0.0 | 6.7 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 7.3 | 0.0 | 7.3 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 7.3 | 0.0 | 7.3 |  |
| th-run-dispatch-err-after-pending-ended-before-successor | termination_history.qnt | th_conf_main | run `DispatchErrAfterPendingEndedBeforeSuccessor` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-stuck-pending-ended-while-stopped-and-deleting | termination_history.qnt | th_conf_main | run `StuckPendingEndedWhileStoppedAndDeleting` | evaluator | run | holds | holds | PASS | 1 | 7.0 | 0.0 | 7.0 |  |
| th-run-refusal-recorded-not-counted | termination_history.qnt | th_conf_main | run `RefusalRecordedNotCounted` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-crash-between-completion-transaction-and-reclaim | termination_history.qnt | th_conf_main | run `CrashBetweenCompletionTransactionAndReclaim` | evaluator | run | holds | holds | PASS | 1 | 7.0 | 0.0 | 7.0 |  |
| th-run-persistent-cleanup-failure-paced | termination_history.qnt | th_conf_main | run `PersistentCleanupFailurePaced` | evaluator | run | holds | holds | PASS | 1 | 6.7 | 0.0 | 6.7 |  |
| th-run-exit-vs-end-launch-one-record | termination_history.qnt | th_conf_main | run `ExitVsEndLaunchOneRecord` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-lost-execution-ended-once | termination_history.qnt | th_conf_main | run `LostExecutionEndedOnce` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-stopped-allocation-ends-with-stoppers-cause-after-restart | termination_history.qnt | th_conf_main | run `StoppedAllocationEndsWithStoppersCauseAfterRestart` | evaluator | run | holds | holds | PASS | 1 | 6.7 | 0.0 | 6.7 |  |
| th-run-reclaim-before-retry-keeps-cause | termination_history.qnt | th_conf_main | run `ReclaimBeforeRetryKeepsCause` | evaluator | run | holds | holds | PASS | 1 | 6.5 | 0.0 | 6.5 |  |
| th-run-record-write-fails-before-arm-stop | termination_history.qnt | th_conf_main | run `RecordWriteFailsBeforeArmStop` | evaluator | run | holds | holds | PASS | 1 | 7.5 | 0.0 | 7.5 |  |

## Inputs (sha256)

- `checks.toml` `18668b6452c1d21f4c434705b6e2ad5216b4c11f980eeacf1156f3d491403236`
- `hazard/termination_history_hazards.qnt` `0938c512b6b40009aee4ff39f8536dc93c8d8c9d3821e82999f8d1534d7faec8`
- `termination_history.qnt` `98924b598aca20de3dbee019d6d2537106fded52f61f6b40b16c838b43f27858`
