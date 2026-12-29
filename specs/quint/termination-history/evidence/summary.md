# Quint evidence — `termination-history`

Written by `cargo xtask quint check --subsystem termination-history --record`; do not edit. `cargo xtask quint verify-evidence --subsystem termination-history` checks it against the specs.

| | |
|---|---|
| Result | 17 of 17 check(s) matched `expect` |
| Run | `351233-1798574390.947`, 2026-12-29T19:59:50.946561536Z → 2026-12-29T20:00:10.614828544Z |
| Jobs | 64 |
| Git | `05e34e006760e140deac780c6199517f2bf635d2` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| th-safety | termination_history.qnt | th_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 19.2 | 0.0 | 19.2 |  |
| th-live-delete-completes | termination_history.qnt | th_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 11.1 | 0.0 | 11.1 |  |
| th-hazard-record-in-separate-step | hazard/termination_history_hazards.qnt | th_bugRecordInSeparateStep | invariant `RecordIffEnded` | tlc | exhaustive | violation | violation | PASS | 1 | 12.4 | 0.0 | 12.4 | [traces/th-hazard-record-in-separate-step.txt](traces/th-hazard-record-in-separate-step.txt) [traces/th-hazard-record-in-separate-step.tlc.txt](traces/th-hazard-record-in-separate-step.tlc.txt) |
| th-hazard-mint-skips | hazard/termination_history_hazards.qnt | th_bugMintSkips | invariant `DenseOrdinals` | tlc | exhaustive | violation | violation | PASS | 1 | 13.5 | 0.0 | 13.5 | [traces/th-hazard-mint-skips.txt](traces/th-hazard-mint-skips.txt) [traces/th-hazard-mint-skips.tlc.txt](traces/th-hazard-mint-skips.tlc.txt) |
| th-hazard-count-from-retained | hazard/termination_history_hazards.qnt | th_bugCountFromRetained | invariant `ExactCount` | tlc | exhaustive | violation | violation | PASS | 1 | 12.4 | 0.0 | 12.4 | [traces/th-hazard-count-from-retained.txt](traces/th-hazard-count-from-retained.txt) [traces/th-hazard-count-from-retained.tlc.txt](traces/th-hazard-count-from-retained.tlc.txt) |
| th-hazard-no-eviction | hazard/termination_history_hazards.qnt | th_bugNoEviction | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 13.5 | 0.0 | 13.5 | [traces/th-hazard-no-eviction.txt](traces/th-hazard-no-eviction.txt) [traces/th-hazard-no-eviction.tlc.txt](traces/th-hazard-no-eviction.tlc.txt) |
| th-hazard-complete-before-retire | hazard/termination_history_hazards.qnt | th_bugCompleteBeforeRetire | invariant `IncarnationScoped` | tlc | exhaustive | violation | violation | PASS | 1 | 12.4 | 0.0 | 12.4 | [traces/th-hazard-complete-before-retire.txt](traces/th-hazard-complete-before-retire.txt) [traces/th-hazard-complete-before-retire.tlc.txt](traces/th-hazard-complete-before-retire.tlc.txt) |
| th-run-crash-loop-beyond-window-keeps-count | termination_history.qnt | th_conf_main | run `CrashLoopBeyondWindowKeepsCount` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| th-run-failed-launch-then-retry-counted | termination_history.qnt | th_conf_main | run `FailedLaunchThenRetryCounted` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| th-run-boot-abandoned-launch-recorded | termination_history.qnt | th_conf_main | run `BootAbandonedLaunchRecorded` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| th-run-operator-restart-recorded | termination_history.qnt | th_conf_main | run `OperatorRestartRecorded` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| th-run-platform-reclamation-recorded | termination_history.qnt | th_conf_main | run `PlatformReclamationRecorded` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| th-run-restamp-adds-no-record | termination_history.qnt | th_conf_main | run `RestampAddsNoRecord` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| th-run-race-exit-vs-stop-one-record | termination_history.qnt | th_conf_main | run `RaceExitVsStopOneRecord` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| th-run-crash-before-first-row-no-phantom | termination_history.qnt | th_conf_main | run `CrashBeforeFirstRowNoPhantom` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| th-run-delete-redeploy-resets-history | termination_history.qnt | th_conf_main | run `DeleteRedeployResetsHistory` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |
| th-run-probe-kill-recorded | termination_history.qnt | th_conf_main | run `ProbeKillRecorded` | evaluator | run | holds | holds | PASS | 1 | 2.8 | 0.0 | 2.8 |  |

## Inputs (sha256)

- `checks.toml` `a0822c8c9cf72f539659f380de5384c1a39f536c50ca34450d70a08b3d3e9a97`
- `hazard/termination_history_hazards.qnt` `e4af0a1724aae4cf4dbf52ac592271c29c3acf629a3d068af16247f865b87fcc`
- `termination_history.qnt` `4a5cbf94d8862cb16b839424ab473eb1c0fd08198ce419a3b2184d9653c029ee`
