# RCA: workload_deletion `tick_until` / "budget exhausted" flakes

HEAD 6422a00ac, branch `marcus-sa/workload-deletion-nw-new`. Metal host, `cgroup-default` guest.

## 1. Problem and scope

Two intermittent failures, same commit, same command:

1. `reuse_the_id::an_exhausted_restart_budget_does_not_carry_over_to_the_redeployed_workload` fails at "the restart budget is exhausted before the delete" (sibling `a_crash_looping_service_is_deleted_and_no_restart_is_placed` shares the precondition).
2. `erase_volumes::a_delete_during_a_volume_claim_wait_supersedes_the_launch_and_erases_the_volume` fails in `tick_until` (`support.rs:859`) with "the launch is waiting for the volume claim: not reached within 600 ticks".

A third test fails the same way and is in scope as a population member: `erase_volumes::a_crash_while_a_launch_passes_the_claim_check_never_lets_a_vmm_overlap_the_reclaim` ("the replacement launch has passed the claim check: not reached within 600 ticks").

Out of scope: the `#[should_panic]` pending state of the erase_volumes tests (a different, expected panic message; the flake changes which message is raised).

## 2. Verdict

**One mechanism for all three: a lost last-writer-wins race in the exit observer that silently drops the crash.** It is a production defect, pre-existing, not introduced by workload-deletion. The tests are correct; they are the first to crash an allocation in the one-tick window after it reaches Running.

## 3. Evidence

### 3.1 Populations (passing vs failing, instrumented, `--no-capture`)

Temporary `eprintln!` in `exit_observer`, `SimDriver::inject_exit_after`, and a post-failure dump in `tick_until` (reverted; patch kept at `.context/workload-deletion/rca-instrumentation.patch`).

Passing run (`.context/workload-deletion/rca-widen-2.log`):

```
observer recv alloc=alloc-herdr-box-0 kind=Crashed { signal: Some(9) }
handle_exit prior state=Running at=counter 4 terminal=Some(Stable { settled_in_ms: 0, witness: ... "none (opted out)" })
observer outcome wrote=true
```

Failing run, natural, no widening (`rca-hog-3.log`, 1 in 10 iterations of the three tests; `rca-hog-2.log`, 2 in 8; `rca-hog-1.log`, 1 in 4; note "hog" in those file names is a misnomer, the CPU hog was never active):

```
observer recv alloc=alloc-herdr-box-0 kind=Crashed { signal: Some(9) }
handle_exit prior state=Running at=counter 3 terminal=None
observer outcome wrote=false
NOWRITE current=(Running, counter 4, reason Started)
  occ Absent -> Pending  source=Reconciler  at=2
  occ Pending -> Running source=Driver(Vm)  at=3
  occ Running -> Running source=Reconciler  at=4 terminal=Stable { settled_in_ms: 0, "none (opted out)" }
tick_until EXHAUSTED ...
row alloc-herdr-box-0 state=Running rc=0
```

The only difference between populations: the observer's prior read happened before (counter 3) or after (counter 4) the reconciler's `Stable` claim write.

### 3.2 Mechanism (source)

1. The action shim writes the Running row (counter 3) then fires the exit gate (`action_shim/mod.rs:2676`). The first reconcile tick after Running emits a `Stable` claim; a service with no startup probe settles immediately (`settled_in_ms: 0`, "none (opted out)"). The shim writes it as another LWW row, `Running -> Running`, counter 4 (`action_shim/mod.rs:2052`).
2. A crash in that window reaches `handle_exit_event`, which reads the prior row (counter 3, `exit_observer.rs:484`), builds a successor with counter 3+1 = 4, and writes it (`exit_observer.rs:569`).
3. If the `Stable` write lands between the read and the write, the observer's row has counter 4 against a stored counter 4 from the same writer (`local`). `LogicalTimestamp::dominates` is strict on equal counters with equal writers (`overdrive-core/src/traits/observation_store.rs:358-367`), so `write_alloc_lifecycle_transaction` returns `Ok(None)` (`overdrive-store-local/src/observation_backend.rs:457-475`, "valid non-dominating/equal current returns `Ok(None)`" per the trait doc at `observation_store.rs:1592`).
4. `handle_exit_event` returns `Ok(occurrence.map(..))` = `Ok(None)`; `run_with_retry` maps that to `RetryOutcome::NoWrite` (`exit_observer.rs:376`), documented as "no prior row, or the same-attempt terminal fence". A lost race is a third meaning folded into the same arm. The exit event was already consumed from the channel; nothing retries.
5. The row stays `Running` with the VMM gone. `workload-lifecycle` is level-triggered on rows, sees a healthy Running replica, and never restarts it: budget 0, no Pending row. Test symptom 1 (budget never exhausts) and symptom 2 (no Pending row ever appears, so "waiting for the volume claim" is never reached) follow directly.

### 3.3 Asymmetry with the sibling writer

The shim's `StopAllocation` arm already handles exactly this: it re-reads the current winner on `Ok(None)` and rebuilds from it (`action_shim/mod.rs:3390-3395`, comment "closes ... equal-timestamp exit observation between the read and write", commit f2a66c918). The exit observer, the other half of the same race, was not given the same treatment. This is the check-and-act defect class of `.claude/rules/rust.md` § "Check-and-act must be atomic": the mutation's own return value is the verdict and it is discarded as "no-op".

### 3.4 Deterministic reproduction

Temporary: 250 ms real sleep in `handle_exit_event` right after the prior read, and 30 ms sleep before the `Stable` write in the shim. Result (`rca-widen-3.log`): 3 of 3 tests fail, 3 of 3 with the NOWRITE signature above (prior counter 3, current counter 4 `Stable`). Without the delays, the same three tests pass (`rca-widen-1/2`): prior is already counter 4. This confirms the interleaving is sufficient, and the reuse test (plain `SimDriver`, `inject_exit_after`) fails by the same path as the VM-machine tests (`VmMachine::crash`), so one cause covers both drivers.

### 3.5 Falsified alternatives

- Harness tick-loop racing a real-time task / lost wake / gate signalled before the waiter registers: the instrumented `SimDriver` shows gate present, resolved, and `exit_tx.send` ok in the failing and passing cases; the observer receives the event in every failing run (`observer recv` precedes `wrote=false`). The exit is not lost before the observer.
- Slow settle (20 ms) under load: after 600 ticks the dump continues 60 extra ticks at 250 ms real time each; the row never changes. State is stuck, not slow.
- Rates: roughly 1 in 10 to 1 in 4 iterations (of three tests together) failed naturally with the instrumented build in this session; the reuse test did not fail unwidened in 25 + 6 + 30 runs here, but failed 2 of 3 and 2 of 20 earlier. The rate depends on where the test's crash lands relative to a reconcile tick, which load shifts. I did not isolate why the reuse test hit more often in the earlier sibling runs; the widened reproduction shows it is the same mechanism, not that the rates are explained.

## 4. Five whys (single branch)

| Why | Answer | Evidence |
|---|---|---|
| 1. Why did the test see budget 0 / no Pending row for 600 ticks? | The allocation row stayed Running with a dead VMM; no restart was ever planned | 3.1 dump |
| 2. Why did the row stay Running? | The observer's Failed row was rejected by the store as non-dominating and discarded | NOWRITE, counter 3 vs 4 |
| 3. Why non-dominating? | The observer proposed counter prior+1 from a read taken before the `Stable` write, which also wrote prior+1 as the same writer | 3.2 steps 1-3 |
| 4. Why discarded silently? | `Ok(None)` from `write_alloc_lifecycle` is mapped to `NoWrite` with the meaning "terminal fence / no prior row"; the event is one-shot | `exit_observer.rs:376, 479-570` |
| 5. Why was that allowed? | Root: the observer is an edge-triggered, single-attempt writer with no rebase on a lost LWW race, unlike the stop arm patched in f2a66c918; `RetryOutcome::NoWrite` conflates three distinct outcomes | 3.3 |

Backward validation: if a crash lands between the Running write and the `Stable` write, and the observer's read precedes the latter, then the Failed row is rejected, the row stays Running, nothing restarts; every observed symptom follows, including the three tests' different surface messages. If the crash lands after the `Stable` write (the common case), the observer reads counter 4 and writes 5: the passing population.

## 5. Harness or production; pre-existing or introduced

- **Production.** Reachable on `serve` + `deploy`: any workload with no startup probe that crashes within one reconcile tick of Running (the "crashed immediately" case) can be left Running forever with its VMM gone. The Restart arm releases the gate at the same point (`action_shim/mod.rs:3316`); whether its successor row has the same window was not checked.
- **Pre-existing.** The `Ok(None) => NoWrite` mapping and the read-then-write shape are present at b9c9cb826 (the earlier analysis reproduced 2 of 20 there). No workload-deletion commit touched `worker/exit_observer.rs` or `overdrive-sim/src/adapters/driver.rs` (`git log --grep=workload-deletion` on both is empty). The feature only added tests that crash an allocation immediately after Running: acceptance tests 9df66e7e9 (2026-12-07), and the reuse and erase_volumes tests that followed. They expose the defect; they do not cause it.
- Not a harness bug. Tuning `MAX_TICKS`, settle time, or adding a tick between Running and the crash would hide a real production fault and is not recommended.

## 6. Fix (not committed)

Owner: **crafter**, production, in `exit_observer.rs` only; no public API change, nothing in the design pins this internal shape.

Minimal: in `handle_exit_event`, when the write returns `Ok(None)`, re-read the current winner. If it is the same-attempt terminal fence (`allocation_attempt_transition(..) == NoChange`) or the row is already terminal for this attempt, the event is a no-op. Otherwise rebuild the successor from the fresh winner (`LogicalTimestamp::dominating` over it) and write again. Bound it at two or three attempts like the stop arm's `for _ in 0..2`; each `Ok(None)` implies a strictly newer accepted write, so the loop makes progress. The cleaner fix is to split `NoWrite` into the real reasons so a lost race can never be reported as a fence. Reuse the stop arm's approach rather than inventing a store API.

Regression test: acceptance designer, deterministic, not a timing test: an `ObservationStore` decorator that, between the observer's prior read and its write, lands a `Stable` row (a driven-port fault; the existing `AllocatorFaultStore`-style decorators in the test crates are the pattern). Assert the allocation ends Failed and a replacement is placed. This is a new test, so per CLAUDE.md "agents propose, the user adds" it is a proposal: the production-reachable failure is section 5; cost is one default-lane test, no new lane.

Detection: after the fix, the three flaking tests should stop flaking with no test edits; they are the end-to-end check. Run them with `--stress-count 30` once.

## 7. Open points

- Whether other `Ok(None)` consumers of `write_alloc_lifecycle` (shim arms at `action_shim/mod.rs:255, 311, 2057, 2089, 5103`) have the same silent-drop shape was not audited; only the stop arm was read.
- No GitHub issue search was done for an existing tracker of this defect; do that before filing (do not create without user approval).

## 8. Reproduction notes

Instrumentation patch and logs: `.context/workload-deletion/rca-*.log`, `rca-instrumentation.patch`. The patch also includes the 250 ms / 30 ms widening and a disabled CPU hog; apply with `git apply` for a deterministic repro, and revert with `git apply -R`.
