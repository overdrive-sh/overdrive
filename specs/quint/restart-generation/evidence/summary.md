# Quint evidence — `restart-generation`

Written by `cargo xtask quint check --subsystem restart-generation --record`; do not edit. `cargo xtask quint verify-evidence --subsystem restart-generation` checks it against the specs.

| | |
|---|---|
| Result | 24 of 24 check(s) matched `expect` |
| Run | `216816-1797721800.220`, 2026-12-19T23:10:00.21965184Z → 2026-12-19T23:14:12.471772928Z |
| Jobs | 64 |
| Git | `2387d9be76c61293fe070197a448c7c607f5ff0d` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| rg-safety-tlc | restart_generation.qnt | rg_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 251.8 | 0.0 | 251.8 |  |
| rg-live-replacement | restart_generation.qnt | rg_live_replacement | temporal `RunIntentProgress` | tlc | exhaustive | holds | holds | PASS | 1 | 120.9 | 0.0 | 120.9 |  |
| rg-live-prefail | restart_generation.qnt | rg_live_prefail | temporal `PreFailExhausts` | tlc | exhaustive | holds | holds | PASS | 1 | 16.5 | 0.0 | 16.5 |  |
| rg-hazard-stamp-on-emit | hazard/restart_generation_hazards.qnt | rg_bugStampOnEmit | temporal `RunIntentProgress` | tlc | exhaustive | violation | violation | PASS | 1 | 23.1 | 0.0 | 23.1 | [traces/rg-hazard-stamp-on-emit.txt](traces/rg-hazard-stamp-on-emit.txt) [traces/rg-hazard-stamp-on-emit.tlc.txt](traces/rg-hazard-stamp-on-emit.tlc.txt) |
| rg-hazard-prefail-no-row | hazard/restart_generation_hazards.qnt | rg_bugPrefailNoRow | temporal `PreFailExhausts` | tlc | exhaustive | violation | violation | PASS | 1 | 23.1 | 0.0 | 23.1 | [traces/rg-hazard-prefail-no-row.txt](traces/rg-hazard-prefail-no-row.txt) [traces/rg-hazard-prefail-no-row.tlc.txt](traces/rg-hazard-prefail-no-row.tlc.txt) |
| rg-hazard-refusal-charged | hazard/restart_generation_hazards.qnt | rg_bugRefusalCharged | invariant `I_CAPACITY_WAIT_NEVER_EXHAUSTS` | tlc | exhaustive | violation | violation | PASS | 1 | 21.5 | 0.0 | 21.5 | [traces/rg-hazard-refusal-charged.txt](traces/rg-hazard-refusal-charged.txt) [traces/rg-hazard-refusal-charged.tlc.txt](traces/rg-hazard-refusal-charged.tlc.txt) |
| rg-hazard-abandon-writes-no-row | hazard/restart_generation_hazards.qnt | rg_bugAbandonWritesNoRow | temporal `RunIntentProgress` | tlc | exhaustive | violation | violation | PASS | 1 | 22.8 | 0.0 | 22.8 | [traces/rg-hazard-abandon-writes-no-row.txt](traces/rg-hazard-abandon-writes-no-row.txt) [traces/rg-hazard-abandon-writes-no-row.tlc.txt](traces/rg-hazard-abandon-writes-no-row.tlc.txt) |
| rg-hazard-abandoned-row-counts | hazard/restart_generation_hazards.qnt | rg_bugAbandonedRowCounts | invariant `I_ABANDONED_ROWS_DO_NOT_COUNT` | tlc | exhaustive | violation | violation | PASS | 1 | 22.6 | 0.0 | 22.6 | [traces/rg-hazard-abandoned-row-counts.txt](traces/rg-hazard-abandoned-row-counts.txt) [traces/rg-hazard-abandoned-row-counts.tlc.txt](traces/rg-hazard-abandoned-row-counts.tlc.txt) |
| rg-hazard-orphan-survives | hazard/restart_generation_hazards.qnt | rg_bugOrphanSurvives | invariant `I_BOOT_LEAVES_NO_ORPHAN` | tlc | exhaustive | violation | violation | PASS | 1 | 22.3 | 0.0 | 22.3 | [traces/rg-hazard-orphan-survives.txt](traces/rg-hazard-orphan-survives.txt) [traces/rg-hazard-orphan-survives.tlc.txt](traces/rg-hazard-orphan-survives.tlc.txt) |
| rg-run-control-plane-crash-reclaims-running-vmm-and-relaunches-uncharged | restart_generation.qnt | rg_conf | run `control_plane_crash_reclaims_running_vmm_and_relaunches_uncharged` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| rg-run-node-reboot-reclaims-running-vmm-as-after-a-control-plane-crash | restart_generation.qnt | rg_conf | run `node_reboot_reclaims_running_vmm_as_after_a_control_plane_crash` | evaluator | run | holds | holds | PASS | 1 | 5.3 | 0.0 | 5.3 |  |
| rg-run-control-plane-crash-reclaims-running-job-and-redrives-it | restart_generation.qnt | rg_conf_job | run `control_plane_crash_reclaims_running_job_and_redrives_it` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| rg-run-control-plane-crash-during-restart-launch-relaunches-once | restart_generation.qnt | rg_conf | run `control_plane_crash_during_restart_launch_relaunches_once` | evaluator | run | holds | holds | PASS | 1 | 24.9 | 0.0 | 24.9 |  |
| rg-run-second-restart-loses-launch-then-one-placement | restart_generation.qnt | rg_conf | run `second_restart_loses_launch_then_one_placement` | evaluator | run | holds | holds | PASS | 1 | 23.9 | 0.0 | 23.9 |  |
| rg-run-resume-while-running-stops-and-replaces | restart_generation.qnt | rg_conf | run `resume_while_running_stops_and_replaces` | evaluator | run | holds | holds | PASS | 1 | 5.3 | 0.0 | 5.3 |  |
| rg-run-restart-of-exhausted-workload-relaunches-uncharged | restart_generation.qnt | rg_conf | run `restart_of_exhausted_workload_relaunches_uncharged` | evaluator | run | holds | holds | PASS | 1 | 72.8 | 0.0 | 72.8 |  |
| rg-run-generation-replacement-forgives-predecessor-failure | restart_generation.qnt | rg_conf | run `generation_replacement_forgives_predecessor_failure` | evaluator | run | holds | holds | PASS | 1 | 77.0 | 0.0 | 77.0 |  |
| rg-run-persistent-prelaunch-failure-ends-in-backoff-exhausted | restart_generation.qnt | rg_conf | run `persistent_prelaunch_failure_ends_in_backoff_exhausted` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| rg-run-transient-prelaunch-failure-recovers | restart_generation.qnt | rg_conf | run `transient_prelaunch_failure_recovers` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| rg-run-admission-refusal-leaves-no-row-and-waits-for-capacity | restart_generation.qnt | rg_conf | run `admission_refusal_leaves_no_row_and_waits_for_capacity` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| rg-run-restart-of-completed-job-does-nothing-and-issues-no-id | restart_generation.qnt | rg_conf_job | run `restart_of_completed_job_does_nothing_and_issues_no_id` | evaluator | run | holds | holds | PASS | 1 | 40.5 | 0.0 | 40.5 |  |
| rg-run-resume-of-stopped-job-does-nothing-and-issues-no-id | restart_generation.qnt | rg_conf_job | run `resume_of_stopped_job_does_nothing_and_issues_no_id` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| rg-run-crash-restart-abandoned-by-operator-restart-forgives-the-crash | restart_generation.qnt | rg_conf | run `crash_restart_abandoned_by_operator_restart_forgives_the_crash` | evaluator | run | holds | holds | PASS | 1 | 23.9 | 0.0 | 23.9 |  |
| rg-run-consecutive-abandoned-launches-charge-the-crash-once | restart_generation.qnt | rg_conf | run `consecutive_abandoned_launches_charge_the_crash_once` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |

## Inputs (sha256)

- `checks.toml` `df6accebcf80a0978f60adc5fc9e9ae2b38ca1ce85fddc33e542547dbd8324d8`
- `hazard/restart_generation_hazards.qnt` `2c00304054a8d33e28fac85923125c2697554c5b08a75b26758618f4c4984ace`
- `restart_budget.qnt` `1dd686c4e07b3c3509848f98be20023aca4d66eb684fe53a654cf58199302f07`
- `restart_generation.qnt` `75a95d43fc2f806f8349310969f31495ff1ffa63400fb2975fe5535c0fc9c4a4`
