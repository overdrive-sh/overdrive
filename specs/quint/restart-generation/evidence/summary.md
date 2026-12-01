# Quint evidence — `restart-generation`

Written by `cargo xtask quint check --subsystem restart-generation --record`; do not edit. `cargo xtask quint verify-evidence --subsystem restart-generation` checks it against the specs.

| | |
|---|---|
| Result | 20 of 20 check(s) matched `expect` |
| Run | `729296-1796125354.540`, 2026-12-01T11:42:34.539515648Z → 2026-12-01T11:44:25.111858432Z |
| Jobs | 16 |
| Git | `82b5bcafe95e2812a361cc288e159b6787bbf421` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-38-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| rg-safety-tlc | restart_generation.qnt | rg_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 108.7 | 0.0 | 108.7 |  |
| rg-live-replacement | restart_generation.qnt | rg_live_replacement | temporal `RunIntentProgress` | tlc | exhaustive | holds | holds | PASS | 1 | 58.0 | 0.0 | 58.0 |  |
| rg-live-prefail | restart_generation.qnt | rg_live_prefail | temporal `PreFailExhausts` | tlc | exhaustive | holds | holds | PASS | 1 | 10.9 | 0.0 | 10.9 |  |
| rg-hazard-stamp-on-emit | hazard/restart_generation_hazards.qnt | rg_bugStampOnEmit | temporal `RunIntentProgress` | tlc | exhaustive | violation | violation | PASS | 1 | 13.7 | 0.0 | 13.7 | [traces/rg-hazard-stamp-on-emit.txt](traces/rg-hazard-stamp-on-emit.txt) [traces/rg-hazard-stamp-on-emit.tlc.txt](traces/rg-hazard-stamp-on-emit.tlc.txt) |
| rg-hazard-prefail-no-row | hazard/restart_generation_hazards.qnt | rg_bugPrefailNoRow | temporal `PreFailExhausts` | tlc | exhaustive | violation | violation | PASS | 1 | 15.7 | 0.0 | 15.7 | [traces/rg-hazard-prefail-no-row.txt](traces/rg-hazard-prefail-no-row.txt) [traces/rg-hazard-prefail-no-row.tlc.txt](traces/rg-hazard-prefail-no-row.tlc.txt) |
| rg-hazard-refusal-charged | hazard/restart_generation_hazards.qnt | rg_bugRefusalCharged | invariant `I_CAPACITY_WAIT_NEVER_EXHAUSTS` | tlc | exhaustive | violation | violation | PASS | 1 | 17.3 | 0.0 | 17.3 | [traces/rg-hazard-refusal-charged.txt](traces/rg-hazard-refusal-charged.txt) [traces/rg-hazard-refusal-charged.tlc.txt](traces/rg-hazard-refusal-charged.tlc.txt) |
| rg-hazard-abandon-writes-no-row | hazard/restart_generation_hazards.qnt | rg_bugAbandonWritesNoRow | temporal `RunIntentProgress` | tlc | exhaustive | violation | violation | PASS | 1 | 16.5 | 0.0 | 16.5 | [traces/rg-hazard-abandon-writes-no-row.txt](traces/rg-hazard-abandon-writes-no-row.txt) [traces/rg-hazard-abandon-writes-no-row.tlc.txt](traces/rg-hazard-abandon-writes-no-row.tlc.txt) |
| rg-hazard-abandoned-row-counts | hazard/restart_generation_hazards.qnt | rg_bugAbandonedRowCounts | invariant `I_ABANDONED_ROWS_DO_NOT_COUNT` | tlc | exhaustive | violation | violation | PASS | 1 | 15.2 | 0.0 | 15.2 | [traces/rg-hazard-abandoned-row-counts.txt](traces/rg-hazard-abandoned-row-counts.txt) [traces/rg-hazard-abandoned-row-counts.tlc.txt](traces/rg-hazard-abandoned-row-counts.tlc.txt) |
| rg-run-control-plane-crash-during-restart-launch-relaunches-once | restart_generation.qnt | rg_conf | run `control_plane_crash_during_restart_launch_relaunches_once` | evaluator | run | holds | holds | PASS | 1 | 27.6 | 0.0 | 27.6 |  |
| rg-run-second-restart-loses-launch-then-one-placement | restart_generation.qnt | rg_conf | run `second_restart_loses_launch_then_one_placement` | evaluator | run | holds | holds | PASS | 1 | 25.8 | 0.0 | 25.8 |  |
| rg-run-resume-while-running-stops-and-replaces | restart_generation.qnt | rg_conf | run `resume_while_running_stops_and_replaces` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| rg-run-restart-of-exhausted-workload-relaunches-uncharged | restart_generation.qnt | rg_conf | run `restart_of_exhausted_workload_relaunches_uncharged` | evaluator | run | holds | holds | PASS | 1 | 62.2 | 0.0 | 62.2 |  |
| rg-run-generation-replacement-forgives-predecessor-failure | restart_generation.qnt | rg_conf | run `generation_replacement_forgives_predecessor_failure` | evaluator | run | holds | holds | PASS | 1 | 64.0 | 0.0 | 64.0 |  |
| rg-run-persistent-prelaunch-failure-ends-in-backoff-exhausted | restart_generation.qnt | rg_conf | run `persistent_prelaunch_failure_ends_in_backoff_exhausted` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| rg-run-transient-prelaunch-failure-recovers | restart_generation.qnt | rg_conf | run `transient_prelaunch_failure_recovers` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| rg-run-admission-refusal-leaves-no-row-and-waits-for-capacity | restart_generation.qnt | rg_conf | run `admission_refusal_leaves_no_row_and_waits_for_capacity` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| rg-run-restart-of-completed-job-does-nothing-and-issues-no-id | restart_generation.qnt | rg_conf_job | run `restart_of_completed_job_does_nothing_and_issues_no_id` | evaluator | run | holds | holds | PASS | 1 | 34.6 | 0.0 | 34.6 |  |
| rg-run-resume-of-stopped-job-does-nothing-and-issues-no-id | restart_generation.qnt | rg_conf_job | run `resume_of_stopped_job_does_nothing_and_issues_no_id` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| rg-run-crash-restart-abandoned-by-operator-restart-forgives-the-crash | restart_generation.qnt | rg_conf | run `crash_restart_abandoned_by_operator_restart_forgives_the_crash` | evaluator | run | holds | holds | PASS | 1 | 24.4 | 0.0 | 24.4 |  |
| rg-run-consecutive-abandoned-launches-charge-the-crash-once | restart_generation.qnt | rg_conf | run `consecutive_abandoned_launches_charge_the_crash_once` | evaluator | run | holds | holds | PASS | 1 | 4.9 | 0.0 | 4.9 |  |

## Inputs (sha256)

- `checks.toml` `ad6cfcf76c63d7afe1ee7a0f565f5d07329608a6a98f9a06ac9c52da02c3a119`
- `hazard/restart_generation_hazards.qnt` `3eca02f4a2597fcc1e66ac2b65344770223aeb4e2792efd161106727abdb7a94`
- `restart_budget.qnt` `1dd686c4e07b3c3509848f98be20023aca4d66eb684fe53a654cf58199302f07`
- `restart_generation.qnt` `f3b7cfbd5f88d5e9c8c6bc2bf1ba264703a5128c55846922aba90488ec33d88e`
