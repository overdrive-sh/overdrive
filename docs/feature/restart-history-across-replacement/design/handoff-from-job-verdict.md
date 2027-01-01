# Handoff from #430 (Job verdict) to restart-history-across-replacement

#430: `overdrive workload describe` prints `Verdict: Failed (backoff exhausted)` for an operator-stopped Job.
Cause is CLI-only: `derive_job_verdict` (crates/overdrive-cli/src/render.rs:1185-1201) reads state + exit_code and
falls into a catch-all; it never reads the typed `terminal` already on the wire (api.rs:532-592, handlers.rs:224).
#430 is now scoped to the CLI verdict (ADR-0446). Stop recording stays with restart-history (ADR-0439..0445).

## Obligations restart-history must keep (the verdict depends on them)
1. An explained stop's row carries `terminal: Stopped{by}` naming the stopper (ADR-0441 item 2 already says
   "exactly as the stop arm writes it at HEAD"). Keep this when the stop arm stops writing rows (ADR-0443).
2. Budget exhaustion stays a typed terminal `BackoffExhausted{attempts}`; the verdict never infers it from
   `restart_count` / `restart_budget` (user decision D3, 2026-12-31).
3. Rows stay listed oldest-first by ordinal (handlers.rs:2058-2059); the verdict takes the NEWEST row, and the
   wire row carries no ordinal. If the listing order changes, the verdict breaks silently.
4. ADR-0441 item 3/6 shapes need a verdict label: a crash during a stop (`Failed`, no terminal, intent alongside)
   -> e.g. "Failed (crashed while being stopped by X)"; `Failed / ExecutionLost` (ADR-0442) -> its own label.
   Expose the standing intent + observed exit on the describe wire row so the CLI can render them (ADR-0441 item 6).

## Findings from the #430 design work that restart-history can use
- `VmDriver::stop` claims the supervision entry (vm_driver.rs:2110-2135) before the watcher's `try_begin_ending`
  (:1121-1141); in production an operator stop emits NO ExitEvent. Only `SimDriver` sets `intentional_stop=true`
  (overdrive-sim/src/adapters/driver.rs ~401-459, ~633) — sim/prod divergence ADR-0439 item 1 removes.
- The `reason`-only stop shape (`reason: Stopped{Operator}`, `terminal: None`) is sim-only. Once `intentional_stop`
  is deleted, `is_operator_stopped` / `is_intentionally_stopped` / `is_finished_job` can drop their `reason`
  disjuncts (workload_lifecycle.rs ~1548).
- Tests that defend the deleted flag (delete with it): exit_observer.rs
  `clean_exit_intentional_true_terminates_with_operator_stop`, `crashed_intentional_true_terminates_with_operator_stop`;
  tests/integration/workload_lifecycle/exit_observer.rs `simulated_intentional_stop_writes_terminated_to_obs`,
  `intentional_stop_flag_serialises_with_natural_exit_race`; workload_lifecycle_reconcile_branches.rs
  `intentional_stop_marker_in_reason_only_filters_row`, `intentional_stop_via_reason_only_operator_short_circuits`;
  reason-only cases in generation_replacement_pending.rs, restart_generation_reconcile.rs,
  start_blocked_only_by_capacity.rs (`Class::OperatorStoppedByObserver`).
- DST invariant crates/overdrive-sim/src/invariants/terminal_contention.rs scripts an exit AFTER stop — it must
  follow whatever SimDriver reports under ADR-0439.
- Quint (discarded spec, findings only): at HEAD the observer's fence is Job-only (`allocation_attempt_transition`),
  so on the exit-first race a Service row can lose its stop terminal; moot once the stop arm writes no row
  (ADR-0443), but the restart-history spec should cover exit-first vs stop. ADR-0037's two-proposal bound: second
  rejection unreachable in the HEAD model.
- A stop with nothing Running writes no row; the verdict then reads "Between attempts".
- Research: docs/research/orchestration/job-terminal-verdict-labelling-comprehensive-research.md — every surveyed
  orchestrator has the decider write a typed cause and the CLI print it; none re-derives stop vs fail client-side.
