# E16 attempt 3 — different-fox review

Reviewer: independent evidence reviewer (did not implement the feature or capture the evidence). Method: tried to refute; read the
README claim, edge cases, non-effects and refutation list against the per-step files, not against SUMMARY.md.

## Verdict: SATISFIED for the recorded SHA and environment, with one README narrowing (no-volume wording) and four recorded caveats

Status the expectation should carry: `satisfied` (point-in-time, SHA f71e70bf0 for the checked-in examples and guest programs;
the `overdrive` binary was built at 05c74afb1, see item 9). Attempt 2's two gaps (inactive-after-boot not exercised; no-volume
workload crash-looped) are both closed by executed evidence below.

## Per item

| # | Item | Result |
|---|---|---|
| 1 | Volume inactive after the reboot, before serve | satisfied |
| 2 | Activation by the relaunch, no operator step | satisfied |
| 3 | Data survival across the reboot | satisfied |
| 4 | LV count exactly one at every step | satisfied |
| 5 | First record byte-identical | satisfied |
| 6 | Oversized typed reason; first workload unchanged; no extra LV | satisfied |
| 7 | `describe` volume line before and after; none for no-volume | satisfied |
| 8 | No-volume workload "behaves as before" | satisfied only once narrowed (see below) |
| 9 | Reused binary / honesty of the capture SHA | satisfied with caveat |
| 10 | No host read between reboot and relaunch | satisfied (deliberate, disclosed) |
| 11 | Host read with no VMM holder (non-effect 4) | satisfied |
| 12 | Running workload at reboot (edge case 1); data smaller than device (edge case 2) | satisfied |

### 1 Inactive after boot
`40-postreboot-state.out` (boot_id 7bb26997..., up since 17:40:38, `systemd-detect-virt` none, no serve, `pgrep rc=1`):
`ovd-b360d226078cd1bdec4c03f2945a0930 ... 1.00g        -wi-------` (blank Active column), `dmsetup`: `No devices found`,
`/dev/mapper` holds only `control`; `41-lvs-before-serve.out` (17:43:02Z) repeats `-wi-------`. Pre-reboot `38`: `active -wi-ao----`,
dm Open 1, so the transition active -> inactive is across the reboot, not an artefact. VG AutoAct blank (off) is the provisioning
change f71e70bf0; that is the product's intended node state, not a capture trick. Satisfied.

### 2 Activation by the relaunch, no operator step
`42-lv-attr-sampler.out` (0.5 s): `17:43:03.785Z -wi-------;` -> `17:43:04.345Z -wi-a-----;` -> `17:43:04.907Z -wi-ao----;`.
`43-serve-2-post-reboot.start` = `2026-12-02T17:43:03Z`, first serve log line 17:43:03.858Z, so the change follows the serve start
by about half a second. `grep` of every `*.sh`/`*.cmd` for `lvchange|vgchange`: only `00-preflight.sh` (read-only preflight, before
the reboot); `postreboot.sh` and `lvsample.sh` are read-only. The workload was relaunched from persisted intent (`44`: alloc-volume-notes-3
Running, `terminal: Stable`, `startup probe ... last=pass`, `READY alloc=alloc-volume-notes-3`), no deploy. `47`:
`--disk path=/dev/mapper/overdrive-ovd--b360...,image_type=raw,direct=on,serial=ovd-volume`. Satisfied. Minor: sampler lines are not
strictly time-ordered (`17:43:07.633Z` precedes `17:43:07.608Z`; `...14.943Z` precedes `...14.632Z`), parallel sample completion
jitter in a read-only loop; it does not touch the 17:43:03-05 transition.

### 3 Data survival across the reboot
`51-hostread-post-reboot-final.out` (17:43:26Z, `pgrep rc=1`, `fuser rc=1`, dm `:0`, `O_DIRECT pread bytes: 8192`): four notes,
`seq=1 prior_verified=0`, `seq=2 prior_verified=1`, `seq=3 prior_verified=2`, `seq=4 prior_verified=3`, `note_count: 4`. Seq 4 was written
by the post-reboot start and says it read three predecessors; seq 1-3 were written before the reboot (`17`, `29` host reads show seq 1-2;
seq 3 by the third start `36`, running at `38`). Satisfied. Caveat: seq 3 was never host-read before the reboot, so its bytes are
checked across the reboot only by the guest's `prior_verified=3` plus its presence at `51`, not by a pre/post hash. SUMMARY.md cites
`36`/`37` for "seq=3"; `37-wait-ready-start3.out` contains no `seq=` text, the seq=3 evidence is `51`. Wrong citation, not wrong fact.

### 4 LV count exactly one
`05` 0 (before any deploy); `lv count: 1` in `20`, `23`, `33`, `38`, `41`, `46` and 1 LV row in `13`, `16`, `28`, `40`, `50`, same name
throughout. Never above one across oversized deploy, no-volume deploy and the reboot. Satisfied.

### 5 First record byte-identical
sector 0 sha256 `db99deb04670c2506fdaf31cd1eae8c752ff172ac7ca6e592b7dcdd2a769bd46` in `17`, `29` and `51`; sector 1
`1029addde8fb...` identical in `29` and `51`. Satisfied (no read exists between reboot and relaunch, see 10).

### 6 Oversized
`22-describe-oversized.out`: `reason: VM volume unavailable: the volume needs 1000TiB but the pool has only 15028191232B free; declare a
smaller size, ...` and `error: workload volume unavailable: InsufficientSpace { needed: VolumeSize(1099511627776000), free:
ByteCount(15028191232) }`: names the volume, cause, figures and remedy. Deployed while volume-notes Running (`24`: alloc-volume-notes-1
Running, same digest e3f57e07..., Volume line unchanged); `23` lv count 1. Satisfied. Noted, not a refutation: a retry stream of Failed
allocations (SUMMARY says 6 in ~25 s).

### 7 `describe` volume line
`12`, `38`, `45`: `Volume  1GiB (guest disk: virtio serial ovd-volume)`. `32-describe-novolume.out`: no `Volume` line (README refutation
list not hit). Satisfied.

### 8 No-volume workload "behaves as before"
Executed: `31`/`32` show `alloc-service-vm-e08-0   Running      0`, 0 `Failed` matches, startup probe last=pass at
1796232929569 and readiness last=pass at 1796233032172 (about 103 s apart, 17:35:29 to 17:37:12 Z), one `--disk`, `lines containing
ovd-volume: 0`, `lv count: 1` unchanged. The attempt-2 crash-loop is explained by the example guest program (RCA
`docs/analysis/root-cause-analysis-service-kind-vm-example-exit-101.md`, fix 5cc08417c), not the platform, and it did not recur. But
there is no pre-feature baseline run (the SUMMARY says so), so "as before" is a comparison nobody made. The evidence is sufficient
for what it observably shows; it is not sufficient for the word "as before". Narrow the wording (see README changes). With that
narrowing: satisfied. It was also not exercised across the reboot (not claimed).

### 9 Binary reuse and capture SHA
`02b-build-root.out`: `Finished dev profile ... in 0.34s`, sha256 `4eaf4cc779f1...db229`, mtime 12:46:25 (before the capture). Attempt
2 recorded the same sha256 (`attempt-2/verification.yaml`: `binary_under_test: ... sha256 4eaf4cc7...`). `git diff --name-only
05c74afb1..f71e70bf0` lists no path under `crates/`, `xtask/` or any `Cargo.*`; changes are examples, infra, docs, evidence. So
the claim that the crates did not change holds, cargo agrees it was up to date, and the SHA the files carry is honest as long as it
is read as "examples/guest programs/infra at f71e70bf0, binary built at 05c74afb1". verification.yaml says exactly that in
`binary_under_test`, but `overdrive_sha` alone does not; the README record should state both SHAs. Not rebuilt from clean:
disclosed (SUMMARY anomaly 4). Satisfied with caveat.

### 10 No host read between reboot and relaunch
Disclosed (SUMMARY anomaly 1). Reading the device while inactive would require activating it, which is the operator step the
claim excludes; `40` shows no `/dev/mapper/overdrive-*` node, so no read was possible without it. The post-reboot data evidence is
the guest note plus the post-relaunch host read. This is a gap in the claim's strongest form ("first record byte-identical after each
step"), but the byte comparison across the reboot (`17`/`29` vs `51`) stands. Not a refutation.

### 11 Host direct-I/O read with no holder
`17`, `29`, `51`: `pgrep rc=1`, `fuser rc=1`, dm Open `:0`, `O_DIRECT pread bytes: 8192`. Satisfied.

### 12 Edge cases 1 and 2
Edge case 1: `38` shows alloc-volume-notes-2 Running at 17:38:42 and the reboot at 17:38:50 (`39-reboot.cmd`:
`sudo -n systemctl reboot (owner-authorized)`); intent still said run, and `43` relaunched it from intent. Edge case 2: `note_count: 4`
in an 8192-byte read of a 1 GiB device; not a zero-fill read-back. Satisfied.

## Refutation list (README) — each checked
- post-reboot data/first record differs: not observed (3, 5).
- post-reboot launch Failed with a volume cause / never Running: not observed; `44` alloc-3 Running. The `alloc-volume-notes-2 Failed
  crashed (exit None, signal None)` row in `44` is the pre-reboot allocation killed by the reboot, not a volume failure.
- operator step needed: not observed (2).
- `describe` omits/mis-sizes volume, or shows one for the no-volume workload: not observed (7).
- oversized shows no typed reason: not observed (6).
- LV count not exactly one: not observed (4).

## Other findings (none changes the verdict)
- The reboot authorisation has no artifact beyond the cmd annotation (same as attempt 2); the capture session instruction is the record.
- One 1 GiB LV is deliberately left on the box (nothing in this slice deletes volumes); recorded.
- The SUMMARY's `(c=...)` counters are not monotone across allocations (alloc-2 `c=442`, alloc-3 `c=26` after serve restart); outside this
  claim, not investigated.

## README changes required before marking satisfied
1. Header status: `pending` -> `satisfied` with "attempt 3, SHA f71e70bf0 (binary built at 05c74afb1; no crate source changed in
   between), native-metal, reviewed by a different fox".
2. Edge case 4 wording: replace "behaves as before: no second disk, no volume line in `describe`" with "launches and runs stably with no
   second disk and no volume line in `describe`". Say plainly that no pre-feature baseline run was made. As written, "as before" claims
   a comparison the capture did not perform.
3. Substrate/capture-plan text: note the claim covers inactive-after-boot only because provisioning sets LVM autoactivation off
   (f71e70bf0); on a node with autoactivation on, this capture shows nothing about activation.
4. Drop "no `evidence/` and no `satisfied` status" from the last paragraph.
