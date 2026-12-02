# E16 attempt 2 — different-fox evidence review

Reviewer posture: tried to refute; read the per-step `.out/.start/.end` files, not only SUMMARY.md. Captured at SHA
05c74afb1 on native metal (`systemd-detect-virt` = `none`, kernel 7.0.0-44-generic, `50-post-reboot-state.out`), boot_id
changed c4c35ef9 -> c89e3a70 (`42`, `50`). Timestamps are monotone across steps (10 @12:49:44 ... 44 @13:04:09, 50 @13:08:01,
51/53 @13:08:15, 58-59 @13:09:04). The evidence is executed output, not narration.

## Sub-claims

| Item | Verdict | Evidence |
|---|---|---|
| 1a. Data readable after a real node reboot | satisfied | `51` (host O_DIRECT read after reboot, before serve): `note_count: 3`, `seq=3 prior_verified=2`; after relaunch `58`: `sector 3: OVD-VOLUME-NOTE seq=4 prior_verified=3`, `note_count: 4`. |
| 1b. Volume inactive after boot; relaunch activates it with no operator step | **not exercised** (the "inactive" half); "no operator step" half satisfied | `50`/`52`/`59`: `ovd-b360... 1.00g active -wi-a-----` before serve ran. The launch path therefore never had an inactive volume to activate. `53` is `run-example.sh serve` only; workload relaunched from persisted intent as alloc-volume-notes-3 (`55`: `Running ... driver started`), no lvchange/mkfs/redeploy. |
| 2a. `describe` shows `Volume  <n>GiB (guest disk: virtio serial ovd-volume)` before and after reboot | satisfied | `13`, `42`: `Volume  1GiB (guest disk: virtio serial ovd-volume)`; `55` (post-reboot): same line. |
| 2b. Oversized spec: typed reason naming volume, cause, figures, remedy | satisfied | `23`: `Volume  1000TiB (...)`; `reason: VM volume unavailable: the volume needs 1000TiB but the pool has only 15028191232B free; declare a smaller size, ... or re-provision this node with a larger pool`; `error: ... InsufficientSpace { needed: VolumeSize(1099511627776000), free: ByteCount(15028191232) }`. Repeated retries (6 Failed allocs) all carry it. |

## Edge cases

| Edge case | Verdict | Evidence |
|---|---|---|
| Workload Running when node reboots; volume inactive after boot; relaunch activates | partially: Running-at-reboot satisfied; inactive-after-boot **not exercised** | `42`: alloc-volume-notes-2 `Running`, LV `-wi-ao----` open=1, reboot at 13:04:09; `55` shows that alloc `Failed ... crashed (exit None, signal None)` (reboot kill) and a fresh alloc-3 Running. LV active after boot (above). |
| Few records, not whole device | satisfied | `51/58`: `O_DIRECT pread bytes: 8192`, 3-4 non-zero sectors, rest zero; sha256 of sector 0 matches across steps, so not a zero-read-as-zero argument. |
| Oversized deployed beside first workload; first unchanged; pool gains no LV | satisfied | `21` and `24`: 1 LV each; `25`: volume-notes `Replicas 1/1`, alloc-1 Running, same spec digest e3f57e07..., Volume line unchanged. |
| Workload without `[vm.volume]` behaves as before | **partially satisfied** | `35`: no `Volume` line (describe lists only Memory/CPU/Addresses/VIP/Listeners); `37`: `lines containing ovd-volume: 0`, single `--disk path=...rootfs...img,image_type=raw`; `38`: 1 LV. But `35` shows 6 allocs `Failed ... crashed (exit Some(101), signal None)`. "Behaves as before" cannot be confirmed: no pre-feature baseline run of this example is in evidence, so a regression from the changed launch path is neither shown nor excluded. The structural sub-claims (no second disk, no volume line) are satisfied; the behavioural one ("as before") is not established. |

## Non-effects

| Non-effect | Verdict | Evidence |
|---|---|---|
| No operator action between deploy and readable data | satisfied | `53` serve only; `lvchange`/`mkfs` absent from every `.cmd`; `55` Running. |
| Volume never recreated/blanked; LV count never grows; first record byte-identical | satisfied | `lvs` records `10` (0 before first deploy) then 1 at `14, 17, 21, 24, 29, 33, 38, 42, 50, 52, 56, 59`; same LV name `ovd-b360d226...` throughout; sector 0 sha256 `fa0e956a01e5...` identical in `16-r2`, `28`, `51`, `58`. (Not read between 28 and 51, but 51 is post-reboot so the chain is intact where it matters.) |
| Reboot / oversized workload does not delete or erase a volume | satisfied | LV present and notes 1..3 intact after both (`51`). |
| Not read back from guest state alone: host direct-I/O read with no VMM holder | satisfied (see judgment below) | `16-r2,28,51,58`: `fuser rc=1`, `dmsetup ... overdrive-ovd--b360...:0` (Open=0), no cloud-hypervisor match, `O_DIRECT pread bytes: 8192`. Caveat: the `pgrep -af "^cloud-hypervisor "` holder check is weak (`16-r2` matched its own ssh wrapper; `28` printed a pgrep error and rc=1). Open=0 and fuser carry the proof. |

## Refutation bullets
- Post-reboot data/first record differs: not observed (satisfied against refutation).
- Post-reboot launch Failed/never Running: not observed (`55`, `54` Running, probes pass).
- Needed operator step: not observed.
- describe omits/mismatches volume, or shows volume for no-volume workload: not observed.
- Oversized lacks typed reason: not observed.
- LV count != 1: not observed.
None of the listed refutations occurs.

## Specific judgments

1. **Inactive-after-boot.** Not exercised, not refuted. The LV was `active` before serve (`50`, `52`), almost certainly
   LVM autoactivation at boot (`/dev/mapper` empty at `50` start, then `dm-0` symlink). The claim's data-survives and
   no-operator-step halves are observed; the "activation by the launch path" half has no evidence from this node. The README
   itself says reactivation is covered by S-VOL-T3-05 and in-process tests, so this is a gap in the point-in-time record,
   not a failure. The expectation should record it as "observed: LV already active after boot on this host (autoactivation);
   launch-path activation of an inactive volume not exercised by E16, covered by S-VOL-T3-05", and the README's
   precondition text ("inactive after the boot") should be reworded to "present after the boot (active or inactive)".
2. **python O_DIRECT instead of `dd iflag=direct`.** Valid independent host read. It opens the LV's device node with
   `O_RDONLY|O_DIRECT` through a page-aligned mmap buffer, bypassing the page cache, as a separate host process with no VMM
   holder (Open=0). The dd failure (`dd: IO error: Invalid input`, uutils 0.10.0) is a tool limitation retained in each
   `.out`. It does mean `run-example.sh`'s own `read_notes_from_host` likely fails on this box; that is a harness defect
   to fix separately, not evidence against the claim.
3. **No-volume workload guest crash-loop (exit 101).** The two structural halves of the edge case are satisfied; "behaves as
   before" is **not established** (undiagnosed crash loop, no baseline). Do not claim that sub-edge satisfied. Either capture a
   baseline on a pre-volume SHA, diagnose exit 101 as unrelated (guest_server read/write `expect` after probe close, per
   SUMMARY), or narrow the README edge case to "no second disk, no volume line, no LV change".
4. **LV count and first record.** Satisfied, quoted above.

## Other nits (not blocking)
- Dirty state of the box tree "checked over ssh, not saved as a file" (SUMMARY): record gap; local dirty files are unrelated and saved.
- `03-serve-1` has no `.exit/.end` (reboot killed it); explained.
- Capture-script slips (wait.sh, pgrep self-match, `26` TIMEOUT) are disclosed and do not touch the claim.
- The reboot was owner-authorized per SUMMARY/verification.yaml; no separate artifact of the authorization is in evidence.

## Overall verdict: partially satisfied

The core claim (data survives a real native reboot byte-identically, relaunch needs no operator step, `describe` shows the
volume before and after, oversized yields the typed `InsufficientSpace` reason, exactly one LV at every step, independent
host reads) is satisfied by executed, time-ordered evidence, and no refutation bullet is triggered. Two items are not
satisfied as written: the inactive-after-boot activation edge case (not exercised) and "no-volume workload behaves as
before" (not established; guest crash-loops).

**Recommended status:** `partially satisfied` (record sub-claims 1a, 2a, 2b and the non-effects as satisfied; record the
inactive-activation precondition as not exercised and the no-volume "behaves as before" as not established), SHA
05c74afb1b3776580d4b0c46ff6d3b1089e00761, substrate native-metal. It may be promoted to `satisfied` only by narrowing the
README's two edge-case statements as described above (a claim edit, recorded with this review) or by a further capture that
exercises an inactive volume and a baselined no-volume workload. Do not mark it `satisfied` on this evidence unedited.
