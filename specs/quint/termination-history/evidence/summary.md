# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 26 of 26 check(s) matched `expect` |
| Run | `1363737-1798649231.497`, 2026-12-30T16:47:11.497223936Z → 2026-12-30T16:47:44.196382976Z |
| Jobs | 64 |
| Git | `8ae9c6b3381fa39ba1632788e2e6341daeac6c1a` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 32.2 | 0.0 | 32.2 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 18.8 | 0.0 | 18.8 |  |
| th-live-pending-ended | termination_history.qnt | th_live | temporal `L_PENDING_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 18.2 | 0.0 | 18.2 |  |
| th-live-stale-reclaimed | termination_history.qnt | th_live | temporal `L_STALE_RECLAIMED` | tlc | exhaustive | holds | holds | PASS | 1 | 18.8 | 0.0 | 18.8 |  |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 25.5 | 0.0 | 25.5 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 25.5 | 0.0 | 25.5 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 26.0 | 0.0 | 26.0 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-delete-before-transaction | hazard/termination_history_hazards.qnt | th_bugDeleteBeforeTransaction | invariant `ExactCount` | tlc | exhaustive | violation | violation | PASS | 1 | 25.2 | 0.0 | 25.2 | [traces/th-hazard-delete-before-transaction.txt](traces/th-hazard-delete-before-transaction.txt) [traces/th-hazard-delete-before-transaction.tlc.txt](traces/th-hazard-delete-before-transaction.tlc.txt) |
| th-hazard-refusal-counted-as-termination | hazard/termination_history_hazards.qnt | th_bugRefusalCountedAsTermination | invariant `RefusalsOutsideTerminations` | tlc | exhaustive | violation | violation | PASS | 1 | 25.7 | 0.0 | 25.7 | [traces/th-hazard-refusal-counted-as-termination.txt](traces/th-hazard-refusal-counted-as-termination.txt) [traces/th-hazard-refusal-counted-as-termination.tlc.txt](traces/th-hazard-refusal-counted-as-termination.tlc.txt) |
| th-hazard-mint-over-pending | hazard/termination_history_hazards.qnt | th_bugMintOverPending | invariant `LowerAllocationsEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 25.2 | 0.0 | 25.2 | [traces/th-hazard-mint-over-pending.txt](traces/th-hazard-mint-over-pending.txt) [traces/th-hazard-mint-over-pending.tlc.txt](traces/th-hazard-mint-over-pending.tlc.txt) |
| th-hazard-backoff-never-elapses | hazard/termination_history_hazards.qnt | th_bugBackoffNeverElapses | temporal `L_PENDING_ENDED` | tlc | exhaustive | violation | violation | PASS | 1 | 25.7 | 0.0 | 25.7 | [traces/th-hazard-backoff-never-elapses.txt](traces/th-hazard-backoff-never-elapses.txt) [traces/th-hazard-backoff-never-elapses.tlc.txt](traces/th-hazard-backoff-never-elapses.tlc.txt) |
| th-hazard-visible-from-physical | hazard/termination_history_hazards.qnt | th_bugVisibleFromPhysical | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 25.5 | 0.0 | 25.5 | [traces/th-hazard-visible-from-physical.txt](traces/th-hazard-visible-from-physical.txt) [traces/th-hazard-visible-from-physical.tlc.txt](traces/th-hazard-visible-from-physical.tlc.txt) |
| th-hazard-visible-by-ordinal | hazard/termination_history_hazards.qnt | th_bugVisibleByOrdinal | invariant `ExactRefusals` | tlc | exhaustive | violation | violation | PASS | 1 | 25.5 | 0.0 | 25.5 | [traces/th-hazard-visible-by-ordinal.txt](traces/th-hazard-visible-by-ordinal.txt) [traces/th-hazard-visible-by-ordinal.tlc.txt](traces/th-hazard-visible-by-ordinal.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 5.5 | 0.0 | 5.5 |  |
| th-run-non-exit-sources-recorded | termination_history.qnt | th_conf_main | run `NonExitSourcesRecorded` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 6.3 | 0.0 | 6.3 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 6.3 | 0.0 | 6.3 |  |
| th-run-dispatch-err-after-pending-ended-before-successor | termination_history.qnt | th_conf_main | run `DispatchErrAfterPendingEndedBeforeSuccessor` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| th-run-stuck-pending-ended-while-stopped-and-deleting | termination_history.qnt | th_conf_main | run `StuckPendingEndedWhileStoppedAndDeleting` | evaluator | run | holds | holds | PASS | 1 | 5.5 | 0.0 | 5.5 |  |
| th-run-refusal-recorded-not-counted | termination_history.qnt | th_conf_main | run `RefusalRecordedNotCounted` | evaluator | run | holds | holds | PASS | 1 | 5.5 | 0.0 | 5.5 |  |
| th-run-crash-between-completion-transaction-and-reclaim | termination_history.qnt | th_conf_main | run `CrashBetweenCompletionTransactionAndReclaim` | evaluator | run | holds | holds | PASS | 1 | 5.0 | 0.0 | 5.0 |  |
| th-run-persistent-cleanup-failure-paced | termination_history.qnt | th_conf_main | run `PersistentCleanupFailurePaced` | evaluator | run | holds | holds | PASS | 1 | 6.3 | 0.0 | 6.3 |  |

## Inputs (sha256)

- `checks.toml` `ea550b0e52e182aad6c37cd874fe35d4a447109f0ad0aff8f3edab6faa319d64`
- `hazard/termination_history_hazards.qnt` `9ef0af173ecc41ceb275d68d540b32dbb66ff9274f9ba4eb654c9037cfb571ea`
- `termination_history.qnt` `e74920f9215bb81cd0b4dfbf292830c70dbb08261c5955bc5003495a38ccb852`
