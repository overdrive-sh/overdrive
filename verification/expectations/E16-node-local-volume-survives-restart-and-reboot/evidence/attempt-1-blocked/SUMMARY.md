# E16 capture attempt 1 — BLOCKED (no verdict)

SHA 783b2377f49cc19c1cd588d457916059f22fa2ae, box ubuntu@151.115.99.251, native x86_64, kernel 7.0.0-38-generic.
Files are append-only per step: `NN-name.{cmd,out,exit,start,end}` (cap.sh), helper scripts `*.sh`.

## Host prerequisites found missing (worked around at runtime, recorded; not persisted, lost on reboot)
1. root cgroup did not delegate `io` (`cat /sys/fs/cgroup/cgroup.subtree_control` = `cpu memory pids`), so serve's
   `+cpu +memory +io +pids` write to overdrive.slice failed ENOENT: `03-serve-pre-reboot.out`.
   Worked around with `echo +io > /sys/fs/cgroup/cgroup.subtree_control` (`04-enable-io-controller.out`).
2. `vsock_loopback` not loaded: serve's forwarder probe `bind(VMADDR_CID_LOCAL)` -> EADDRNOTAVAIL
   (`05-serve-pre-reboot-attempt2.out`, `06-diag.strace` line "bind(... VMADDR_CID_LOCAL ...) = -1 EADDRNOTAVAIL").
   Worked around with `modprobe vsock_loopback` (`07-modprobe-vsock-loopback.out`). Both are needed again after a reboot.
(`cargo xtask kmod-load`: ovd_fwd already loaded at the current version.)

## What ran (serve attempt 3, `08-*`)
- `lvs overdrive`: 0 LVs (`10-*`). `overdrive deploy --detach examples/node-local-volume/volume-service.toml` accepted (`11-*`).
- `12-*`: describe shows `Volume  1GiB (guest disk: virtio serial ovd-volume)`, alloc-volume-notes-0 Running,
  readiness probe `last=pass`. `14-*`: exactly 1 LV (1.00g, active).

## Blocker: `overdrive serve` fail-stops by itself
Both runs, ~1-2 minutes after boot, with the workload running and its readiness probe active:
`shared guest-network audit returned a typed postcondition mismatch component=Forwarder ... expected=Forwarder { live_pairs: 0, live_watches: 0 } observed=... live_pairs: 0, live_watches: 0`
-> `owner entered bounded recovery` -> 5 s later `RecoveryDeadlineExceeded` -> `fail-stop requested` -> serve exits 1.
Attempt 3: boot 10:21:44, mismatch 10:22:53 (`08-serve-pre-reboot-attempt3.out`); attempt 4 (workload relaunched as
alloc-volume-notes-1 from persisted intent, a note was written): boot 10:24:31, mismatch 10:26:08 (`16-serve-attempt4-relaunch.out`).
Every later CLI call then fails "could not reach the control plane" (`13-*`, `15-*`, `17-*`).
Source reading (not a verdict): `audit_shared` in crates/overdrive-control-plane/src/guest_network.rs:1422 compares
`live_pairs+live_watches+queued_ends` of the kernel inventory with the owner's pair+watch count; the logged fact omits
`queued_ends`, so a non-zero `queued_ends` (end records of the readiness probe's dropped host dials, "stream_dropped" every second)
would produce this exact log line. Not confirmed; cause could also be host-global vsock mode vs the metal wrapper's local-mode netns.

## Incidental observation
After the fail-stop (serve gone, no hypervisor, no LV holder) a direct-I/O host read of the volume device returned
`seq=1 prior_verified=0` and `seq=2 prior_verified=1` (2 notes: one per launch; alloc-volume-notes-0, then -1), LV count 1 throughout
(`18-host-read-volume-after-failstop.out`). That is a partial datum for the restart half only (serve restart, not node reboot).
The fail-stop left an empty cgroup scope and run dir for alloc-volume-notes-1 (`19-*`), removed by hand (`21-*`).

## Not done
Oversized spec, no-volume workload, stop/resume with host read between, the node reboot, post-reboot relaunch. No reboot was triggered.

## Box final state
serve stopped, no hypervisor, `run-example.sh cleanup` run (`20-*`), residue scope/run dir removed and the 1 GiB LV removed by hand
(`21-*`; VG overdrive 15 GiB, 0 LVs). `io` controller and `vsock_loopback` left enabled/loaded (runtime, benign).
