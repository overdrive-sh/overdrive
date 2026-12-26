# Quint evidence — `random-allocation-identity`

Written by `cargo xtask quint check --subsystem random-allocation-identity --record`; do not edit. `cargo xtask quint verify-evidence --subsystem random-allocation-identity` checks it against the specs.

| | |
|---|---|
| Result | 13 of 13 check(s) matched `expect` |
| Run | `1549843-1798241922.626`, 2026-12-25T23:38:42.625950464Z → 2026-12-25T23:40:10.600554752Z |
| Jobs | 64 |
| Git | `b525ba4f1fd1da32befa7253c7ddef56903c0717` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| raid-unique-ids | random_allocation_identity.qnt | raid_main | invariant `UniqueIds` | tlc | exhaustive | holds | holds | PASS | 1 | 81.6 | 0.0 | 81.6 |  |
| raid-ordinals-unique-in-incarnation | random_allocation_identity.qnt | raid_main | invariant `OrdinalsUniqueInIncarnation` | tlc | exhaustive | holds | holds | PASS | 1 | 87.3 | 0.0 | 87.3 |  |
| raid-current-is-highest-ordinal | random_allocation_identity.qnt | raid_main | invariant `CurrentIsHighestOrdinal` | tlc | exhaustive | holds | holds | PASS | 1 | 77.4 | 0.0 | 77.4 |  |
| raid-mint-above-floor | random_allocation_identity.qnt | raid_main | invariant `MintAboveFloor` | tlc | exhaustive | holds | holds | PASS | 1 | 78.7 | 0.0 | 78.7 |  |
| raid-no-second-live-successor | random_allocation_identity.qnt | raid_main | invariant `NoSecondLiveSuccessor` | tlc | exhaustive | holds | holds | PASS | 1 | 80.8 | 0.0 | 80.8 |  |
| raid-hazard-id-from-ordinal | hazard/random_allocation_identity_hazards.qnt | raid_bugIdFromOrdinal | invariant `UniqueIds` | tlc | exhaustive | violation | violation | PASS | 1 | 11.7 | 0.0 | 11.7 | [traces/raid-hazard-id-from-ordinal.txt](traces/raid-hazard-id-from-ordinal.txt) [traces/raid-hazard-id-from-ordinal.tlc.txt](traces/raid-hazard-id-from-ordinal.tlc.txt) |
| raid-hazard-nonce-reused-across-crash | hazard/random_allocation_identity_hazards.qnt | raid_bugNonceReusedAcrossCrash | invariant `UniqueIds` | tlc | exhaustive | violation | violation | PASS | 1 | 11.5 | 0.0 | 11.5 | [traces/raid-hazard-nonce-reused-across-crash.txt](traces/raid-hazard-nonce-reused-across-crash.txt) [traces/raid-hazard-nonce-reused-across-crash.tlc.txt](traces/raid-hazard-nonce-reused-across-crash.tlc.txt) |
| raid-hazard-current-by-id-order | hazard/random_allocation_identity_hazards.qnt | raid_bugCurrentByIdOrder | invariant `CurrentIsHighestOrdinal` | tlc | exhaustive | violation | violation | PASS | 1 | 12.2 | 0.0 | 12.2 | [traces/raid-hazard-current-by-id-order.txt](traces/raid-hazard-current-by-id-order.txt) [traces/raid-hazard-current-by-id-order.tlc.txt](traces/raid-hazard-current-by-id-order.tlc.txt) |
| raid-hazard-floor-ignored-by-mint | hazard/random_allocation_identity_hazards.qnt | raid_bugFloorIgnoredByMint | invariant `MintAboveFloor` | tlc | exhaustive | violation | violation | PASS | 1 | 12.2 | 0.0 | 12.2 | [traces/raid-hazard-floor-ignored-by-mint.txt](traces/raid-hazard-floor-ignored-by-mint.txt) [traces/raid-hazard-floor-ignored-by-mint.tlc.txt](traces/raid-hazard-floor-ignored-by-mint.tlc.txt) |
| raid-run-crash-loop-ordinals-ascend | random_allocation_identity.qnt | raid_conf_main | run `CrashLoopOrdinalsAscend` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| raid-run-crash-after-view-write-before-row-reissues | random_allocation_identity.qnt | raid_conf_main | run `CrashAfterViewWriteBeforeRowReissues` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| raid-run-crash-after-first-row-keeps-current | random_allocation_identity.qnt | raid_conf_main | run `CrashAfterFirstRowKeepsCurrent` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| raid-run-redeclare-continues-above-floor | random_allocation_identity.qnt | raid_conf_main | run `RedeclareContinuesAboveFloor` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |

## Inputs (sha256)

- `checks.toml` `728d0fdb26b68fa4424864be913e7da882105f30c72aa28b400efd794258b1e2`
- `hazard/random_allocation_identity_hazards.qnt` `32934e8ec9d2171c1910032c07b8d435453ac72a06ece9fd38770c5f0e7af7dd`
- `random_allocation_identity.qnt` `3b10ae2f2c5187e43740363c34192eae3efac30f8429c99f4e30819a18421230`
