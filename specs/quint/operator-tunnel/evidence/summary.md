# Quint evidence — `operator-tunnel`

Written by `cargo xtask quint check --subsystem operator-tunnel --record`; do not edit. `cargo xtask quint verify-evidence --subsystem operator-tunnel` checks it against the specs.

| | |
|---|---|
| Result | 21 of 21 check(s) matched `expect` |
| Run | `3780563-1796089378.947`, 2026-12-01T01:42:58.946532864Z → 2026-12-01T01:43:33.976211712Z |
| Jobs | 16 |
| Git | `93c5b93fd86481382a3d6abac2d828ed3bd9d8fa` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-38-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| tunnel-safety | tunnel_session.qnt | tunnel_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 14.4 | 0.0 | 14.4 |  |
| tunnel-decoupled-progress | tunnel_session.qnt | tunnel_ok | temporal `DecoupledProgress` | tlc | exhaustive | holds | holds | PASS | 1 | 16.0 | 0.0 | 16.0 |  |
| tunnel-drain-progress | tunnel_session.qnt | tunnel_ok | temporal `DrainProgress` | tlc | exhaustive | holds | holds | PASS | 1 | 20.7 | 0.0 | 20.7 |  |
| tunnel-hazard-dd3-eager-end | hazard/tunnel_hazards.qnt | tunnel_bugEagerEnd | invariant `CompletedNeedsBoth` | tlc | exhaustive | violation | violation | PASS | 1 | 14.0 | 0.0 | 14.0 | [traces/tunnel-hazard-dd3-eager-end.txt](traces/tunnel-hazard-dd3-eager-end.txt) [traces/tunnel-hazard-dd3-eager-end.tlc.txt](traces/tunnel-hazard-dd3-eager-end.tlc.txt) |
| tunnel-hazard-dd4-serial-relay | hazard/tunnel_hazards.qnt | tunnel_bugSerialRelay | temporal `DecoupledProgress` | tlc | exhaustive | violation | violation | PASS | 1 | 15.9 | 0.0 | 15.9 | [traces/tunnel-hazard-dd4-serial-relay.txt](traces/tunnel-hazard-dd4-serial-relay.txt) [traces/tunnel-hazard-dd4-serial-relay.tlc.txt](traces/tunnel-hazard-dd4-serial-relay.tlc.txt) |
| tunnel-hazard-dd6-dial-by-address | hazard/tunnel_hazards.qnt | tunnel_bugDialByAddr | invariant `NoWrongInstance` | tlc | exhaustive | violation | violation | PASS | 1 | 12.4 | 0.0 | 12.4 | [traces/tunnel-hazard-dd6-dial-by-address.txt](traces/tunnel-hazard-dd6-dial-by-address.txt) [traces/tunnel-hazard-dd6-dial-by-address.tlc.txt](traces/tunnel-hazard-dd6-dial-by-address.tlc.txt) |
| tunnel-hazard-dd8-no-cancel | hazard/tunnel_hazards.qnt | tunnel_bugNoCancel | temporal `DrainProgress` | tlc | exhaustive | violation | violation | PASS | 1 | 15.9 | 0.0 | 15.9 | [traces/tunnel-hazard-dd8-no-cancel.txt](traces/tunnel-hazard-dd8-no-cancel.txt) [traces/tunnel-hazard-dd8-no-cancel.tlc.txt](traces/tunnel-hazard-dd8-no-cancel.tlc.txt) |
| tunnel-hazard-dd10-first-event-cause | hazard/tunnel_hazards.qnt | tunnel_bugFirstEventCause | invariant `EndOnceAndTruthful` | tlc | exhaustive | violation | violation | PASS | 1 | 12.7 | 0.0 | 12.7 | [traces/tunnel-hazard-dd10-first-event-cause.txt](traces/tunnel-hazard-dd10-first-event-cause.txt) [traces/tunnel-hazard-dd10-first-event-cause.tlc.txt](traces/tunnel-hazard-dd10-first-event-cause.tlc.txt) |
| tunnel-run-bulk-both-ways-completes | tunnel_session.qnt | tunnel_conf | run `bulk_both_ways_completes` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| tunnel-run-client-half-close-first | tunnel_session.qnt | tunnel_conf | run `client_half_close_first` | evaluator | run | holds | holds | PASS | 1 | 3.8 | 0.0 | 3.8 |  |
| tunnel-run-guest-half-close-first | tunnel_session.qnt | tunnel_conf | run `guest_half_close_first` | evaluator | run | holds | holds | PASS | 1 | 3.3 | 0.0 | 3.3 |  |
| tunnel-run-guest-reset-mid-transfer | tunnel_session.qnt | tunnel_conf | run `guest_reset_mid_transfer` | evaluator | run | holds | holds | PASS | 1 | 3.3 | 0.0 | 3.3 |  |
| tunnel-run-service-stop-mid-transfer | tunnel_session.qnt | tunnel_conf | run `service_stop_mid_transfer` | evaluator | run | holds | holds | PASS | 1 | 3.8 | 0.0 | 3.8 |  |
| tunnel-run-service-stop-idle-session | tunnel_session.qnt | tunnel_conf | run `service_stop_idle_session` | evaluator | run | holds | holds | PASS | 1 | 3.8 | 0.0 | 3.8 |  |
| tunnel-run-serve-shutdown-mid-transfer | tunnel_session.qnt | tunnel_conf | run `serve_shutdown_mid_transfer` | evaluator | run | holds | holds | PASS | 1 | 3.8 | 0.0 | 3.8 |  |
| tunnel-run-serve-shutdown-client-stalled | tunnel_session.qnt | tunnel_conf | run `serve_shutdown_client_stalled` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| tunnel-run-replaced-between-select-and-dial | tunnel_session.qnt | tunnel_conf | run `replaced_between_select_and_dial` | evaluator | run | holds | holds | PASS | 1 | 3.8 | 0.0 | 3.8 |  |
| tunnel-run-early-responder-no-reader | tunnel_session.qnt | tunnel_conf | run `early_responder_no_reader` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| tunnel-run-capacity-refused-before-101 | tunnel_session.qnt | tunnel_conf | run `capacity_refused_before_101` | evaluator | run | holds | holds | PASS | 1 | 3.8 | 0.0 | 3.8 |  |
| tunnel-run-client-vanishes-mid-dial | tunnel_session.qnt | tunnel_conf | run `client_vanishes_mid_dial` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| tunnel-run-shutdown-cancels-dial-in-flight | tunnel_session.qnt | tunnel_conf | run `shutdown_cancels_dial_in_flight` | evaluator | run | holds | holds | PASS | 1 | 3.8 | 0.0 | 3.8 |  |

## Inputs (sha256)

- `checks.toml` `cfac4c6a26576490c59f8c1044b599b8aabd090854994353dc790d19c63ef176`
- `hazard/tunnel_hazards.qnt` `48dc431e7d1adbaf2708ce87a2a3a7f4616a1a9d178cb0429d02704bf79de0dd`
- `tunnel_session.qnt` `59342d7e789d640df8ebccfceedbdb8de129c30a508da5207eb972dc718aff04`
