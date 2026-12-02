# E16 capture attempt 2 — captured, awaiting different-fox review (NOT satisfied)

SHA 05c74afb1b3776580d4b0c46ff6d3b1089e00761 (HEAD of the capture worktree), box ubuntu@151.115.99.251, native x86_64
(`systemd-detect-virt` = none), kernel 7.0.0-44-generic before and after the reboot. Binary: `target/debug/overdrive`
built on the box from that SHA (`01-build.out`), sha256 4eaf4cc779f17596d13a50711431aa00c9dc28f6f70589d5194e51bb9d0db229.
Dirty state: only unrelated files (modified spike-scratch Cargo.lock, untracked review diffs; `local-dirty-status.txt`,
`local-dirty-diff.patch`); the box tree showed the same status when checked over ssh before `00-preflight` (not saved as a file).
Files are append-only per step: `NN-name.{cmd,out,exit,start,end}`; helper scripts `*.sh`, `*.py`. Attempt 1 is untouched.
Serve ran as `examples/node-local-volume/run-example.sh serve` (`03-serve-1`, `53-serve-2-post-reboot`).
The GH #374 fail-stop did not recur: serve 1 ran 12:49:15Z until the reboot at ~13:04:10Z (0 fail-stop/mismatch lines,
`43-serve-health-pre-reboot.out`); serve 2 ran 13:08:15Z until a deliberate SIGTERM at 13:09:18Z (`60-serve-health-final.out`).

## What was observed, per step
Step 1 (deploy, notes, restart/resume)
- `10`: `lvs overdrive` empty, exit 0 (0 LVs). `11`: `deploy --detach examples/node-local-volume/volume-service.toml` Accepted.
- `12`/`13`: describe shows `Volume  1GiB (guest disk: virtio serial ovd-volume)`, alloc-volume-notes-0 Running, readiness
  probe `last=pass`. `14`: exactly 1 LV (`ovd-b360d226...`, 1.00g, active, open). VMM disk args carry the volume as a second
  `--disk path=/dev/mapper/overdrive-ovd--b360...,image_type=raw,direct=on,serial=ovd-volume` (`40-restart-resume-2-sample-vmm-cmdline.out`).
- `15`: `job stop` -> Terminated. `16-...-r2`: direct-I/O host read of the LV with no VMM (`fuser` rc=1, dm Open=0):
  sector 0 `seq=1 prior_verified=0 uptime_s=0.78`, sha256 fa0e956a...; `note_count: 1`. LV count 1 (`17`).
- `18`/`20`: `workload restart` resumed it as alloc-volume-notes-1, ready. `27`/`28`: after stop, host read shows `seq=1`
  (same sha256 fa0e956a...) and `seq=2 prior_verified=1`; `note_count: 2`; 1 LV (`29`).
Step 2 (oversized, deployed while the first workload was Running; `21`-`25`)
- describe of `volume-oversized`: `Volume  1000TiB (...)`, allocs Failed with `reason: VM volume unavailable: the volume
  needs 1000TiB but the pool has only 15028191232B free; declare a smaller size, no larger than the free space, or
  re-provision this node with a larger pool` and `error: workload volume unavailable: InsufficientSpace { needed:
  VolumeSize(1099511627776000), free: ByteCount(15028191232) }`. The control plane retried (6 Failed allocations in
  ~25 s, each with the same typed reason). LV count before 1, after 1 (`21`, `24`); first workload's describe unchanged
  (alloc-volume-notes-1 Running, `25`).
No-volume workload (`examples/service-kind-vm-workloads/service.toml`, deployed after the volume workloads were stopped; `31`-`38`)
- describe has no `Volume` line (0 matches, `35`), the VMM command line has one `--disk` (the rootfs) and no `ovd-volume`
  (`36`, `37`); LV count stayed 1 (`33`, `38`). See anomaly 3 for its guest crash loop.
Step 3 (reboot)
- `40`/`41`: third start (alloc-volume-notes-2) Running+ready; `42`: pre-reboot state (describe, 1 LV active+open, prep dir,
  /srv/vm mounted, boot_id c4c35ef9..., up since 12:39:39). Reboot issued with `sudo -n systemctl reboot` (owner
  authorized) at ~13:04:10Z (`44`). ssh returned on a new boot (boot_id c89e3a70..., up since 13:05:53).
- `50`: /srv/vm mounted, preparation dir present, `ovd_fwd` loaded at the same version (e2b939e4...), `vsock_loopback`/
  `vhost_vsock` loaded, 1 LV, `overdrive` VG now on `/dev/nvme1n1p1` (NVMe names swapped across the boot; the pool is
  found by partition label), no serve, no VMM.
- `51`: direct-I/O host read after the reboot, before serve: 3 notes, `seq=1` sha256 fa0e956a... (byte-identical to the
  pre-reboot reads), `seq=2` df33b9ba..., `seq=3 prior_verified=2`.
- `53`/`54`: `run-example.sh serve` against the same preparation directory; with no operator step, serve relaunched the
  workload from persisted intent as alloc-volume-notes-3 (Running, `Volume  1GiB (...)`, readiness `last=pass`). The
  pre-reboot allocation alloc-volume-notes-2 is shown `Failed ... crashed (exit None, signal None)`.
- `56`: 1 LV during the relaunch. `57`/`58`: after stop, host read shows 4 notes: seq=1 (sha256 fa0e956a..., unchanged),
  seq=2, seq=3, and **`seq=4 prior_verified=3`**. `59`: final LV count 1.

## Anomalies / deviations (recorded, not tidied)
1. **uutils `dd` cannot do the README's direct-I/O read.** The box's `dd` is uutils coreutils 0.10.0; `dd iflag=direct
   bs=512` fails `dd: IO error: Invalid input` (EINVAL: its read buffer is not sector aligned; strace in the first
   diagnosis, not retained as a file). Attempt 1's `dd` read worked, presumably by allocation luck. `run-example.sh`'s
   `read_notes_from_host` uses the same `dd`, so `run restart-survives` would likely fail on this box. Direct-I/O reads in
   this capture use `hostread2.py` (python3, `O_DIRECT`, page-aligned mmap buffer, host reads with no VMM). The failing
   dd output is kept in each `hostread` file. First attempt: `16-hostread-after-first-stop.out` (dd only, failed).
2. **The volume was active after boot, not inactive.** The README's edge case expects "inactive after the boot"; `50`/`52`
   show the LV `active` (`-wi-a-----`) before serve ran, so reactivation by the launch path was not exercised. The
   claim's relaunch-with-no-operator-step and data survival are observed; the inactive-volume precondition is not.
3. **service-vm-e08 (no-volume example) crash-loops in its guest**: allocs Failed `crashed (exit Some(101))` (6 allocs in
   ~45 s), while its startup/readiness probes passed in between (`32`, `35`). exit 101 is a Rust panic in
   `guest_server.rs` (`expect(...)` on read/write after the probe closes its connection; `stream_dropped` events appear in
   serve logs). This was not diagnosed further; it is the same guest binary the service-kind bundle uses, no volume code
   is involved, and nothing here shows the volume feature caused it, but "behaves as before" is only shown for: no Volume
   line, no second `--disk`, no LV change.
4. Capture-script slips (kept as files): wait.sh matched the first alloc row (TIMEOUT in `19`; `20` with wait2.sh is
   the READY record); `16-hostread-after-first-stop-r2` pgrep matched its own ssh wrapper (the line shown is the capture
   command, not a VMM; `fuser`/dm Open=0 are the holder checks); `26-job-stop-oversized` TIMEOUT because that script waits for
   Terminated and the oversized allocs are Failed (the stop itself returned `Stopped workload`, `30`).
5. 03-serve-1 has no `.exit`/`.end` because the reboot killed it.

## Box final state
Serve stopped (SIGTERM 13:09:18Z, clean "shutting down"), no VMM, `run-example.sh cleanup` rc=0 removed the
`svm-e08` materialization and the cgroup `vm` scope remains empty (`70`). **One 1 GiB logical volume
(`ovd-b360d226078cd1bdec4c03f2945a0930`, active) remains in VG `overdrive`**: nothing in this slice deletes a volume
(README Limits; GH #211), and it was not removed by hand. Left over: `/srv/vm/e16-capture/attempt-2` on the box (copy pulled).
