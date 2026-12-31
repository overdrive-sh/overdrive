# Quint specification: terminal-hook ownership (feature service-allocation-readiness-and-ending)

Model-checked specification of the protocols pinned by decisions D1, D3, D5, D6, D7, D8, D9, D10, D11, D13 and D14 (D15 and D16 consume the same model), and the B1 (ADR-0265) and B2 (ADR-0266) rulings of 2026-11-03, of
`docs/feature/service-allocation-readiness-and-ending/feature-delta.md` (ADR-0255 to ADR-0267), per
`.claude/rules/design.md` § "Concurrent protocols carry a model-checked Quint specification". It is the oracle for DISTILL
`quint-connect` drivers (`.claude/rules/testing.md` § "Quint conformance"; scenario S-9). D2 (the hook contract is
row-independent and idempotent) and D4 (the two shim hooks stay, `cleanup_restart_predecessor` gains none) are contract and
non-change decisions: they are covered by named runs and by assumption HO-3, with no hazard of their own. B3 (ADR-0258) is
text only: `failed_crash` abstracts the two Failed reasons the exit observer writes for a guest that ended on its own,
`WorkloadCrashedImmediately` and `VmOutOfMemory`; the shim's fail-closed supersessions of a `Running` row
(`MtlsInterceptInstallFailed`, `WorkloadNetnsProvisionFailed`, `DriverInternalError`) are not guest crashes and are outside this
class (they are `failed_other`). The specification is seven modules in six spec files (`hook_ownership`, `restart_authority`,
`liveness_gate`, `progress_deadline`, `stream_snapshot`, `guest_report`, `guest_report_host`); `guest_report` is the model check and
`guest_report_host` the conformance target. D12 (backend eligibility) has no model: it is a pure predicate over one hydrated fact, covered
by proptest S-46 and the composed S-47; `restart_authority` and `liveness_gate` carry no eligibility.

Run (the user's directive: metal, never Lima): `cargo xtask metal run -- cargo xtask quint typecheck`, then
`cargo xtask metal run -- cargo xtask quint check --subsystem service-allocation-readiness-and-ending [--name <check>]`.
Evidence: `evidence/summary.md` (written only by `--record`, which re-runs only stale checks unless given `--full`; `cargo xtask quint verify-evidence --subsystem service-allocation-readiness-and-ending`).

## Modules (each is a state machine with `init`, `step` and named runs)

Every module is parameterised by `OFF` (the rules switched off, for hazards) and `REC` (record `conf_step`, the action that
produced each state, for conformance: `quint test` emits no `mbt::actionTaken`, as in probe-count D-UP-1). Instances:
`*_ok` (REC = false, the design, model-checked), `*_conf` (REC = true; only the named runs are checked on it),
`*_bug*` (in `hazard/`, one decision's rule off).

| File | Decisions | Abstraction |
|---|---|---|
| `hook_ownership.qnt` | D1, D3, and D13, D16 of restart-history-across-replacement (D2, D4 by runs) | per allocation id (two ids: an attempt and its fresh-id successor): VM started, `on_alloc_running` (supervisor registered), `release_for_exit_emission` (gate), guest died (by itself or because the stop destroyed it), `ExitEvent` none/queued/consumed (one event per exit, a stop's included), the stop arm `StopEffects` (record, destroy, `kill_scope`: it writes no row and calls no hook or release), the observer's `Consume` (hook at the exit event, then the row write attempt; a landed write releases the slot), `Retry` (the observer's next round over a retained event) and `ProcessDies` (R27: a failed write retains the event and keeps the claim; a process death drops the retained event, the claim and the supervisor together), `VmReclamation`'s executor over a row whose execution is gone (D16: `ReclaimLost`, one atomic step, hook then row), finalize hook, supervisor present, terminal row, the stopper's slot (`claim`). Actors: shim start, watcher, observer, stop arm, `VmReclamation` executor, shim finalize |
| `restart_authority.qnt` | D5, D6, D7, D8 (D14 item 3 by `gl`) | one Service, attempts 0..CEIL with fresh ids; per attempt row state (`running`, `failed_crash`, `failed_other`, `t_startup`, `t_liveness`, `t_operator`, `t_clean`), startup probe row (`absent/fail/pass`, sequence, producer-counted streak), workload flag `gl` (the startup descriptor is `GuestListeners`: no `Fail` before the deadline; stop gate threshold 1 instead of `MAXA`), deadline, Stable, `terminal_announced`, stop outcome and stop failure stage (`landed`, `pre_commit`, `post_commit`, `row_write`: ADR-0446, ADR-0439), the committed stop intent `ci`, VM slot, the failure claim and its author. Actors: `ServiceLifecycle` (`stable`, `startup_stop`, `liveness_stop`), `WorkloadLifecycle` (`restart`, `give_up`), environment (crash, clean exit, operator stop, probe rows, deadline) |
| `liveness_gate.qnt` | D9 | one allocation: supervisor, retained liveness descriptors, liveness role absent/live, `committed` (the row carries Stable), the Stable write outcome (`landed`/`failed`: B1), `on_alloc_stable` hook, liveness streak and rows since Stable |
| `progress_deadline.qnt` | D10 | the Service stream's timer racing the lifecycle terminals; time in 10 s ticks (FLOOR 9 = 90 s, MARGIN 3 = 30 s, startup deadline 1 or 12 ticks); stream slots: one in the checked instance, two in the conformance instance (a redeploy opens a new stream with a new clock) |
| `stream_snapshot.qnt` | D11 | the stream's real subscription before the recorded-verdict scan, relist, and one-poll FIFO drain; the shim's commit and publish per attempt; `lag`, `read_fault`, fresh-id restart; `service_event_from_terminal` modelled by `proj` (restartable stops project to none). A test-local observation-port gate holds the first scan after the bus receiver exists; `Accepted` alone is not the subscription boundary. |
| `guest_report.qnt` | D13 items 1, 3, 10 (PR-1) | the beacon report channel: workload `wl`, the kernel `ring` (capacity 1), the single writer's `wire` (pair names and `exit`), the host reader's `rd`, the board's reported set (`rset`), the guest-report `wait`; ghosts `produced` (with a dropped marker), `eof`, `junk`; alphabet `tcp80`, `udp53` (declared), `other` (undeclared) |
| `guest_report.qnt` (module `guest_report_host`) | D13 items 3, 10 (A3) | the conformance projection of the host reader's half, the only conformance target of the report protocol: `rset`, `exitrep` (the exit observer's `AllocStatusRow` read through `ObservationStore::alloc_status_row`); model-only `wait`, `lines` (scripted input: `listen(p)`, `exit`, `junk`), `eof`; the pair of a valid line ranges over the declared pairs and one undeclared pair; `exitrep` is three-valued (`none` / `guest-reported` / `no-report`) and moves off `none` only by `VmmExit`, with a model-only guest status `gstat` set when the reader reads `exit`; actions `HostRead`, `AppendListen(p)`, `AppendExit`, `HostGarbage`, `BeaconClose`, `VmmExit`; no hazard, no invariant of its own |

D10 and D11 are two modules of one stream (the design lists them as one abstraction): D11's `armed` flag stands for D10's
deadline being armed after the read, and D10's `Open` arms at stream open. A combined module was built first and checked;
the split keeps each exhaustive check small and loses no property the
design names, because the one interplay (the deadline arms only when the read found no verdict) is the `armed` flag asserted
by the D11 runs.

`restart_authority`: the ceiling is the module parameter `CEIL`. The checks run on `ra_ok` (CEIL = 1, two attempts: the
restart, the give-up and the successor are all reached); the named runs run on `ra_conf` (CEIL = 5 = production
`RESTART_BACKOFF_CEILING`: restart iff `used < CEIL`, so 5 restarts and 6 attempts, ids 0..5; DG-1). The start outcome
(DG-2) is a nondeterministic parameter `ok` of the start-producing actions `Deploy(decl, gl, ok)` and `WLRestart(ok)`, applied
atomically (`ok`: `running` row, supervisor, VM; rejected: `failed_other`, never Running; there is no `pending` row state and no
`StartOk` / `StartRejected` action). `SLAnnounceTerminal(i)` (DG-12): every allocation `ServiceLifecycle` observes in `Failed`
or `Terminated` joins `terminal_announced` (`ann`), whatever its `started_at`; `NoStableOverPendingStop`'s disjointness clause
is therefore stated for `running` rows (a Stable allocation that later ended is both Stable and announced). The startup max_attempts is 2, the bound on startup rows per attempt is 3. The
dispatch of a stop is awaited inside the reconcile tick (RA-2, as probe-count PC-4), so its landed/failed outcome is decided
in the step that emits it.

## Invariants (named after the decision they defend)

| Module | Invariant | Decision | Meaning |
|---|---|---|---|
| hook_ownership | `NoRegisterAfterEnd` | D3 | a supervisor is never registered for an id after its end was claimed |
| | `ClaimHeldUntilRow` | D13 of restart-history-across-replacement (ADR-0439, ADR-0443) | the stopper's slot is held from `Driver::stop` until the observer's consumption of the stop's event writes the row (or finds it written) and releases it: a held slot implies a stop whose event is not yet consumed or is retained by the observer, and a consumed, written event never leaves the slot held |
| | `RetainedEventHoldsClaim` | R27 (ADR-0439) | an observer that retains the exit event of a stop keeps the claim, so reclamation cannot end the row under it |
| | `EndedImpliesEventuallyUnsupervised` (TLC temporal, weak fairness on Overdrive's own actions: the shim, the watcher, the observer, `VmReclamation`'s executor) | D1 and D16 of restart-history-across-replacement | an id with an `ExitEvent` out is eventually unsupervised, whatever the write outcome: by the observer's hook, or, when the observer's consumption failed, by the lost-execution executor |
| restart_authority | `NoStartupVerdictOverCrash` | D5 | no startup stop is decided for an allocation whose row is not `running` |
| | `CrashedAllocEventuallyDecidedByRestartAuthority` (temporal) | D5 | a failed allocation is eventually restarted or given up on by `WorkloadLifecycle` |
| | `OneAuthorPerEnding` | D6 | every failure claim on any row was authored by `workload_lifecycle` |
| | `StartupFailureNamedOnlyAtGiveUp` | D7 | a `startup_probe_failed` claim exists only as the final attempt's give-up |
| | `NoStableOverPendingStop` | D8 | `stable` is never announced for an announced id unless the latest startup row is `pass`; `terminal_announced` and Stable stay disjoint |
| | `CommittedStopIsNotSaved` | D20 of restart-history-across-replacement (ADR-0446) | Stable is never announced for an allocation whose committed stop intent (`ci`) stands: `ServiceLifecycle` owes it nothing and `WorkloadLifecycle` completes the stop. A ghost (`savedCommitted`), because a liveness stop commits over an already Stable allocation, which is not a save |
| | `FailedStartupStopIsRetried` (temporal) | D8 | an id that stays `running` with the gates holding, whose stop failed, is stopped again while it is owed; no newer row is needed (D12, ADR-0438) |
| | `LatePassUnstrandsTheInstance` (temporal) | D8 | an announced `running` id whose latest startup row is `pass` reaches Stable |
| liveness_gate | `LivenessOnlyAfterStable` | D9, B1 | the liveness role is live only for an id whose row carries Stable (`committed`) |
| | `StableEventuallyCommitted` (temporal, conditional on A-STORE: a write retried for ever lands) | B1 (ADR-0265) | a `Running`, supervised allocation with no committed Stable is eventually committed: a failed Stable write is emitted again |
| | `NoLivenessStopBeforeStable` | D9 | a liveness stop is never enabled or emitted for an id whose row does not carry Stable |
| | `NoLivenessForEndedId` | D9 | the liveness role is never live for an id whose supervisor was removed |
| | `LivenessStreakStartsAtStable` | D9 | the streak is at most the liveness rows written since Stable |
| progress_deadline | `HealthySlowStartNeverTimesOut` | D10, scoped by DL-6 | a Stable committed at or before the startup deadline never coexists with a `timeout` closure; the model starts the stream clock and the startup clock together (assumption DL-6: boot plus placement plus one evaluation is at most the 30 s margin; where it fails the timeout is honest and retracts nothing, exposure E-4) |
| stream_snapshot | `NoMissedTerminal` (temporal) | D11 | an open stream that has subscribed and read, whose current attempt has a committed projecting terminal, closes |
| | `RestartableStopNeverEndsStream` | D7, D11 | no closure from a startup or liveness stop, on the live path or the read path |
| | `FailedReadNeverWaits` | D11 | a failed read closes the stream as `error` |
| | `StreamEndsOnceHonestly` | D11 | the stream yields at most one verdict line, never `stable` unless a Stable was committed |
| guest_report | `ListenBeforeExit` | D13 item 1 | in the wire, every listen precedes `exit` |
| | `DeliveredBeforeExit` | D13 item 1 | when `exit` is on the wire, every produced, non-dropped event is on the wire before it |
| | `ExitEventuallyReported` (temporal; fair only on the host's read, conditional on init's writer steps) | D13 item 3 | if the guest's init keeps writing, a workload that exits with the beacon open ends the guest-report wait. Unconditionally it fails: finding `gr-finding-exit-report-needs-the-guest` |

Invariants that hold by construction were dropped from the checks, each after a guard-deletion trial (the action guard that
makes it hold removed in a scratch copy; a kept invariant, hazard or named run then failed, so the dropped invariant was
redundant): `SupervisorImpliesNotEnded` (subsumed by `EndedImpliesEventuallyUnsupervised` and the stop and finalize runs),
`StartupStopAtMostOncePerRow` (the retry runs), `StartupStopStopsTheInstance`, `StartupStopIsRestartable` and
`EarlyExitIffPreStartupCrash` (the runs that name the effect), `PreStartupCrashStaysObservable` (`NoStartupVerdictOverCrash`).
The real functions are tested directly: S-1, S-7, S-10, S-15, S-16, S-22, S-23, S-29, S-34, S-39, S-40. `NoStableOverPendingStop`
stays: no other check failed when its guards (the `terminal_announced` clause and the declared-probe pass requirement of the
Stable action) were deleted. Assumption SS-6 and the `Restart` guard that encodes it stay.

## Named runs (critical scenario -> run; all listed in `checks.toml`, `backend = "evaluator"`, on the `*_conf` instance)

| Scenario | Module | Run |
|---|---|---|
| #334 crash without restart | hook_ownership | `crash_without_restart` |
| #318 crash then fresh-id restart | hook_ownership | `crash_then_fresh_id_restart` |
| D1 outcome independence (write exhausted / NoWrite) | hook_ownership | `write_exhaustion_still_stops_probes` |
| D4, D13 (restart-history) operator or liveness stop: the arm destroys and writes no row; the stop's exit is one `ExitEvent` the observer consumes like any exit (hook, row, release); the slot is held until then | hook_ownership | `operator_or_liveness_stop_is_consumed_like_any_exit` |
| D4 finalize on a live VM | hook_ownership | `finalize_on_live_vm_stops_probes` |
| D2 double fire | hook_ownership | `double_fire_is_idempotent` |
| D5 crash after streak at max, then deadline | restart_authority | `crash_after_attempts_exhausted_then_deadline_passes` |
| D5 live path still stops | restart_authority | `running_alloc_with_exhausted_probes_past_deadline_is_stopped` |
| D6 pre-startup crash loop | restart_authority | `pre_startup_crash_loop_gives_up_early_exit` |
| D6 successor passes | restart_authority | `pre_startup_crash_then_successor_passes` |
| D6 post-pass crash loop | restart_authority | `crash_after_startup_pass_gives_up_backoff_exhausted` |
| D6 opt-out crash loop | restart_authority | `opt_out_service_crash_loop_gives_up_backoff_exhausted` |
| D6 non-crash failed row | restart_authority | `non_crash_failed_row_gives_up_backoff_exhausted` |
| D6 liveness-kill precedence | restart_authority | `liveness_kill_loop_gives_up_liveness_probe_failed` |
| D7 never passes, stop, restart, give-up | restart_authority | `startup_never_passes_loop_gives_up_startup_probe_failed` |
| R-2 latest startup row gates the stop (pass, fail, fail) | restart_authority | `pass_then_fails_before_stable_is_stopped` |
| D7 successor passes | restart_authority | `startup_stop_then_successor_passes_is_stable` |
| D7 last cause wins (both orders) | restart_authority | `startup_stop_then_crash_names_last_cause`, `crash_then_startup_stop_names_last_cause` |
| D7 a startup-stopped row restarts, an operator-stopped row beside it does not (no intentional-stop flag exists after D13) | restart_authority | `startup_stopped_row_restarts_operator_stopped_row_does_not` |
| D8 a late pass before the intent is committed ends the owed stop and reaches Stable | restart_authority | `late_pass_before_commit_ends_the_owed_stop` |
| D20 (restart-history, ADR-0446) a committed probe kill completes though the verdict lapses; ServiceLifecycle does not save it | restart_authority | `committed_probe_kill_completes_though_the_verdict_lapses` |
| R27 a failed stop row write is retried by the observer, the supervisor released at the exit event (startup and liveness stop) | restart_authority | `stop_row_write_failure_is_retried` |
| R27 (restart-history) a failed observer write is retried holding the claim (the hook fired; the event and the claim are retained, reclamation is not enabled; the retry writes the row and releases the slot) | hook_ownership | `failed_observer_write_is_retried_holding_the_claim` |
| D16, R27 (restart-history) the process dies while the observer retains the event: the claim, the event and the supervisor are lost together, the row stays `Running`, and the executor's one step (hook, then row) ends it | hook_ownership | `observer_death_with_retained_event_is_ended_by_reclamation` |
| D9 liveness failing during startup | liveness_gate | `liveness_failing_during_startup_is_not_stopped` |
| D9 starts at Stable, stops on failure | liveness_gate | `liveness_starts_at_stable_and_stops_on_failure` |
| D9 Stable after the end | liveness_gate | `stable_after_end_starts_no_liveness` |
| D9 opt-out | liveness_gate | `opt_out_service_starts_liveness_at_first_running_stable` |
| B1 a lost Stable write is re-announced | liveness_gate | `lost_stable_write_is_reannounced` |
| D10 slow start | progress_deadline | `slow_start_within_startup_deadline_reaches_stable_not_timeout` |
| D10 never ready | progress_deadline | `never_ready_times_out_with_last_attempt_cause` |
| D10 give-up inside the deadline | progress_deadline | `giveup_inside_deadline_wins_over_timeout` |
| D10 redeploy opens a new clock | progress_deadline | `redeploy_unchanged_opens_new_clock` |
| D11 redeploy of a Stable service | stream_snapshot | `redeploy_unchanged_of_stable_ends_stable` |
| D11 commit between subscribe and read | stream_snapshot | `terminal_between_subscribe_and_read_is_not_lost` |
| D11 restartable stop is not a verdict | stream_snapshot | `restartable_stop_recorded_is_not_a_verdict` |
| D11 superseded attempt | stream_snapshot | `superseded_attempt_terminal_is_not_reported` |
| D11 lag then relist | stream_snapshot | `lagged_relist_recovers_terminal` |
| D11 publish after a relist reaches the channel (FIFO) | stream_snapshot | `publish_after_relist_reaches_channel` |
| DG-12 crashed and start-rejected allocations join `terminal_announced` | restart_authority | `crashed_and_rejected_allocs_join_terminal_announced` |
| D11 failed read (G-8 failure projection) | stream_snapshot | `failed_read_ends_with_error` |
| D13 happy path and the drain race: a listen produced just before exit is on the wire before `exit` | guest_report | `listen_then_exit_drains_first` |
| D13 a dropped declared event leaves the set partial; the wait ends on `exit` | guest_report | `ring_drop_leaves_set_partial` |
| D13 the set reaches the declared pair (the input to `Pass`) while the wait stays open; `exitrep` stays `none` | guest_report_host | `host_all_declared_reported` |
| D13 an unparseable line is dropped; later lines still take effect; `VmmExit` after the guest status gives `guest-reported` | guest_report_host | `host_garbage_line_is_dropped` |
| D13 EOF with a partial set: the wait ends, the set is frozen; `VmmExit` with no guest status gives `no-report` | guest_report_host | `host_beacon_closes_with_partial_set` |
| D13 a listen read after `exit` does not change the set; `exitrep` stays `none` until `VmmExit`, then `guest-reported` | guest_report_host | `host_listen_after_exit_is_ignored` |
| D14 item 3 (PR-3) first `Fail` at the deadline with no earlier row stops the instance; the successor's first row is a `Pass` | restart_authority | `first_fail_at_deadline_with_no_earlier_row_stops` |

`failed_read_ends_with_error` is the G-8 unavailable boundary (`FailedReadNeverWaits`, S-42); `startup_stopped_row_restarts_operator_stopped_row_does_not` is the G-5 unrelated-state boundary (a startup-stopped row is
restarted and an operator-stopped row beside it is not). Each is the run a conformance driver pins for a boundary
the design names. `commit before or after the read` (the D11 race) is covered by `terminal_between_subscribe_and_read_is_not_lost`
together with the exhaustive `NoMissedTerminal`.

## Hazards (`hazard/`, `expect = "violation"`; one per decision)

| Decision | Instance | Rule removed | Violated |
|---|---|---|---|
| D1 | `hooks_bugHookGatedOnRowWrite` | the observer fires the hook only after a successful row write | `EndedImpliesEventuallyUnsupervised` |
| D3 | `hooks_bugGateBeforeRegistration` | the gate is released before registration | `NoRegisterAfterEnd` |
| D5 | `ra_bugGuardAcceptsFailed` | the startup-failure guard accepts a `failed` row | `NoStartupVerdictOverCrash` |
| D6 | `ra_bugSlFinalisesCrash` | `ServiceLifecycle` finalises a crash row with `early_exit` while `WorkloadLifecycle` restarts it | `OneAuthorPerEnding` |
| D7 | `ra_bugSlFinalisesStartup` | `ServiceLifecycle` writes `startup_probe_failed` on a live row (no stop) | `StartupFailureNamedOnlyAtGiveUp` (and `OneAuthorPerEnding`) |
| D12 (ADR-0438; was D8) | `ra_bugGateStopOnAnnounced` | the stop is gated on `not(terminal_announced)`, which emission sets, so an announced allocation whose stop failed is never re-planned | `FailedStartupStopIsRetried` |
| B1 | `lg_bugStampAtEmission` | `Stable` emission is guarded by a record that a `Stable` write was attempted, set at emission | `StableEventuallyCommitted` |
| D9 | `lg_bugSpawnAtRunning` | `on_alloc_running` spawns the liveness tasks | `LivenessOnlyAfterStable` (and `NoLivenessStopBeforeStable`, `LivenessStreakStartsAtStable`) |
| D10 | `pd_bugFixedCap` (one stream slot) | the fixed 90 s cap with a startup deadline above it | `HealthySlowStartNeverTimesOut` |
| D11 | `ss_bugReadBeforeSubscribe` | read the recorded verdict, then subscribe | `NoMissedTerminal` |
| D13 item 1 | `gr_bugNoDrainBeforeExit` | `WriterExit` is enabled without the ring being empty (the drain removed) | `DeliveredBeforeExit` (the single check `gr-hazard-no-drain-before-exit`, which expects a violation of `DeliveredBeforeExit`) |

No witnesses: every state of interest is reached by a named run. No Apalache checks: all instances are small and finite, TLC is
exhaustive.

## Assumptions (kernel, VMM, store, environment; each maps to a validation item or obligation)

| Id | Assumption | Discharged by |
|---|---|---|
| HO-1 | the gate send is the last effect of `release_for_exit_emission`; the watcher emits only after it | V5, S-4 |
| HO-2 | a driver reports the exit of a stop as one `ExitEvent`; the observer consumes it with the full effect of any exit (hook, row, release) | V1 (the VM driver emits the stop's event after the reap), the observer acceptance for a stop's event and the seeded `SimDriver` stop cases of § 3.4c |
| HO-3 | the hook is infallible, synchronous, idempotent; a no-op for an unknown id | V2, S-7 |
| HO-4 | a registered supervisor implies a held VM slot. The observer fires the hook at the exit event (ADR-0439) and keeps the slot until the row write has landed. A failed write retains the event and the claim and is retried, the row stays `Running` (R27); the environment assumption is that a store that fails for every writer for as long as it fails holds the row `Running`, and the failed attempts of a run are bounded. A process death clears the retained event, the slot and the supervisor together (all process-local); the lost-execution rule (ADR-0442) then ends the row. The state 'slot released, row `Running`, supervisor registered' has no producer. The stopper's slot is held from the stop until the observer's release (ADR-0443) | V7, the observer acceptance for a failed write (hook fired, event and claim retained, rounds retried) and the D16 executor test |
| HO-5 | the observer's driver upgrade succeeds while the process runs | V27 (`exit_observer.rs:262-265`, D1 Q2) |
| RA-1 | the D1 hook ran at a crash or stop: the supervisor is gone and the startup streak stops growing | S-1, S-5, V2 |
| RA-2 | the shim's `StopAllocation` dispatch is awaited inside the `ServiceLifecycle` reconcile tick, so a stop's outcome is known before the next evaluation, and the arm's cleanup effects are idempotent when it runs again | V28 (reads `mtls_lifecycle.stop_alloc` and the other effects), S-30 (scripted `SimDriver::stop` failure); the production claim is probe-count PC-4 (`reconciler_runtime.rs:1604-1640`) |
| RA-3 | a terminal row is never deleted or rewritten by a successor (fresh ids) | V9 |
| RA-4 | a dead guest cannot produce a startup `Pass`; probe rows are written only while the supervisor is present | V18, S-30 |
| RA-5 | a failed stop that stays owed is re-emitted on the teardown backoff (1, 2, 5, 10, 30 s, then every 60 s) whatever the probe period, from `ServiceLifecycle`'s retry memory while no committed intent stands (before the record, or a `Recorded` intent: its retry memory and its withdrawal) and from `WorkloadLifecycle`'s `cleanup_emissions` once one is committed; the model abstracts the emitter and the schedule as "any time later" | the G-4 and G-6 emission-schedule cases (`reconcile` with injected `tick.now_unix`) and the seeded persistent-failure case |
| RA-6 | a re-emission held back on its backoff is re-evaluated at its deadline (`next_evaluation_at` returns the earliest held deadline), an Overdrive timer, so weak fairness on the stop action is justified | the G-4 case "held-back tick is re-evaluated at the deadline" and the seeded persistent-failure case |
| LG-1 | `Stable` is committed before `on_alloc_stable` fires, on every Stable path | V19, S-31 |
| LG-2 | `start_liveness` is atomic with `stop_alloc` | V20, S-31 |
| LG-3 | the first liveness row lands one interval after the role goes live, streak 1 | S-31, S-32 |
| LG-4 | a committed `Stable` claim is never dropped while the allocation is `Running` (the premise that `committed` is monotone and that D12 reads) | V31, S-43 |
| DL-2 | the give-up reaches the bus no earlier than `6 x sd + 1` ticks | V15 |
| DL-3 | the stream receives every attempt-ending event published after it opened | V21 |
| DL-4 | the timer is the injected Clock, armed at stream open | S-35 |
| DL-6 | boot plus placement plus one evaluation is at most the 30 s margin (`PROGRESS_DEADLINE_MARGIN` = `VM_BOOT_DEADLINE`); scopes `HealthySlowStartNeverTimesOut`; where it fails the timeout is honest (exposure E-4) | V30, S-35 (f) |
| DL-5 | a CLI disconnect persists nothing; a redeploy opens a new stream with a new clock | S-35 (d) |
| SS-1 | the shim commits a row before it publishes the event for it | V23, S-41 |
| SS-2 | the stream receives every event published after it subscribed, except those a lagged receiver drops | V21, S-40 |
| SS-7 | the bus channel is FIFO per receiver (tokio broadcast); `Lag` drops all unseen events whereas tokio resumes at the oldest retained one after `Lagged`: harmless because the relist reads the store and commit precedes publish (SS-1); `Deliver` starts at the oldest event and drains the ready FIFO until a verdict or Pending, and is disabled while lagged; `Publish` still appends while lagged | V21, S-40 |
| SS-3 | `current_alloc` selects the current attempt | V25 |
| SS-4 | the recorded terminal equals the event's terminal | S-41 |
| SS-5 | the read and the relist are single atomic store scans | S-40 |
| SS-6 | an attempt's event is published before its successor is minted | V29 |
| GR-1 | the kernel enqueues a listen event for every `listen()` of the workload before the workload can observe the socket serving | V34, V35, V36 |
| GR-2 | the ring drops and counts on full; a dropped event is never delivered | V37 |
| GR-3 | vsock preserves the order of one stream; the host reader treats lines in the order read | V38 |
| GR-4 | the model starts with the workload running and the hooks attached (the workload is created directly in the workload cgroup with the programs attached; the `CLONE_INTO_CGROUP` claim is the V42 row of the feature delta, not restated here) | V36, V42 |

## Findings (underspecified points and exposures)

The architect's resolutions R-1 to R-4 (the reclaimed row, the latest startup row in the three gates, the E-2 exposure, the
SS-6 ordering) are recorded in the feature delta's § Pinned readings.

1. B2 modelling choices: `Crash` and `CleanExit` need a live VM slot (a guest whose VM was stopped by a failed-row-write stop
   cannot crash), and a startup `Pass` needs a live VM (RA-4). The liveness stop's retry is modelled as re-enabling the stop
   while the row is `Running` and Stable (the liveness row streak is `liveness_gate`'s). Neither is stated verbatim by the design;
   both follow V18 and ADR-0266's "probe rows against a dead guest are harmless".
2. Not modelled, stated by the design: a disconnected bus (`Closed` gives `StreamInterrupted`, G-8), backend membership and
   readiness, the Job kind, and the reconciler backoff (a restart is enabled any time after its terminal row). A clean exit
   (`Terminated`, `Stopped { Process }`) is modelled as restartable and budget-consuming because D6.b says it gives up as
   `BackoffExhausted` in production; D6 and D7 do not otherwise state its restart treatment.
3. Liveness-stop retry in conformance: the run `stop_row_write_failure_is_retried` drives the liveness stop's retry by a new
   liveness probe row. The model re-enables the stop while the row is `Running` and `Stable`; the streak is `liveness_gate`'s,
   so the conformance driver supplies the new liveness row through the recording prober.

## guest_report: coverage split and modelling notes

User ruling 2026-11-04: `overdrive-init` has no writer seam, so the guest-half invariants (`ListenBeforeExit`,
`DeliveredBeforeExit`, the drain rule) are covered by Tier-3 real boots only (V36, scenario G-10 (9)). The full `guest_report`
module is not a conformance target; its two runs, the two invariants, `ExitEventuallyReported` and the one hazard are the
design's model check. The conformance target is `guest_report_host` (A3).

`guest_report_host` actions to driving port (every handler calls the owner through the `BeaconIo` seam, `SimBeaconIo`):

| Action | Driving-port call |
|---|---|
| `HostRead` | `SimBeaconIo::release_read` (the real reader consumes the next scripted line and routes it, D13 item 3) |
| `AppendListen(p)` | `SimBeaconIo::guest_write` of a valid `LISTEN <proto> <port>` line |
| `AppendExit` | `SimBeaconIo::guest_write` of an `EXIT` line |
| `HostGarbage` | `SimBeaconIo::guest_write` of an unparseable line |
| `BeaconClose` | `SimBeaconIo::guest_close` |
| `VmmExit` | `SimVmm::exit_process` plus `Driver::release_for_exit_emission`; the production exit observer then writes the `AllocStatusRow`. Preconditions: a started VM with an accepted READY/EXEC session (a pending exit release), no `Driver::stop`, the `Running` row committed first. The `wait == ended` guard abstracts the driver's ordering (`HostRead` before `VmmExit`); see finding 6 |

Pinned accessors: `rset` is `GuestListenerReports::reported(alloc)` (read while the entry is open: it is removed only by
`close`, a lifecycle call that is not an action of the projection, D13 item 10); `exitrep` is projected from the exit observer's `AllocStatusRow` through `ObservationStore::alloc_status_row`, three-valued: `none` (no row, or a non-terminal row), `guest-reported` (`Terminated` / `Stopped{Process}`, or `Failed` / `WorkloadCrashedImmediately{exit_code: Some}`), `no-report` (`Failed` / `WorkloadCrashedImmediately{exit_code: None}`, or `Failed` / `VmOutOfMemory`). Only `VmmExit` moves it off `none`; a read of `exit` does not set it. `gstat`, `wait`, `lines` and `eof` are model-only and never projected. Named runs:
`host_all_declared_reported`, `host_garbage_line_is_dropped`, `host_beacon_closes_with_partial_set`,
`host_listen_after_exit_is_ignored` (the reader's rule: a `listen` read after the wait ended does not change `rset`). The full module's runs are `listen_then_exit_drains_first` and `ring_drop_leaves_set_partial`; the host-visible scenarios are the `guest_report_host` runs.

4. The design's variable `set` is named `rset` in the spec (`set` is a Quint built-in name). `Idle` is the house stutter step.
5. Not stated by the design, modelled minimally: `ready` is not on the wire (no action writes it and no host rule reads it);
   the workload starts running (no start action); `HostGarbage` is a host-side delivery of an unparseable line from the scripted
   line source, not a wire append (the single writer never writes garbage); the writer cannot append once the beacon is closed;
   the reader consumes the entries written before EOF and then sees EOF; `WriterDrain` is one atomic move of the whole ring.

6. `VmmExit` maps to `SimVmm::exit_process` and the exit-gate release. The existing `VmStop` handler of `quint_flows_beacon.rs` (`vm_stop`) calls `SimVmm::exit_process(pid, Some(0), None)`, wakes the beacon sim (`observe_vm_exits`) and releases the unread reads of that VM; it does not call `Driver::release_for_exit_emission`, so it does not release the exit watcher's pre-emit gate, and it does not take the exit receiver or read an `ExitEvent`. A `guest_report_host` driver therefore has to fire the release itself and read `exitrep` from the `AllocStatusRow` the exit observer writes; the design pins this mapping (D15, D16).

## restart_authority and the guest-listener producer

The workload-level flag `gl` (set at `Deploy` beside `decl`, only with `decl`) marks a Service whose startup descriptor is
`GuestListeners` (D14 item 3). It carries exactly two rules: a `Fail` row is written only once the deadline has passed (the
producer rule, PR-3; a `Pass` is unconstrained), and the stop gate threshold is `sstreak >= 1` instead of `MAXA`. The counter
is honest for both kinds: `sstreak` is the producer-counted consecutive `Fail` rows (capped at `MAXA`, the model's bound) and 0
on a `Pass`, so an explicit `[[health_check.startup]]` dial probe (`gl` unset) keeps the counted rule that D15 and G-10 (6) say
is unchanged. Runs: `first_fail_at_deadline_with_no_earlier_row_stops` (`gl` set; the first `Fail` at the deadline carries
`sstreak == 1` and enables the stop; the successor's `Pass` is the first row of its attempt),
`explicit_probe_fail_after_deadline_keeps_counted_streak` (`gl` unset; the first `Fail` after the deadline does not enable the
stop, the second does). The D8 / D12 re-emission for `gl` is folded into the first run (the first stop fails before the hook and stays owed; its re-emission lands, `sstreak` 1, `sseq` 1, ). `gl` is pinned false in `ra_ok` and in every hazard instance (module parameter `GLFREE = false`) and free only in `ra_conf`. A startup `Pass` with no earlier `Fail` is reached by
`pre_startup_crash_then_successor_passes` and `startup_stop_then_successor_passes_is_stable`.

No hazard for the gate threshold: under "the gate uses `MAXA` for `gl`" every restart_authority invariant and temporal property
still holds (checked by a scratch trial), because every property is stated relative to the gate itself; only the named run
`first_fail_at_deadline_with_no_earlier_row_stops` fails. The run is the evidence; a property that a `gl` workload whose first
`Fail` at the deadline is eventually stopped would be new scope and is not added.

## Fairness policy (design.md "Fairness only on Overdrive's own actions", user ruling 2026-11-30)

- **guest_report.** `ExitEventuallyReported` was fair on init's writer steps (`WriterForward`, `WriterDrain`, `WriterExit`) and the
  host read. Init runs in the guest, so only `HostRead` keeps fairness; the writer steps are a named premise (`GuestInitRuns`) and the
  property says what it can: if init keeps writing, the wait ends. `BeaconClose` (the VMM exiting closes the beacon, which also ends
  the wait) is an environment event with no fairness. **Finding, no bound in the code:** the host's guest-report wait
  (`drain_guest_report`, `crates/overdrive-worker/src/vm_driver.rs:2514-2540`) races the beacon line against the VMM's exit and has no
  deadline (the startup deadline `VM_BOOT_DEADLINE`, `vm_driver.rs:67`, ends only the boot wait, before READY, and the exit watch
  `:978-1000` ends the beacon writer only after the VMM exits). A workload that exited under an init that never writes EXIT and never
  powers the VM off holds the wait, and the allocation's exit row, until the VMM is ended from outside (an operator stop).
  `ExitReportedWithoutTheGuest` (fair on `HostRead` only) fails: check `gr-finding-exit-report-needs-the-guest`, `expect = "violation"`.
  Fixing it needs a bound on the post-exit wait (a design decision, not made here).
- **liveness_gate.** `StableEventuallyCommitted` was already conditional on `weakFair(StableCommit("landed"))`; the premise is now
  named `StoreLandsAWrite` and justified: assumption **A-STORE**, a Stable write that `ServiceLifecycle` re-emits on every evaluation
  (B1, the retrying caller is in the model) lands at some point. The store is Overdrive's own local observation store; a store that
  fails every write for ever is a broken node, no protocol rule helps, and the property is not claimed for it (persistent store
  failure is not modelled). Discharged by: the existing re-announce run `lost_stable_write_is_reannounced` and the conformance
  replay with an injected failing write that then succeeds.

## ADR-0438 (restart-history-across-replacement D12): the act-once marker is deleted

`ServiceLifecycleView.startup_last_acted_run` and `liveness_last_acted_run` no longer exist, so the model has no `acted`
variable. A startup stop is *owed* while the three gates and the D5 guard hold on a `running` row (`startupStopEnabled` =
`startupGates and startupGuard`, no marker), and a failed stop stays owed and is planned again with no newer startup row
(`retryDue` no longer needs one; `FailedStartupStopIsRetried` keeps its shape under weak fairness on `stopAny`).

**Execution model (assumption).** One atomic step of the owner is one evaluation of `ServiceLifecycle` for the workload's
target: it plans the whole owed set and dispatches it, awaited in the same tick (PC-4). The stop's dispatch outcome
(`landed`, `pre_commit`, `post_commit`, `row_write`) completes within that step. The environment's actions are the probe rows, the
deadline, crash, clean exit and operator stop.

**The paced re-emission is not modelled (stated, not omitted).** ServiceLifecycle holds a re-emission back on the teardown
backoff (`probe_kill_emissions`, ADR-0438, G-4). The spec's own treatment of every backoff is "any time later" (header
comment): the stop action may be scheduled at any later point, and the liveness property is stated under weak fairness on
the stop. An Overdrive-owned fair timer would add no state any invariant reads, so none is added; the pacing is a
pure-function `reconcile` case and a seeded-simulation case. The model also keeps its guard that a pending startup stop is
taken in the same tick as every other `ServiceLifecycle` action (`IDS.forall(j => not(startupStopEnabled(...)))`); a
held-back re-emission, in which another action runs while an owed stop waits on its backoff, is therefore not an
interleaving of the model, and a conformance driver advances the injected clock past the backoff before it drives a
re-emission.

The ghost `g.emitCount`, its `EMITCAP` saturation and the increment in `SLStartupStop` are deleted: no invariant or property
reads it, and it existed to bound a state space the named runs do not need. Its four expectations are gone with it
(`first_fail_at_deadline_with_no_earlier_row_stops`, `late_pass_before_commit_ends_the_owed_stop`,
`stop_row_write_failure_is_retried`, and the deleted run `failed_startup_stop_is_retried_while_owed`). The `Ghost` record keeps
`startupOverTerm` and `stableOverAnn`.

**`NoStrandedStop` and `hookBeforeRowWrite` (B2) are deleted: not load-bearing for convergence.** `NoStrandedStop` said a
`running` row whose VM slot is not live has a supervisor present, "so its next probe row re-emits the stop". Under D12 the stop is
owed from the persisted rows (the gates), not from a next probe row, so a missing supervisor strands nothing: with the hook
before the row write the stop is still owed and its re-emission lands. The invariant restated a proxy for the retry the marker
deletion removed, and its hazard `ra_bugHookBeforeRowWrite` falsified the proxy directly. ADR-0266's order (effects, row write,
hook) is superseded by ADR-0443: the stop arm writes no row and calls no hook; the observer's order (hook, row write, release) is the
one modelled, in the `hook_ownership` run `operator_or_liveness_stop_is_consumed_like_any_exit` (`StopEffects`, then `Die`, `Emit`
and `Consume`: the supervisor is released after the row) and checked by its conformance driver. Keeping the invariant would need an outcome form
(a failed stop is re-planned while the supervisor is absent), which `FailedStartupStopIsRetried` already states. The run
`failed_startup_stop_is_retried_while_owed` is deleted: its actions are those of `first_fail_at_deadline_with_no_earlier_row_stops`
(a failed stop at `pre_commit`, still enabled and `retryDue`, then a landing re-emission) and `stop_row_write_failure_is_retried`
(the same at `row_write`), and `FailedStartupStopIsRetried` states the property.

**No `Draining` row, a standing stop intent (D14, D17).** The model gains no row class. A stop that fails after its record leaves a `Running` row with a standing stop intent, which the driver's `row_class` already projects as `running` (a stop still owed); the model's "stop owed" is emitter-agnostic. The emitter is `ServiceLifecycle` while no intent stands (the record failed) and `WorkloadLifecycle` (G-3) once one stands (RA-5). At that step the driver asserts that `ServiceLifecycle::reconcile` over the same facts plans no `StopAllocation` (the `no standing intent` gate); there is no model-level expectation, because the model has no intent state to hold one.

**Conformance projection and drivers.** The conformance `State` has no `acted`; the driver does not read `startup_last_acted_run`,
and advances the injected clock past the backoff before it drives a re-emission; it loses `emitCount` from its `State`.

**Hazard (one per decision).** `ra_bugGateStopOnAnnounced` is the D12 hazard, renamed for the rule it violates (it gates the stop on `terminal_announced` membership, which emission sets): gate the stop on `not(a.ann)` (the
`terminal_announced` membership emission sets), so an announced allocation whose stop failed is never planned again; it
violates `FailedStartupStopIsRetried`. `lg_bugStampAtEmission` is B1's hazard of the `Stable` write, which shares no rule with D12's.

## Hook ownership after the stop-path redesign (restart-history-across-replacement D13, D16, D17)

`hook_ownership` models the redesigned stop: `StopEffects` records the intent and destroys the execution and writes no row and calls no hook or release; the guest's death is one `ExitEvent` (`Die`, `Emit`) that `Consume` handles like any exit (hook, row write, release of the slot, for every outcome). `StopRow`, `StopHook`, `RecordEnd`, `RecordFails` and `ReleaseClaim` of the earlier shape are deleted. R27 replaces the earlier `ObserverFails`: a failed `Consume` (`wrote = false`) fires the hook (the supervisor is released), writes no row and RETAINS the event and the claim (`ret`); `Retry` is the observer's next round (Overdrive's own, fair), and `ProcessDies` (the environment) drops the retained event, the claim and the supervisor together, after which `ReclaimLost` (the executor's one atomic step, hook then row, merged from the earlier `ReclaimLostRow` and `ReclaimLostHook`, which split one production step) ends the row. New invariant `ClaimHeldUntilRow` and its hazard `hooks-hazard-observer-drops-stop-event` (the observer consumes a stop's event with no effect: the slot stays held past the consumed event). `EndedImpliesEventuallyUnsupervised` carries weak fairness on `Retry` and `ReclaimLost` (Overdrive's own), so the row a failed write leaves is ended. New invariant `RetainedEventHoldsClaim`.

`FinalizeFailed` stays: `canStop` requires that no terminal row exists (the arm over a terminal row runs the idempotent cleanup only, ADR-0443 item 1), so a stop never takes the slot over a row `Finalize` wrote.

Measured: `hooks_ok` 641 distinct states (0 s). The largest main of the subsystem is `ra_ok` at 29,508 distinct states; the largest check of the recorded evidence is `ra-crashed-alloc-eventually-decided-by-restart-authority` at 42.7 s; the sum of the 84 recorded per-check times is 745.9 s (12.4 minutes, slightly above the 12-minute series ceiling; 41 checks were carried over unchanged from earlier parallel runs and 43 re-run in this revision's record run; the excess is in checks this revision did not change).
