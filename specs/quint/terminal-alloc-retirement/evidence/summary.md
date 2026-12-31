# Quint evidence — `terminal-alloc-retirement`

Written by `cargo xtask quint check --subsystem terminal-alloc-retirement --record`; do not edit. `cargo xtask quint verify-evidence --subsystem terminal-alloc-retirement` checks it against the specs.

| | |
|---|---|
| Result | 19 of 19 check(s) matched `expect` |
| Run | `227366-1798728665.262`, 2026-12-31T14:51:05.261865984Z → 2026-12-31T14:51:45.685621504Z |
| Jobs | 64 |
| Git | `7db1d20abb9fa80620614ce088e1b79ed22d6f9b` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| tar-safety | terminal_alloc.qnt | tar_main | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 40.0 | 0.0 | 40.0 |  |
| tar-live-rows-bounded-eventually | terminal_alloc.qnt | tar_live | temporal `rowsBoundedEventually` | tlc | exhaustive | holds | holds | PASS | 1 | 16.6 | 0.0 | 16.6 |  |
| tar-hazard-late-probe-creates-row | hazard/terminal_alloc_hazards.qnt | tar_bugLateProbeCreatesRow | invariant `NoResurrection` | tlc | exhaustive | violation | violation | PASS | 1 | 16.9 | 0.0 | 16.9 | [traces/tar-hazard-late-probe-creates-row.txt](traces/tar-hazard-late-probe-creates-row.txt) [traces/tar-hazard-late-probe-creates-row.tlc.txt](traces/tar-hazard-late-probe-creates-row.tlc.txt) |
| tar-hazard-supersede-creates-row | hazard/terminal_alloc_hazards.qnt | tar_bugSupersedeCreatesRow | invariant `NoResurrection` | tlc | exhaustive | violation | violation | PASS | 1 | 16.6 | 0.0 | 16.6 | [traces/tar-hazard-supersede-creates-row.txt](traces/tar-hazard-supersede-creates-row.txt) [traces/tar-hazard-supersede-creates-row.tlc.txt](traces/tar-hazard-supersede-creates-row.tlc.txt) |
| tar-hazard-retire-ignores-holder | hazard/terminal_alloc_hazards.qnt | tar_bugRetireIgnoresHolder | invariant `LeaseSafety` | tlc | exhaustive | violation | violation | PASS | 1 | 15.8 | 0.0 | 15.8 | [traces/tar-hazard-retire-ignores-holder.txt](traces/tar-hazard-retire-ignores-holder.txt) [traces/tar-hazard-retire-ignores-holder.tlc.txt](traces/tar-hazard-retire-ignores-holder.tlc.txt) |
| tar-hazard-retire-count-basis | hazard/terminal_alloc_hazards.qnt | tar_bugRetireCountBasis | invariant `DecisionPreserved` | tlc | exhaustive | violation | violation | PASS | 1 | 16.1 | 0.0 | 16.1 | [traces/tar-hazard-retire-count-basis.txt](traces/tar-hazard-retire-count-basis.txt) [traces/tar-hazard-retire-count-basis.tlc.txt](traces/tar-hazard-retire-count-basis.tlc.txt) |
| tar-hazard-prune-hydrated-key | hazard/terminal_alloc_hazards.qnt | tar_bugPruneHydratedKey | invariant `DedupHeldWhileHydrated` | tlc | exhaustive | violation | violation | PASS | 1 | 16.1 | 0.0 | 16.1 | [traces/tar-hazard-prune-hydrated-key.txt](traces/tar-hazard-prune-hydrated-key.txt) [traces/tar-hazard-prune-hydrated-key.tlc.txt](traces/tar-hazard-prune-hydrated-key.tlc.txt) |
| tar-hazard-complete-before-retire | hazard/terminal_alloc_hazards.qnt | tar_bugCompleteBeforeRetire | invariant `DeletedHoldsNoRows` | tlc | exhaustive | violation | violation | PASS | 1 | 16.1 | 0.0 | 16.1 | [traces/tar-hazard-complete-before-retire.txt](traces/tar-hazard-complete-before-retire.txt) [traces/tar-hazard-complete-before-retire.tlc.txt](traces/tar-hazard-complete-before-retire.tlc.txt) |
| tar-run-crash-loop-retires-superseded | terminal_alloc.qnt | tar_conf_main | run `CrashLoopRetiresSuperseded` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-late-probe-write-dropped | terminal_alloc.qnt | tar_conf_main | run `LateProbeWriteDropped` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| tar-run-late-observer-write-dropped | terminal_alloc.qnt | tar_conf_main | run `LateObserverWriteDropped` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| tar-run-lease-holder-stays-then-retires | terminal_alloc.qnt | tar_conf_main | run `LeaseHolderStaysThenRetires` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| tar-run-host-artifact-holder-stays-then-retires | terminal_alloc.qnt | tar_conf_main | run `HostArtifactHolderStaysThenRetires` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-crash-after-persist-orphan-key-pruned | terminal_alloc.qnt | tar_conf_main | run `CrashAfterPersistOrphanKeyPruned` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-service-view-pruned-after-retire | terminal_alloc.qnt | tar_conf_main | run `ServiceViewPrunedAfterRetire` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| tar-run-delete-retires-before-deleted | terminal_alloc.qnt | tar_conf_main | run `DeleteRetiresBeforeDeleted` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| tar-run-delete-waits-for-lease | terminal_alloc.qnt | tar_conf_main | run `DeleteWaitsForLease` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| tar-run-redeploy-starts-at-ordinal-one | terminal_alloc.qnt | tar_conf_main | run `RedeployStartsAtOrdinalOne` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| tar-run-count-basis-retained | terminal_alloc.qnt | tar_conf_main | run `CountBasisRetained` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |

## Inputs (sha256)

- `checks.toml` `38317307d07a4d5b30041e255a3a86e4660d0024a5464651a79c28da336dd3aa`
- `hazard/terminal_alloc_hazards.qnt` `a98135de207caf46ed8248ed76dcfb7b7b8296bbc9dfce8040b86312b374a852`
- `terminal_alloc.qnt` `f624dd308cf3764dacc6f96a90840f7d1261386e6db6ee381fff7c345e82cdd3`
