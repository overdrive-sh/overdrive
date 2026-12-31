# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 38 of 38 check(s) matched `expect` |
| Run | `111188-1798686778.650`, 2026-12-31T03:12:58.64982016Z → 2026-12-31T03:14:18.89010944Z |
| Jobs | 64 |
| Git | `c0180c8010feccdd5e654943cb8708d3674e2829` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 64.5 | 0.0 | 64.5 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 56.9 | 0.0 | 56.9 |  |
| th-live-pending-ended | termination_history.qnt | th_live | temporal `L_PENDING_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 38.5 | 0.0 | 38.5 |  |
| th-live-lost-ended | termination_history.qnt | th_live | temporal `L_LOST_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 54.1 | 0.0 | 54.1 |  |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 41.2 | 0.0 | 41.2 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 41.5 | 0.0 | 41.5 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 45.0 | 0.0 | 45.0 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-delete-before-transaction | hazard/termination_history_hazards.qnt | th_bugDeleteBeforeTransaction | invariant `ExactCount` | tlc | exhaustive | violation | violation | PASS | 1 | 42.6 | 0.0 | 42.6 | [traces/th-hazard-delete-before-transaction.txt](traces/th-hazard-delete-before-transaction.txt) [traces/th-hazard-delete-before-transaction.tlc.txt](traces/th-hazard-delete-before-transaction.tlc.txt) |
| th-hazard-refusal-counted-as-termination | hazard/termination_history_hazards.qnt | th_bugRefusalCountedAsTermination | invariant `RefusalsOutsideTerminations` | tlc | exhaustive | violation | violation | PASS | 1 | 41.8 | 0.0 | 41.8 | [traces/th-hazard-refusal-counted-as-termination.txt](traces/th-hazard-refusal-counted-as-termination.txt) [traces/th-hazard-refusal-counted-as-termination.tlc.txt](traces/th-hazard-refusal-counted-as-termination.tlc.txt) |
| th-hazard-mint-over-pending | hazard/termination_history_hazards.qnt | th_bugMintOverPending | invariant `LowerAllocationsEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 42.8 | 0.0 | 42.8 | [traces/th-hazard-mint-over-pending.txt](traces/th-hazard-mint-over-pending.txt) [traces/th-hazard-mint-over-pending.tlc.txt](traces/th-hazard-mint-over-pending.tlc.txt) |
| th-hazard-visible-from-physical | hazard/termination_history_hazards.qnt | th_bugVisibleFromPhysical | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 43.4 | 0.0 | 43.4 | [traces/th-hazard-visible-from-physical.txt](traces/th-hazard-visible-from-physical.txt) [traces/th-hazard-visible-from-physical.tlc.txt](traces/th-hazard-visible-from-physical.tlc.txt) |
| th-hazard-no-lost-execution-end | hazard/termination_history_hazards.qnt | th_bugNoLostExecutionEnd | temporal `L_LOST_ENDED` | tlc | exhaustive | violation | violation | PASS | 1 | 47.3 | 0.0 | 47.3 | [traces/th-hazard-no-lost-execution-end.txt](traces/th-hazard-no-lost-execution-end.txt) [traces/th-hazard-no-lost-execution-end.tlc.txt](traces/th-hazard-no-lost-execution-end.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 10.2 | 0.0 | 10.2 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 10.2 | 0.0 | 10.2 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 9.9 | 0.0 | 9.9 |  |
| th-run-non-exit-sources-recorded | termination_history.qnt | th_conf_main | run `NonExitSourcesRecorded` | evaluator | run | holds | holds | PASS | 1 | 10.4 | 0.0 | 10.4 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 11.5 | 0.0 | 11.5 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 9.9 | 0.0 | 9.9 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 10.2 | 0.0 | 10.2 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 10.5 | 0.0 | 10.5 |  |
| th-run-dispatch-err-after-pending-ended-before-successor | termination_history.qnt | th_conf_main | run `DispatchErrAfterPendingEndedBeforeSuccessor` | evaluator | run | holds | holds | PASS | 1 | 9.9 | 0.0 | 9.9 |  |
| th-run-stuck-pending-ended-while-stopped-and-deleting | termination_history.qnt | th_conf_main | run `StuckPendingEndedWhileStoppedAndDeleting` | evaluator | run | holds | holds | PASS | 1 | 11.2 | 0.0 | 11.2 |  |
| th-run-refusal-recorded-not-counted | termination_history.qnt | th_conf_main | run `RefusalRecordedNotCounted` | evaluator | run | holds | holds | PASS | 1 | 9.9 | 0.0 | 9.9 |  |
| th-run-crash-between-completion-transaction-and-reclaim | termination_history.qnt | th_conf_main | run `CrashBetweenCompletionTransactionAndReclaim` | evaluator | run | holds | holds | PASS | 1 | 10.5 | 0.0 | 10.5 |  |
| th-run-persistent-cleanup-failure-paced | termination_history.qnt | th_conf_main | run `PersistentCleanupFailurePaced` | evaluator | run | holds | holds | PASS | 1 | 10.5 | 0.0 | 10.5 |  |
| th-run-exit-vs-end-launch-one-record | termination_history.qnt | th_conf_main | run `ExitVsEndLaunchOneRecord` | evaluator | run | holds | holds | PASS | 1 | 9.9 | 0.0 | 9.9 |  |
| th-run-lost-execution-ended-once | termination_history.qnt | th_conf_main | run `LostExecutionEndedOnce` | evaluator | run | holds | holds | PASS | 1 | 9.7 | 0.0 | 9.7 |  |
| th-run-stopped-allocation-ends-with-stoppers-cause-after-restart | termination_history.qnt | th_conf_main | run `StoppedAllocationEndsWithStoppersCauseAfterRestart` | evaluator | run | holds | holds | PASS | 1 | 10.2 | 0.0 | 10.2 |  |
| th-run-intent-write-fails-before-arm-destroys | termination_history.qnt | th_conf_main | run `IntentWriteFailsBeforeArmDestroys` | evaluator | run | holds | holds | PASS | 1 | 10.2 | 0.0 | 10.2 |  |
| th-live-stop-completes | termination_history.qnt | th_live | temporal `L_STOP_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 51.5 | 0.0 | 51.5 |  |
| th-hazard-observer-skips-stop-exit | hazard/termination_history_hazards.qnt | th_bugObserverSkipsStopExit | invariant `ExitRecordedAsObserved` | tlc | exhaustive | violation | violation | PASS | 1 | 41.5 | 0.0 | 41.5 | [traces/th-hazard-observer-skips-stop-exit.txt](traces/th-hazard-observer-skips-stop-exit.txt) [traces/th-hazard-observer-skips-stop-exit.tlc.txt](traces/th-hazard-observer-skips-stop-exit.tlc.txt) |
| th-hazard-destroy-before-intent | hazard/termination_history_hazards.qnt | th_bugDestroyBeforeIntent | invariant `IntentBeforeDestruction` | tlc | exhaustive | violation | violation | PASS | 1 | 45.0 | 0.0 | 45.0 | [traces/th-hazard-destroy-before-intent.txt](traces/th-hazard-destroy-before-intent.txt) [traces/th-hazard-destroy-before-intent.tlc.txt](traces/th-hazard-destroy-before-intent.tlc.txt) |
| th-hazard-exit-under-intent-is-the-stop | hazard/termination_history_hazards.qnt | th_bugExitUnderIntentIsTheStop | invariant `CrashStaysVisible` | tlc | exhaustive | violation | violation | PASS | 1 | 45.0 | 0.0 | 45.0 | [traces/th-hazard-exit-under-intent-is-the-stop.txt](traces/th-hazard-exit-under-intent-is-the-stop.txt) [traces/th-hazard-exit-under-intent-is-the-stop.tlc.txt](traces/th-hazard-exit-under-intent-is-the-stop.tlc.txt) |
| th-hazard-no-owed-completion | hazard/termination_history_hazards.qnt | th_bugNoOwedCompletion | temporal `L_STOP_COMPLETES` | tlc | exhaustive | violation | violation | PASS | 1 | 46.0 | 0.0 | 46.0 | [traces/th-hazard-no-owed-completion.txt](traces/th-hazard-no-owed-completion.txt) [traces/th-hazard-no-owed-completion.tlc.txt](traces/th-hazard-no-owed-completion.tlc.txt) |
| th-run-crash-during-stop-stays-visible | termination_history.qnt | th_conf_main | run `CrashDuringStopStaysVisible` | evaluator | run | holds | holds | PASS | 1 | 10.7 | 0.0 | 10.7 |  |
| th-run-observer-write-exhausted-ends-lost | termination_history.qnt | th_conf_main | run `ObserverWriteExhaustedEndsLost` | evaluator | run | holds | holds | PASS | 1 | 11.3 | 0.0 | 11.3 |  |
| th-run-standing-intent-completes-under-run-intent | termination_history.qnt | th_conf_main | run `StandingIntentCompletesUnderRunIntent` | evaluator | run | holds | holds | PASS | 1 | 10.2 | 0.0 | 10.2 |  |
| th-run-platform-reclaim-records-intent-first | termination_history.qnt | th_conf_main | run `PlatformReclaimRecordsIntentFirst` | evaluator | run | holds | holds | PASS | 1 | 9.4 | 0.0 | 9.4 |  |

## Inputs (sha256)

- `checks.toml` `cf4208f2b829701e0b594418d78999b196cfaced69b929ce16f04968b00f9faa`
- `hazard/termination_history_hazards.qnt` `a79947bc045010b8750e9fc77b467ccf3a1b0eb84f707534c75a03a1708c4283`
- `termination_history.qnt` `d1b6723f2050af074be30917ad499833ee9e53350f7521faa38030c1d6d4888e`
