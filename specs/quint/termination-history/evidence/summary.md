# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 51 of 51 check(s) matched `expect` |
| Run | `282261-1798730600.964`, 2026-12-31T15:23:20.963760128Z → 2026-12-31T15:25:52.881222144Z |
| Jobs | 64 |
| Carried over | 50 check(s) were not re-run by this run: their inputs are unchanged since the run named in their `run_id` in summary.json |
| Git | `33f3374050e539f0881e8f0c5617fe47db06c4f8` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 213.1 | 0.0 | 213.1 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 174.6 | 0.0 | 174.6 |  |
| th-live-pending-ended | termination_history.qnt | th_live | temporal `L_PENDING_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 101.8 | 0.0 | 101.8 |  |
| th-live-lost-ended | termination_history.qnt | th_live | temporal `L_LOST_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 151.4 | 0.0 | 151.4 |  |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 68.0 | 0.0 | 68.0 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 59.9 | 0.0 | 59.9 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 62.3 | 0.0 | 62.3 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-delete-before-transaction | hazard/termination_history_hazards.qnt | th_bugDeleteBeforeTransaction | invariant `ExactCount` | tlc | exhaustive | violation | violation | PASS | 1 | 68.8 | 0.0 | 68.8 | [traces/th-hazard-delete-before-transaction.txt](traces/th-hazard-delete-before-transaction.txt) [traces/th-hazard-delete-before-transaction.tlc.txt](traces/th-hazard-delete-before-transaction.tlc.txt) |
| th-hazard-refusal-counted-as-termination | hazard/termination_history_hazards.qnt | th_bugRefusalCountedAsTermination | invariant `RefusalsOutsideTerminations` | tlc | exhaustive | violation | violation | PASS | 1 | 62.6 | 0.0 | 62.6 | [traces/th-hazard-refusal-counted-as-termination.txt](traces/th-hazard-refusal-counted-as-termination.txt) [traces/th-hazard-refusal-counted-as-termination.tlc.txt](traces/th-hazard-refusal-counted-as-termination.tlc.txt) |
| th-hazard-mint-over-pending | hazard/termination_history_hazards.qnt | th_bugMintOverPending | invariant `LowerAllocationsEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 58.8 | 0.0 | 58.8 | [traces/th-hazard-mint-over-pending.txt](traces/th-hazard-mint-over-pending.txt) [traces/th-hazard-mint-over-pending.tlc.txt](traces/th-hazard-mint-over-pending.tlc.txt) |
| th-hazard-visible-from-physical | hazard/termination_history_hazards.qnt | th_bugVisibleFromPhysical | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 60.2 | 0.0 | 60.2 | [traces/th-hazard-visible-from-physical.txt](traces/th-hazard-visible-from-physical.txt) [traces/th-hazard-visible-from-physical.tlc.txt](traces/th-hazard-visible-from-physical.tlc.txt) |
| th-hazard-no-lost-execution-end | hazard/termination_history_hazards.qnt | th_bugSurfaceDecidesTheEnd | temporal `L_LOST_ENDED` | tlc | exhaustive | violation | violation | PASS | 1 | 60.7 | 0.0 | 60.7 | [traces/th-hazard-no-lost-execution-end.txt](traces/th-hazard-no-lost-execution-end.txt) [traces/th-hazard-no-lost-execution-end.tlc.txt](traces/th-hazard-no-lost-execution-end.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 17.3 | 0.0 | 17.3 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 16.2 | 0.0 | 16.2 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 16.2 | 0.0 | 16.2 |  |
| th-run-non-exit-sources-recorded | termination_history.qnt | th_conf_main | run `NonExitSourcesRecorded` | evaluator | run | holds | holds | PASS | 1 | 16.3 | 0.0 | 16.3 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 17.6 | 0.0 | 17.6 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 17.5 | 0.0 | 17.5 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 17.3 | 0.0 | 17.3 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 16.8 | 0.0 | 16.8 |  |
| th-run-dispatch-err-after-pending-ended-before-successor | termination_history.qnt | th_conf_main | run `DispatchErrAfterPendingEndedBeforeSuccessor` | evaluator | run | holds | holds | PASS | 1 | 17.8 | 0.0 | 17.8 |  |
| th-run-stuck-pending-ended-while-stopped-and-deleting | termination_history.qnt | th_conf_main | run `StuckPendingEndedWhileStoppedAndDeleting` | evaluator | run | holds | holds | PASS | 1 | 17.0 | 0.0 | 17.0 |  |
| th-run-refusal-recorded-not-counted | termination_history.qnt | th_conf_main | run `RefusalRecordedNotCounted` | evaluator | run | holds | holds | PASS | 1 | 16.5 | 0.0 | 16.5 |  |
| th-run-crash-between-completion-transaction-and-reclaim | termination_history.qnt | th_conf_main | run `CrashBetweenCompletionTransactionAndReclaim` | evaluator | run | holds | holds | PASS | 1 | 16.8 | 0.0 | 16.8 |  |
| th-run-persistent-cleanup-failure-paced | termination_history.qnt | th_conf_main | run `PersistentCleanupFailurePaced` | evaluator | run | holds | holds | PASS | 1 | 16.5 | 0.0 | 16.5 |  |
| th-run-exit-vs-end-launch-one-record | termination_history.qnt | th_conf_main | run `ExitVsEndLaunchOneRecord` | evaluator | run | holds | holds | PASS | 1 | 17.3 | 0.0 | 17.3 |  |
| th-run-lost-execution-ended-once | termination_history.qnt | th_conf_main | run `LostExecutionEndedOnce` | evaluator | run | holds | holds | PASS | 1 | 17.1 | 0.0 | 17.1 |  |
| th-run-stopped-allocation-ends-with-stoppers-cause-after-restart | termination_history.qnt | th_conf_main | run `StoppedAllocationEndsWithStoppersCauseAfterRestart` | evaluator | run | holds | holds | PASS | 1 | 17.3 | 0.0 | 17.3 |  |
| th-run-intent-write-fails-before-arm-destroys | termination_history.qnt | th_conf_main | run `IntentWriteFailsBeforeArmDestroys` | evaluator | run | holds | holds | PASS | 1 | 16.8 | 0.0 | 16.8 |  |
| th-live-stop-completes | termination_history.qnt | th_live | temporal `L_STOP_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 271.5 | 0.0 | 271.5 |  |
| th-hazard-observer-skips-stop-exit | hazard/termination_history_hazards.qnt | th_bugObserverSkipsStopExit | invariant `ExitRecordedAsObserved` | tlc | exhaustive | violation | violation | PASS | 1 | 57.2 | 0.0 | 57.2 | [traces/th-hazard-observer-skips-stop-exit.txt](traces/th-hazard-observer-skips-stop-exit.txt) [traces/th-hazard-observer-skips-stop-exit.tlc.txt](traces/th-hazard-observer-skips-stop-exit.tlc.txt) |
| th-hazard-destroy-before-intent | hazard/termination_history_hazards.qnt | th_bugDestroyBeforeIntent | invariant `IntentBeforeDestruction` | tlc | exhaustive | violation | violation | PASS | 1 | 68.5 | 0.0 | 68.5 | [traces/th-hazard-destroy-before-intent.txt](traces/th-hazard-destroy-before-intent.txt) [traces/th-hazard-destroy-before-intent.tlc.txt](traces/th-hazard-destroy-before-intent.tlc.txt) |
| th-hazard-exit-under-intent-is-the-stop | hazard/termination_history_hazards.qnt | th_bugExitUnderIntentIsTheStop | invariant `CrashStaysVisible` | tlc | exhaustive | violation | violation | PASS | 1 | 59.3 | 0.0 | 59.3 | [traces/th-hazard-exit-under-intent-is-the-stop.txt](traces/th-hazard-exit-under-intent-is-the-stop.txt) [traces/th-hazard-exit-under-intent-is-the-stop.tlc.txt](traces/th-hazard-exit-under-intent-is-the-stop.tlc.txt) |
| th-hazard-no-owed-completion | hazard/termination_history_hazards.qnt | th_bugNoOwedCompletion | temporal `L_STOP_COMPLETES` | tlc | exhaustive | violation | violation | PASS | 1 | 61.0 | 0.0 | 61.0 | [traces/th-hazard-no-owed-completion.txt](traces/th-hazard-no-owed-completion.txt) [traces/th-hazard-no-owed-completion.tlc.txt](traces/th-hazard-no-owed-completion.tlc.txt) |
| th-run-crash-during-stop-stays-visible | termination_history.qnt | th_conf_main | run `CrashDuringStopStaysVisible` | evaluator | run | holds | holds | PASS | 1 | 16.8 | 0.0 | 16.8 |  |
| th-run-platform-reclaim-records-intent-first | termination_history.qnt | th_conf_main | run `PlatformReclaimRecordsIntentFirst` | evaluator | run | holds | holds | PASS | 1 | 17.3 | 0.0 | 17.3 |  |
| th-run-launch-ended-after-crash-carries-intent | termination_history.qnt | th_conf_main | run `LaunchEndedAfterCrashCarriesIntent` | evaluator | run | holds | holds | PASS | 1 | 17.0 | 0.0 | 17.0 |  |
| th-run-natural-exit-observer-dies-leftover-surface-ends-lost | termination_history.qnt | th_conf_main | run `NaturalExitObserverDiesLeftoverSurfaceEndsLost` | evaluator | run | holds | holds | PASS | 1 | 17.6 | 0.0 | 17.6 |  |
| th-run-stop-then-crash-leftover-surface-ends-lost-with-intent | termination_history.qnt | th_conf_main | run `StopThenCrashLeftoverSurfaceEndsLostWithIntent` | evaluator | run | holds | holds | PASS | 1 | 16.8 | 0.0 | 16.8 |  |
| th-run-retried-stop-over-gone-execution-ends-once-lost | termination_history.qnt | th_conf_main | run `RetriedStopOverGoneExecutionEndsOnceLost` | evaluator | run | holds | holds | PASS | 1 | 16.8 | 0.0 | 16.8 |  |
| th-run-platform-kill-busy-then-empty-ends-platform | termination_history.qnt | th_conf_main | run `PlatformKillBusyThenEmptyEndsPlatform` | evaluator | run | holds | holds | PASS | 1 | 16.8 | 0.0 | 16.8 |  |
| th-run-launch-site-record-fails-nothing-destroyed-ended-by-end-launch | termination_history.qnt | th_conf_main | run `LaunchSiteRecordFailsNothingDestroyedEndedByEndLaunch` | evaluator | run | holds | holds | PASS | 1 | 17.8 | 0.0 | 17.8 |  |
| th-run-stop-intent-orphan-swept-at-boot | termination_history.qnt | th_conf_main | run `StopIntentOrphanSweptAtBoot` | evaluator | run | holds | holds | PASS | 1 | 17.3 | 0.0 | 17.3 |  |
| th-run-observer-write-fails-then-retried-keeps-facts | termination_history.qnt | th_conf_main | run `ObserverWriteFailsThenRetriedKeepsFacts` | evaluator | run | holds | holds | PASS | 1 | 17.6 | 0.0 | 17.6 |  |
| th-run-probe-kill-withdrawn-when-verdict-lapses | termination_history.qnt | th_conf_main | run `ProbeKillWithdrawnWhenVerdictLapses` | evaluator | run | holds | holds | PASS | 1 | 16.5 | 0.0 | 16.5 |  |
| th-run-committed-probe-kill-is-not-withdrawn | termination_history.qnt | th_conf_main | run `CommittedProbeKillIsNotWithdrawn` | evaluator | run | holds | holds | PASS | 1 | 16.2 | 0.0 | 16.2 |  |
| th-run-recorded-probe-intent-survives-crash-and-is-redecided | termination_history.qnt | th_conf_main | run `RecordedProbeIntentSurvivesCrashAndIsRedecided` | evaluator | run | holds | holds | PASS | 1 | 17.0 | 0.0 | 17.0 |  |
| th-hazard-withdraw-is-bare-clear | hazard/termination_history_hazards.qnt | th_bugWithdrawIsBareClear | invariant `CommittedIntentOutlivesDestruction` | tlc | exhaustive | violation | violation | PASS | 1 | 61.0 | 0.0 | 61.0 | [traces/th-hazard-withdraw-is-bare-clear.txt](traces/th-hazard-withdraw-is-bare-clear.txt) [traces/th-hazard-withdraw-is-bare-clear.tlc.txt](traces/th-hazard-withdraw-is-bare-clear.tlc.txt) |
| th-hazard-platform-intent-over-gone-execution | hazard/termination_history_hazards.qnt | th_bugSurfaceDecidesTheEnd | invariant `PlatformIntentNamesLiveExecution` | tlc | exhaustive | violation | violation | PASS | 1 | 58.6 | 0.0 | 58.6 | [traces/th-hazard-platform-intent-over-gone-execution.txt](traces/th-hazard-platform-intent-over-gone-execution.txt) [traces/th-hazard-platform-intent-over-gone-execution.tlc.txt](traces/th-hazard-platform-intent-over-gone-execution.tlc.txt) |
| th-run-operator-stop-supersedes-recorded-probe-intent | termination_history.qnt | th_conf_main | run `OperatorStopSupersedesRecordedProbeIntent` | evaluator | run | holds | holds | PASS | 1 | 16.5 | 0.0 | 16.5 |  |
| th-run-deleting-workload-completes-over-recorded-probe-intent | termination_history.qnt | th_conf_main | run `DeletingWorkloadCompletesOverRecordedProbeIntent` | evaluator | run | holds | holds | PASS | 1 | 17.5 | 0.0 | 17.5 |  |

## Inputs (sha256)

- `checks.toml` `806e276bc53730b507fe4e2ce639578cbcd294124d4d9fa5b1b48e58b23331dd`
- `hazard/termination_history_hazards.qnt` `bf4f4aca4ba417c03f7dc43f3d3d41b4dd4a7baab97abf6f0bd14e72ebe33e14`
- `termination_history.qnt` `fcd356b44dda6a48bdcf6a95bfedcb12f4bb80b86d8b250cf9f26f1c9ae2d923`
