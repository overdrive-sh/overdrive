# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 43 of 43 check(s) matched `expect` |
| Run | `134986-1798691399.771`, 2026-12-31T04:29:59.770728704Z → 2026-12-31T04:31:54.405485568Z |
| Jobs | 64 |
| Git | `75401bac982c07dbd8eb1a2d319bae144d4c9379` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 114.1 | 0.0 | 114.1 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 85.8 | 0.0 | 85.8 |  |
| th-live-pending-ended | termination_history.qnt | th_live | temporal `L_PENDING_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 53.5 | 0.0 | 53.5 |  |
| th-live-lost-ended | termination_history.qnt | th_live | temporal `L_LOST_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 88.9 | 0.0 | 88.9 |  |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 51.0 | 0.0 | 51.0 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 48.7 | 0.0 | 48.7 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 48.7 | 0.0 | 48.7 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-delete-before-transaction | hazard/termination_history_hazards.qnt | th_bugDeleteBeforeTransaction | invariant `ExactCount` | tlc | exhaustive | violation | violation | PASS | 1 | 45.2 | 0.0 | 45.2 | [traces/th-hazard-delete-before-transaction.txt](traces/th-hazard-delete-before-transaction.txt) [traces/th-hazard-delete-before-transaction.tlc.txt](traces/th-hazard-delete-before-transaction.tlc.txt) |
| th-hazard-refusal-counted-as-termination | hazard/termination_history_hazards.qnt | th_bugRefusalCountedAsTermination | invariant `RefusalsOutsideTerminations` | tlc | exhaustive | violation | violation | PASS | 1 | 48.9 | 0.0 | 48.9 | [traces/th-hazard-refusal-counted-as-termination.txt](traces/th-hazard-refusal-counted-as-termination.txt) [traces/th-hazard-refusal-counted-as-termination.tlc.txt](traces/th-hazard-refusal-counted-as-termination.tlc.txt) |
| th-hazard-mint-over-pending | hazard/termination_history_hazards.qnt | th_bugMintOverPending | invariant `LowerAllocationsEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 50.2 | 0.0 | 50.2 | [traces/th-hazard-mint-over-pending.txt](traces/th-hazard-mint-over-pending.txt) [traces/th-hazard-mint-over-pending.tlc.txt](traces/th-hazard-mint-over-pending.tlc.txt) |
| th-hazard-visible-from-physical | hazard/termination_history_hazards.qnt | th_bugVisibleFromPhysical | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 49.0 | 0.0 | 49.0 | [traces/th-hazard-visible-from-physical.txt](traces/th-hazard-visible-from-physical.txt) [traces/th-hazard-visible-from-physical.tlc.txt](traces/th-hazard-visible-from-physical.tlc.txt) |
| th-hazard-no-lost-execution-end | hazard/termination_history_hazards.qnt | th_bugSurfaceDecidesTheEnd | temporal `L_LOST_ENDED` | tlc | exhaustive | violation | violation | PASS | 1 | 54.1 | 0.0 | 54.1 | [traces/th-hazard-no-lost-execution-end.txt](traces/th-hazard-no-lost-execution-end.txt) [traces/th-hazard-no-lost-execution-end.tlc.txt](traces/th-hazard-no-lost-execution-end.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 8.0 | 0.0 | 8.0 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 9.5 | 0.0 | 9.5 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 9.0 | 0.0 | 9.0 |  |
| th-run-non-exit-sources-recorded | termination_history.qnt | th_conf_main | run `NonExitSourcesRecorded` | evaluator | run | holds | holds | PASS | 1 | 8.1 | 0.0 | 8.1 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 8.6 | 0.0 | 8.6 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 8.0 | 0.0 | 8.0 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 8.6 | 0.0 | 8.6 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 8.8 | 0.0 | 8.8 |  |
| th-run-dispatch-err-after-pending-ended-before-successor | termination_history.qnt | th_conf_main | run `DispatchErrAfterPendingEndedBeforeSuccessor` | evaluator | run | holds | holds | PASS | 1 | 8.3 | 0.0 | 8.3 |  |
| th-run-stuck-pending-ended-while-stopped-and-deleting | termination_history.qnt | th_conf_main | run `StuckPendingEndedWhileStoppedAndDeleting` | evaluator | run | holds | holds | PASS | 1 | 8.3 | 0.0 | 8.3 |  |
| th-run-refusal-recorded-not-counted | termination_history.qnt | th_conf_main | run `RefusalRecordedNotCounted` | evaluator | run | holds | holds | PASS | 1 | 8.3 | 0.0 | 8.3 |  |
| th-run-crash-between-completion-transaction-and-reclaim | termination_history.qnt | th_conf_main | run `CrashBetweenCompletionTransactionAndReclaim` | evaluator | run | holds | holds | PASS | 1 | 8.1 | 0.0 | 8.1 |  |
| th-run-persistent-cleanup-failure-paced | termination_history.qnt | th_conf_main | run `PersistentCleanupFailurePaced` | evaluator | run | holds | holds | PASS | 1 | 9.6 | 0.0 | 9.6 |  |
| th-run-exit-vs-end-launch-one-record | termination_history.qnt | th_conf_main | run `ExitVsEndLaunchOneRecord` | evaluator | run | holds | holds | PASS | 1 | 8.3 | 0.0 | 8.3 |  |
| th-run-lost-execution-ended-once | termination_history.qnt | th_conf_main | run `LostExecutionEndedOnce` | evaluator | run | holds | holds | PASS | 1 | 7.8 | 0.0 | 7.8 |  |
| th-run-stopped-allocation-ends-with-stoppers-cause-after-restart | termination_history.qnt | th_conf_main | run `StoppedAllocationEndsWithStoppersCauseAfterRestart` | evaluator | run | holds | holds | PASS | 1 | 8.6 | 0.0 | 8.6 |  |
| th-run-intent-write-fails-before-arm-destroys | termination_history.qnt | th_conf_main | run `IntentWriteFailsBeforeArmDestroys` | evaluator | run | holds | holds | PASS | 1 | 8.3 | 0.0 | 8.3 |  |
| th-live-stop-completes | termination_history.qnt | th_live | temporal `L_STOP_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 87.2 | 0.0 | 87.2 |  |
| th-hazard-observer-skips-stop-exit | hazard/termination_history_hazards.qnt | th_bugObserverSkipsStopExit | invariant `ExitRecordedAsObserved` | tlc | exhaustive | violation | violation | PASS | 1 | 51.8 | 0.0 | 51.8 | [traces/th-hazard-observer-skips-stop-exit.txt](traces/th-hazard-observer-skips-stop-exit.txt) [traces/th-hazard-observer-skips-stop-exit.tlc.txt](traces/th-hazard-observer-skips-stop-exit.tlc.txt) |
| th-hazard-destroy-before-intent | hazard/termination_history_hazards.qnt | th_bugDestroyBeforeIntent | invariant `IntentBeforeDestruction` | tlc | exhaustive | violation | violation | PASS | 1 | 49.0 | 0.0 | 49.0 | [traces/th-hazard-destroy-before-intent.txt](traces/th-hazard-destroy-before-intent.txt) [traces/th-hazard-destroy-before-intent.tlc.txt](traces/th-hazard-destroy-before-intent.tlc.txt) |
| th-hazard-exit-under-intent-is-the-stop | hazard/termination_history_hazards.qnt | th_bugExitUnderIntentIsTheStop | invariant `CrashStaysVisible` | tlc | exhaustive | violation | violation | PASS | 1 | 49.7 | 0.0 | 49.7 | [traces/th-hazard-exit-under-intent-is-the-stop.txt](traces/th-hazard-exit-under-intent-is-the-stop.txt) [traces/th-hazard-exit-under-intent-is-the-stop.tlc.txt](traces/th-hazard-exit-under-intent-is-the-stop.tlc.txt) |
| th-hazard-no-owed-completion | hazard/termination_history_hazards.qnt | th_bugNoOwedCompletion | temporal `L_STOP_COMPLETES` | tlc | exhaustive | violation | violation | PASS | 1 | 51.3 | 0.0 | 51.3 | [traces/th-hazard-no-owed-completion.txt](traces/th-hazard-no-owed-completion.txt) [traces/th-hazard-no-owed-completion.tlc.txt](traces/th-hazard-no-owed-completion.tlc.txt) |
| th-run-crash-during-stop-stays-visible | termination_history.qnt | th_conf_main | run `CrashDuringStopStaysVisible` | evaluator | run | holds | holds | PASS | 1 | 9.3 | 0.0 | 9.3 |  |
| th-run-observer-write-exhausted-ends-lost | termination_history.qnt | th_conf_main | run `ObserverWriteExhaustedEndsLost` | evaluator | run | holds | holds | PASS | 1 | 9.6 | 0.0 | 9.6 |  |
| th-run-standing-intent-completes-under-run-intent | termination_history.qnt | th_conf_main | run `StandingIntentCompletesUnderRunIntent` | evaluator | run | holds | holds | PASS | 1 | 10.0 | 0.0 | 10.0 |  |
| th-run-platform-reclaim-records-intent-first | termination_history.qnt | th_conf_main | run `PlatformReclaimRecordsIntentFirst` | evaluator | run | holds | holds | PASS | 1 | 9.3 | 0.0 | 9.3 |  |
| th-run-launch-ended-after-crash-carries-intent | termination_history.qnt | th_conf_main | run `LaunchEndedAfterCrashCarriesIntent` | evaluator | run | holds | holds | PASS | 1 | 10.1 | 0.0 | 10.1 |  |
| th-run-natural-exit-exhausted-leftover-surface-ends-lost | termination_history.qnt | th_conf_main | run `NaturalExitExhaustedLeftoverSurfaceEndsLost` | evaluator | run | holds | holds | PASS | 1 | 8.3 | 0.0 | 8.3 |  |
| th-run-stop-then-crash-leftover-surface-ends-lost-with-intent | termination_history.qnt | th_conf_main | run `StopThenCrashLeftoverSurfaceEndsLostWithIntent` | evaluator | run | holds | holds | PASS | 1 | 8.3 | 0.0 | 8.3 |  |
| th-run-retried-stop-over-gone-execution-ends-once-lost | termination_history.qnt | th_conf_main | run `RetriedStopOverGoneExecutionEndsOnceLost` | evaluator | run | holds | holds | PASS | 1 | 8.3 | 0.0 | 8.3 |  |
| th-run-platform-kill-busy-then-empty-ends-platform | termination_history.qnt | th_conf_main | run `PlatformKillBusyThenEmptyEndsPlatform` | evaluator | run | holds | holds | PASS | 1 | 8.6 | 0.0 | 8.6 |  |

## Inputs (sha256)

- `checks.toml` `e4e78db90029632518e9ee07934525ba89204bc08b75d0f85e3cc4d0abaff2e6`
- `hazard/termination_history_hazards.qnt` `98792665bd0ac28934e61365e4d8d5c601dcf11a73119c60d2deedf1e235a6a5`
- `termination_history.qnt` `5cbe6c142a8899061647b91c812527a33c0f0e66437480279afcbb206906590a`
