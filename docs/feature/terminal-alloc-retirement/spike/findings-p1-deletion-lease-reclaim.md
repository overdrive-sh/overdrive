# Spike findings: P-1 (V-8), does a terminal row's lease get released while the head is `Deleting`?

## Verdict

**WORKS. V-8 holds, with two corrections to the prediction and one confound found in the probe's first design.**

Under a `Deleting` head, a terminal allocation row that still holds a guest-network lease and whose cgroup scope survived the stop had both reclaimed by the current production path: `vm-reclamation` removed the scope on its next sweep, and the `workload-lifecycle` reclaim retry then released the lease. The head stayed `Deleting` throughout and completed afterwards. The same run on today's code (no stage) shows the defect ADR-0419 exists to close: the delete completes in about 245 ms and the lease and scope leak for good.

## Substrate

`uname -r` = `7.0.0-48-generic`, x86_64, native metal (`OVERDRIVE_METAL_SUBSTRATE substrate=native`), run through `cargo xtask metal run -- cargo nextest run --manifest-path=spike-scratch/terminal-alloc-retirement-p1/Cargo.toml`. Each scenario is one disposable `cgroup-default` guest running the production `run_server` over the real adapters (real cgroupfs, real Cloud Hypervisor, real dataplane), driven only through the public HTTPS API (submit, stop, `DELETE /v1/workloads/{id}`, `GET /v1/allocs`). Probe: `spike-scratch/terminal-alloc-retirement-p1/` (own workspace, path-depends on `overdrive-system-conformance`). Evidence: `spike-scratch/terminal-alloc-retirement-p1/evidence/`.

## What the code says is reachable (read before running)

- A terminal row holds a lease whenever the scope outlives the stop: `teardown_guest_network` (`crates/overdrive-control-plane/src/action_shim/mod.rs:1514`) releases the lease only when the scope is observed absent; otherwise it calls `guest_pool.retire` and logs `guest_network.lease_held`. `VmDriver::stop`'s host teardown is best-effort, so the terminal row is written either way.
- `WorkloadLifecycle::reconcile` calls `append_reclaim_actions` unconditionally (`workload_lifecycle.rs:274`), including under a `Deleting` head; the candidates are terminal rows with a lease.
- `vm-reclamation` (`vm_reclamation.rs`) joins the intent body against the rows. A `Deleting` head keeps its body and its floor, so a terminal row of that workload is `facts.terminal` and a scope-bearing one gets `DiscardStrandedArtifacts`. After `Deleted` the body is gone, the row is out of scope, and a scope-only leftover is "no entry, scope-only": never reclaimed (row 6 of `plan_reclamation`).

## Fault

A real empty child cgroup is created inside the allocation's scope before the stop, so the scope's `rmdir` fails and the scope survives the stop (the fixture `tests/conformance/tests/vm_reclamation.rs` uses). It is removed after 8 s: "the transient condition cleared". No lease, row or scope state is written by the probe.

## Predicted vs actual

Prediction (feature-delta section 10, P-1): the lease is released within one backoff step of the terminal write and `Remaining` lists `RetiringAllocations` until then; the head is `Deleted` afterwards.

### Scenario HeldDelete: head kept `Deleting` (run `a305aa13a470fd83ea356435`)

The completion is withheld by refusing (`IntentStoreError::Busy`) every commit that puts `workloads/<id>/current`, at the accepted intent-store driven port, so the evaluation keeps running and the head stays `Deleting`. This models the state the proposed `RetiringAllocations` stage produces (completion not emitted).

```
    7278 ms  MARK  DELETE sent -> 200 OK accepted
    7279 ms  EVENT guest_network.lease_retired alloc=1fc794..
    7432 ms  EVENT vm.lifecycle.cleanup_calls_finished alloc=1fc794..
    7448 ms  EVENT guest_network.lease_held alloc=1fc794.. | guest network lease held while the VM's scope is present
    7806 ms  MARK  every row terminal; scope_exists=true
   15874 ms  MARK  8 s with blocker present: scope_exists=true failed_completion_commits=1946 delete_outcomes=["200 OK already_deleting", ...
   15875 ms  MARK  blocker removed (transient condition cleared)
   33564 ms  EVENT guest_network.lease_released alloc=1fc794.. | guest network lease released
   33573 ms  MARK  after clear: lease_released=true scope_gone=true (ms from blocker removal: Some(33564))
   33587 ms  MARK  head outcome after clear: 200 OK already_deleting
   33587 ms  MARK  completion commits allowed again (refused 6769 while failing)
   73671 ms  MARK  head outcome after release: 200 OK already_deleted
   73679 ms  MARK  alloc rows after Deleted: Ok(0)
```

`guest_network.lease_held` repeated 28 times, about once a second (7448, 7491, 8515, 9519, ... 32549 ms): the reclaim retry kept running under `Deleting`. After the blocker went, the lease was released 17.69 s later, and the head was still `Deleting` (`already_deleting`).

### Scenario Stop: head stays `Declared`, no delete (run `d49006661ea6584ce54797ac`)

Same fault, `POST /stop` instead of `DELETE`. Blocker removed at 15968 ms, lease released at 33670 ms: 17.70 s, the same latency as the held-delete scenario. (An earlier run of this scenario, id `6521f38fa91a47dfb3ed73dd`, is not cited: its release check matched the probe's own note line and was fixed before the run above.)

```
   16243 ms  MARK  blocker removed (transient condition cleared)
   33670 ms  EVENT guest_network.lease_released alloc=alloc-34dcc1.. | guest network lease released
   33700 ms  MARK  after clear: lease_released=true scope_gone=true (ms from blocker removal: Some(33670))
```

### Scenario Delete: today's code, no hold (run `a305aa13a470fd83ea356435`)

```
    7306 ms  MARK  DELETE sent -> 200 OK accepted
    7470 ms  EVENT guest_network.lease_held alloc=0e5e37..
    7507 ms  EVENT guest_network.lease_held alloc=0e5e37..
    7551 ms  MARK  head Deleted (DELETE answers already_deleted); scope_exists=true
   15633 ms  MARK  blocker removed (transient condition cleared)
  175746 ms  MARK  after clear: lease_released=false scope_gone=false (ms from blocker removal: None)
  245819 ms  MARK  baseline +70 s after clear: scope_exists=true lease_released_event=false
```

Two `lease_held` events, then `Deleted` 245 ms after the DELETE. 230 s later (more than seven 30 s resync passes) the scope is still on disk and the lease was never released. The guest teardown then failed its own cleanup check ("host links, namespaces, scopes ... restored exceeded 15s"), which is the same leak seen by the harness.

## Corrections to the prediction

1. **"Within one backoff step" is wrong for a scope-blocked row.** The release follows the scope's removal, and the scope is removed by `vm-reclamation`, whose only trigger is the 30 s resync pass (`VM_RECLAMATION_SWEEP_INTERVAL`). Observed 17.69 s (HeldDelete) and 17.70 s (Stop) after the fault cleared, both inside one 30 s period; the worst case is about 30 s plus the roughly 1 s reclaim retry. `Remaining` would list `RetiringAllocations` that long. (When the scope is removed by the stop itself the lease is released inside the stop's own dispatch; that unblocked path was not re-measured here, only the induced-fault path.)
2. **The reclaim retry and the reclaim of the scope are two separate owners on two targets.** The retry runs on `workload/<id>` (observed once a second); the scope removal runs on `node/<id>`. Both survive a `Deleting` head, which is what V-8 asks.

## Confound found and removed (recorded, not hidden)

The first HeldDelete design parked the completion commit inside the executor (the shape `GatedIntentStore` in `route_reference.rs` uses). Result in run `d49006661ea6584ce54797ac`: the lease was released only 17 ms after the parked commit was let go, and `lease_held` appeared once, not every second. A parked commit holds the in-flight evaluation of `workload/<id>`, and one evaluation per target runs at a time (V-1), so no reclaim retry ran. That is an artefact of parking, not of the design: the stage withholds the `CompleteWorkloadDeletion` action and does not park it. The refusing store above replaced it. A design that left the completion action in flight while waiting would reproduce the artefact, which is one more reason the stage must be decided from `actual` and withhold the action.

## Edge cases and limits

- If the scope never clears (the blocker stays, or the VMM cannot be killed), the lease is never released and the stage pins deletion for good, as a stuck `Running` row already does. The child-cgroup blocker is a test fixture; the production cause would be a VMM that survives `cgroup.kill`.
- The probe injects the refusal at the intent store, so `refused 6769` completion commits in 18 s (a tight re-emit loop of `CompleteWorkloadDeletion`) belongs to the injection. The stage emits no completion while a row remains, so it has no such loop.
- What the probe cannot show: the stage itself (the crates are not touched), and what wakes the target after the last lease release. `next_reclaim_evaluation_at` returns `None` once no candidate remains, so unless the reclaim dispatch re-enqueues the target, the evaluation that names the now-unleased row waits for the next resync pass (30 s). Not measured; `feature-delta` section 3.4 "Wakeup" should say which.
- One kernel, one guest kit, one blocker shape (child cgroup). `run_dir` and clone artifacts were not made to outlive a stop here.

## Design implications

- **ADR-0419 / D7:** the falsification condition did not occur. Keep the stage as written. Change the Consequences sentence "Whether the lease ... is released ... is validation item V-8 / probe P-1" to a proven fact, and state the release latency as up to the next `vm-reclamation` sweep (30 s) plus the reclaim retry, not "one backoff step". The feature-delta V-8 row becomes Held; the Quint model's coupling "a lease is reclaimed once its scope is gone" is confirmed for the scope-blocked shape.
- Today's behaviour is a real leak (delete completes in 245 ms and strands lease and scope), so the stage defends a reachable production state, not a test seam.
- Section 3.4 "Wakeup" must name what wakes the evaluation after the final lease release (reclaim dispatch re-enqueue, or accept the 30 s resync).

## Gate recommendation

PROMOTE D7 as designed; mark V-8 Held and correct the latency statement.
