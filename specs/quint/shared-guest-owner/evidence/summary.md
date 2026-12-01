# Quint evidence — `shared-guest-owner`

Written by `cargo xtask quint check --subsystem shared-guest-owner --record`; do not edit. `cargo xtask quint verify-evidence --subsystem shared-guest-owner` checks it against the specs.

| | |
|---|---|
| Result | 21 of 21 check(s) matched `expect` |
| Run | `617988-1796122930.815`, 2026-12-01T11:02:10.815194368Z → 2026-12-01T11:02:50.181816576Z |
| Jobs | 16 |
| Git | `82b5bcafe95e2812a361cc288e159b6787bbf421` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-38-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| guest-safety-tlc | shared_guest.qnt | guest_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 9.6 | 0.0 | 9.6 |  |
| guest-every-client-terminates | shared_guest.qnt | guest_ok | temporal `EveryClientTerminates` | tlc | exhaustive | holds | holds | PASS | 1 | 17.2 | 0.0 | 17.2 |  |
| guest-hazard-owner | hazard/guest_hazards.qnt | guest_bugNoLock | invariant `I_OWNER_UNIQUE` | tlc | exhaustive | violation | violation | PASS | 1 | 10.9 | 0.0 | 10.9 | [traces/guest-hazard-owner.txt](traces/guest-hazard-owner.txt) [traces/guest-hazard-owner.tlc.txt](traces/guest-hazard-owner.tlc.txt) |
| guest-hazard-serial | hazard/guest_hazards.qnt | guest_bugNoSerial | invariant `I_SERIAL` | tlc | exhaustive | violation | violation | PASS | 1 | 10.6 | 0.0 | 10.6 | [traces/guest-hazard-serial.txt](traces/guest-hazard-serial.txt) [traces/guest-hazard-serial.tlc.txt](traces/guest-hazard-serial.tlc.txt) |
| guest-hazard-taint | hazard/guest_hazards.qnt | guest_bugNoTaint | invariant `I_NO_REUSE` | tlc | exhaustive | violation | violation | PASS | 1 | 10.1 | 0.0 | 10.1 | [traces/guest-hazard-taint.txt](traces/guest-hazard-taint.txt) [traces/guest-hazard-taint.tlc.txt](traces/guest-hazard-taint.tlc.txt) |
| guest-hazard-orphan | hazard/guest_hazards.qnt | guest_bugOrphan | invariant `I_NO_ORPHAN` | tlc | exhaustive | violation | violation | PASS | 1 | 10.1 | 0.0 | 10.1 | [traces/guest-hazard-orphan.txt](traces/guest-hazard-orphan.txt) [traces/guest-hazard-orphan.tlc.txt](traces/guest-hazard-orphan.tlc.txt) |
| guest-hazard-detach | hazard/guest_hazards.qnt | guest_bugCancelOnDisconnect | invariant `I_SERIAL` | tlc | exhaustive | violation | violation | PASS | 1 | 10.4 | 0.0 | 10.4 | [traces/guest-hazard-detach.txt](traces/guest-hazard-detach.txt) [traces/guest-hazard-detach.tlc.txt](traces/guest-hazard-detach.tlc.txt) |
| guest-hazard-bound | hazard/guest_hazards.qnt | guest_bugNoBound | temporal `EveryClientTerminates` | tlc | exhaustive | violation | violation | PASS | 1 | 13.5 | 0.0 | 13.5 | [traces/guest-hazard-bound.txt](traces/guest-hazard-bound.txt) [traces/guest-hazard-bound.tlc.txt](traces/guest-hazard-bound.tlc.txt) |
| guest-hazard-idle | hazard/guest_hazards.qnt | guest_bugIdleAnyTime | invariant `I_IDLE_NO_LOSS` | tlc | exhaustive | violation | violation | PASS | 1 | 11.7 | 0.0 | 11.7 | [traces/guest-hazard-idle.txt](traces/guest-hazard-idle.txt) [traces/guest-hazard-idle.tlc.txt](traces/guest-hazard-idle.tlc.txt) |
| guest-run-happy-path-three-clients-share-one-guest | shared_guest.qnt | guest_conf | run `happy_path_three_clients_share_one_guest` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| guest-run-failure-then-replacement-guest | shared_guest.qnt | guest_conf | run `failure_then_replacement_guest` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| guest-run-guest-lost-mid-exec-then-replacement | shared_guest.qnt | guest_conf | run `guest_lost_mid_exec_then_replacement` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| guest-run-disconnect-while-running-next-waits | shared_guest.qnt | guest_conf | run `disconnect_while_running_next_waits` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| guest-run-disconnect-while-queued-is-removed | shared_guest.qnt | guest_conf | run `disconnect_while_queued_is_removed` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| guest-run-boot-failure-then-retry-boot-on-next-attach | shared_guest.qnt | guest_conf | run `boot_failure_then_retry_boot_on_next_attach` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| guest-run-exec-bound-discards-guest-and-replies-bound | shared_guest.qnt | guest_conf | run `exec_bound_discards_guest_and_replies_bound` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| guest-run-idle-exit-only-when-empty | shared_guest.qnt | guest_conf | run `idle_exit_only_when_empty` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| guest-run-concurrent-first-arrival-one-owner | shared_guest.qnt | guest_ok | run `concurrent_first_arrival_one_owner` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| guest-run-owner-crash-then-new-owner-elected | shared_guest.qnt | guest_ok | run `owner_crash_then_new_owner_elected` | evaluator | run | holds | holds | PASS | 1 | 2.0 | 0.0 | 2.0 |  |
| guest-hazard-boot-bound | hazard/guest_hazards.qnt | guest_bugNoBootBound | temporal `EveryClientTerminates` | tlc | exhaustive | violation | violation | PASS | 1 | 12.9 | 0.0 | 12.9 | [traces/guest-hazard-boot-bound.txt](traces/guest-hazard-boot-bound.txt) [traces/guest-hazard-boot-bound.tlc.txt](traces/guest-hazard-boot-bound.tlc.txt) |
| guest-hazard-elect-bound | hazard/guest_hazards.qnt | guest_bugNoElectBound | temporal `EveryClientTerminates` | tlc | exhaustive | violation | violation | PASS | 1 | 13.7 | 0.0 | 13.7 | [traces/guest-hazard-elect-bound.txt](traces/guest-hazard-elect-bound.txt) [traces/guest-hazard-elect-bound.tlc.txt](traces/guest-hazard-elect-bound.tlc.txt) |

## Inputs (sha256)

- `checks.toml` `d23ad71a5298da3c189f71327902a0184979878d3edb607921043ba5d0de2114`
- `hazard/guest_hazards.qnt` `fc3cbe727d74f9edbf952e7fb4ffbee301fbb62f4cf0e60488307c972bae7cce`
- `shared_guest.qnt` `4571492199392a5a1b65b195061f52ce2aac4a1b5f1ee75a4dd4b1570f891dee`
