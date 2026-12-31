# Quint evidence — `terminal-alloc-retirement`

Written by `cargo xtask quint check --subsystem terminal-alloc-retirement --record`; do not edit. `cargo xtask quint verify-evidence --subsystem terminal-alloc-retirement` checks it against the specs.

| | |
|---|---|
| Result | 20 of 20 check(s) matched `expect` |
| Run | `360504-1798758242.607`, 2026-12-31T23:04:02.607300096Z → 2026-12-31T23:06:27.182488576Z |
| Jobs | 64 |
| Git | `7510f2fbd1f0185eb21457e1af8064862dc46301` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| tar-safety | terminal_alloc.qnt | tar_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 144.1 | 0.0 | 144.1 |  |
| tar-live-rows-bounded-eventually | terminal_alloc.qnt | tar_live | temporal `rowsBoundedEventually` | tlc | exhaustive | holds | holds | PASS | 1 | 25.3 | 0.0 | 25.3 |  |
| tar-hazard-late-probe-creates-row | hazard/terminal_alloc_hazards.qnt | tar_bugLateProbeCreatesRow | invariant `NoResurrection` | tlc | exhaustive | violation | violation | PASS | 1 | 17.9 | 0.0 | 17.9 | [traces/tar-hazard-late-probe-creates-row.txt](traces/tar-hazard-late-probe-creates-row.txt) [traces/tar-hazard-late-probe-creates-row.tlc.txt](traces/tar-hazard-late-probe-creates-row.tlc.txt) |
| tar-hazard-supersede-creates-row | hazard/terminal_alloc_hazards.qnt | tar_bugSupersedeCreatesRow | invariant `NoResurrection` | tlc | exhaustive | violation | violation | PASS | 1 | 18.6 | 0.0 | 18.6 | [traces/tar-hazard-supersede-creates-row.txt](traces/tar-hazard-supersede-creates-row.txt) [traces/tar-hazard-supersede-creates-row.tlc.txt](traces/tar-hazard-supersede-creates-row.tlc.txt) |
| tar-hazard-retire-ignores-holder | hazard/terminal_alloc_hazards.qnt | tar_bugRetireIgnoresHolder | invariant `LeaseSafety` | tlc | exhaustive | violation | violation | PASS | 1 | 17.6 | 0.0 | 17.6 | [traces/tar-hazard-retire-ignores-holder.txt](traces/tar-hazard-retire-ignores-holder.txt) [traces/tar-hazard-retire-ignores-holder.tlc.txt](traces/tar-hazard-retire-ignores-holder.tlc.txt) |
| tar-hazard-retire-count-basis | hazard/terminal_alloc_hazards.qnt | tar_bugRetireCountBasis | invariant `DecisionPreserved` | tlc | exhaustive | violation | violation | PASS | 1 | 18.1 | 0.0 | 18.1 | [traces/tar-hazard-retire-count-basis.txt](traces/tar-hazard-retire-count-basis.txt) [traces/tar-hazard-retire-count-basis.tlc.txt](traces/tar-hazard-retire-count-basis.tlc.txt) |
| tar-hazard-prune-hydrated-key | hazard/terminal_alloc_hazards.qnt | tar_bugPruneHydratedKey | invariant `DedupHeldWhileHydrated` | tlc | exhaustive | violation | violation | PASS | 1 | 17.3 | 0.0 | 17.3 | [traces/tar-hazard-prune-hydrated-key.txt](traces/tar-hazard-prune-hydrated-key.txt) [traces/tar-hazard-prune-hydrated-key.tlc.txt](traces/tar-hazard-prune-hydrated-key.tlc.txt) |
| tar-hazard-complete-before-retire | hazard/terminal_alloc_hazards.qnt | tar_bugCompleteBeforeRetire | invariant `DeletedHoldsNoRows` | tlc | exhaustive | violation | violation | PASS | 1 | 18.1 | 0.0 | 18.1 | [traces/tar-hazard-complete-before-retire.txt](traces/tar-hazard-complete-before-retire.txt) [traces/tar-hazard-complete-before-retire.tlc.txt](traces/tar-hazard-complete-before-retire.tlc.txt) |
| tar-hazard-retire-drops-failure-count | hazard/terminal_alloc_hazards.qnt | tar_bugRetireDropsFailureCount | invariant `SvidFailuresConserved` | tlc | exhaustive | violation | violation | PASS | 1 | 19.1 | 0.0 | 19.1 | [traces/tar-hazard-retire-drops-failure-count.txt](traces/tar-hazard-retire-drops-failure-count.txt) [traces/tar-hazard-retire-drops-failure-count.tlc.txt](traces/tar-hazard-retire-drops-failure-count.tlc.txt) |
| tar-run-crash-loop-retires-superseded | terminal_alloc.qnt | tar_conf_main | run `CrashLoopRetiresSuperseded` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-late-probe-write-dropped | terminal_alloc.qnt | tar_conf_main | run `LateProbeWriteDropped` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| tar-run-late-observer-write-dropped | terminal_alloc.qnt | tar_main | run `LateObserverWriteDropped` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-lease-holder-stays-then-retires | terminal_alloc.qnt | tar_conf_main | run `LeaseHolderStaysThenRetires` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| tar-run-crash-after-persist-orphan-key-pruned | terminal_alloc.qnt | tar_main | run `CrashAfterPersistOrphanKeyPruned` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| tar-run-service-view-pruned-after-retire | terminal_alloc.qnt | tar_conf_main | run `ServiceViewPrunedAfterRetire` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| tar-run-delete-retires-before-deleted | terminal_alloc.qnt | tar_conf_main | run `DeleteRetiresBeforeDeleted` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-delete-waits-for-lease | terminal_alloc.qnt | tar_conf_main | run `DeleteWaitsForLease` | evaluator | run | holds | holds | PASS | 1 | 4.1 | 0.0 | 4.1 |  |
| tar-run-redeploy-starts-at-ordinal-one | terminal_alloc.qnt | tar_conf_main | run `RedeployStartsAtOrdinalOne` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| tar-run-count-basis-retained | terminal_alloc.qnt | tar_conf_main | run `CountBasisRetained` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-retire-folds-failure-count | terminal_alloc.qnt | tar_conf_main | run `RetireFoldsFailureCount` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |

## Inputs (sha256)

- `checks.toml` `4448e18136b87a833463704cad165f25cf33e4768ffd6a0a3336124c7c86b794`
- `hazard/terminal_alloc_hazards.qnt` `60653202b7fcd3824246df8e15883064f84d4447f388ea7e1b9c929a98ebcf81`
- `terminal_alloc.qnt` `bcddb8138d5e4c24c45d09cbdae122283db5018415773fcec4bb8556f4945006`
