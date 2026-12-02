# RCA: `overdrive serve` fail-stops on a false Forwarder audit mismatch while a probed VM workload runs

Date: 2026-12-02. Investigator: Rex (troubleshooter). Product code: HEAD `5fdcaaab7` (capture ran at `783b2377f`; no product-code difference on this path).
Known issue: **GH #374** "Remove the guest-network owner's forwarder inventory comparison from the shared audit" (open; read with `--comments`: no comments). It already names this defect, its mechanism and its fix. This RCA independently confirms it on native metal and adds the population comparison and the exact `serve` + `deploy` reach.

## 1. Symptom

E16 capture attempt 1 (`verification/expectations/E16-node-local-volume-survives-restart-and-reboot/evidence/attempt-1-blocked/SUMMARY.md`): about 1-2 minutes after boot, with `examples/node-local-volume/volume-service.toml` Running and its readiness probe active, `serve` logs a Forwarder postcondition mismatch in which `expected` and `observed` are identical, enters bounded recovery, 5 s later fail-stops (`RecoveryDeadlineExceeded`, `attempts: 0`) and exits 1. Reproduced twice in the capture and 2/2 in this RCA.

Capture log (`08-serve-pre-reboot-attempt3.out`, ANSI stripped):

```
10:22:53.706242Z INFO alloc=alloc-volume-notes-0 cid=16777218 kind="host_dial" cause="stream_dropped"
10:22:53.706742Z WARN shared guest-network audit returned a typed postcondition mismatch component=Forwarder ... expected=Forwarder { generation: ForwarderGeneration(1), live_pairs: 0, live_watches: 0 } observed=Some(Forwarder { generation: ForwarderGeneration(1), live_pairs: 0, live_watches: 0 })
10:22:53.712797Z WARN shared guest-network owner entered bounded recovery component=Forwarder cause="audit_mismatch"
10:22:54.708973Z WARN probe run wrote no observation row ... role="readiness" reason="quiesced"   (x5)
10:22:58.713434Z ERROR shared guest-network recovery reached its per-component bound cause=RecoveryDeadlineExceeded cleanup="abandoned_to_shutdown"
10:22:58.713682Z ERROR shared guest-network fail-stop requested ... attempts: 0, elapsed: 5.000669021s
```

The mismatch lands 0.5 ms after a probe dial's `stream_dropped` close.

## 2. Prior art searched (CLAUDE.md "search issues and ADRs first")

- `gh issue list --state all --search "forwarder audit postcondition"` -> **#374** (OPEN). Its body: the audit compares `live_pairs + live_watches + queued_ends` with the owner's `pairs + dial_watches`; `OwnerObservedStream::drop` and the failed-dial path remove `dial_watches[watch]` immediately while the forwarder can still hold that watch's queued end record; probes dialing once a second hit the window; "the logged expected/observed facts were identical. The difference sat in `queued_ends`, which the log does not print"; the `vsock_walking_skeleton` metal test fails 2/2 on it; once in fail-stop. User ruling 2026-11-20: remove the comparison.
- The earlier pair-side variant was fixed by adding `queued_ends` to the sum: `ba85e05c3` (2026-11-01), regression `9dc7bb9ba`.
- `grep queued_ends docs/product/architecture` -> nothing; no Quint spec models the comparison (per #374).
- ADR-0124 / 0151 / 0169 and `docs/feature/netns-density-295/feature-delta.md` define a mismatch as "Overdrive's own drift" (cited by #374; not re-read here).

## 3. Code path

`audit_shared` (`crates/overdrive-control-plane/src/guest_network.rs:1422`), run on the 1 s `SHARED_NETWORK_AUDIT_PERIOD` tick (`crates/overdrive-control-plane/src/lib.rs:1164`):

- `:1426-1431` snapshot `expected_pairs = state.pairs.len()`, `expected_watches = state.dial_watches.len()` under the owner lock.
- `:1438` then reads the kernel forwarder `inventory()` (a separate, later read, no common lock).
- `:1447-1451` `inventory_places = live_pairs + live_watches + queued_ends`; `expected_places = expected_pairs + expected_watches`.
- `:1452-1463` a mismatch is re-checked only against the **owner** state, not against a fresh inventory.
- `:1464-1483` mismatch -> `PostconditionMismatch`. The logged `observed` fact (`:1474-1478`) carries only `live_pairs`/`live_watches`, so `queued_ends` is invisible in the log (this is why expected == observed in the output).

Owner side of the asymmetry:

- `OwnerDialHold::drop` (`crates/overdrive-control-plane/src/guest_network/dial.rs:588-597`) removes `state.dial_watches[watch]` the moment the dial's stream is dropped (also the failed-dial path, `dial.rs:400`, and `:446`).
- The kernel side moves the watch from `live_watches` into `queued_ends` when the host half closes; the owner learns of the end only when `consume_ends` (`owner_runtime.rs:1401-1409`) reads it and `process_end` runs (`owner_runtime.rs:1416+`, which also does `state.dial_watches.remove(&end.id)` at its own pace).
- Pairs do not have the problem: the owner keeps `state.pairs[id]` until `process_end`, so `queued_ends` balances it. Watches are the one place the owner forgets the entry before the forwarder's end record is consumed.

Window: `OwnerDialHold::drop` (owner count 0) -> `consume_ends` reads the record. In that interval, `inventory_places = 0 + 0 + 1` vs `expected_places = 0`. If the 1 Hz audit tick lands in it, the audit reports forwarder damage that does not exist.

## 4. Hypotheses, triples, verdicts

| # | Hypothesis | Predicted | Falsified if | Verdict |
|---|------------|-----------|--------------|---------|
| H1 | The mismatch is the watch/`queued_ends` window created by probe dials (capture agent's lead). | Mismatch occurs within ms of a `host_dial ... stream_dropped`; absent when no recurring dials run; independent of the volume. | Mismatch with no adjacent dial close, or it appears with probes disabled. | **Confirmed** (4.1, 4.2). |
| H2 | The volume (LV / guest disk) matters. | Same workload without the volume passes. | Mismatch occurs with the volume irrespective of probe; or disappears only when volume removed. | **Not supported**: with the volume and no readiness probe the node survived 150 s (case E). A no-volume probed population was not obtained (B discarded, see 4.3), so "volume irrelevant" rests on E plus the code path, which has no volume input. |
| H3 | Host-global vsock mode (vs the metal wrapper's `local`-mode netns) is the cause. | Would not reproduce in a local-mode netns. | Reproduces in global mode with identical expected/observed and `stream_dropped` adjacency, and the audit logic has no vsock-mode input. | **Rejected as cause**: cases D/F ran in global mode (`ns=net:[4026531833]`, host ns) and reproduce; #374 reports the same mismatch under the wrapper in `vsock_walking_skeleton`. Local-mode was not re-run here. |
| H4 | Real forwarder damage (module bug, lost reply). | Non-zero live pairs/watches or an `Io` error from the context. | Logged counts 0/0 on both sides, no `Io` error, recovery attempts 0. | **Rejected**. #374 also notes no module bug or crash scenario is named anywhere. |

### 4.1 Population comparison (this RCA, box `ubuntu@151.115.99.251`, kernel `7.0.0-44-generic`, native, `serve` in host-global vsock mode, binary at HEAD `5fdcaaab7`)

Same prepared rootfs/kernel, same guest program (`volume-notes`), same `serve`; only the readiness probe differs. Logs on the box under `/srv/vm/rca/` (`D-volume-probe-r1`, `E-volume-noprobe`, `F-volume-probe-r2`, `*.serve.plain.log`).

| Case | Spec | Probe dials in 150 s window | Outcome |
|------|------|-----------------------------|---------|
| D | `volume-service.toml` (volume + readiness HTTP 1 Hz) | 75 (`stream_dropped=75`) | serve exited after 81 s: 1 mismatch, 1 fail-stop |
| F | same as D, repeat | 80 | serve exited after 87 s: 1 mismatch, 1 fail-stop |
| E | `volume-service.toml` with `[[health_check.readiness]]` removed (volume kept, startup TCP probe only) | 1 | survived 150 s: 0 mismatch, 0 fail-stop |

D, at the mismatch (`D-volume-probe-r1.serve.plain.log` 345-368):

```
11:05:34.371508Z INFO alloc=alloc-volume-notes-0 cid=16777218 kind="host_dial" cause="stream_dropped"
11:05:34.379785Z WARN shared guest-network audit returned a typed postcondition mismatch component=Forwarder ... expected=Forwarder { ... live_pairs: 0, live_watches: 0 } observed=Some(Forwarder { ... live_pairs: 0, live_watches: 0 })
11:05:34.385619Z WARN shared guest-network owner entered bounded recovery component=Forwarder cause="audit_mismatch"
11:05:39.385926Z ERROR shared guest-network recovery reached its per-component bound cause=RecoveryDeadlineExceeded
11:05:39.386115Z ERROR shared guest-network fail-stop requested ... attempts: 0, elapsed: 5.000307003s
```

F: `11:09:46.712632Z ... stream_dropped` -> `11:09:46.718929Z ... postcondition mismatch` (6 ms later).
Counts line from the run logs: `D: counts: stream_dropped=75 mismatch=1 failstop=1 probe_dials=75`; `F: stream_dropped=80 mismatch=1 failstop=1`; `E: stream_dropped=1 mismatch=0 failstop=0`.

Rate consistency: a ~10 ms window against a 1 s audit period predicts about 1 hit per ~100 dials; observed hits at dial 75 and 80 (capture: ~70 dials, 1-2 min). Not a deterministic first-dial failure, which is why a short capture or a quiet node can pass and a longer probed run cannot.

### 4.2 Why the logged facts are equal

The log prints `live_pairs`, `live_watches` only. The decision used `live_pairs + live_watches + queued_ends` (`guest_network.rs:1447-1451`). Equal printed facts plus a mismatch can only come from `queued_ends > 0` with an owner count of 0. I did not capture `queued_ends` directly (the log never prints it); this is a source-supported inference, matched by the timing (0.5-8 ms after the dial close) and by #374's note that "the difference sat in `queued_ends`". A confirming probe would print `inventory.queued_ends` at the mismatch.

### 4.3 Discarded runs (environment, not the defect)

- Case A (first attempt): guest failed `finit_module(/modules/vsock.ko) ... disagrees about version of symbol module_layout`. The box rebooted onto `7.0.0-44-generic` while the staged guest kernel/rootfs were built for `-38`. Fixed by re-running `overdrive-stage-guest-base-image` as root (`/srv/vm/rca/restage.log`).
- Case B (`service-kind-vm-workloads/service.toml`, no volume, with probe): guest `e08-server` crashed (exit 101) on every start, so no stable probed no-volume population exists; discarded. Case C similar (discarded, aborted).
- A first volume run hit `PoolCommandFailed { operation: Claim }: No such device or address`: a stale `/dev/mapper/overdrive-ovd-*` node left by my own earlier `lvremove` made `LvmVolumeBacking::ensure` return early (`volume_backing.rs:~300`, `node_exists`) and the `O_EXCL` open fail ENXIO. Incidental and caused by hand cleanup, not by the product; the product never removes volumes. Noted only because the capture's own by-hand LV removal (`21-*`) would leave the same stale node.

## 5. Five Whys

1. Why did serve exit? The supervisor fail-stopped after `RecoveryDeadlineExceeded` (`lib.rs:~1787-1800`, `attempts: 0`, 5 s `SHARED_NETWORK_RECOVERY_DEADLINE`). *Evidence: logs above.*
2. Why was recovery entered? The 1 Hz `audit_shared` reported a Forwarder `PostconditionMismatch`. *Evidence: `guest_network.rs:1464-1483`; log line.*
3. Why did the audit report damage? It compared the owner's `pairs + dial_watches` with the kernel's `live_pairs + live_watches + queued_ends` from two non-atomic reads, and a probe dial's watch had left the owner but was still a queued end record in the kernel. *Evidence: 4.1 timing; `dial.rs:588-597` vs `owner_runtime.rs:1401-1450`.*
4. Why can the watch leave the owner early? `OwnerDialHold::drop` removes `dial_watches[watch]` eagerly when the host stream drops, whereas pairs are kept until `process_end`. The `queued_ends` fix (`ba85e05c3`) covered the pair side only; the audit's invariant "owner place count == kernel place count + queued ends" was never specified or modelled for watches. *Evidence: code above; #374 "never modelled" (no Quint spec mentions `queued_ends`).*
5. **Root cause.** A node-wide fail-stop is wired to an invariant (owner table == kernel inventory) that Overdrive's own correct operation transiently violates, and that no named failure justifies; each new owner-side removal path (here, watch removal on dial drop) re-opens a false-positive window, and the first workload with a recurring host dial (a readiness probe at 1 Hz) hits it within minutes. Recovery itself then fails inside its 5 s bound (`attempts: 0`), turning a false alarm into process death.

Recovery not completing (secondary, not root): `attempts: 0` over 5 s means the Forwarder repair never finished one attempt. Hypothesis (unverified): the quiesce/repair path blocks on in-flight flows while the probe tasks are "quiesced" (`reason="quiesced"` x5). #374 lists this as "related, not in scope" and expects it to stop mattering once the false alarm is gone. Needs its own probe if the comparison is kept.

## 6. Introduction and reach

- Audit comparison: `7105b5807` 2026-10-27 "implement shared guest network density cut (Step 12-01)" (`audit_shared` introduced there; repair keyed by component in `6934d2b5f`, 2026-11-14). The comparison traces to ADR-0124's once-a-second detection bound (netns-density-295).
- Pair-side false positive found and patched by `ba85e05c3` (2026-11-01, 64-VM cohort).
- Eager watch removal on dial drop: present in `7105b5807` and moved into `OwnerDialHold::drop` by `b3fd294f0` (2026-11-30, operator-tcp-tunnel owned halves). Which of these made the watch window newly reachable could not be isolated by blame; the exposure requires a dial that repeats every second.
- Reachable through production `serve` + `deploy`: yes, exactly this. `overdrive serve` (no test seam) boots the guest-network owner and audit supervisor; `overdrive deploy <service with a [[health_check.readiness]] http probe on a VM workload>` makes the worker dial the guest every `interval_seconds` over the vsock path (log: `purpose="probe"`, `kind="host_dial"`). Every dial ends `cause="stream_dropped"` and runs `OwnerDialHold::drop`. No `*_override`, `Sim*` or disabled gate is involved (cases D/F used `run-example.sh serve` verbatim). The volume is incidental: any probed VM workload carries the exposure.

## 7. Fix

Simplest correct option (matches the user ruling recorded in #374): delete the inventory-vs-owner comparison from `audit_shared` (`guest_network.rs:1437-1485`), keep the `Io`-error detection of the forwarder context as the Forwarder component's damage signal, keep the post-repair "fresh context shows no live pair, watch or queued end" check, delete the code and tests that exist only for the comparison (including `a_queued_pair_end_overlapping_shared_audit_does_not_start_recovery`), and amend ADR-0124/0151/0169 and the feature-delta text that define Forwarder damage as inventory drift. Maps to the root cause: no invariant, no false positive.

Alternatives (all keep the comparison and the class of bug):
1. Make `OwnerDialHold::drop` leave `dial_watches[watch]` until `process_end` (mirror pairs). Closes this window, leaves the comparison as a standing source of new windows (every future owner-side removal path) and a non-atomic two-read check.
2. Print `queued_ends` and re-read the inventory in the recheck. Only improves diagnosis and narrows, not removes, the race.
3. Debounce (require N consecutive mismatches). A heuristic compensating for an unobservable fact, which `design.md` § "Design the correct mechanism" calls a design defect.

Also recommend (small, independent): log `queued_ends` in `GuestNetworkFact::Forwarder` if any comparison remains.

Verification after the fix (per #374): `vsock_walking_skeleton` on metal repeatedly; the E16 capture should be re-attempted after the fix lands, since attempt 1 was blocked by this.

## 8. Validation and confidence

- Forward chain: owner removes watch on stream drop -> kernel queues end record -> audit tick lands in window -> `0+0+1 != 0` -> mismatch with equal printed facts -> recovery -> quiesce stalls 5 s (`attempts: 0`) -> fail-stop. Each link has a log or code citation, except the `queued_ends > 0` value (inferred, 4.2) and the recovery stall (hypothesis, 5).
- Consistent with all symptoms: equal counts, 0.5-8 ms adjacency to `stream_dropped`, minute-scale onset, no-probe survival (E), reproduction in global vsock mode.
- Confidence: high (about 90%) that this is the #374 mechanism; medium on why recovery cannot finish in 5 s.
- Not done: direct `queued_ends` capture, local-mode netns re-run, a probed no-volume workload, any code change.

## 9. Box state (ubuntu@151.115.99.251)

Kernel `7.0.0-44-generic` (rebooted since the capture); `ovd_fwd` loaded (rebuilt for -44), `vsock_loopback` loaded, `io` delegated at the cgroup root. No `serve`, no hypervisor, VG `overdrive` has 0 LVs, stale `/dev/mapper` node, alloc cgroup scope and run dir removed, `run-example.sh cleanup` run. Left behind on purpose: re-staged guest base image for -44 in `/srv/vm/overdrive-testing/{kernel,rootfs.ext4}` (the previous one no longer matched the booted kernel), `/srv/vm/rca/` (scripts and logs, append-only), `/srv/vm/rca/kernel44`.
