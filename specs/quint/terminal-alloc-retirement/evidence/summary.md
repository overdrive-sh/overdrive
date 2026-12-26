# Quint evidence — `terminal-alloc-retirement`

Written by `cargo xtask quint check --subsystem terminal-alloc-retirement --record`; do not edit. `cargo xtask quint verify-evidence --subsystem terminal-alloc-retirement` checks it against the specs.

| | |
|---|---|
| Result | 23 of 23 check(s) matched `expect` |
| Run | `1568447-1798242139.881`, 2026-12-25T23:42:19.881451008Z → 2026-12-25T23:45:42.664836096Z |
| Jobs | 64 |
| Carried over | 14 check(s) were not re-run by this run: their inputs are unchanged since the run named in their `run_id` in summary.json |
| Git | `b525ba4f1fd1da32befa7253c7ddef56903c0717` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| terminal-alloc-retirement-retire-only-terminal | terminal_alloc.qnt | terminal_retire_store | invariant `RetireOnlyTerminal` | tlc | exhaustive | holds | holds | PASS | 1 | 28.2 | 0.0 | 28.2 |  |
| terminal-alloc-retirement-lease-safety | terminal_alloc.qnt | terminal_retire_store | invariant `LeaseSafety` | tlc | exhaustive | holds | holds | PASS | 1 | 29.5 | 0.0 | 29.5 |  |
| terminal-alloc-retirement-current-always-held | terminal_alloc.qnt | terminal_retire_store | invariant `CurrentAlwaysHeld` | tlc | exhaustive | holds | holds | PASS | 1 | 27.1 | 0.0 | 27.1 |  |
| terminal-alloc-retirement-bounded | terminal_alloc.qnt | terminal_retire_store | invariant `Bounded` | tlc | exhaustive | holds | holds | PASS | 1 | 27.1 | 0.0 | 27.1 |  |
| terminal-alloc-retirement-no-resurrection | terminal_alloc.qnt | terminal_retire_store | invariant `NoResurrection` | tlc | exhaustive | holds | holds | PASS | 1 | 28.4 | 0.0 | 28.4 |  |
| terminal-alloc-retirement-deleted-holds-no-rows | terminal_alloc.qnt | terminal_retire_store | invariant `DeletedHoldsNoRows` | tlc | exhaustive | holds | holds | PASS | 1 | 26.6 | 0.0 | 26.6 |  |
| terminal-alloc-retirement-no-re-emit | terminal_alloc.qnt | terminal_retire_views | invariant `NoReEmit` | tlc | exhaustive | holds | holds | PASS | 1 | 13.0 | 0.0 | 13.0 |  |
| terminal-alloc-retirement-view-within-held | terminal_alloc.qnt | terminal_retire_views | invariant `ViewWithinHeld` | tlc | exhaustive | holds | holds | PASS | 1 | 12.8 | 0.0 | 12.8 |  |
| terminal-alloc-retirement-rows-bounded-eventually | terminal_alloc.qnt | terminal_retire_store | temporal `rowsBoundedEventually` | tlc | exhaustive | holds | holds | PASS | 1 | 202.3 | 0.0 | 202.3 |  |
| terminal-alloc-retirement-hazard-d6-late-probe-creates-row | hazard/terminal_alloc_hazards.qnt | retire_bugLateProbeCreatesRow | invariant `NoResurrection` | tlc | exhaustive | violation | violation | PASS | 1 | 18.3 | 0.0 | 18.3 | [traces/terminal-alloc-retirement-hazard-d6-late-probe-creates-row.txt](traces/terminal-alloc-retirement-hazard-d6-late-probe-creates-row.txt) [traces/terminal-alloc-retirement-hazard-d6-late-probe-creates-row.tlc.txt](traces/terminal-alloc-retirement-hazard-d6-late-probe-creates-row.tlc.txt) |
| terminal-alloc-retirement-hazard-d7-retire-ignores-lease | hazard/terminal_alloc_hazards.qnt | retire_bugRetireIgnoresLease | invariant `LeaseSafety` | tlc | exhaustive | violation | violation | PASS | 1 | 19.1 | 0.0 | 19.1 | [traces/terminal-alloc-retirement-hazard-d7-retire-ignores-lease.txt](traces/terminal-alloc-retirement-hazard-d7-retire-ignores-lease.txt) [traces/terminal-alloc-retirement-hazard-d7-retire-ignores-lease.tlc.txt](traces/terminal-alloc-retirement-hazard-d7-retire-ignores-lease.tlc.txt) |
| terminal-alloc-retirement-hazard-d8-window-too-large | hazard/terminal_alloc_hazards.qnt | retire_bugWindowTooLarge | invariant `Bounded` | tlc | exhaustive | violation | violation | PASS | 1 | 16.2 | 0.0 | 16.2 | [traces/terminal-alloc-retirement-hazard-d8-window-too-large.txt](traces/terminal-alloc-retirement-hazard-d8-window-too-large.txt) [traces/terminal-alloc-retirement-hazard-d8-window-too-large.tlc.txt](traces/terminal-alloc-retirement-hazard-d8-window-too-large.tlc.txt) |
| terminal-alloc-retirement-hazard-d9-prune-ungated | hazard/terminal_alloc_hazards.qnt | retire_bugPruneUngated | invariant `NoReEmit` | tlc | exhaustive | violation | violation | PASS | 1 | 16.4 | 0.0 | 16.4 | [traces/terminal-alloc-retirement-hazard-d9-prune-ungated.txt](traces/terminal-alloc-retirement-hazard-d9-prune-ungated.txt) [traces/terminal-alloc-retirement-hazard-d9-prune-ungated.tlc.txt](traces/terminal-alloc-retirement-hazard-d9-prune-ungated.tlc.txt) |
| terminal-alloc-retirement-hazard-d10-complete-before-retire | hazard/terminal_alloc_hazards.qnt | retire_bugCompleteBeforeRetire | invariant `DeletedHoldsNoRows` | tlc | exhaustive | violation | violation | PASS | 1 | 19.9 | 0.0 | 19.9 | [traces/terminal-alloc-retirement-hazard-d10-complete-before-retire.txt](traces/terminal-alloc-retirement-hazard-d10-complete-before-retire.txt) [traces/terminal-alloc-retirement-hazard-d10-complete-before-retire.tlc.txt](traces/terminal-alloc-retirement-hazard-d10-complete-before-retire.tlc.txt) |
| terminal-alloc-retirement-run-retire-oldest-beyond-window | terminal_alloc.qnt | terminal_retire_conf | run `RetireOldestBeyondWindow` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| terminal-alloc-retirement-run-late-probe-write-dropped | terminal_alloc.qnt | terminal_retire_conf | run `LateProbeWriteDropped` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| terminal-alloc-retirement-run-lease-holder-stays-then-retires | terminal_alloc.qnt | terminal_retire_conf | run `LeaseHolderStaysThenRetires` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| terminal-alloc-retirement-run-crash-between-retire-and-prune | terminal_alloc.qnt | terminal_retire_conf | run `CrashBetweenRetireAndPrune` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| terminal-alloc-retirement-run-unread-listing-prunes-nothing | terminal_alloc.qnt | terminal_retire_conf | run `UnreadListingPrunesNothing` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| terminal-alloc-retirement-run-store-refuses-non-terminal | terminal_alloc.qnt | terminal_retire_conf | run `StoreRefusesNonTerminal` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| terminal-alloc-retirement-run-orphan-retired-at-resync | terminal_alloc.qnt | terminal_retire_conf | run `OrphanRetiredAtResync` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| terminal-alloc-retirement-run-delete-retires-before-deleted | terminal_alloc.qnt | terminal_retire_conf | run `DeleteRetiresBeforeDeleted` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| terminal-alloc-retirement-run-redeclare-starts-empty | terminal_alloc.qnt | terminal_retire_conf | run `RedeclareStartsEmpty` | evaluator | run | holds | holds | PASS | 1 | 3.4 | 0.0 | 3.4 |  |

## Inputs (sha256)

- `checks.toml` `cf3f143754edbba42bb421cdb10cd6f0e3847bfaa77ab7a1590436b83f9578f7`
- `hazard/terminal_alloc_hazards.qnt` `0c3527222a10b186b014f2f3db4fd9283a7a88e92cac65c8080a8fb674b6bf94`
- `terminal_alloc.qnt` `5aca13e0caf3ca776b399c60bd434a0b9abd250d694638bd100eba532849ec3d`
