# Spike findings: lost-execution end (V-10, ADR-0440)

## Verdict

**WORKS — V-10 holds.** While a `VmDriver`-managed VMM is alive, its supervision claim (`VmDriver.live`) is held and its cgroup scope, run dir and clone link all exist. No sampled instant had the row `Running`, the VMM alive and the D14 predicate (no surface, claim free) true.

## Substrate

`uname -r` = `7.0.0-48-generic`, x86_64, `systemd-detect-virt` = `none` (native metal). Cloud Hypervisor v56.0.0, production guest kernel and rootfs (`/srv/vm/overdrive-testing/{kernel,rootfs.ext4}`). Probe: `spike-scratch/restart-history-lost-execution/increment-a/` driving the real `VmDriver` over `CloudHypervisorVmm`, `RealCgroupFs`, `RealVmHostState` and `VsockBeaconIo`. A sampler thread replays `VmReclamation::hydrate_actual`'s read order (`vm_reclamation.rs:288-309`) at ~650–1030 samples/s (max gap 27 ms), with a `/proc/<pid>/stat` liveness oracle. The action shim and exit observer are emulated at their documented call points; this is not a full `serve` + `deploy` run.

## Predicted vs actual

Predicted from code reading before the first run: the claim is taken at `start` step 0 (`vm_driver.rs:1496`) before any surface; `stop` moves `Live` → `EndingInFlight` and reaps before removing surfaces (scope via `kill_scope`, which waits for `populated 0`, then run dir, then clone, `:1791-1805`); the claim is released only after the stop completes and the terminal write is attempted. All predictions matched.

Real output (run `run-20261230T221406Z.log`; run `run-20261230T220456Z.log` gave the same outcome):

```
SUBSTRATE uname_r=7.0.0-48-generic machine=x86_64 virt=none date=2026-12-30T22:14:06Z
CH cloud-hypervisor v56.0.0 sha256=2d1a89a154df5723a20d05f30ea17f7e11cbe3655fc5934a2640c59137d531c1
KERNEL=/srv/vm/overdrive-testing/kernel sha256=f913bd9c704ac8a5fc7f06603d8edc5f93714e9ebadade2a846c4cb0beb410a3
ROOTFS=/srv/vm/overdrive-testing/rootfs.ext4 sha256=ab87ee3b3cd59c52c4c2f33a13cc938f26bfd4111ede57d0349796c109179885
=== SCENARIO S1 start -> steady(4s) -> stop -> terminal -> release: samples=5842 elapsed=6.08s rate=961/s max_gap=11.215004ms
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
=== SCENARIO S3 SIGSTOPped VMM -> stop: samples=12910 elapsed=12.99s rate=994/s max_gap=13.276825ms
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
=== SCENARIO S4 SIGKILL VMM (row Running) -> stop -> release: samples=4103 elapsed=4.00s rate=1025/s max_gap=11.533165ms
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
=== SCENARIO S5 restart: successor overlap, double stop, same-id re-start: samples=6975 elapsed=7.74s rate=901/s max_gap=21.522958ms
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
=== SCENARIO S8 restart chain: samples=13973 elapsed=15.15s rate=923/s max_gap=21.430556ms
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
=== SCENARIO S6 CONTROL lost execution (stop ok, terminal write failed, claim released): samples=3086 elapsed=3.06s rate=1007/s max_gap=10.926697ms
    d14_predicate(row Running & no surface & claim free)=615  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
  CONTROL RESULT: d14_predicate=615 (must be >0) d14_while_alive=0 (must be 0) -> as predicted
=== SCENARIO S7 CONTROL injected fault: claim freed + run dir removed under a live VMM: samples=2426 elapsed=2.49s rate=976/s max_gap=11.982989ms
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=56
  CONTROL RESULT: claim_free_while_alive=56 loose_while_alive=56 d14_while_alive=0 (strict needs the scope gone too; not injectable while populated) -> sampler DETECTS the injected fault
=== SCENARIO S2 natural exit (guest exits after EXEC release): samples=2225 elapsed=2.35s rate=948/s max_gap=13.103264ms
    d14_predicate(row Running & no surface & claim free)=0  d14_while_VMM_alive=0  loose_while_alive(row Running & alive & (claim free | surface absent))=0
  PASS : S1 start -> steady -> stop
  PASS : S3 stalled VMM stop
  PASS : S4 crash then stop
  PASS : S5 restart shapes
  PASS : S8 restart chain (10 allocs, overlapped stop/start)
  PASS : S6 lost-execution control (predicate fires, VMM dead)
  PASS : S7 fault-injection control (sampler detects)
  PASS : S2 natural exit
```

Kernel fact recorded in the same run: `/proc/<pid>/cgroup` is the allocation's scope, `cgroup.procs` holds only the VMM pid, and `rmdir` of the populated scope returned `EBUSY` while the VMM was alive.

Controls: S6 (stop succeeds, terminal write fails, claim released) fires the D14 predicate on 615 samples, all with the VMM dead. S7 (claim freed and run dir removed under a live VMM, injected) is flagged on 56 samples. The sampler therefore reports the lost-execution state when it exists and detects an injected live-VMM fault.

## Edge cases

1. **`KilledNotReaped` (code reading only).** `cleanup_driver_artifacts` skips `kill_scope` but removes the run dir and clone, so a stuck unreaped VMM lacks two of three surfaces. The scope remains (ADR-0348) and the claim stays `EndingInFlight`, so D14 cannot fire; the existing surface path acts if the terminal write also fails. Not produced on hardware.
2. **Stale desired against fresh actual (observed once, S5).** The row was read `Running` just before the stopper's terminal write and claim release landed, so the planner would emit `ReclaimAllocation` for an already-terminal row with the VMM dead. The executor's re-read of the row (terminal is a no-op) is the guard; it is load-bearing.
3. **Crashed VMM with the exit gate closed (S4).** Row `Running`, VMM dead, claim held, surfaces present: D14 correctly does nothing.
4. **`serve` process death (not run).** A new process has an empty claim table, but an orphaned live VMM still has its scope, so the surface path acts, not D14.
5. **Coverage.** Windows under 1 ms are covered only by the code-order argument. The steady-state guest has its exec gate closed (stock rootfs has no long-running command); natural exit is covered by S2.

## Design implications

- D14's predicate, claim ordering and executor hook need no change.
- Restate V-10 as two facts, both measured: the claim is held from `start`'s first step until `release_supervision`, which follows stop completion and the terminal-write attempt; a live VMM always has its scope, because it is enrolled in it and the kernel refuses `rmdir` of a populated cgroup. The run dir and clone are redundant for D14's safety.
- The reclamation executor's row re-read is mandatory and needs a test (edge case 2).

## Gate recommendation

PROMOTE: D14's authorising condition needs no redesign.
