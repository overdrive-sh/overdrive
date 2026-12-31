# Spike findings: P-2 (V-2, V-4), do the two late writers occur on the production path?

## Verdict

**Neither late writer was observed. The V-2 window exists by code but is sub-millisecond-to-milliseconds wide; the V-4 premise as worded ("the exit observer writes over a terminal Service row") did not occur and, on the VM path, the exit observer wrote nothing after a stop.** The prediction ("both occur") is **not confirmed**. Verdict: **DOESN'T-WORK (premise unproven by measurement)**, with the code evidence below deciding what remains defensible. This is a ground-the-premise confirmation, not a contract-shaping item, so the verdict feeds a user decision rather than blocking approval.

## Substrate

`uname -r` = `7.0.0-48-generic`, x86_64, native metal. Production `run_server` in a `cgroup-default` guest, real Cloud Hypervisor VMs, a Service with a TCP and an HTTP readiness probe at `interval_seconds = 1` (plus the default startup gate), driven only through the public API (submit, stop). The node's real `ObservationStore` is wrapped by a recording decorator injected through `NodeAdapters.boot.observation` (the accepted driven-port seam). On every `write_alloc_lifecycle` and `write_probe_result` it reads the allocation row as it stands at that instant and records it. Probe: `spike-scratch/terminal-alloc-retirement-p2/`. Evidence: `spike-scratch/terminal-alloc-retirement-p2/evidence/`.

## Code reading (before running)

- **V-2.** `supervised_probe_loop` (`crates/overdrive-worker/src/probe_runner/mod.rs:975`) races only the sleep against the cancel token; once the sleep arm wins, `probe_tick` and its write run to completion. The cancel (`on_alloc_terminal` -> `probe_runner.stop_alloc`) is called by the stop arm **after** the terminal row is durable (`action_shim/mod.rs:3598`, `if terminal_row_durable && let Some(driver) = terminal_driver { driver.on_alloc_terminal(..) }`). So a tick that fires between the terminal write and the cancel, or one already in its prober call at the terminal write, writes a probe row for an allocation whose row is terminal. `write_probe_result` does not read the allocation row.
- **V-4.** `handle_exit_event` (`worker/exit_observer.rs`) returns `NoChange` only for a finished Job (`allocation_attempt_transition`); for a Service it classifies and writes over any prior row. A write over an already-terminal Service row needs an exit event processed after the stop arm's terminal write.

## Measurements

| Run | Stops | Late probe row after a terminal alloc row | `write_alloc_lifecycle` over a terminal row |
|---|---|---|---|
| `a27d1c85cf916947a3fb33cd`, clean operator stops | 10 | 0 | 0 |
| `3b380ed1537eca168c5c3e00`, clean stops, stop phase swept over the 1 s probe period | 30 | 0 | 0 |
| `89794edaf99986f5fa534101`, VMM SIGSTOPped, then stop (stop takes about 10 s) | 6 | 0 | 0 |
| `89794edaf99986f5fa534101`, VMM SIGKILLed at -300, -120, -40, 0, 25, 60, 120, 250 ms around the stop POST | 8 | 0 | 1 (the reverse order, below) |
| **Total** | **54** | **0** | **1** |

Each allocation carried three probe tasks (startup, readiness 0 and 1). The `SUMMARY TOTAL` lines read `probe_writes_after_terminal=0 lifecycle_writes_over_terminal=0 applied=0` for the 10- and 30-stop runs.

A clean stop, from the 10-stop run (the stop at 60055 ms, terminal 224 ms later, no later write of any kind):

```
   59473 ms  OBS write_probe_result alloc=alloc-2ba521 alloc_row_at_write=Running alloc_row_terminal=false ... Readiness Pass
   60055 ms  MARK cycle=5 POST stop alloc=alloc-2ba521
   60279 ms  OBS write_alloc_lifecycle alloc=alloc-2ba521 prior=Running new=Terminated source=Reconciler reason=Some(Stopped { by: Reconciler }) prior_terminal=false applied=true
   65589 ms  MARK cycle=5 settled alloc=alloc-2ba521
```

After a clean stop there is exactly one lifecycle write (`source=Reconciler`): **the exit observer wrote nothing for a stopped VM allocation**, so there was no late exit event to apply over the terminal row.

The one lifecycle write over a terminal row came from the race, and it is the other order (the observer's crash row first, then the stop arm over it):

```
  181192 ms  MARK p2r-5 POST stop alloc=alloc-187ccd
  181256 ms  MARK p2r-5 VMM SIGKILL delivered=true
  181292 ms  OBS write_alloc_lifecycle alloc=alloc-187ccd prior=Running new=Failed source=Driver(Vm) reason=Some(WorkloadCrashedImmediately { exit_code: None, signal: Some(9), ... }) prior_terminal=false applied=true
  181370 ms  OBS write_alloc_lifecycle alloc=alloc-187ccd prior=Failed new=Terminated source=Reconciler reason=Some(Stopped { by: Reconciler }) prior_terminal=true applied=true
```

That is a stop write superseding a terminal `Failed` row (a `Supersede` over an existing row); it is not the exit observer writing over `Terminated`, and the row it wrote over existed, so it is not the D5 hazard (a write over an absent row).

Stalled VMM: probes kept writing every second while the row was `Running` (23 probe writes per allocation) and stopped at the terminal row: last probe write 17363 ms, terminal 17628 ms, no write after (the next tick at about 18.36 s did not write).

## Reachability and rate, from the code and the measurements

- **A (probe row after the terminal row):** reachable on the production path in a narrow window. The width is the time from the end of `write_alloc_lifecycle` to the cancel, plus, for a prober that outlasts the terminal write, the rest of its call (the HTTP and TCP probers have a `timeout_seconds`). For a fast prober the per-stop rate is about (window width) / (1 s interval) per probe task. 0 of 54 stops, 3 probe tasks each, is consistent with a window of a few milliseconds or less (about 1.2 hits expected at 10 ms, 0.12 at 1 ms). A slow or hung probe target is the case that would widen it; this probe did not construct one (the guest answered at once). So: reachable by code, rate unmeasured and low, consequence unbounded (an orphan probe row that nothing retires).
- **B (exit observer over a terminal Service row):** not observed. On the VM path a stop produces no exit-observer write. The code window needs an exit event processed after the terminal write; for the D5 hazard (the row retired between the observer's read and write) it additionally needs the retirement, which is at least a restart backoff (1 s) after the row went terminal, to fall inside the observer's read-to-write window, which is milliseconds unless a retryable store error stretches it (`RETRY_BACKOFFS`). No such case was constructed and none occurred.

## Edge cases and limits

- VM driver only; a process driver's exit events were not exercised. Service only (the V-4 text is about Services).
- The recording decorator reads the row just before the write, so its "terminal at write" flag is a read-then-act sample, not an atomic view; a probe write racing a terminal write by less than one read could be mislabeled in either direction. It cannot hide a probe write: every write is logged.
- No slow-prober fixture; the guest app is the stock `v6-peer`.

## Design implications

- **ADR-0415 probe clause (D4: `write_probe_result` for an allocation with no row is a no-op):** the premise "a probe row can follow the terminal row" is true by code (cancel after the terminal write, uncancelled tick) but **not demonstrated by 54 real stops**. After retirement the same window becomes a probe write for an allocation with no row at all (retire removes the row, then a straggler tick writes), which is the case the clause closes. Two options for the user: keep the clause (one `alloc_status` point read inside the write transaction that already exists, closing an unbounded orphan-row leak that the Quint `LateProbeWriteDropped` run models), or drop it as unmeasured. I would keep it: the failure is code-reachable on the production composition with no test seam, and the cost is one in-transaction point read. This is a recommendation for the user to rule on, not a design change.
- **ADR-0434 (D5 `WriteBasis`):** the exit observer did not write after a stop, and a write over an absent row would need an exit event delayed past a retirement. Not observed, and the mechanism is wide (a new parameter on `write_alloc_lifecycle`, an assignment table over about ten writers, and a conformance change in two adapters). Under "defend a failure Overdrive can reach", this item has the weakest premise of the two. Recommend the user decide D5 on the stated cost and this evidence: either remove it, or keep it for the one window the code does show (the exit observer's retry backoff, which can hold a read across a retirement); do not keep it on the claim that the late exit "occurs".
- The V-2 and V-4 rows in the feature-delta should read "reachable by code; not observed in 54 stops (kernel 7.0.0-48, VM driver)" and not "Held".

## Gate recommendation

Do not treat V-2 or V-4 as confirmed premises; ask the user to rule on D4's probe clause (keep, recommended) and on D5 (remove or keep with the narrower stated window).
