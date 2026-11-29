# Quint evidence — `operator-tunnel`

Written by `cargo xtask quint check --subsystem operator-tunnel --record`; do not edit. `cargo xtask quint verify-evidence --subsystem operator-tunnel` checks it against the specs.

| | |
|---|---|
| Result | 19 of 19 check(s) matched `expect` |
| Run | `3213132-1795972071.546`, 2026-11-29T17:07:51.545928704Z → 2026-11-29T17:09:24.619196416Z |
| Jobs | 16 |
| Git | `1983e5d4dd7184246a0ab8f9c1aadc2af82effdd` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-38-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| tunnel-safety | tunnel_session.qnt | tunnel_ok | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 62.7 | 0.0 | 62.7 |  |
| tunnel-decoupled-progress | tunnel_session.qnt | tunnel_ok | temporal `DecoupledProgress` | tlc | exhaustive | holds | holds | PASS | 1 | 74.8 | 0.0 | 74.8 |  |
| tunnel-drain-progress | tunnel_session.qnt | tunnel_ok | temporal `DrainProgress` | tlc | exhaustive | holds | holds | PASS | 1 | 92.7 | 0.0 | 92.7 |  |
| tunnel-hazard-dd3-eager-end | hazard/tunnel_hazards.qnt | tunnel_bugEagerEnd | invariant `CompletedNeedsBoth` | tlc | exhaustive | violation | violation | PASS | 1 | 14.6 | 0.0 | 14.6 | [traces/tunnel-hazard-dd3-eager-end.txt](traces/tunnel-hazard-dd3-eager-end.txt) [traces/tunnel-hazard-dd3-eager-end.tlc.txt](traces/tunnel-hazard-dd3-eager-end.tlc.txt) |
| tunnel-hazard-dd4-serial-relay | hazard/tunnel_hazards.qnt | tunnel_bugSerialRelay | temporal `DecoupledProgress` | tlc | exhaustive | violation | violation | PASS | 1 | 17.1 | 0.0 | 17.1 | [traces/tunnel-hazard-dd4-serial-relay.txt](traces/tunnel-hazard-dd4-serial-relay.txt) [traces/tunnel-hazard-dd4-serial-relay.tlc.txt](traces/tunnel-hazard-dd4-serial-relay.tlc.txt) |
| tunnel-hazard-dd6-dial-by-address | hazard/tunnel_hazards.qnt | tunnel_bugDialByAddr | invariant `NoWrongInstance` | tlc | exhaustive | violation | violation | PASS | 1 | 15.2 | 0.0 | 15.2 | [traces/tunnel-hazard-dd6-dial-by-address.txt](traces/tunnel-hazard-dd6-dial-by-address.txt) [traces/tunnel-hazard-dd6-dial-by-address.tlc.txt](traces/tunnel-hazard-dd6-dial-by-address.tlc.txt) |
| tunnel-hazard-dd8-no-cancel | hazard/tunnel_hazards.qnt | tunnel_bugNoCancel | temporal `DrainProgress` | tlc | exhaustive | violation | violation | PASS | 1 | 15.8 | 0.0 | 15.8 | [traces/tunnel-hazard-dd8-no-cancel.txt](traces/tunnel-hazard-dd8-no-cancel.txt) [traces/tunnel-hazard-dd8-no-cancel.tlc.txt](traces/tunnel-hazard-dd8-no-cancel.tlc.txt) |
| tunnel-run-bulk-both-ways-completes | tunnel_session.qnt | tunnel_conf | run `bulk_both_ways_completes` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| tunnel-run-client-half-close-first | tunnel_session.qnt | tunnel_conf | run `client_half_close_first` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| tunnel-run-guest-half-close-first | tunnel_session.qnt | tunnel_conf | run `guest_half_close_first` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |
| tunnel-run-guest-reset-mid-transfer | tunnel_session.qnt | tunnel_conf | run `guest_reset_mid_transfer` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| tunnel-run-service-stop-mid-transfer | tunnel_session.qnt | tunnel_conf | run `service_stop_mid_transfer` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| tunnel-run-serve-shutdown-mid-transfer | tunnel_session.qnt | tunnel_conf | run `serve_shutdown_mid_transfer` | evaluator | run | holds | holds | PASS | 1 | 3.3 | 0.0 | 3.3 |  |
| tunnel-run-serve-shutdown-client-stalled | tunnel_session.qnt | tunnel_conf | run `serve_shutdown_client_stalled` | evaluator | run | holds | holds | PASS | 1 | 4.7 | 0.0 | 4.7 |  |
| tunnel-run-replaced-between-select-and-dial | tunnel_session.qnt | tunnel_conf | run `replaced_between_select_and_dial` | evaluator | run | holds | holds | PASS | 1 | 3.4 | 0.0 | 3.4 |  |
| tunnel-run-early-responder-no-reader | tunnel_session.qnt | tunnel_conf | run `early_responder_no_reader` | evaluator | run | holds | holds | PASS | 1 | 3.4 | 0.0 | 3.4 |  |
| tunnel-run-capacity-refused-before-101 | tunnel_session.qnt | tunnel_conf | run `capacity_refused_before_101` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| tunnel-run-client-vanishes-mid-dial | tunnel_session.qnt | tunnel_conf | run `client_vanishes_mid_dial` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| tunnel-run-shutdown-cancels-dial-in-flight | tunnel_session.qnt | tunnel_conf | run `shutdown_cancels_dial_in_flight` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |

## Inputs (sha256)

- `checks.toml` `39e4464855b5ac166327b8b6c188c3d421e97806e6c568858e8b277519ae66ce`
- `hazard/tunnel_hazards.qnt` `5d8ed43f281d9ceae741df9144aab24a54c9478d50697998c01ee1f4507359b7`
- `tunnel_session.qnt` `55f489bd68210dda32fd379b8aab7998c39f59fd83eee266851def0a580d7d04`
