# Workflow terminal outcome and step-result protocol

Four decisions, one state machine (`workflow_terminal.qnt`, module `workflow_terminal`; `init`, `step`).

- **D-WT** (ADR-0403): the engine publishes the `WorkflowTerminal` observation row for an instance only from a Terminal entry already durable in the instance's journal. A failed Terminal append is retried in place by the same task (it stays `Decided`, holding its claim, nothing published).
- **D-WS** (ADR-0404): every journal append or read infrastructure failure is retried in place (the task stays `Driving`, holding its claim, nothing observable changes). An infrastructure fault never becomes a terminal status. The adapter dropping its database and lazily reopening it is ADR-0406, an environment/adapter behaviour that is not modelled.
- **D-B1** (ADR-0405): `start` takes the live-instance claim first and loads the journal under the claim.
- **D-WR** (ADR-0407): a failed Terminal append leaves no partial entry but may have committed; the retry reconciles first (the engine reloads the journal and compares its length with the entries it has written): a landed entry is success and no second entry is appended. The model abstracts the length comparison as `landed`.

The design's conformance projection, action-to-driver-call mapping, scenario-to-run mapping and the append contract live in `docs/feature/dst-seed-exploration/feature-delta.md` sections "Workflow terminal publication" and "Journal port contract and redb recovery" § 2.

## Abstraction

One workflow instance, one engine process at a time. The body's outcome is the environment input `ext` (the behaviour of the non-journaled external steps); it does not depend on the disk.

| Owner | Modelled as |
|---|---|
| journal | `journal`: `none` or the first Terminal status (`Completed`, `Failed`; `FailedInfra` exists only in the hazard); durable, survives `Crash` |
| journal store disk | `diskFaulty`: the store's append or read fails. `DiskFail` / `DiskHeal` |
| task phase and claim | `task`: `NoTask`, `Driving` (body running; with `diskFaulty` it is parked on a failed append or read, claim held), `Decided` (body decided, Terminal append pending or failing, claim held), `Journaled` (Terminal durable, row write pending), `Done` (`Published` only in the hazard). Every phase except `NoTask` and `Done` holds the claim |
| `decided` | the status the task decided |
| row | `row`: the process-local observation row; lost by `Crash` |
| observation store | `obsFaulty`: the row write fails. `ObsFail` / `ObsHeal` |
| `ext` | ENVIRONMENT: `Completed` or `Failed`. `ExtSet` (budget `EB`) |
| `pend` | `NoPend`, `PendNone`, `PendTerm`: the journal snapshot an in-flight `start` loaded (fine instance only) |
| `landed` (MODEL-ONLY, task-local) | true iff the current `Decided` task's last Terminal append failed after committing. Reset by `Crash`, `PublishEarly` and the retry (`AppendOk`, `settle`); never compared by the conformance driver |
| ghosts (MODEL-ONLY) | `ever`: every status ever published as a row (survives `Crash`); `tcount`: Terminal entries ever appended |
| `faults`, `eb` | budgets for `Crash`+`DiskFail`+`ObsFail` (`FB = 2`) and `ExtSet` (`EB = 2`); finite budgets are an environment assumption (WA7) |
| `conf_step` | model-only: the coarse action taken, for the conformance driver; never compared. `fine(n)` leaves it unchanged |

### Fine actions

| Action | Meaning |
|---|---|
| `StartLoad` | a `start` loads the journal (snapshot `pend`) |
| `StartClaim` | the same `start` takes the claim. Design: claim held is a no-op (duplicate start); else re-read the current journal under the claim: Terminal means republish, no task; none means task `Driving`. Hazard (`STALE`): trusts the snapshot |
| `StartFresh` | a `start` whose load and claim are adjacent: the interleaving partner of a `StartLoad`..`StartClaim` pair |
| `Decide` | `Driving`, disk healthy: the step append succeeds; `Decided(ext)`. Disabled while the disk is faulty |
| `StepFailInfra` | hazard only (`INFRA`): `Driving`, disk faulty: the task decides `FailedInfra` |
| `AppendOk` | `Decided`, disk healthy: the Terminal becomes durable (no dedup); `Journaled`. When `landed` the retry is idempotent: journal and `tcount` unchanged, `landed := false`. Hazard (`NODEDUP`): appends again |
| `AppendFail` | `Decided`, disk faulty: the append returns `Err`, the task stays `Decided`. Nondeterministic: (a) not committed, nothing changes; (b) committed: the Terminal is durable (`journal` set, `tcount + 1` when newly appended), `landed := true`, nothing published |
| `Publish` | `Journaled`, observation store healthy: row := the appended status, claim released |
| `PublishFail` | `Journaled`, `obsFaulty`: the row write fails, the task ends (claim released), the journal keeps the Terminal; the next start republishes |
| `PublishEarly` | hazard only (`EARLY`): row published from the decided status before the append |
| `DiskFail`, `DiskHeal`, `ObsFail`, `ObsHeal`, `ExtSet` | environment actions |
| `Crash` | process death: task, row and in-flight starts are lost, the observation store is fresh and healthy; journal and `diskFaulty` survive. Also models a graceful engine shutdown (the task ends with no partial state and no publish) |

### Coarse actions (conformance instance, `wt_conf`)

`wt_conf` steps with `coarseStep` at driving-port granularity; the exhaustive checks use `fineStep`. `settle` runs the task's enabled progress to quiescence: `Decide`, then `AppendOk` or park in `Decided`, then `Publish` or `PublishFail`. The progress guards are pairwise disjoint, so the run is a function.

| Coarse action | Fine composition |
|---|---|
| `StartSettle` | claim free: journal has a Terminal, republish (no task); else task `Driving` then `settle` |
| `StartSettleTermFault` | claim free, journal empty, disk healthy, fault budget left: `StartFresh; Decide; DiskFail` (task `Decided`, disk faulty, Terminal append failing) |
| `StartSettleTermFaultLanded` | as `StartSettleTermFault`, but the Terminal append failed after committing: `journal := ext`, `tcount` 1, task `Decided`, claim held, disk faulty, `landed` (fine composition `StartFresh; Decide; DiskFail; AppendFail(b)`) |
| `StartLive` | claim held: the duplicate-start no-op |
| `HealSettle` | `DiskHeal` then `settle` (the parked append or read retries; a landed Terminal is not appended again) |
| `ObsHealSettle` | `ObsHeal` (no task is left `Journaled` at quiescence) |
| `DiskFail`, `ObsFail`, `ExtAny`, `Crash` | the fine action itself |

## Invariants and progress

| Name | Statement |
|---|---|
| `I_PUBLISHED_TERMINAL_NEVER_CHANGES` (D-WT) | `\|ever\| <= 1` |
| `I_ROW_IMPLIES_DURABLE_TERMINAL` (D-WT) | a row exists only if the journal holds the same status |
| `I_ONE_TERMINAL_ENTRY` (D-B1) | `tcount <= 1` |
| `I_NO_INFRA_TERMINAL` (D-WS) | `journal != FailedInfra` |
| `Safety` | the conjunction of the four |
| `EventuallyPublished` (temporal) | `FairProgress and <>[](not diskFaulty and not obsFaulty)` implies `<>[](journal != none and row == journal)`; conditional on the environment healing and staying healed |

**Fairness.** Weak fairness only on Overdrive's own actions: `StartLoad`, `StartClaim` (a start keeps being issued, WA8), `Decide`, `AppendOk` (the engine's retry re-attempting a parked append, WA6), `Publish`. None on `DiskHeal`, `ObsHeal`, `DiskFail`, `ObsFail`, `Crash`, `ExtSet`. With a persistently faulty disk the antecedent is false and no liveness is claimed; safety still holds: the task stays parked holding its claim, nothing is published, nothing is journaled as `FailedInfra`.

## Checks (14, `checks.toml`)

| Check | Main | Expect |
|---|---|---|
| `wt-safety-tlc` | `wt_ok` (fine) | holds (`Safety`) |
| `wt-live-published` | `wt_ok` | holds (`EventuallyPublished`) |
| `wt-hazard-publish-before-append` | `wt_bugPublishBeforeAppend` | violation of `I_PUBLISHED_TERMINAL_NEVER_CHANGES` |
| `wt-hazard-infra-terminal` | `wt_bugInfraTerminal` | violation of `I_NO_INFRA_TERMINAL` |
| `wt-hazard-stale-load-before-claim` | `wt_bugStaleLoadBeforeClaim` | violation of `I_ONE_TERMINAL_ENTRY` |
| `wt-hazard-retry-not-idempotent` | `wt_bugRetryNotIdempotent` | violation of `I_ONE_TERMINAL_ENTRY` |
| 8 named runs (`wt-run-*`) | `wt_conf` | holds; each asserts `Safety` at its steps |

Runs: `happy_path_publishes_after_durable_terminal`, `failed_terminal_append_then_restart_keeps_the_terminal`, `failed_terminal_append_retried_after_heal_publishes_the_same_status`, `failed_terminal_append_that_committed_is_idempotent_on_retry`, `step_append_failure_parks_the_body_and_retries_in_place`, `duplicate_start_while_the_claim_is_held_is_a_noop`, `crash_between_append_and_row_write_republishes_from_journal`, `terminal_in_journal_is_never_redriven`.

### Hazards, one per decision

- **publish-before-append** (ADR-0403): the row is published from the decided status before the Terminal append; a failed append releases the claim, the re-drive decides differently, two outcomes were published.
- **infra-terminal** (ADR-0404): a failed step append ends the drive and decides `FailedInfra`, which is journaled.
- **retry-not-idempotent** (ADR-0407): the retry of a failed Terminal append that had committed appends blindly instead of reconciling, so a second Terminal entry is appended (`tcount` 2).
- **stale-load-before-claim** (ADR-0405): `start` loads before claiming and trusts the snapshot, so a second Terminal entry is appended.

## Assumptions

| Id | Assumption | Discharged by |
|---|---|---|
| WA1 | a failed journal append leaves no partial entry and may or may not have committed; a failed read changes nothing; the caller's retry reloads and compares the journal's length with the entries it has written (ADR-0407). A failed step append that committed is equivalent to a successful step append followed by a crash and retry in the abstraction (the retry reconciles), so it adds no state | the JournalStore port contract, the SimJournalStore both-outcome hook contract test, and the real-redb recovery test over a failing storage backend (`docs/feature/dst-seed-exploration/feature-delta.md` section "Workflow terminal publication") |
| WA2 | the observation row index is process-local, lost at process death; the journal is durable | in-memory row index in `workflow_runtime/mod.rs`; redb journal (ADR-0066) |
| WA3 | one claim per instance (`ClaimSet`) | `workflow_runtime` claim contract and the `6b9bafde` regression test |
| WA4 | a successful append whose process crashes before returning is `Crash` after `AppendOk` | modelled |
| WA5 | a drive's outcome depends only on `ext`, and the retry's time (including time parked in an append or read retry) is excluded from a step's `max_duration` elapsed, so a disk fault never exhausts a step budget | workflows.md rule 3, `assert_replay_equivalent!`; ADR-0404; feature-delta P8 |
| WA6 | the retry of a failed append or read is a clock-driven engine action; its backoff, jitter and cap are not modelled, only that it is eventually re-attempted while enabled. A failed row write is not retried (the task ends; the next start republishes) | the DELIVER engine contract (ADR-0403, ADR-0404); the DST scenario driving `HealSettle` through the paused clock |
| WA7 | recovery of the disk and of the observation store is environment behaviour with no fairness; liveness is conditional on it healing and staying healed, and fault budgets are finite. A persistently failing disk is a failed node (ADR-0403). Recovery of the journal store from a failed storage call is by the adapter dropping its database and lazily reopening it (ADR-0406); the reopen heals only if the disk heals | ADR-0403 (failed-node statement); a stated boundary of the liveness claim |
| WA8 | the lifecycle reconciler re-issues `StartWorkflow` after a restart and keeps doing so (weak fairness on `StartLoad`/`StartClaim`) | `.claude/rules/reconcilers.md`, ADR-0084 resync pass |

## Not modelled

A failed STEP append that committed (equivalent to a successful step append plus a crash and retry, WA1); the adapter's drop and lazy reopen of its database (ADR-0406, WA7); multiple instances; the retry clock's backoff, jitter and cap; journal contents other than the first Terminal; the reconciler that reads the row; the reconciler itself (WA8); a foreign mutation of the journal (no actor on the appliance can do it).
