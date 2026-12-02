# E16 capture attempt 3 — captured, awaiting different-fox review (NOT satisfied)

SHA f71e70bf0cfccf51be9fcbeab62490ff3871c808 (HEAD of the capture worktree, synced with `cargo xtask metal sync`; the box's
HEAD is the same, `00b-preflight-root.out`). Box ubuntu@151.115.99.251, native x86_64 (`systemd-detect-virt` = none), kernel
7.0.0-44-generic before and after the reboot. Dirty state: local and box show the same unrelated status (modified
spike-scratch Cargo.lock, untracked review diffs and spike dirs): `local-dirty-status.txt`, `local-dirty-diff.patch`,
`00b-preflight-root.out`. Files are append-only per step: `NN-name.{cmd,out,exit,start,end}`; helper scripts `*.sh`, `*.py`.
Attempts 1 and 2 are untouched. Capture status: captured / awaiting review.

Binary: `target/debug/overdrive`, sha256 4eaf4cc779f17596d13a50711431aa00c9dc28f6f70589d5194e51bb9d0db229 (`02b-build-root.out`).
It is the same file attempt 2 built from 05c74afb1: `cargo` reported `Finished ... 0.34s` (up to date) at f71e70bf0, and
`git diff 05c74afb1..f71e70bf0` touches no crate source, only `examples/*/*.rs` guest programs (rebuilt by `prepare`,
`03-prepare.out`), `examples/node-local-volume/run-example.sh` and `infra/metal/*`. It was not rebuilt from clean.
Boot ids: 13f596bc-0289-475d-8926-b9868e2f8def (capture start; the box had booted at 17:20:32, before this capture began,
and its pool was inactive at that boot) -> 7bb26997-fa63-44d9-8391-3152261171e7 (after the capture's reboot, up since 17:40:38).

## Pre-capture reset (owner-approved, not part of the claim)
`01-precapture-reset.out`: the 1 GiB LV `ovd-b360d226...` from earlier captures was inactive (`-wi-------`); `lvremove -y`
rc=0; after: 0 LVs, VG `overdrive` 15 GiB free, no `/dev/mapper/overdrive-*` node. `05-lvs-empty.out` repeats 0 LVs with serve up.
Note `00-preflight` (non-root) failed to read LVM (permission denied); `00b-preflight-root` is the root re-run; both kept.
`02-build` (as ubuntu) failed `Permission denied` on the root-owned target dir (rc 126); `02b-build-root` is the root build.

## Observations per sub-claim
Serve 1 (`04-serve-1`, `run-example.sh serve`, started 17:33:28Z): LV count 0 -> deploy
`examples/node-local-volume/volume-service.toml` (`10`, Accepted) -> alloc-volume-notes-0 Running, readiness `last=pass`
(`11`). `12`: `Volume  1GiB (guest disk: virtio serial ovd-volume)`. `13`: 1 LV, `active -wi-ao----` (open).
Step 1, stop and read: `14`/`15` stop -> Terminated. `16`: LV still `active -wi-a-----` (not open) after stop. `17`: host read,
no VMM holder (`pgrep` rc=1, `fuser` rc=1, dm Open=0), `O_DIRECT pread bytes: 8192`: `seq=1 prior_verified=0`, sector 0
sha256 db99deb046..., `note_count: 1`. `18`-`20`: `workload restart` -> alloc-volume-notes-1 Running+ready, 1 LV.
Step 2 (oversized deployed while volume-notes was Running): `21`-`24`. describe shows `Volume  1000TiB (...)`, 6 Failed allocs in
~25 s, each `reason: VM volume unavailable: the volume needs 1000TiB but the pool has only 15028191232B free; declare a smaller
size, no larger than the free space, or re-provision this node with a larger pool` and `error: workload volume unavailable:
InsufficientSpace { needed: VolumeSize(1099511627776000), free: ByteCount(15028191232) }`. LV count 1 before (`20`) and after
(`23`); volume-notes describe unchanged (`24`: same digest e3f57e07..., alloc-1 Running, Volume line unchanged).
Both stopped (`25`, `26`, `27`); `28`: 1 LV; `29`: host read, no holder: sector 0 sha256 db99deb046... (identical to `17`),
`seq=2 prior_verified=1` (sha256 1029addd...), `note_count: 2`.
No-volume workload (`examples/service-kind-vm-workloads/service.toml`, id service-vm-e08, deployed after the volume
workloads were stopped; `31`-`35`): alloc-service-vm-e08-0 Running, Restarts 0, in all four describes spanning 17:35:42Z to
17:37:12Z (~105 s) with no Failed allocation (0 matches for `Failed` in `31`, `32`), startup and readiness probes `last=pass`,
readiness timestamps advancing every poll; 0 `Volume` lines (`31`, `32`); the VMM command line carries exactly 1 `--disk`
(the rootfs) and 0 lines contain `ovd-volume` (`31-chv-samples-novol.raw`, tail of `31`); LV count 1 throughout (`33`).
Then stopped (`34`, `35`). This is the guest that crash-looped with exit 101 in attempt 2; it did not here (the guest fix is in
this SHA's `prepare` output). No pre-feature baseline run was made, so "as before" is shown as: Running and stable, no volume
line, no second disk, no volume change.
Step 3: third start (`36`/`37`: alloc-volume-notes-2 Running + ready, `seq=3`). `38` pre-reboot state, the workload Running:
describe with the volume line, 1 LV `active -wi-ao----`, dm Open=1, preparation dir `svm-e08` present, /srv/vm mounted,
ovd_fwd e2b939e4..., serve fail-stop lines 0. Reboot: `39` (`sudo -n systemctl reboot`, owner-authorized, 17:38:50Z). ssh
back at ~17:42:25Z on a new boot_id.
`40` post-reboot, before serve: /srv/vm mounted (now `/dev/nvme1n1p2`, NVMe names swap across boots), preparation dir present
(same files, mtimes 17:31/17:33), `ovd_fwd` loaded (same version e2b939e4..., unit active), no serve, no VMM, **the LV is present
and INACTIVE: `lvs` Active column blank, attr `-wi-------`, `dmsetup info`: No devices found, `/dev/mapper` has only `control`**;
VG autoactivation column blank (off), 1 LV (`40`, `41`).
Relaunch: `43` serve 2 (`run-example.sh serve`, 17:43:03Z), nothing else done by an operator (no lvchange, no mkfs, no
redeploy; the workload was relaunched from persisted intent). `42-lv-attr-sampler.out` (0.5 s samples; only changes shown):
`17:43:02.157Z -wi-------` (inactive) -> `17:43:04.345Z -wi-a-----` (active) -> `17:43:04.907Z -wi-ao----` (active, open by the VMM).
`44`: alloc-volume-notes-3 Running, readiness `last=pass` (the pre-reboot alloc-volume-notes-2 is shown
`Failed  crashed (exit None, signal None)`, the reboot kill). `45`: `Volume  1GiB (guest disk: virtio serial ovd-volume)`. `46`: 1 LV
`active -wi-ao----`. `47`: VMM `--disk ... path=/dev/mapper/overdrive-ovd--b360...,image_type=raw,direct=on,serial=ovd-volume`.
`48`-`50`: stop -> Terminated, 1 LV. `51`: host read, no holder (`pgrep` rc=1, `fuser` rc=1, dm Open=0), `O_DIRECT` 8192 bytes:
seq=1 (sha256 db99deb046..., identical to `17` and `29`), seq=2 (1029addd..., identical to `29`), seq=3 `prior_verified=2`
(748ae1e2...), **`seq=4 prior_verified=3`** (0c4b465c...), `note_count: 4`. The guest's post-reboot note says it read three
earlier notes back (one written before the reboot, in the third start), and the host read independently shows all four.
`61-serve-health-final.out`: serve 1 and serve 2 show 0 fail-stop/mismatch/recovery lines (serve 2 ended by SIGTERM at
17:44:55Z, "SIGTERM received; shutting down", `60-cleanup.out`).
LV count: 0 (`05`), then 1 at every later `lvs` record (`13`, `16`, `20`, `23`, `28`, `33`, `38`, `40`, `41`, `46`, `50`, `60`), same name
`ovd-b360d226078cd1bdec4c03f2945a0930`.

## Anomalies / deviations (recorded, not tidied)
1. No host read of the volume between the reboot and the relaunch: the LV was inactive, and activating it for a read would be
   the operator step the claim excludes, so it was not done. The post-reboot data evidence is the guest's `seq=4
   prior_verified=3` note (`44`/`51`) plus the final host read after the relaunch and stop. There is also no host read of the
   third note between its write (third start) and the reboot, since a VMM held the device.
2. The LV stays active after a stop (`16`, `28`, `50`: `-wi-a-----`, not open); it is inactive only after a reboot. Recorded
   as observed behaviour, not interpreted.
3. The capture started on a box that had already rebooted at 17:20:32 (before this capture); the reboot in this capture is the
   one at `39`. No attempt-3 state predates the reset.
4. Binary reuse (see above): not rebuilt from clean at f71e70bf0.
5. `04-serve-1` has no `.exit`/`.end` (the reboot killed it).
6. Script slips kept as files: `00-preflight` and `02-build` ran as the wrong user (see above).
7. The reboot authorization has no artifact in evidence beyond the task instruction (as in attempt 2).
8. The oversized workload produced a retry stream of Failed allocations (6 in ~25 s), each with the same typed reason; it was
   stopped with `job stop` (`25`), whose describe still lists them (`30`).

## Refutations observed
None of the README's listed refutations was observed: data/first record unchanged (sha256 identical across `17`, `29`, `51`);
post-reboot launch reached Running and ready; no operator step; describe shows the volume and declared serial before and after,
and no volume line for the no-volume workload; oversized shows the typed reason with cause and figures; LV count exactly one at
every step after the first deploy.

## Box final state
Serve stopped (SIGTERM, clean), no VMM, `run-example.sh cleanup` rc=0 removed the `svm-e08` materialization (`60-cleanup.out`). **One
1 GiB logical volume (`ovd-b360d226078cd1bdec4c03f2945a0930`, active, not open) remains in VG `overdrive`**: nothing in this slice
deletes a volume; not removed by hand. Left on the box: `/srv/vm/e16-capture/attempt-3` (evidence pulled).
