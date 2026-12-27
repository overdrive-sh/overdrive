# Quint evidence — `node-local-volume`

Written by `cargo xtask quint check --subsystem node-local-volume --record`; do not edit. `cargo xtask quint verify-evidence --subsystem node-local-volume` checks it against the specs.

| | |
|---|---|
| Result | 22 of 22 check(s) matched `expect` |
| Run | `4006095-1798377589.759`, 2026-12-27T13:19:49.758748416Z → 2026-12-27T14:18:11.247643904Z |
| Jobs | 64 |
| Git | `8618a58d569787fd27bed0889b72840bda280ad4` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| vol-safety-tlc | node_volume.qnt | vol_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 1646.1 | 0.0 | 1646.1 |  |
| vol-safety-boot-tlc | node_volume.qnt | vol_ok_boot | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 3501.0 | 0.0 | 3501.0 |  |
| vol-live-start | node_volume.qnt | vol_live_start | temporal `EveryStartLiveness` | tlc | exhaustive | holds | holds | PASS | 1 | 160.2 | 0.0 | 160.2 |  |
| vol-hazard-wait | hazard/volume_hazards.qnt | vol_bugNoWait | invariant `I_NO_DRAIN_FAILURE_CHARGES_BUDGET` | tlc | exhaustive | violation | violation | PASS | 1 | 30.4 | 0.0 | 30.4 | [traces/vol-hazard-wait.txt](traces/vol-hazard-wait.txt) [traces/vol-hazard-wait.tlc.txt](traces/vol-hazard-wait.tlc.txt) |
| vol-hazard-boot-deadline | hazard/volume_hazards.qnt | vol_bugNoBootDeadline | temporal `StartLiveness` | tlc | exhaustive | violation | violation | PASS | 1 | 36.6 | 0.0 | 36.6 | [traces/vol-hazard-boot-deadline.txt](traces/vol-hazard-boot-deadline.txt) [traces/vol-hazard-boot-deadline.tlc.txt](traces/vol-hazard-boot-deadline.tlc.txt) |
| vol-hazard-claim-bound | hazard/volume_hazards.qnt | vol_bugNoClaimBound | temporal `ReplacementLiveness` | tlc | exhaustive | violation | violation | PASS | 1 | 96.1 | 0.0 | 96.1 | [traces/vol-hazard-claim-bound.txt](traces/vol-hazard-claim-bound.txt) [traces/vol-hazard-claim-bound.tlc.txt](traces/vol-hazard-claim-bound.tlc.txt) |
| vol-hazard-ensure | hazard/volume_hazards.qnt | vol_bugRecreate | invariant `I_VD9` | tlc | exhaustive | violation | violation | PASS | 1 | 31.7 | 0.0 | 31.7 | [traces/vol-hazard-ensure.txt](traces/vol-hazard-ensure.txt) [traces/vol-hazard-ensure.tlc.txt](traces/vol-hazard-ensure.tlc.txt) |
| vol-hazard-stop | hazard/volume_hazards.qnt | vol_bugStopDeletes | invariant `I_STOP_KEEPS_VOLUME` | tlc | exhaustive | violation | violation | PASS | 1 | 31.2 | 0.0 | 31.2 | [traces/vol-hazard-stop.txt](traces/vol-hazard-stop.txt) [traces/vol-hazard-stop.tlc.txt](traces/vol-hazard-stop.tlc.txt) |
| vol-hazard-interrupt | hazard/volume_hazards.qnt | vol_bugNoInterrupt | invariant `I_SUPERSEDE_ABANDONS_WAITS` | tlc | exhaustive | violation | violation | PASS | 1 | 31.7 | 0.0 | 31.7 | [traces/vol-hazard-interrupt.txt](traces/vol-hazard-interrupt.txt) [traces/vol-hazard-interrupt.tlc.txt](traces/vol-hazard-interrupt.tlc.txt) |
| vol-run-happy-path-deploy-to-running | node_volume.qnt | vol_conf | run `happy_path_deploy_to_running` | evaluator | run | holds | holds | PASS | 1 | 7.2 | 0.0 | 7.2 |  |
| vol-run-restart-waits-for-drain-then-attaches | node_volume.qnt | vol_conf | run `restart_waits_for_drain_then_attaches` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| vol-run-stop-keeps-volume-and-restart-reattaches | node_volume.qnt | vol_conf | run `stop_keeps_volume_and_restart_reattaches` | evaluator | run | holds | holds | PASS | 1 | 6.2 | 0.0 | 6.2 |  |
| vol-run-crash-after-create-before-attach-reuses-volume | node_volume.qnt | vol_conf | run `crash_after_create_before_attach_reuses_volume` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |
| vol-run-node-reboot-reactivates-and-data-survives | node_volume.qnt | vol_conf | run `node_reboot_reactivates_and_data_survives` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| vol-run-launch-bound-exceeded-fails-typed-and-charges-budget | node_volume.qnt | vol_conf | run `launch_bound_exceeded_fails_typed_and_charges_budget` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| vol-run-restart-of-failed-row-forgives-the-failure | node_volume.qnt | vol_conf | run `restart_of_failed_row_forgives_the_failure` | evaluator | run | holds | holds | PASS | 1 | 95.1 | 0.0 | 95.1 |  |
| vol-run-no-space-fails-typed-and-never-attaches | node_volume.qnt | vol_conf | run `no_space_fails_typed_and_never_attaches` | evaluator | run | holds | holds | PASS | 1 | 6.8 | 0.0 | 6.8 |  |
| vol-run-store-absent-fails-typed-and-never-attaches | node_volume.qnt | vol_conf | run `store_absent_fails_typed_and_never_attaches` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |
| vol-run-superseded-launch-result-discarded | node_volume.qnt | vol_conf | run `superseded_launch_result_discarded` | evaluator | run | holds | holds | PASS | 1 | 76.8 | 0.0 | 76.8 |  |
| vol-run-stop-during-boot-wait-terminates-vmm-and-keeps-volume | node_volume.qnt | vol_conf | run `stop_during_boot_wait_terminates_vmm_and_keeps_volume` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |
| vol-run-stop-during-ensure-lets-ensure-finish-then-abandons | node_volume.qnt | vol_conf | run `stop_during_ensure_lets_ensure_finish_then_abandons` | evaluator | run | holds | holds | PASS | 1 | 4.9 | 0.0 | 4.9 |  |
| vol-run-shutdown-abandons-every-launch-including-one-admitted-late | node_volume.qnt | vol_conf | run `shutdown_abandons_every_launch_including_one_admitted_late` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |

## Inputs (sha256)

- `../restart-generation/restart_budget.qnt` `1dd686c4e07b3c3509848f98be20023aca4d66eb684fe53a654cf58199302f07`
- `checks.toml` `a96efbf91c63da29902d14c46cb7a2759bc8a20ce4fe956e96f5c85270fc4eb1`
- `hazard/volume_hazards.qnt` `e58fdbf0252b93c201f477ce5e1fb142828c4b1bf221e71b6dbd824e764471cb`
- `node_volume.qnt` `4c91cc6fb88c07b1de3bd7bd9745a5fd906e97c5f0f0cd338fcbe9a4fbac0d01`
- `vol_trace.qnt` `088359c6205140e4f478ac043652caa7e4b4a4907c101cf4137b4729ac3a3165`
