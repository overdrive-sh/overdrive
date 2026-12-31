# Quint evidence — `service-allocation-readiness-and-ending`

Written by `cargo xtask quint check --subsystem service-allocation-readiness-and-ending --record`; do not edit. `cargo xtask quint verify-evidence --subsystem service-allocation-readiness-and-ending` checks it against the specs.

| | |
|---|---|
| Result | 88 of 88 check(s) matched `expect` |
| Run | `215617-1798727051.793`, 2026-12-31T14:24:11.792572928Z → 2026-12-31T14:25:16.335005696Z |
| Jobs | 64 |
| Carried over | 41 check(s) were not re-run by this run: their inputs are unchanged since the run named in their `run_id` in summary.json |
| Git | `d71802141f36f22e38f5ca1f4c0edb5c02d2b178` (dirty worktree) |
| Quint | 0.32.0 |
| Apalache | 0.56.1 \| build: 70cdaf4 |
| Java | openjdk version "21.0.12.1" 2026-08-18 LTS |
| Kernel | 7.0.0-48-generic |

| Check | Spec | Main | Property | Backend | Bound | Expect | Outcome | Result | Attempts | Seconds | Retry s | Wall s | Evidence |
|---|---|---|---|---|---|---|---|---|---:|---:|---:|---:|---|
| hooks-no-register-after-end | hook_ownership.qnt | hooks_ok | invariant `NoRegisterAfterEnd` | tlc | exhaustive | holds | holds | PASS | 1 | 14.6 | 0.0 | 14.6 |  |
| hooks-claim-held-until-row | hook_ownership.qnt | hooks_ok | invariant `ClaimHeldUntilRow` | tlc | exhaustive | holds | holds | PASS | 1 | 9.3 | 0.0 | 9.3 |  |
| hooks-retained-event-holds-claim | hook_ownership.qnt | hooks_ok | invariant `RetainedEventHoldsClaim` | tlc | exhaustive | holds | holds | PASS | 1 | 13.0 | 0.0 | 13.0 |  |
| hooks-hazard-observer-drops-stop-event | hazard/hook_ownership_hazards.qnt | hooks_bugObserverDropsStopEvent | invariant `ClaimHeldUntilRow` | tlc | exhaustive | violation | violation | PASS | 1 | 11.4 | 0.0 | 11.4 | [traces/hooks-hazard-observer-drops-stop-event.txt](traces/hooks-hazard-observer-drops-stop-event.txt) [traces/hooks-hazard-observer-drops-stop-event.tlc.txt](traces/hooks-hazard-observer-drops-stop-event.tlc.txt) |
| hooks-ended-implies-eventually-unsupervised | hook_ownership.qnt | hooks_ok | temporal `EndedImpliesEventuallyUnsupervised` | tlc | exhaustive | holds | holds | PASS | 1 | 14.6 | 0.0 | 14.6 |  |
| hooks-hazard-hook-gated-on-row-write | hazard/hook_ownership_hazards.qnt | hooks_bugHookGatedOnRowWrite | temporal `EndedImpliesEventuallyUnsupervised` | tlc | exhaustive | violation | violation | PASS | 1 | 10.4 | 0.0 | 10.4 | [traces/hooks-hazard-hook-gated-on-row-write.txt](traces/hooks-hazard-hook-gated-on-row-write.txt) [traces/hooks-hazard-hook-gated-on-row-write.tlc.txt](traces/hooks-hazard-hook-gated-on-row-write.tlc.txt) |
| hooks-hazard-gate-before-registration | hazard/hook_ownership_hazards.qnt | hooks_bugGateBeforeRegistration | invariant `NoRegisterAfterEnd` | tlc | exhaustive | violation | violation | PASS | 1 | 9.8 | 0.0 | 9.8 | [traces/hooks-hazard-gate-before-registration.txt](traces/hooks-hazard-gate-before-registration.txt) [traces/hooks-hazard-gate-before-registration.tlc.txt](traces/hooks-hazard-gate-before-registration.tlc.txt) |
| hooks-run-crash-without-restart | hook_ownership.qnt | hooks_conf | run `crash_without_restart` | evaluator | run | holds | holds | PASS | 1 | 3.2 | 0.0 | 3.2 |  |
| hooks-run-crash-then-fresh-id-restart | hook_ownership.qnt | hooks_conf | run `crash_then_fresh_id_restart` | evaluator | run | holds | holds | PASS | 1 | 3.7 | 0.0 | 3.7 |  |
| hooks-run-write-exhaustion-still-stops-probes | hook_ownership.qnt | hooks_conf | run `write_exhaustion_still_stops_probes` | evaluator | run | holds | holds | PASS | 1 | 3.7 | 0.0 | 3.7 |  |
| hooks-run-operator-or-liveness-stop-is-consumed-like-any-exit | hook_ownership.qnt | hooks_conf | run `operator_or_liveness_stop_is_consumed_like_any_exit` | evaluator | run | holds | holds | PASS | 1 | 3.7 | 0.0 | 3.7 |  |
| hooks-run-finalize-on-live-vm-stops-probes | hook_ownership.qnt | hooks_conf | run `finalize_on_live_vm_stops_probes` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| hooks-run-double-fire-is-idempotent | hook_ownership.qnt | hooks_conf | run `double_fire_is_idempotent` | evaluator | run | holds | holds | PASS | 1 | 3.9 | 0.0 | 3.9 |  |
| hooks-run-failed-observer-write-is-retried-holding-the-claim | hook_ownership.qnt | hooks_conf | run `failed_observer_write_is_retried_holding_the_claim` | evaluator | run | holds | holds | PASS | 1 | 2.9 | 0.0 | 2.9 |  |
| hooks-run-observer-death-with-retained-event-is-ended-by-reclamation | hook_ownership.qnt | hooks_conf | run `observer_death_with_retained_event_is_ended_by_reclamation` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| ra-no-startup-verdict-over-crash | restart_authority.qnt | ra_ok | invariant `NoStartupVerdictOverCrash` | tlc | exhaustive | holds | holds | PASS | 1 | 44.6 | 0.0 | 44.6 |  |
| ra-one-author-per-ending | restart_authority.qnt | ra_ok | invariant `OneAuthorPerEnding` | tlc | exhaustive | holds | holds | PASS | 1 | 45.9 | 0.0 | 45.9 |  |
| ra-startup-failure-named-only-at-give-up | restart_authority.qnt | ra_ok | invariant `StartupFailureNamedOnlyAtGiveUp` | tlc | exhaustive | holds | holds | PASS | 1 | 45.9 | 0.0 | 45.9 |  |
| ra-no-stable-over-pending-stop | restart_authority.qnt | ra_ok | invariant `NoStableOverPendingStop` | tlc | exhaustive | holds | holds | PASS | 1 | 45.9 | 0.0 | 45.9 |  |
| ra-committed-stop-is-not-saved | restart_authority.qnt | ra_ok | invariant `CommittedStopIsNotSaved` | tlc | exhaustive | holds | holds | PASS | 1 | 48.0 | 0.0 | 48.0 |  |
| ra-crashed-alloc-eventually-decided-by-restart-authority | restart_authority.qnt | ra_ok | temporal `CrashedAllocEventuallyDecidedByRestartAuthority` | tlc | exhaustive | holds | holds | PASS | 1 | 64.1 | 0.0 | 64.1 |  |
| ra-failed-startup-stop-is-retried | restart_authority.qnt | ra_ok | temporal `FailedStartupStopIsRetried` | tlc | exhaustive | holds | holds | PASS | 1 | 55.2 | 0.0 | 55.2 |  |
| ra-late-pass-unstrands-the-instance | restart_authority.qnt | ra_ok | temporal `LatePassUnstrandsTheInstance` | tlc | exhaustive | holds | holds | PASS | 1 | 51.3 | 0.0 | 51.3 |  |
| ra-hazard-guard-accepts-failed | hazard/restart_authority_hazards.qnt | ra_bugGuardAcceptsFailed | invariant `NoStartupVerdictOverCrash` | tlc | exhaustive | violation | violation | PASS | 1 | 17.9 | 0.0 | 17.9 | [traces/ra-hazard-guard-accepts-failed.txt](traces/ra-hazard-guard-accepts-failed.txt) [traces/ra-hazard-guard-accepts-failed.tlc.txt](traces/ra-hazard-guard-accepts-failed.tlc.txt) |
| ra-hazard-sl-finalises-crash | hazard/restart_authority_hazards.qnt | ra_bugSlFinalisesCrash | invariant `OneAuthorPerEnding` | tlc | exhaustive | violation | violation | PASS | 1 | 16.8 | 0.0 | 16.8 | [traces/ra-hazard-sl-finalises-crash.txt](traces/ra-hazard-sl-finalises-crash.txt) [traces/ra-hazard-sl-finalises-crash.tlc.txt](traces/ra-hazard-sl-finalises-crash.tlc.txt) |
| ra-hazard-sl-finalises-startup | hazard/restart_authority_hazards.qnt | ra_bugSlFinalisesStartup | invariant `StartupFailureNamedOnlyAtGiveUp` | tlc | exhaustive | violation | violation | PASS | 1 | 17.4 | 0.0 | 17.4 | [traces/ra-hazard-sl-finalises-startup.txt](traces/ra-hazard-sl-finalises-startup.txt) [traces/ra-hazard-sl-finalises-startup.tlc.txt](traces/ra-hazard-sl-finalises-startup.tlc.txt) |
| ra-hazard-gate-stop-on-announced | hazard/restart_authority_hazards.qnt | ra_bugGateStopOnAnnounced | temporal `FailedStartupStopIsRetried` | tlc | exhaustive | violation | violation | PASS | 1 | 54.7 | 0.0 | 54.7 | [traces/ra-hazard-gate-stop-on-announced.txt](traces/ra-hazard-gate-stop-on-announced.txt) [traces/ra-hazard-gate-stop-on-announced.tlc.txt](traces/ra-hazard-gate-stop-on-announced.tlc.txt) |
| ra-run-crash-after-attempts-exhausted-then-deadline-passes | restart_authority.qnt | ra_conf | run `crash_after_attempts_exhausted_then_deadline_passes` | evaluator | run | holds | holds | PASS | 1 | 6.6 | 0.0 | 6.6 |  |
| ra-run-running-alloc-with-exhausted-probes-past-deadline-is-stopped | restart_authority.qnt | ra_conf | run `running_alloc_with_exhausted_probes_past_deadline_is_stopped` | evaluator | run | holds | holds | PASS | 1 | 5.9 | 0.0 | 5.9 |  |
| ra-run-pre-startup-crash-loop-gives-up-early-exit | restart_authority.qnt | ra_conf | run `pre_startup_crash_loop_gives_up_early_exit` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| ra-run-pre-startup-crash-then-successor-passes | restart_authority.qnt | ra_conf | run `pre_startup_crash_then_successor_passes` | evaluator | run | holds | holds | PASS | 1 | 5.0 | 0.0 | 5.0 |  |
| ra-run-crash-after-startup-pass-gives-up-backoff-exhausted | restart_authority.qnt | ra_conf | run `crash_after_startup_pass_gives_up_backoff_exhausted` | evaluator | run | holds | holds | PASS | 1 | 6.3 | 0.0 | 6.3 |  |
| ra-run-opt-out-service-crash-loop-gives-up-backoff-exhausted | restart_authority.qnt | ra_conf | run `opt_out_service_crash_loop_gives_up_backoff_exhausted` | evaluator | run | holds | holds | PASS | 1 | 7.1 | 0.0 | 7.1 |  |
| ra-run-non-crash-failed-row-gives-up-backoff-exhausted | restart_authority.qnt | ra_conf | run `non_crash_failed_row_gives_up_backoff_exhausted` | evaluator | run | holds | holds | PASS | 1 | 6.8 | 0.0 | 6.8 |  |
| ra-run-liveness-kill-loop-gives-up-liveness-probe-failed | restart_authority.qnt | ra_conf | run `liveness_kill_loop_gives_up_liveness_probe_failed` | evaluator | run | holds | holds | PASS | 1 | 7.1 | 0.0 | 7.1 |  |
| ra-run-startup-never-passes-loop-gives-up-startup-probe-failed | restart_authority.qnt | ra_conf | run `startup_never_passes_loop_gives_up_startup_probe_failed` | evaluator | run | holds | holds | PASS | 1 | 6.3 | 0.0 | 6.3 |  |
| ra-run-startup-stop-then-successor-passes-is-stable | restart_authority.qnt | ra_conf | run `startup_stop_then_successor_passes_is_stable` | evaluator | run | holds | holds | PASS | 1 | 6.8 | 0.0 | 6.8 |  |
| ra-run-startup-stop-then-crash-names-last-cause | restart_authority.qnt | ra_conf | run `startup_stop_then_crash_names_last_cause` | evaluator | run | holds | holds | PASS | 1 | 5.9 | 0.0 | 5.9 |  |
| ra-run-crash-then-startup-stop-names-last-cause | restart_authority.qnt | ra_conf | run `crash_then_startup_stop_names_last_cause` | evaluator | run | holds | holds | PASS | 1 | 6.6 | 0.0 | 6.6 |  |
| ra-run-startup-stopped-row-restarts-operator-stopped-row-does-not | restart_authority.qnt | ra_conf | run `startup_stopped_row_restarts_operator_stopped_row_does_not` | evaluator | run | holds | holds | PASS | 1 | 6.8 | 0.0 | 6.8 |  |
| ra-run-late-pass-before-commit-ends-the-owed-stop | restart_authority.qnt | ra_conf | run `late_pass_before_commit_ends_the_owed_stop` | evaluator | run | holds | holds | PASS | 1 | 6.6 | 0.0 | 6.6 |  |
| lg-liveness-only-after-stable | liveness_gate.qnt | lg_ok | invariant `LivenessOnlyAfterStable` | tlc | exhaustive | holds | holds | PASS | 1 | 8.8 | 0.0 | 8.8 |  |
| lg-no-liveness-stop-before-stable | liveness_gate.qnt | lg_ok | invariant `NoLivenessStopBeforeStable` | tlc | exhaustive | holds | holds | PASS | 1 | 8.3 | 0.0 | 8.3 |  |
| lg-no-liveness-for-ended-id | liveness_gate.qnt | lg_ok | invariant `NoLivenessForEndedId` | tlc | exhaustive | holds | holds | PASS | 1 | 11.0 | 0.0 | 11.0 |  |
| lg-liveness-streak-starts-at-stable | liveness_gate.qnt | lg_ok | invariant `LivenessStreakStartsAtStable` | tlc | exhaustive | holds | holds | PASS | 1 | 11.5 | 0.0 | 11.5 |  |
| lg-hazard-spawn-at-running | hazard/liveness_gate_hazards.qnt | lg_bugSpawnAtRunning | invariant `LivenessOnlyAfterStable` | tlc | exhaustive | violation | violation | PASS | 1 | 8.3 | 0.0 | 8.3 | [traces/lg-hazard-spawn-at-running.txt](traces/lg-hazard-spawn-at-running.txt) [traces/lg-hazard-spawn-at-running.tlc.txt](traces/lg-hazard-spawn-at-running.tlc.txt) |
| lg-run-liveness-failing-during-startup-is-not-stopped | liveness_gate.qnt | lg_conf | run `liveness_failing_during_startup_is_not_stopped` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| lg-run-liveness-starts-at-stable-and-stops-on-failure | liveness_gate.qnt | lg_conf | run `liveness_starts_at_stable_and_stops_on_failure` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| lg-run-stable-after-end-starts-no-liveness | liveness_gate.qnt | lg_conf | run `stable_after_end_starts_no_liveness` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| lg-run-opt-out-service-starts-liveness-at-first-running-stable | liveness_gate.qnt | lg_conf | run `opt_out_service_starts_liveness_at_first_running_stable` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| pd-healthy-slow-start-never-times-out | progress_deadline.qnt | pd_ok | invariant `HealthySlowStartNeverTimesOut` | tlc | exhaustive | holds | holds | PASS | 1 | 11.3 | 0.0 | 11.3 |  |
| pd-hazard-fixed-cap | hazard/progress_deadline_hazards.qnt | pd_bugFixedCap | invariant `HealthySlowStartNeverTimesOut` | tlc | exhaustive | violation | violation | PASS | 1 | 10.6 | 0.0 | 10.6 | [traces/pd-hazard-fixed-cap.txt](traces/pd-hazard-fixed-cap.txt) [traces/pd-hazard-fixed-cap.tlc.txt](traces/pd-hazard-fixed-cap.tlc.txt) |
| pd-run-slow-start-within-startup-deadline-reaches-stable-not-timeout | progress_deadline.qnt | pd_conf | run `slow_start_within_startup_deadline_reaches_stable_not_timeout` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| pd-run-never-ready-times-out-with-last-attempt-cause | progress_deadline.qnt | pd_conf | run `never_ready_times_out_with_last_attempt_cause` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| pd-run-giveup-inside-deadline-wins-over-timeout | progress_deadline.qnt | pd_conf | run `giveup_inside_deadline_wins_over_timeout` | evaluator | run | holds | holds | PASS | 1 | 2.4 | 0.0 | 2.4 |  |
| pd-run-redeploy-unchanged-opens-new-clock | progress_deadline.qnt | pd_conf | run `redeploy_unchanged_opens_new_clock` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| ss-stream-ends-once-honestly | stream_snapshot.qnt | ss_ok | invariant `StreamEndsOnceHonestly` | tlc | exhaustive | holds | holds | PASS | 1 | 12.2 | 0.0 | 12.2 |  |
| ss-restartable-stop-never-ends-stream | stream_snapshot.qnt | ss_ok | invariant `RestartableStopNeverEndsStream` | tlc | exhaustive | holds | holds | PASS | 1 | 9.4 | 0.0 | 9.4 |  |
| ss-failed-read-never-waits | stream_snapshot.qnt | ss_ok | invariant `FailedReadNeverWaits` | tlc | exhaustive | holds | holds | PASS | 1 | 9.9 | 0.0 | 9.9 |  |
| ss-no-missed-terminal | stream_snapshot.qnt | ss_ok | temporal `NoMissedTerminal` | tlc | exhaustive | holds | holds | PASS | 1 | 9.6 | 0.0 | 9.6 |  |
| ss-hazard-read-before-subscribe | hazard/stream_snapshot_hazards.qnt | ss_bugReadBeforeSubscribe | temporal `NoMissedTerminal` | tlc | exhaustive | violation | violation | PASS | 1 | 11.2 | 0.0 | 11.2 | [traces/ss-hazard-read-before-subscribe.txt](traces/ss-hazard-read-before-subscribe.txt) [traces/ss-hazard-read-before-subscribe.tlc.txt](traces/ss-hazard-read-before-subscribe.tlc.txt) |
| ss-run-redeploy-unchanged-of-stable-ends-stable | stream_snapshot.qnt | ss_conf | run `redeploy_unchanged_of_stable_ends_stable` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| ss-run-terminal-between-subscribe-and-read-is-not-lost | stream_snapshot.qnt | ss_conf | run `terminal_between_subscribe_and_read_is_not_lost` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| ss-run-restartable-stop-recorded-is-not-a-verdict | stream_snapshot.qnt | ss_conf | run `restartable_stop_recorded_is_not_a_verdict` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| ss-run-superseded-attempt-terminal-is-not-reported | stream_snapshot.qnt | ss_conf | run `superseded_attempt_terminal_is_not_reported` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |
| ss-run-lagged-relist-recovers-terminal | stream_snapshot.qnt | ss_conf | run `lagged_relist_recovers_terminal` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| ss-run-failed-read-ends-with-error | stream_snapshot.qnt | ss_conf | run `failed_read_ends_with_error` | evaluator | run | holds | holds | PASS | 1 | 2.6 | 0.0 | 2.6 |  |
| ra-run-pass-then-fails-before-stable-is-stopped | restart_authority.qnt | ra_conf | run `pass_then_fails_before_stable_is_stopped` | evaluator | run | holds | holds | PASS | 1 | 6.9 | 0.0 | 6.9 |  |
| lg-stable-eventually-committed | liveness_gate.qnt | lg_ok | temporal `StableEventuallyCommitted` | tlc | exhaustive | holds | holds | PASS | 1 | 8.1 | 0.0 | 8.1 |  |
| lg-hazard-stamp-at-emission | hazard/liveness_gate_hazards.qnt | lg_bugStampAtEmission | temporal `StableEventuallyCommitted` | tlc | exhaustive | violation | violation | PASS | 1 | 8.6 | 0.0 | 8.6 | [traces/lg-hazard-stamp-at-emission.txt](traces/lg-hazard-stamp-at-emission.txt) [traces/lg-hazard-stamp-at-emission.tlc.txt](traces/lg-hazard-stamp-at-emission.tlc.txt) |
| lg-run-lost-stable-write-is-reannounced | liveness_gate.qnt | lg_conf | run `lost_stable_write_is_reannounced` | evaluator | run | holds | holds | PASS | 1 | 1.8 | 0.0 | 1.8 |  |
| ra-run-stop-row-write-failure-is-retried | restart_authority.qnt | ra_conf | run `stop_row_write_failure_is_retried` | evaluator | run | holds | holds | PASS | 1 | 6.9 | 0.0 | 6.9 |  |
| ra-run-committed-probe-kill-completes-though-the-verdict-lapses | restart_authority.qnt | ra_conf | run `committed_probe_kill_completes_though_the_verdict_lapses` | evaluator | run | holds | holds | PASS | 1 | 5.7 | 0.0 | 5.7 |  |
| gr-listen-before-exit | guest_report.qnt | gr_ok | invariant `ListenBeforeExit` | tlc | exhaustive | holds | holds | PASS | 1 | 14.1 | 0.0 | 14.1 |  |
| gr-delivered-before-exit | guest_report.qnt | gr_ok | invariant `DeliveredBeforeExit` | tlc | exhaustive | holds | holds | PASS | 1 | 10.2 | 0.0 | 10.2 |  |
| gr-exit-eventually-reported | guest_report.qnt | gr_ok | temporal `ExitEventuallyReported` | tlc | exhaustive | holds | holds | PASS | 1 | 11.7 | 0.0 | 11.7 |  |
| gr-finding-exit-report-needs-the-guest | guest_report.qnt | gr_ok | temporal `ExitReportedWithoutTheGuest` | tlc | exhaustive | violation | violation | PASS | 1 | 12.0 | 0.0 | 12.0 | [traces/gr-finding-exit-report-needs-the-guest.txt](traces/gr-finding-exit-report-needs-the-guest.txt) [traces/gr-finding-exit-report-needs-the-guest.tlc.txt](traces/gr-finding-exit-report-needs-the-guest.tlc.txt) |
| gr-hazard-no-drain-before-exit | hazard/guest_report_hazards.qnt | gr_bugNoDrainBeforeExit | invariant `DeliveredBeforeExit` | tlc | exhaustive | violation | violation | PASS | 1 | 9.9 | 0.0 | 9.9 | [traces/gr-hazard-no-drain-before-exit.txt](traces/gr-hazard-no-drain-before-exit.txt) [traces/gr-hazard-no-drain-before-exit.tlc.txt](traces/gr-hazard-no-drain-before-exit.tlc.txt) |
| gr-run-listen-then-exit-drains-first | guest_report.qnt | gr_conf | run `listen_then_exit_drains_first` | evaluator | run | holds | holds | PASS | 1 | 3.4 | 0.0 | 3.4 |  |
| gr-run-ring-drop-leaves-set-partial | guest_report.qnt | gr_conf | run `ring_drop_leaves_set_partial` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| gr-run-host-all-declared-reported | guest_report.qnt | gr_host_conf | run `host_all_declared_reported` | evaluator | run | holds | holds | PASS | 1 | 3.1 | 0.0 | 3.1 |  |
| gr-run-host-garbage-line-is-dropped | guest_report.qnt | gr_host_conf | run `host_garbage_line_is_dropped` | evaluator | run | holds | holds | PASS | 1 | 4.2 | 0.0 | 4.2 |  |
| gr-run-host-beacon-closes-with-partial-set | guest_report.qnt | gr_host_conf | run `host_beacon_closes_with_partial_set` | evaluator | run | holds | holds | PASS | 1 | 3.4 | 0.0 | 3.4 |  |
| gr-run-host-listen-after-exit-is-ignored | guest_report.qnt | gr_host_conf | run `host_listen_after_exit_is_ignored` | evaluator | run | holds | holds | PASS | 1 | 3.6 | 0.0 | 3.6 |  |
| ra-run-first-fail-at-deadline-with-no-earlier-row-stops | restart_authority.qnt | ra_conf | run `first_fail_at_deadline_with_no_earlier_row_stops` | evaluator | run | holds | holds | PASS | 1 | 6.8 | 0.0 | 6.8 |  |
| ra-run-explicit-probe-fail-after-deadline-keeps-counted-streak | restart_authority.qnt | ra_conf | run `explicit_probe_fail_after_deadline_keeps_counted_streak` | evaluator | run | holds | holds | PASS | 1 | 7.1 | 0.0 | 7.1 |  |
| ra-run-crashed-and-rejected-allocs-join-terminal-announced | restart_authority.qnt | ra_conf | run `crashed_and_rejected_allocs_join_terminal_announced` | evaluator | run | holds | holds | PASS | 1 | 7.1 | 0.0 | 7.1 |  |
| ss-run-publish-after-relist-reaches-channel | stream_snapshot.qnt | ss_conf | run `publish_after_relist_reaches_channel` | evaluator | run | holds | holds | PASS | 1 | 2.1 | 0.0 | 2.1 |  |

## Inputs (sha256)

- `checks.toml` `b61d06e9c62e98b59b1124b5193cf0ab7bf4d3e68c7d1db86257bd7718066f38`
- `guest_report.qnt` `afaf73c297cb353c85db115260dfa3a9c4e000c6e42b3eb7b20843a9ec540170`
- `hazard/guest_report_hazards.qnt` `c84c6c8b77c5f2b05730e60bac9c5d560e0c4e6a105d1a57ed0339564a76faec`
- `hazard/hook_ownership_hazards.qnt` `ca7ca8cc813b416650e9904c35763db72be902d30c9b8cf0e410b6062516a5f2`
- `hazard/liveness_gate_hazards.qnt` `13dcd004b9d8914aafce4dfde0cdb2ca121d6569f24d923a44b9f775324956bd`
- `hazard/progress_deadline_hazards.qnt` `a17f31289bec7c2e39c0a5b55973c9892a6a7e2192b10e8e3f242a1908857889`
- `hazard/restart_authority_hazards.qnt` `702098be4fbd0db58759670c277e4a17cf809d7331edb313d8ee5af7ff6e5a12`
- `hazard/stream_snapshot_hazards.qnt` `f65b2af7b3899703ec222008d7a59f1011aa3bafb8ece35256bf2330c82d85e8`
- `hook_ownership.qnt` `7e50d411cbb16a4a38e891ca36611d7e3ad836115665f5f6e748876cc994d3bd`
- `liveness_gate.qnt` `71153bbea521b18a681bcc6798cad5b4367be27f0ac7ded6a6e3e3508ab374d8`
- `progress_deadline.qnt` `051add9635ecd632a1b68bba01b6131958a36b8b8408956977177e37867f859a`
- `restart_authority.qnt` `c889365b24b1a58d13a4fb06e49090c035d775445d03fe13ad204b6b152dc0e1`
- `stream_snapshot.qnt` `221f32fb71d5b87ddca703316c269f24bfa0c02fd652723bc3952ce3508f41d6`
