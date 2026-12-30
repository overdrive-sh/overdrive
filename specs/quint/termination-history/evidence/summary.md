# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 29 of 29 check(s) matched `expect` |
| Run | `1983121-1798594640.535`, 2026-12-30T01:37:20.535095296Z → 2026-12-30T01:38:18.52460544Z |
| Jobs | 64 |
| Git | `29313c1eb9dd7e840f44364b12b8773ac7eeae0c` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 30.8 | 0.0 | 30.8 |  |
| th-gossip-safety | termination_history.qnt | th_gossip | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 57.5 | 0.0 | 57.5 |  |
| th-ret-safety | termination_history.qnt | th_ret_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 33.1 | 0.0 | 33.1 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 23.0 | 0.0 | 23.0 |  |
| th-live-pending-ended | termination_history.qnt | th_live | temporal `L_PENDING_ENDED` | tlc | exhaustive | holds | holds | PASS | 1 | 23.0 | 0.0 | 23.0 |  |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 31.6 | 0.0 | 31.6 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 32.9 | 0.0 | 32.9 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 32.1 | 0.0 | 32.1 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-completion-leaves-history | hazard/termination_history_hazards.qnt | th_bugCompletionLeavesHistory | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 33.1 | 0.0 | 33.1 | [traces/th-hazard-completion-leaves-history.txt](traces/th-hazard-completion-leaves-history.txt) [traces/th-hazard-completion-leaves-history.tlc.txt](traces/th-hazard-completion-leaves-history.tlc.txt) |
| th-hazard-refusal-counted-as-termination | hazard/termination_history_hazards.qnt | th_bugRefusalCountedAsTermination | invariant `RefusalsOutsideTerminations` | tlc | exhaustive | violation | violation | PASS | 1 | 31.3 | 0.0 | 31.3 | [traces/th-hazard-refusal-counted-as-termination.txt](traces/th-hazard-refusal-counted-as-termination.txt) [traces/th-hazard-refusal-counted-as-termination.tlc.txt](traces/th-hazard-refusal-counted-as-termination.tlc.txt) |
| th-hazard-mint-over-pending | hazard/termination_history_hazards.qnt | th_bugMintOverPending | invariant `LowerAllocationsEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 33.1 | 0.0 | 33.1 | [traces/th-hazard-mint-over-pending.txt](traces/th-hazard-mint-over-pending.txt) [traces/th-hazard-mint-over-pending.tlc.txt](traces/th-hazard-mint-over-pending.tlc.txt) |
| th-hazard-late-write-creates | hazard/termination_history_hazards.qnt | th_bugLateWriteCreates | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 33.1 | 0.0 | 33.1 | [traces/th-hazard-late-write-creates.txt](traces/th-hazard-late-write-creates.txt) [traces/th-hazard-late-write-creates.tlc.txt](traces/th-hazard-late-write-creates.tlc.txt) |
| th-hazard-visible-from-physical | hazard/termination_history_hazards.qnt | th_bugVisibleFromPhysical | invariant `ReplicaVisibleEqualsWriter` | tlc | exhaustive | violation | violation | PASS | 1 | 32.1 | 0.0 | 32.1 | [traces/th-hazard-visible-from-physical.txt](traces/th-hazard-visible-from-physical.txt) [traces/th-hazard-visible-from-physical.tlc.txt](traces/th-hazard-visible-from-physical.tlc.txt) |
| th-hazard-visible-by-ordinal | hazard/termination_history_hazards.qnt | th_bugVisibleByOrdinal | invariant `ReplicaNeverShowsOtherIncarnation` | tlc | exhaustive | violation | violation | PASS | 1 | 32.4 | 0.0 | 32.4 | [traces/th-hazard-visible-by-ordinal.txt](traces/th-hazard-visible-by-ordinal.txt) [traces/th-hazard-visible-by-ordinal.tlc.txt](traces/th-hazard-visible-by-ordinal.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 5.5 | 0.0 | 5.5 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 7.1 | 0.0 | 7.1 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 5.2 | 0.0 | 5.2 |  |
| th-run-non-exit-sources-recorded | termination_history.qnt | th_conf_main | run `NonExitSourcesRecorded` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 5.5 | 0.0 | 5.5 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 5.8 | 0.0 | 5.8 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 5.5 | 0.0 | 5.5 |  |
| th-run-dispatch-err-after-pending-ended-before-successor | termination_history.qnt | th_conf_main | run `DispatchErrAfterPendingEndedBeforeSuccessor` | evaluator | run | holds | holds | PASS | 1 | 5.5 | 0.0 | 5.5 |  |
| th-run-stuck-pending-ended-while-stopped-and-deleting | termination_history.qnt | th_conf_main | run `StuckPendingEndedWhileStoppedAndDeleting` | evaluator | run | holds | holds | PASS | 1 | 6.5 | 0.0 | 6.5 |  |
| th-run-refusal-recorded-not-counted | termination_history.qnt | th_conf_main | run `RefusalRecordedNotCounted` | evaluator | run | holds | holds | PASS | 1 | 6.3 | 0.0 | 6.3 |  |
| th-run-redelivery-after-eviction-and-redeploy-invisible | termination_history.qnt | th_conf_main | run `RedeliveryAfterEvictionAndRedeployInvisible` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-count-survives-row-retirement-while-deleting | termination_history.qnt | th_ret_conf_main | run `CountSurvivesRowRetirementWhileDeleting` | evaluator | run | holds | holds | PASS | 1 | 5.5 | 0.0 | 5.5 |  |
| th-run-late-write-after-retirement-is-no-op | termination_history.qnt | th_ret_conf_main | run `LateWriteAfterRetirementIsNoOp` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |
| th-run-refusal-only-incarnation-redelivered-invisible | termination_history.qnt | th_conf_main | run `RefusalOnlyIncarnationRedeliveredInvisible` | evaluator | run | holds | holds | PASS | 1 | 6.0 | 0.0 | 6.0 |  |

## Inputs (sha256)

- `checks.toml` `3cdce3a1b800bb681e5a799b5ef6ba57cc73d143ccc3743636e973f34df749d7`
- `hazard/termination_history_hazards.qnt` `6e9933585521b17e6e219eec5b94075523e6fb1b9a543cd7b41bdef03fc93fd6`
- `termination_history.qnt` `77610280fc390cf25c0cabf1e840a16cbcecfbfcf32912adbca55c47bea01655`
