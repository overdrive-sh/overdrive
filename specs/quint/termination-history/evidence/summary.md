# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 54 of 54 check(s) matched `expect` |
| Run | `325402-1798734508.075`, 2026-12-31T16:28:28.075080448Z → 2026-12-31T16:34:15.195903232Z |
| Jobs | 64 |
| Carried over | 49 check(s) were not re-run by this run: their inputs are unchanged since the run named in their `run_id` in summary.json |
| Git | `e27833fa3a5c173cb37ff84d86548d53a3e89019` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 270.6 | 0.0 | 270.6 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 217.6 | 0.0 | 217.6 |  |
| th-live-pending-ended | termination_history.qnt | th_live | temporal `L_PENDING_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 115.6 | 0.0 | 115.6 |  |
| th-live-lost-ended | termination_history.qnt | th_live | temporal `L_LOST_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 235.5 | 0.0 | 235.5 |  |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 71.6 | 0.0 | 71.6 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 69.3 | 0.0 | 69.3 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 74.8 | 0.0 | 74.8 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-delete-before-transaction | hazard/termination_history_hazards.qnt | th_bugDeleteBeforeTransaction | invariant `ExactCount` | tlc | exhaustive | violation | violation | PASS | 1 | 69.5 | 0.0 | 69.5 | [traces/th-hazard-delete-before-transaction.txt](traces/th-hazard-delete-before-transaction.txt) [traces/th-hazard-delete-before-transaction.tlc.txt](traces/th-hazard-delete-before-transaction.tlc.txt) |
| th-hazard-refusal-counted-as-termination | hazard/termination_history_hazards.qnt | th_bugRefusalCountedAsTermination | invariant `RefusalsOutsideTerminations` | tlc | exhaustive | violation | violation | PASS | 1 | 74.3 | 0.0 | 74.3 | [traces/th-hazard-refusal-counted-as-termination.txt](traces/th-hazard-refusal-counted-as-termination.txt) [traces/th-hazard-refusal-counted-as-termination.tlc.txt](traces/th-hazard-refusal-counted-as-termination.tlc.txt) |
| th-hazard-mint-over-pending | hazard/termination_history_hazards.qnt | th_bugMintOverPending | invariant `LowerAllocationsEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 68.0 | 0.0 | 68.0 | [traces/th-hazard-mint-over-pending.txt](traces/th-hazard-mint-over-pending.txt) [traces/th-hazard-mint-over-pending.tlc.txt](traces/th-hazard-mint-over-pending.tlc.txt) |
| th-hazard-visible-from-physical | hazard/termination_history_hazards.qnt | th_bugVisibleFromPhysical | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 76.4 | 0.0 | 76.4 | [traces/th-hazard-visible-from-physical.txt](traces/th-hazard-visible-from-physical.txt) [traces/th-hazard-visible-from-physical.tlc.txt](traces/th-hazard-visible-from-physical.tlc.txt) |
| th-hazard-no-lost-execution-end | hazard/termination_history_hazards.qnt | th_bugSurfaceDecidesTheEnd | temporal `L_LOST_ENDED` | tlc | exhaustive | violation | violation | PASS | 1 | 71.6 | 0.0 | 71.6 | [traces/th-hazard-no-lost-execution-end.txt](traces/th-hazard-no-lost-execution-end.txt) [traces/th-hazard-no-lost-execution-end.tlc.txt](traces/th-hazard-no-lost-execution-end.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 16.7 | 0.0 | 16.7 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 10.9 | 0.0 | 10.9 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 10.9 | 0.0 | 10.9 |  |
| th-run-non-exit-sources-recorded | termination_history.qnt | th_conf_main | run `NonExitSourcesRecorded` | evaluator | run | holds | holds | PASS | 1 | 10.6 | 0.0 | 10.6 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 16.2 | 0.0 | 16.2 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 15.1 | 0.0 | 15.1 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 16.4 | 0.0 | 16.4 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 15.1 | 0.0 | 15.1 |  |
| th-run-dispatch-err-after-pending-ended-before-successor | termination_history.qnt | th_conf_main | run `DispatchErrAfterPendingEndedBeforeSuccessor` | evaluator | run | holds | holds | PASS | 1 | 17.2 | 0.0 | 17.2 |  |
| th-run-stuck-pending-ended-while-stopped-and-deleting | termination_history.qnt | th_conf_main | run `StuckPendingEndedWhileStoppedAndDeleting` | evaluator | run | holds | holds | PASS | 1 | 15.6 | 0.0 | 15.6 |  |
| th-run-refusal-recorded-not-counted | termination_history.qnt | th_conf_main | run `RefusalRecordedNotCounted` | evaluator | run | holds | holds | PASS | 1 | 11.4 | 0.0 | 11.4 |  |
| th-run-crash-between-completion-transaction-and-reclaim | termination_history.qnt | th_conf_main | run `CrashBetweenCompletionTransactionAndReclaim` | evaluator | run | holds | holds | PASS | 1 | 15.9 | 0.0 | 15.9 |  |
| th-run-persistent-cleanup-failure-paced | termination_history.qnt | th_conf_main | run `PersistentCleanupFailurePaced` | evaluator | run | holds | holds | PASS | 1 | 10.9 | 0.0 | 10.9 |  |
| th-run-exit-vs-end-launch-one-record | termination_history.qnt | th_conf_main | run `ExitVsEndLaunchOneRecord` | evaluator | run | holds | holds | PASS | 1 | 15.9 | 0.0 | 15.9 |  |
| th-run-lost-execution-ended-once | termination_history.qnt | th_conf_main | run `LostExecutionEndedOnce` | evaluator | run | holds | holds | PASS | 1 | 16.4 | 0.0 | 16.4 |  |
| th-run-stopped-allocation-ends-with-stoppers-cause-after-restart | termination_history.qnt | th_conf_main | run `StoppedAllocationEndsWithStoppersCauseAfterRestart` | evaluator | run | holds | holds | PASS | 1 | 16.7 | 0.0 | 16.7 |  |
| th-run-intent-write-fails-before-arm-destroys | termination_history.qnt | th_conf_main | run `IntentWriteFailsBeforeArmDestroys` | evaluator | run | holds | holds | PASS | 1 | 16.4 | 0.0 | 16.4 |  |
| th-live-stop-completes | termination_history.qnt | th_live | temporal `L_STOP_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 346.7 | 0.0 | 346.7 |  |
| th-hazard-observer-skips-stop-exit | hazard/termination_history_hazards.qnt | th_bugObserverSkipsStopExit | invariant `ExitRecordedAsObserved` | tlc | exhaustive | violation | violation | PASS | 1 | 70.0 | 0.0 | 70.0 | [traces/th-hazard-observer-skips-stop-exit.txt](traces/th-hazard-observer-skips-stop-exit.txt) [traces/th-hazard-observer-skips-stop-exit.tlc.txt](traces/th-hazard-observer-skips-stop-exit.tlc.txt) |
| th-hazard-destroy-before-intent | hazard/termination_history_hazards.qnt | th_bugDestroyBeforeIntent | invariant `IntentBeforeDestruction` | tlc | exhaustive | violation | violation | PASS | 1 | 73.6 | 0.0 | 73.6 | [traces/th-hazard-destroy-before-intent.txt](traces/th-hazard-destroy-before-intent.txt) [traces/th-hazard-destroy-before-intent.tlc.txt](traces/th-hazard-destroy-before-intent.tlc.txt) |
| th-hazard-exit-under-intent-is-the-stop | hazard/termination_history_hazards.qnt | th_bugExitUnderIntentIsTheStop | invariant `CrashStaysVisible` | tlc | exhaustive | violation | violation | PASS | 1 | 78.0 | 0.0 | 78.0 | [traces/th-hazard-exit-under-intent-is-the-stop.txt](traces/th-hazard-exit-under-intent-is-the-stop.txt) [traces/th-hazard-exit-under-intent-is-the-stop.tlc.txt](traces/th-hazard-exit-under-intent-is-the-stop.tlc.txt) |
| th-hazard-no-owed-completion | hazard/termination_history_hazards.qnt | th_bugNoOwedCompletion | temporal `L_STOP_COMPLETES` | tlc | exhaustive | violation | violation | PASS | 1 | 70.3 | 0.0 | 70.3 | [traces/th-hazard-no-owed-completion.txt](traces/th-hazard-no-owed-completion.txt) [traces/th-hazard-no-owed-completion.tlc.txt](traces/th-hazard-no-owed-completion.tlc.txt) |
| th-run-crash-during-stop-stays-visible | termination_history.qnt | th_conf_main | run `CrashDuringStopStaysVisible` | evaluator | run | holds | holds | PASS | 1 | 15.3 | 0.0 | 15.3 |  |
| th-run-platform-reclaim-records-intent-first | termination_history.qnt | th_conf_main | run `PlatformReclaimRecordsIntentFirst` | evaluator | run | holds | holds | PASS | 1 | 16.7 | 0.0 | 16.7 |  |
| th-run-launch-ended-after-crash-carries-intent | termination_history.qnt | th_conf_main | run `LaunchEndedAfterCrashCarriesIntent` | evaluator | run | holds | holds | PASS | 1 | 16.4 | 0.0 | 16.4 |  |
| th-run-natural-exit-observer-dies-leftover-surface-ends-lost | termination_history.qnt | th_conf_main | run `NaturalExitObserverDiesLeftoverSurfaceEndsLost` | evaluator | run | holds | holds | PASS | 1 | 16.6 | 0.0 | 16.6 |  |
| th-run-stop-then-crash-leftover-surface-ends-lost-with-intent | termination_history.qnt | th_conf_main | run `StopThenCrashLeftoverSurfaceEndsLostWithIntent` | evaluator | run | holds | holds | PASS | 1 | 15.4 | 0.0 | 15.4 |  |
| th-run-retried-stop-over-gone-execution-ends-once-lost | termination_history.qnt | th_conf_main | run `RetriedStopOverGoneExecutionEndsOnceLost` | evaluator | run | holds | holds | PASS | 1 | 17.2 | 0.0 | 17.2 |  |
| th-run-platform-kill-busy-then-empty-ends-platform | termination_history.qnt | th_conf_main | run `PlatformKillBusyThenEmptyEndsPlatform` | evaluator | run | holds | holds | PASS | 1 | 15.3 | 0.0 | 15.3 |  |
| th-run-launch-site-record-fails-nothing-destroyed-ended-by-end-launch | termination_history.qnt | th_conf_main | run `LaunchSiteRecordFailsNothingDestroyedEndedByEndLaunch` | evaluator | run | holds | holds | PASS | 1 | 16.7 | 0.0 | 16.7 |  |
| th-run-stop-intent-orphan-swept-at-boot | termination_history.qnt | th_conf_main | run `StopIntentOrphanSweptAtBoot` | evaluator | run | holds | holds | PASS | 1 | 16.4 | 0.0 | 16.4 |  |
| th-run-observer-write-fails-then-retried-keeps-facts | termination_history.qnt | th_conf_main | run `ObserverWriteFailsThenRetriedKeepsFacts` | evaluator | run | holds | holds | PASS | 1 | 16.9 | 0.0 | 16.9 |  |
| th-run-probe-kill-withdrawn-when-verdict-lapses | termination_history.qnt | th_conf_main | run `ProbeKillWithdrawnWhenVerdictLapses` | evaluator | run | holds | holds | PASS | 1 | 11.9 | 0.0 | 11.9 |  |
| th-run-committed-probe-kill-is-not-withdrawn | termination_history.qnt | th_conf_main | run `CommittedProbeKillIsNotWithdrawn` | evaluator | run | holds | holds | PASS | 1 | 10.6 | 0.0 | 10.6 |  |
| th-run-recorded-probe-intent-survives-crash-and-is-redecided | termination_history.qnt | th_conf_main | run `RecordedProbeIntentSurvivesCrashAndIsRedecided` | evaluator | run | holds | holds | PASS | 1 | 15.6 | 0.0 | 15.6 |  |
| th-hazard-withdraw-is-bare-clear | hazard/termination_history_hazards.qnt | th_bugWithdrawIsBareClear | invariant `CommittedIntentOutlivesDestruction` | tlc | exhaustive | violation | violation | PASS | 1 | 70.9 | 0.0 | 70.9 | [traces/th-hazard-withdraw-is-bare-clear.txt](traces/th-hazard-withdraw-is-bare-clear.txt) [traces/th-hazard-withdraw-is-bare-clear.tlc.txt](traces/th-hazard-withdraw-is-bare-clear.tlc.txt) |
| th-hazard-platform-intent-over-gone-execution | hazard/termination_history_hazards.qnt | th_bugSurfaceDecidesTheEnd | invariant `PlatformIntentNamesLiveExecution` | tlc | exhaustive | violation | violation | PASS | 1 | 69.5 | 0.0 | 69.5 | [traces/th-hazard-platform-intent-over-gone-execution.txt](traces/th-hazard-platform-intent-over-gone-execution.txt) [traces/th-hazard-platform-intent-over-gone-execution.tlc.txt](traces/th-hazard-platform-intent-over-gone-execution.tlc.txt) |
| th-run-operator-stop-supersedes-recorded-probe-intent | termination_history.qnt | th_conf_main | run `OperatorStopSupersedesRecordedProbeIntent` | evaluator | run | holds | holds | PASS | 1 | 11.4 | 0.0 | 11.4 |  |
| th-run-deleting-workload-completes-over-recorded-probe-intent | termination_history.qnt | th_conf_main | run `DeletingWorkloadCompletesOverRecordedProbeIntent` | evaluator | run | holds | holds | PASS | 1 | 16.4 | 0.0 | 16.4 |  |
| th-run-host-gate-contradicts-forged-delivery-claim | termination_history.qnt | th_conf_main | run `HostGateContradictsForgedDeliveryClaim` | evaluator | run | holds | holds | PASS | 1 | 11.9 | 0.0 | 11.9 |  |
| th-hazard-join-trusts-guest-claim | hazard/termination_history_hazards.qnt | th_bugJoinTrustsGuestClaim | invariant `CrashNeverLaunderedAsStop` | tlc | exhaustive | violation | violation | PASS | 1 | 68.7 | 0.0 | 68.7 | [traces/th-hazard-join-trusts-guest-claim.txt](traces/th-hazard-join-trusts-guest-claim.txt) [traces/th-hazard-join-trusts-guest-claim.tlc.txt](traces/th-hazard-join-trusts-guest-claim.tlc.txt) |
| th-hazard-clear-before-row | hazard/termination_history_hazards.qnt | th_bugClearBeforeRow | invariant `EndCarriesDestroyingIntent` | tlc | exhaustive | violation | violation | PASS | 1 | 73.5 | 0.0 | 73.5 | [traces/th-hazard-clear-before-row.txt](traces/th-hazard-clear-before-row.txt) [traces/th-hazard-clear-before-row.tlc.txt](traces/th-hazard-clear-before-row.tlc.txt) |

## Inputs (sha256)

- `checks.toml` `d722a679b2f5127bbda7637a78e92e2bfeac772a920cd2e18b909119db3bb651`
- `hazard/termination_history_hazards.qnt` `2bc65074232b27ff48ef5d76091803a5ec034a9606ada41194079c03a70fbf80`
- `termination_history.qnt` `ed5bcb455a6650c11ac138f970ede51803b38bdc726ad14cd4edc24abe353006`
