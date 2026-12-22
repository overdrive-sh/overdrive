# Quint evidence — `workload-deletion`

Written by `cargo xtask quint check --subsystem workload-deletion --record`; do not edit. `cargo xtask quint verify-evidence --subsystem workload-deletion` checks it against the specs.

| | |
|---|---|
| Result | 17 of 17 check(s) matched `expect` |
| Run | `1048678-1797909620.682`, 2026-12-22T03:20:20.682285824Z → 2026-12-22T03:23:00.511615744Z |
| Jobs | 64 |
| Git | `3bb035acc7da42625a4f6ece978b598571f49239` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| wd-safety-tlc | workload_deletion.qnt | wd_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 159.4 | 0.0 | 159.4 |  |
| wd-live-delete-completes | workload_deletion.qnt | wd_live | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | holds | holds | PASS | 1 | 22.0 | 0.0 | 22.0 |  |
| wd-hazard-unguarded | hazard/deletion_hazards.qnt | wd_bugUnguarded | invariant `I_NO_STRAY_STOP` | tlc | exhaustive | violation | violation | PASS | 1 | 22.3 | 0.0 | 22.3 | [traces/wd-hazard-unguarded.txt](traces/wd-hazard-unguarded.txt) [traces/wd-hazard-unguarded.tlc.txt](traces/wd-hazard-unguarded.tlc.txt) |
| wd-hazard-no-floor | hazard/deletion_hazards.qnt | wd_bugNoFloor | invariant `I_FRESH_INCARNATION` | tlc | exhaustive | violation | violation | PASS | 1 | 22.0 | 0.0 | 22.0 | [traces/wd-hazard-no-floor.txt](traces/wd-hazard-no-floor.txt) [traces/wd-hazard-no-floor.tlc.txt](traces/wd-hazard-no-floor.tlc.txt) |
| wd-hazard-complete-early | hazard/deletion_hazards.qnt | wd_bugCompleteEarly | invariant `I_COMPLETE_LAST` | tlc | exhaustive | violation | violation | PASS | 1 | 22.0 | 0.0 | 22.0 | [traces/wd-hazard-complete-early.txt](traces/wd-hazard-complete-early.txt) [traces/wd-hazard-complete-early.tlc.txt](traces/wd-hazard-complete-early.tlc.txt) |
| wd-hazard-latch | hazard/deletion_hazards.qnt | wd_bugLatch | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | violation | violation | PASS | 1 | 22.3 | 0.0 | 22.3 | [traces/wd-hazard-latch.txt](traces/wd-hazard-latch.txt) [traces/wd-hazard-latch.tlc.txt](traces/wd-hazard-latch.tlc.txt) |
| wd-hazard-reclaim-no-guard | hazard/deletion_hazards.qnt | wd_bugReclaimNoGuard | invariant `I_NO_LEAK` | tlc | exhaustive | violation | violation | PASS | 1 | 22.3 | 0.0 | 22.3 | [traces/wd-hazard-reclaim-no-guard.txt](traces/wd-hazard-reclaim-no-guard.txt) [traces/wd-hazard-reclaim-no-guard.tlc.txt](traces/wd-hazard-reclaim-no-guard.tlc.txt) |
| wd-hazard-body-at-delete | hazard/deletion_hazards.qnt | wd_bugBodyAtDelete | temporal `L_DELETE_COMPLETES` | tlc | exhaustive | violation | violation | PASS | 1 | 22.3 | 0.0 | 22.3 | [traces/wd-hazard-body-at-delete.txt](traces/wd-hazard-body-at-delete.txt) [traces/wd-hazard-body-at-delete.tlc.txt](traces/wd-hazard-body-at-delete.tlc.txt) |
| wd-run-delete-volume-less-job | workload_deletion.qnt | wd_conf | run `delete_volume_less_job` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| wd-run-delete-service-with-volume | workload_deletion.qnt | wd_conf | run `delete_service_with_volume` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| wd-run-delete-during-launch-supersedes | workload_deletion.qnt | wd_conf | run `delete_during_launch_supersedes` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| wd-run-crash-at-each-stage-resumes | workload_deletion.qnt | wd_conf | run `crash_at_each_stage_resumes` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| wd-run-redeploy-refused-then-fresh | workload_deletion.qnt | wd_conf | run `redeploy_refused_then_fresh` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| wd-run-release-failure-retried-until-free | workload_deletion.qnt | wd_conf | run `release_failure_retried_until_free` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| wd-run-stop-racing-delete-conflicts | workload_deletion.qnt | wd_conf | run `stop_racing_delete_conflicts` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| wd-run-present-inactive-volume-reclaimed | workload_deletion.qnt | wd_conf | run `present_inactive_volume_reclaimed` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |
| wd-run-volume-held-by-draining-vmm-waits | workload_deletion.qnt | wd_conf | run `volume_held_by_draining_vmm_waits` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |

## Inputs (sha256)

- `checks.toml` `0d4be23c596c3c8dd293178a06d44c785479bd8030d4970a45c893fa944422dc`
- `hazard/deletion_hazards.qnt` `e27549fa095009f68d95ff19e43cd4ff29e41bca89cd1a210504aa732630b918`
- `workload_deletion.qnt` `1c013b71b0b4f41d3034e4e6a9a9990fcc2378a7b86066368b11b0c267b2d8ae`
