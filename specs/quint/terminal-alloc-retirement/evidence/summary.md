# Quint evidence — `terminal-alloc-retirement`

Written by `cargo xtask quint check --subsystem terminal-alloc-retirement --record`; do not edit. `cargo xtask quint verify-evidence --subsystem terminal-alloc-retirement` checks it against the specs.

| | |
|---|---|
| Result | 20 of 20 check(s) matched `expect` |
| Run | `363257-1798759318.449`, 2026-12-31T23:21:58.448931072Z → 2026-12-31T23:24:23.933271808Z |
| Jobs | 64 |
| Git | `b58cc7727608fd975a665e683078a40ab7eddab3` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| tar-safety | terminal_alloc.qnt | tar_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 145.0 | 0.0 | 145.0 |  |
| tar-live-rows-bounded-eventually | terminal_alloc.qnt | tar_live | temporal `rowsBoundedEventually` | tlc | exhaustive | holds | holds | PASS | 1 | 26.0 | 0.0 | 26.0 |  |
| tar-hazard-late-probe-creates-row | hazard/terminal_alloc_hazards.qnt | tar_bugLateProbeCreatesRow | invariant `NoResurrection` | tlc | exhaustive | violation | violation | PASS | 1 | 18.7 | 0.0 | 18.7 | [traces/tar-hazard-late-probe-creates-row.txt](traces/tar-hazard-late-probe-creates-row.txt) [traces/tar-hazard-late-probe-creates-row.tlc.txt](traces/tar-hazard-late-probe-creates-row.tlc.txt) |
| tar-hazard-supersede-creates-row | hazard/terminal_alloc_hazards.qnt | tar_bugSupersedeCreatesRow | invariant `NoResurrection` | tlc | exhaustive | violation | violation | PASS | 1 | 19.2 | 0.0 | 19.2 | [traces/tar-hazard-supersede-creates-row.txt](traces/tar-hazard-supersede-creates-row.txt) [traces/tar-hazard-supersede-creates-row.tlc.txt](traces/tar-hazard-supersede-creates-row.tlc.txt) |
| tar-hazard-retire-ignores-holder | hazard/terminal_alloc_hazards.qnt | tar_bugRetireIgnoresHolder | invariant `LeaseSafety` | tlc | exhaustive | violation | violation | PASS | 1 | 17.9 | 0.0 | 17.9 | [traces/tar-hazard-retire-ignores-holder.txt](traces/tar-hazard-retire-ignores-holder.txt) [traces/tar-hazard-retire-ignores-holder.tlc.txt](traces/tar-hazard-retire-ignores-holder.tlc.txt) |
| tar-hazard-retire-count-basis | hazard/terminal_alloc_hazards.qnt | tar_bugRetireCountBasis | invariant `DecisionPreserved` | tlc | exhaustive | violation | violation | PASS | 1 | 17.7 | 0.0 | 17.7 | [traces/tar-hazard-retire-count-basis.txt](traces/tar-hazard-retire-count-basis.txt) [traces/tar-hazard-retire-count-basis.tlc.txt](traces/tar-hazard-retire-count-basis.tlc.txt) |
| tar-hazard-prune-hydrated-key | hazard/terminal_alloc_hazards.qnt | tar_bugPruneHydratedKey | invariant `DedupHeldWhileHydrated` | tlc | exhaustive | violation | violation | PASS | 1 | 18.2 | 0.0 | 18.2 | [traces/tar-hazard-prune-hydrated-key.txt](traces/tar-hazard-prune-hydrated-key.txt) [traces/tar-hazard-prune-hydrated-key.tlc.txt](traces/tar-hazard-prune-hydrated-key.tlc.txt) |
| tar-hazard-complete-before-retire | hazard/terminal_alloc_hazards.qnt | tar_bugCompleteBeforeRetire | invariant `DeletedHoldsNoRows` | tlc | exhaustive | violation | violation | PASS | 1 | 18.2 | 0.0 | 18.2 | [traces/tar-hazard-complete-before-retire.txt](traces/tar-hazard-complete-before-retire.txt) [traces/tar-hazard-complete-before-retire.tlc.txt](traces/tar-hazard-complete-before-retire.tlc.txt) |
| tar-hazard-retire-drops-failure-count | hazard/terminal_alloc_hazards.qnt | tar_bugRetireDropsFailureCount | invariant `SvidFailuresConserved` | tlc | exhaustive | violation | violation | PASS | 1 | 17.9 | 0.0 | 17.9 | [traces/tar-hazard-retire-drops-failure-count.txt](traces/tar-hazard-retire-drops-failure-count.txt) [traces/tar-hazard-retire-drops-failure-count.tlc.txt](traces/tar-hazard-retire-drops-failure-count.tlc.txt) |
| tar-run-crash-loop-retires-superseded | terminal_alloc.qnt | tar_conf_main | run `CrashLoopRetiresSuperseded` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| tar-run-late-probe-write-dropped | terminal_alloc.qnt | tar_conf_main | run `LateProbeWriteDropped` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-late-observer-write-dropped | terminal_alloc.qnt | tar_main | run `LateObserverWriteDropped` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-lease-holder-stays-then-retires | terminal_alloc.qnt | tar_conf_main | run `LeaseHolderStaysThenRetires` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| tar-run-crash-after-persist-orphan-key-pruned | terminal_alloc.qnt | tar_main | run `CrashAfterPersistOrphanKeyPruned` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| tar-run-service-view-pruned-after-retire | terminal_alloc.qnt | tar_conf_main | run `ServiceViewPrunedAfterRetire` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-delete-retires-before-deleted | terminal_alloc.qnt | tar_conf_main | run `DeleteRetiresBeforeDeleted` | evaluator | run | holds | holds | PASS | 1 | 4.4 | 0.0 | 4.4 |  |
| tar-run-delete-waits-for-lease | terminal_alloc.qnt | tar_conf_main | run `DeleteWaitsForLease` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| tar-run-redeploy-starts-at-ordinal-one | terminal_alloc.qnt | tar_conf_main | run `RedeployStartsAtOrdinalOne` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-count-basis-retained | terminal_alloc.qnt | tar_conf_main | run `CountBasisRetained` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| tar-run-retire-folds-failure-count | terminal_alloc.qnt | tar_conf_main | run `RetireFoldsFailureCount` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |

## Inputs (sha256)

- `checks.toml` `e29a002733d3ef37d46894f866c262117d2d73e254b5769432bc8a3a1fc57e24`
- `hazard/terminal_alloc_hazards.qnt` `60653202b7fcd3824246df8e15883064f84d4447f388ea7e1b9c929a98ebcf81`
- `terminal_alloc.qnt` `21a80c9ee07a766081136d5132a5e58df628a47ea47434e6f86389f436705c21`
