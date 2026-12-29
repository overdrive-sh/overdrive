# Quint evidence — `random-allocation-identity`

Written by `cargo xtask quint check --subsystem random-allocation-identity --record`; do not edit. `cargo xtask quint verify-evidence --subsystem random-allocation-identity` checks it against the specs.

| | |
|---|---|
| Result | 8 of 8 check(s) matched `expect` |
| Run | `2541355-1798505660.720`, 2026-12-29T00:54:20.719900416Z → 2026-12-29T00:54:43.463592448Z |
| Jobs | 64 |
| Git | `6458e76965ea7bbe6083c52f460fe9d61f9efbe4` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| raid-safety | random_allocation_identity.qnt | raid_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 22.3 | 0.0 | 22.3 |  |
| raid-hazard-nonce-reused-across-crash | hazard/random_allocation_identity_hazards.qnt | raid_bugNonceReusedAcrossCrash | invariant `UniqueIds` | tlc | exhaustive | violation | violation | PASS | 1 | 9.4 | 0.0 | 9.4 | [traces/raid-hazard-nonce-reused-across-crash.txt](traces/raid-hazard-nonce-reused-across-crash.txt) [traces/raid-hazard-nonce-reused-across-crash.tlc.txt](traces/raid-hazard-nonce-reused-across-crash.tlc.txt) |
| raid-hazard-current-by-id-order | hazard/random_allocation_identity_hazards.qnt | raid_bugCurrentByIdOrder | invariant `CurrentIsHighestOrdinal` | tlc | exhaustive | violation | violation | PASS | 1 | 8.6 | 0.0 | 8.6 | [traces/raid-hazard-current-by-id-order.txt](traces/raid-hazard-current-by-id-order.txt) [traces/raid-hazard-current-by-id-order.tlc.txt](traces/raid-hazard-current-by-id-order.tlc.txt) |
| raid-hazard-floor-ignored-by-mint | hazard/random_allocation_identity_hazards.qnt | raid_bugFloorIgnoredByMint | invariant `MintAboveFloor` | tlc | exhaustive | violation | violation | PASS | 1 | 9.1 | 0.0 | 9.1 | [traces/raid-hazard-floor-ignored-by-mint.txt](traces/raid-hazard-floor-ignored-by-mint.txt) [traces/raid-hazard-floor-ignored-by-mint.tlc.txt](traces/raid-hazard-floor-ignored-by-mint.tlc.txt) |
| raid-run-crash-loop-ordinals-ascend | random_allocation_identity.qnt | raid_conf_main | run `CrashLoopOrdinalsAscend` | evaluator | run | holds | holds | PASS | 1 | 3.4 | 0.0 | 3.4 |  |
| raid-run-crash-after-view-write-before-row-reissues | random_allocation_identity.qnt | raid_conf_main | run `CrashAfterViewWriteBeforeRowReissues` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| raid-run-crash-after-first-row-keeps-current | random_allocation_identity.qnt | raid_conf_main | run `CrashAfterFirstRowKeepsCurrent` | evaluator | run | holds | holds | PASS | 1 | 3.4 | 0.0 | 3.4 |  |
| raid-run-redeclare-continues-above-floor | random_allocation_identity.qnt | raid_conf_main | run `RedeclareContinuesAboveFloor` | evaluator | run | holds | holds | PASS | 1 | 3.4 | 0.0 | 3.4 |  |

## Inputs (sha256)

- `checks.toml` `6c8843118b332c63fbddbb3ff258f8206b1e66d7843367a725ca7ee69b5c81c9`
- `hazard/random_allocation_identity_hazards.qnt` `5d4b08a0660fc08e732e8abe18aee3232f3ded9ea4935443d7854db008c1cabe`
- `random_allocation_identity.qnt` `35cd6429bbbb5fa74101e27db1f52c8314a7e928b248a14ae00bb1e4349598f7`
