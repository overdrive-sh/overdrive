# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 28 of 28 check(s) matched `expect` |
| Run | `1756914-1798591919.778`, 2026-12-30T00:51:59.777580288Z → 2026-12-30T00:52:29.623924224Z |
| Jobs | 64 |
| Git | `6eafb47381d97a568d8b1c531bb2c2b1ca937dfe` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 27.5 | 0.0 | 27.5 |  |
| th-gossip-safety | termination_history.qnt | th_gossip | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 23.9 | 0.0 | 23.9 |  |
| th-ret-safety | termination_history.qnt | th_ret_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 29.4 | 0.0 | 29.4 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 23.4 | 0.0 | 23.4 |  |
| th-live-pending-ended | termination_history.qnt | th_live | temporal `L_PENDING_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 22.6 | 0.0 | 22.6 |  |
| th-replica-refusals | termination_history.qnt | th_replica_refs | invariant `ReplicaRefusalsConverge` | tlc | exhaustive | violation | violation | PASS | 1 | 20.8 | 0.0 | 20.8 | [traces/th-replica-refusals.txt](traces/th-replica-refusals.txt) [traces/th-replica-refusals.tlc.txt](traces/th-replica-refusals.tlc.txt) |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 29.4 | 0.0 | 29.4 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 28.8 | 0.0 | 28.8 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 28.6 | 0.0 | 28.6 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-complete-before-retire | hazard/termination_history_hazards.qnt | th_bugCompleteBeforeRetire | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 28.8 | 0.0 | 28.8 | [traces/th-hazard-complete-before-retire.txt](traces/th-hazard-complete-before-retire.txt) [traces/th-hazard-complete-before-retire.tlc.txt](traces/th-hazard-complete-before-retire.tlc.txt) |
| th-hazard-refusal-counted-as-termination | hazard/termination_history_hazards.qnt | th_bugRefusalCountedAsTermination | invariant `RefusalsOutsideTerminations` | tlc | exhaustive | violation | violation | PASS | 1 | 29.1 | 0.0 | 29.1 | [traces/th-hazard-refusal-counted-as-termination.txt](traces/th-hazard-refusal-counted-as-termination.txt) [traces/th-hazard-refusal-counted-as-termination.tlc.txt](traces/th-hazard-refusal-counted-as-termination.tlc.txt) |
| th-hazard-mint-over-pending | hazard/termination_history_hazards.qnt | th_bugMintOverPending | invariant `LowerAllocationsEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 28.6 | 0.0 | 28.6 | [traces/th-hazard-mint-over-pending.txt](traces/th-hazard-mint-over-pending.txt) [traces/th-hazard-mint-over-pending.tlc.txt](traces/th-hazard-mint-over-pending.tlc.txt) |
| th-hazard-late-write-creates | hazard/termination_history_hazards.qnt | th_bugLateWriteCreates | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 28.8 | 0.0 | 28.8 | [traces/th-hazard-late-write-creates.txt](traces/th-hazard-late-write-creates.txt) [traces/th-hazard-late-write-creates.tlc.txt](traces/th-hazard-late-write-creates.tlc.txt) |
| th-hazard-visible-from-physical | hazard/termination_history_hazards.qnt | th_bugVisibleFromPhysical | invariant `ReplicaVisibleEqualsWriter` | tlc | exhaustive | violation | violation | PASS | 1 | 29.1 | 0.0 | 29.1 | [traces/th-hazard-visible-from-physical.txt](traces/th-hazard-visible-from-physical.txt) [traces/th-hazard-visible-from-physical.tlc.txt](traces/th-hazard-visible-from-physical.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 6.3 | 0.0 | 6.3 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 5.2 | 0.0 | 5.2 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 5.0 | 0.0 | 5.0 |  |
| th-run-non-exit-sources-recorded | termination_history.qnt | th_conf_main | run `NonExitSourcesRecorded` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 4.9 | 0.0 | 4.9 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 4.9 | 0.0 | 4.9 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 5.4 | 0.0 | 5.4 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| th-run-dispatch-err-after-pending-ended-before-successor | termination_history.qnt | th_conf_main | run `DispatchErrAfterPendingEndedBeforeSuccessor` | evaluator | run | holds | holds | PASS | 1 | 5.2 | 0.0 | 5.2 |  |
| th-run-stuck-pending-ended-while-stopped-and-deleting | termination_history.qnt | th_conf_main | run `StuckPendingEndedWhileStoppedAndDeleting` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| th-run-refusal-recorded-not-counted | termination_history.qnt | th_conf_main | run `RefusalRecordedNotCounted` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| th-run-redelivery-after-eviction-and-redeploy-invisible | termination_history.qnt | th_conf_main | run `RedeliveryAfterEvictionAndRedeployInvisible` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |
| th-run-count-survives-row-retirement-while-deleting | termination_history.qnt | th_ret_conf_main | run `CountSurvivesRowRetirementWhileDeleting` | evaluator | run | holds | holds | PASS | 1 | 5.0 | 0.0 | 5.0 |  |
| th-run-late-write-after-retirement-is-no-op | termination_history.qnt | th_ret_conf_main | run `LateWriteAfterRetirementIsNoOp` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |

## Inputs (sha256)

- `checks.toml` `89d51befe8b744a531c286f726f637157ec5a6280544566bedc548bb9251ee67`
- `hazard/termination_history_hazards.qnt` `009d047edbd0e908956180c52838b71eee49cd63fbc78f9bd48262b0e6c08d40`
- `termination_history.qnt` `82791ec76e54183d4e70045ebe648e9f86c515960a46b263ac0786f3d3443e2f`
