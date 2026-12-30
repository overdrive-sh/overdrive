# Quint evidence — `probe-count`

Written by `cargo xtask quint check --subsystem probe-count --record`; do not edit. `cargo xtask quint verify-evidence --subsystem probe-count` checks it against the specs.

| | |
|---|---|
| Result | 23 of 23 check(s) matched `expect` |
| Run | `2429562-1798665654.140`, 2026-12-30T21:20:54.14029056Z → 2026-12-30T21:21:06.00912128Z |
| Jobs | 64 |
| Git | `784a2b994fe72fdd1b6f88edde84ceb8ce29ff96` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| probe-count-no-early-terminate | probe_count.qnt | probe_streak | invariant `NoEarlyTerminate` | tlc | exhaustive | holds | holds | PASS | 1 | 11.4 | 0.0 | 11.4 |  |
| probe-count-no-terminate-when-stopped | probe_count.qnt | probe_streak | invariant `NoTerminateWhenStopped` | tlc | exhaustive | holds | holds | PASS | 1 | 11.1 | 0.0 | 11.1 |  |
| probe-count-no-missed-terminate | probe_count.qnt | probe_streak | invariant `NoMissedTerminate` | tlc | exhaustive | holds | holds | PASS | 1 | 10.9 | 0.0 | 10.9 |  |
| probe-count-no-early-ready | probe_count.qnt | probe_streak | invariant `NoEarlyReady` | tlc | exhaustive | holds | holds | PASS | 1 | 11.4 | 0.0 | 11.4 |  |
| probe-count-streak-exact | probe_count.qnt | probe_streak | invariant `StreakExact` | tlc | exhaustive | holds | holds | PASS | 1 | 11.4 | 0.0 | 11.4 |  |
| probe-count-missing-sample-inert | probe_count.qnt | probe_streak | invariant `MissingSampleInert` | tlc | exhaustive | holds | holds | PASS | 1 | 11.4 | 0.0 | 11.4 |  |
| probe-count-store-holds-latest | probe_count.qnt | probe_streak | invariant `StoreHoldsLatest` | tlc | exhaustive | holds | holds | PASS | 1 | 11.4 | 0.0 | 11.4 |  |
| probe-count-safety | probe_count.qnt | probe_streak | invariant `Safety` | tlc | exhaustive | holds | holds | PASS | 1 | 11.1 | 0.0 | 11.1 |  |
| probe-count-hazard-reconstruct | hazard/probe_count_hazards.qnt | streak_bugReconstruct | invariant `NoEarlyTerminate` | tlc | exhaustive | violation | violation | PASS | 1 | 10.4 | 0.0 | 10.4 | [traces/probe-count-hazard-reconstruct.txt](traces/probe-count-hazard-reconstruct.txt) [traces/probe-count-hazard-reconstruct.tlc.txt](traces/probe-count-hazard-reconstruct.tlc.txt) |
| probe-count-hazard-nosample-fail | hazard/probe_count_hazards.qnt | streak_bugNoSampleFail | invariant `MissingSampleInert` | tlc | exhaustive | violation | violation | PASS | 1 | 10.4 | 0.0 | 10.4 | [traces/probe-count-hazard-nosample-fail.txt](traces/probe-count-hazard-nosample-fail.txt) [traces/probe-count-hazard-nosample-fail.tlc.txt](traces/probe-count-hazard-nosample-fail.tlc.txt) |
| probe-count-hazard-lww-observed-at | hazard/probe_count_hazards.qnt | streak_bugLwwObservedAt | invariant `StoreHoldsLatest` | tlc | exhaustive | violation | violation | PASS | 1 | 10.1 | 0.0 | 10.1 | [traces/probe-count-hazard-lww-observed-at.txt](traces/probe-count-hazard-lww-observed-at.txt) [traces/probe-count-hazard-lww-observed-at.tlc.txt](traces/probe-count-hazard-lww-observed-at.tlc.txt) |
| probe-count-run-happy-path-three-fails-terminate-at-threshold | probe_count.qnt | probe_streak_conf | run `HappyPathThreeFailsTerminateAtThreshold` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| probe-count-run-coalesced-fails-terminate-on-first-look | probe_count.qnt | probe_streak_conf | run `CoalescedFailsTerminateOnFirstLook` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| probe-count-run-missing-sample-changes-nothing | probe_count.qnt | probe_streak_conf | run `MissingSampleChangesNothing` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| probe-count-run-re-read-of-crossed-row-while-running-stays-owed | probe_count.qnt | probe_streak_conf | run `ReReadOfCrossedRowWhileRunningStaysOwed` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| probe-count-run-failed-stop-retried-on-next-row | probe_count.qnt | probe_streak_conf | run `FailedStopRetriedOnNextRow` | evaluator | run | holds | holds | PASS | 1 | 2.3 | 0.0 | 2.3 |  |
| probe-count-run-new-streak-after-pass-terminates-again | probe_count.qnt | probe_streak_conf | run `NewStreakAfterPassTerminatesAgain` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| probe-count-run-flip-between-looks-no-early-terminate | probe_count.qnt | probe_streak_conf | run `FlipBetweenLooksNoEarlyTerminate` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| probe-count-run-readiness-reaches-threshold | probe_count.qnt | probe_streak_conf | run `ReadinessReachesThreshold` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| probe-count-run-clock-step-back-does-not-lose-row | probe_count.qnt | probe_streak_conf | run `ClockStepBackDoesNotLoseRow` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| probe-count-run-hazard-reconstruct | hazard/probe_count_hazards.qnt | streak_bugReconstruct | run `FlipBetweenLooksNoEarlyTerminate` | evaluator | run | violation | violation | PASS | 1 | 2.6 | 0.0 | 2.6 | [traces/probe-count-run-hazard-reconstruct.txt](traces/probe-count-run-hazard-reconstruct.txt) [traces/probe-count-run-hazard-reconstruct.test.txt](traces/probe-count-run-hazard-reconstruct.test.txt) |
| probe-count-run-hazard-nosample-fail | hazard/probe_count_hazards.qnt | streak_bugNoSampleFail | run `MissingSampleChangesNothing` | evaluator | run | violation | violation | PASS | 1 | 2.1 | 0.0 | 2.1 | [traces/probe-count-run-hazard-nosample-fail.txt](traces/probe-count-run-hazard-nosample-fail.txt) [traces/probe-count-run-hazard-nosample-fail.test.txt](traces/probe-count-run-hazard-nosample-fail.test.txt) |
| probe-count-run-hazard-lww-observed-at | hazard/probe_count_hazards.qnt | streak_bugLwwObservedAt | run `ClockStepBackDoesNotLoseRow` | evaluator | run | violation | violation | PASS | 1 | 2.3 | 0.0 | 2.3 | [traces/probe-count-run-hazard-lww-observed-at.txt](traces/probe-count-run-hazard-lww-observed-at.txt) [traces/probe-count-run-hazard-lww-observed-at.test.txt](traces/probe-count-run-hazard-lww-observed-at.test.txt) |

## Inputs (sha256)

- `checks.toml` `b87b63844bc74d7cd341e439e16ae326c5fba4da5cfac80b481d811c6c3374f2`
- `hazard/probe_count_hazards.qnt` `ffc53f419c1a2aa5df7d70087a865db74d7c74a3cf8a0e6731900e2afd13ded8`
- `probe_count.qnt` `b8eced92da2315508af37c92a9f4e27b1ebefb2fe7b7585c0a5be093231b42ed`
