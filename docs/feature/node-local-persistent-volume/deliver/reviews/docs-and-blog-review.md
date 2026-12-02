# Review: node-local volume documentation and blog post

Commit under review: `0eb50bd43`. Files: `website/content/docs/concepts/node-local-volumes.mdx`,
`website/content/docs/how-to/keep-data-in-a-vm-volume.mdx`, `website/content/blog/a-disk-that-outlives-the-vm.mdx`,
edits to `reference/workload-spec.mdx`, `concepts/microvms.mdx`, and both `meta.json` files.

Method: claims checked against `infra/metal/provision.sh`, `examples/node-local-volume/`, `crates/overdrive-core`
(`volume.rs`, `transition_reason.rs`, `aggregate/mod.rs`), `crates/overdrive-host/src/volume_backing.rs`,
`crates/overdrive-cli/src/render.rs`, ADR-0310 to ADR-0319, `spike/findings.md`, and E16 attempts 1 to 3
(`SUMMARY.md`). Issues #364, #365, #366, #211, #75, #301, #374 read with comments.

## Verdict: CHANGES_REQUESTED

No factual blocker. Every number in the post traces to the spike or the E16 capture, every provisioning command matches
`provision.sh`, and each cited issue covers the limitation it is cited for. Four should-fix items (one is a possible missing
limitation, one is a destructive-command description, two are style rules the skill makes blocking) need resolving first.

## Blockers

None.

## Should-fix

1. **Possible untracked limitations: the `Waiting` line.** `design/wave-decisions.md` lists L6 (#265), L7 (#261), L8 (#367)
   for the waiting state this feature ships (`render.rs:252, 638-650`, "Waiting  guest-network attachment capacity is full
   ..."). No page documents the `Waiting` line or its three limits (no start time or history, guest-network capacity only,
   `describe` only). Fix: either add a short subsection to the concept page ("A workload waiting for node capacity") with the
   three limits and descriptive issue links, or confirm with the owner that the waiting state ships under another feature's
   docs. All other limits L1 to L5 and L9 are present and correctly tracked.

2. **`keep-data-in-a-vm-volume.mdx:39` understates a destructive command.** "`--second-disk DISK --pool-size SIZE` does all of
   the steps above" omits that it partitions the whole named disk (pool partition plus an XFS data partition, per
   `provision.sh:14-16`). Fix: "partitions the whole second disk into a pool partition of `--pool-size` and an XFS data
   partition, then performs all of the steps above. Use it only on a disk you can erase."

3. **Private names in reader-facing text (technical-writer principle 9).**
   - `keep-data-in-a-vm-volume.mdx:65-66` (also the identical example file): `kernel = "/srv/vm/overdrive-testing/svm-e08/kernel"`
     and `rootfs = ".../svm-e08/rootfs.ext4"`. `svm-e08` is an internal bundle id. Fix: use `/srv/vm/kernel` and
     `/srv/vm/rootfs.ext4` with a sentence "Use the paths of the kernel and rootfs you supply", and say the shipped example
     file uses the test machine's paths.
   - `a-disk-that-outlives-the-vm.mdx:23, 27, 53`: "the spike reports", "In the spike the limit was 128 MiB", "In the
     spike a second VMM booted". "The spike" is a process label. Fix: "our measurements show", "in our test the limit was
     128 MiB", "in our test a second VMM booted".

4. **Unexplained mechanisms in the post (principle "introduce context before relying on it").** First use of each of these has
   no one-sentence definition: Landlock and seccomp (line 19), `dm-log-writes` (21), `RLIMIT_FSIZE` and SIGXFSZ (27), the
   io_uring, AIO and sync I/O engines (27, 53, 57), the open-file-description lock (51), and "the restart budget" (55). Fix:
   add a clause at each first use, for example "`dm-log-writes`, a device-mapper target that logs every write and flush so
   we can replay the disk to any flush point", and "the restart budget, the five retries `serve` allows a workload before it
   gives up".

## Nits

5. `node-local-volumes.mdx:83` and `keep-data-in-a-vm-volume.mdx:143` state that a never-creatable volume ends the workload as
   `BackoffExhausted`. That is the design (`feature-delta.md`, ADR-0037 reconciler ownership). The E16 capture saw six failed
   allocations in about 25 s and stopped the workload by hand, so the end state itself was not observed. Keep it, but do not
   add it to the blog's observed list (the blog correctly does not).
6. `a-disk-that-outlives-the-vm.mdx:71` says the first run's forwarder mismatch "was not real". The attempt-1 summary calls the
   cause unconfirmed. #374 establishes the false alarm for a different test. Fix: "the mismatch was a false alarm of the kind
   issue #374 describes" or soften to "we believe".
7. `a-disk-that-outlives-the-vm.mdx:91-97` omits the #301 limit ("restart on a stopped Job does nothing") that the concept
   page lists, so the post's list is not the full list. Add the bullet, or link "the full list" to the concept page.
8. `a-disk-that-outlives-the-vm.mdx:91` "The limits are present-tense facts:" is a meta sentence. Delete it.
9. `node-local-volumes.mdx:79` shows a reason with run-specific figures (`1000TiB`, `15028191232B`) under the heading "Reason text
   starts with". Use `<size>` and `<free bytes>` placeholders.
10. `keep-data-in-a-vm-volume.mdx:28, 37` explain rationale inside a how-to (wipe rationale, autoactivation rationale). Principle
    12 says link to background. Move one sentence each to the concept page and link.
11. `microvms.mdx:104-109` re-wraps the paragraph raggedly (line 109 is much longer than its neighbours). Reflow.
12. Blog lines 67-87: the evidence reports binary reuse (attempt 3 reused the attempt-2 binary and did not rebuild from clean)
    and that the capture used one workload, one volume, one reboot. The post already says the latter. Add "built from the
    same source as an earlier run" only if the post cites the binary.

## Checks that passed

- **Volume pool prerequisite is exact.** GPT partition named `overdrive-volumes`, partition type GUID
  `E6D6D379-F507-44C2-A23C-238F2A3DF928`, wipe before label, `blockdev --rereadpt`, `pvcreate`, `vgcreate --physicalextentsize
  4194304b --setautoactivation n overdrive`, check with `vgs -o ... autoactivation` (blank when off). Matches
  `provision.sh:37-38, 576-761` and `volume_backing.rs:29`. Boot probe table matches ADR-0314 and
  `lib.rs:3644` (`volume_backing.not_composed`, `health.startup.refused`, `volume_backing.probe`).
- **Spec reference matches code.** `volume.rs:53-56` ("at least 1GiB", "whole number of GiB"), `aggregate/mod.rs:863`
  ("a volume requires replicas = 1"), `render.rs:667` (`Volume  <size> (guest disk: virtio serial ovd-volume)`),
  `VOLUME_DISK_SERIAL = "ovd-volume"`. Reason texts match `transition_reason.rs:360-373`.
- **Blog numbers.** 1,412 ms vs 3,179 to 3,941 ms; 198 us vs 489 to 786 us; 7,450 to 7,708 ms vs 9,743 to 16,280 ms; 1.2x to
  2.5x; n = 10 per cell; 60/60 and 120 acknowledged writes with 0 violations; negative control 40 of 40; 128 MiB
  `RLIMIT_FSIZE`; 28 ms vs 2.4 s; 20 iterations and 30 kills landed; 15 VMM crashes; status 111 on `EBUSY`; five attempts
  one second apart; 30 s wait; 2^-64; thin and loop alternatives and "not measured" disclosure; E16 attempt 3 (inactive
  `-wi-------` after reboot, inactive to open within about 2.8 s, `seq=4 prior_verified=3`, 1 LV at every step, six failed
  allocations in about 25 s, about 105 s no-volume run, kernel 7.0.0-44). All match `spike/findings.md`, ADR-0312, ADR-0316,
  ADR-0317, ADR-0319 and `evidence/attempt-3/SUMMARY.md`.
- **Limitation issues.** #364, #365, #366 each state the limit and its lifting work. #211 carries a comment adding volume
  reclamation to its scope. #75 carries a comment requiring the volume pool in the image. #301 covers restart of a stopped
  Job. #374 describes the false-alarm forwarder comparison the first capture hit. None of the seven is a stand-in for a
  different planned mechanism.
- **Decision story.** Problem, three rejected alternatives plus the file alternative with measurements, cost of the choice
  (reserved extents, GPL tooling, pool dependency, hash-collision bound), discoveries that changed the design (alias hole,
  claim wait, flush fix, autoactivation), and what is proved and unmeasured (power loss, throughput, one server, one reboot)
  are all present, and measured results stay separate from guesses ("We have not measured why. Our guess ...").
- **Style.** No semicolons in prose, no "simply/just/easy/currently/soon/under the hood/please", no workflow roles, ADR or ticket
  IDs, or phase names in prose (issue links are descriptive). "Metal" appears only inside a path in code formatting.
  Decisions use "we".
- **Navigation and links.** `node-local-volumes` is in `concepts/meta.json` after `microvms`, `keep-data-in-a-vm-volume` in
  `how-to/meta.json`, the blog file has complete frontmatter, `/docs/reference/workload-spec#vmvolume` resolves
  (`## \`[vm.volume]\`` slugs to `vmvolume`), and the `#provision-the-volume-pool` and `#limits` anchors exist. I did not run
  the website build.

## Resolution

All four should-fix items and all nits are addressed.

1. **`Waiting` line.** No page documented it. Added the section "A workload waiting for node capacity" to `concepts/node-local-volumes.mdx`. It shows the `Waiting` line, says when it appears and clears (grounded in `render_capacity_wait_section` and `start_blocked_only_by_capacity`), and lists the three limits with descriptive links to #265 (wait age and history), #261 (CPU and memory accounting) and #367 (`workload list`). Each issue was read with comments first.
2. **Destructive command.** `keep-data-in-a-vm-volume.mdx` now says `--second-disk` partitions the whole second disk into a pool partition and an XFS data partition, and to use it only on a disk you can erase.
3. **Private names.** The how-to spec uses `/srv/vm/kernel` and `/srv/vm/rootfs.ext4`, with a sentence on supplying your own paths and noting the shipped example uses the test machine's. The blog's three "the spike" phrasings became "our measurements show" and "in our test".
4. **Unexplained mechanisms.** The blog defines Landlock, seccomp, `dm-log-writes`, `RLIMIT_FSIZE`, SIGXFSZ, the three I/O engines, the open-file-description lock and the restart budget at first use.

Nits: 5 kept as is, and the blog does not list it. 6 softened to "we believe was a false alarm" of the kind #374 describes. 7 added the #301 bullet and a link to the full list. 8 removed the meta sentence. 9 replaced run-specific figures in the concept table with `<size>` and `<free bytes>`. 10 moved the wipe and autoactivation rationale to the concept page, and the how-to links to it. 11 reflowed the `microvms.mdx` paragraph. 12 not applicable, since the post does not cite the binary.

Validation in `website/`: `bun run typecheck`, `bun run lint`, `bun run build` and `bun run assert:one-index` pass. `bun run test:blog` still fails identically in "docs search top hit" (expected `/docs/concepts/deterministic-simulation-testing`, got `/docs/concepts/workload-identity-lifecycle`).

## Re-review

Commit under review: `be72f1cd8`. Method: `git show be72f1cd8`, the new section checked against `render_capacity_wait_section`
(`render.rs:640-653`), `start_blocked_only_by_capacity` and `start_decision` (`workload_lifecycle.rs:1514, 1637-1672`), and issues #265, #261,
#367 read with comments (all open). I did not re-run the website build and rely on the Resolution section for validation results.

### Verdict: APPROVED

All four should-fix items and the nits are resolved correctly. No blocker. Two optional wording items remain.

### Findings resolved

1. **`Waiting` line.** `node-local-volumes.mdx:85-99` adds "A workload waiting for node capacity". The line text matches
   `render.rs:650` exactly, with `<held>` and `<cap>` placeholders. The three limits match the sources: #265 states durable,
   queryable events and carries no wait age today, #261 states that CPU and memory are not accounted across workloads and that
   `TransitionReason::NoCapacity` has no emit site, and #367 states there is no `workload list` and names a status column that
   includes waits. Links are descriptive and no promise language is used. "Placement then resumes with no operator step" and "does
   not use the restart budget" match `start_decision`, which returns `NothingOwed` and emits no start action while blocked. The
   Schedule kind never shows the line, and the page's "stopped, finished" cases map to `NoStart` arms.
2. **Destructive command.** `keep-data-in-a-vm-volume.mdx:39` now says the flag "partitions the whole second disk into a pool
   partition of `--pool-size` and an XFS data partition, then performs all of the steps above. Use it only on a disk you can erase."
3. **Private names.** The spec uses `/srv/vm/kernel` and `/srv/vm/rootfs.ext4`, with "Use the paths of the kernel and rootfs you
   supply" and a note that the shipped example's test-machine paths were replaced. This is accurate: the example still carries
   `svm-e08`. The blog's three "spike" phrasings are gone (grep for `spike|svm-e08|metal|lima` finds only `infra/metal/provision.sh`
   in code formatting and "bare-metal server").
4. **Mechanisms defined at first use.** Landlock, seccomp, `dm-log-writes`, `RLIMIT_FSIZE`, SIGXFSZ, the three engines, the
   open-file-description lock and the restart budget each have a clause at first use. The restart budget definition ("the five
   retries one second apart that `serve` allows a workload before it gives up") matches ADR-0317.

Nits 5 to 11 verified: placeholders in the reason table, wipe and autoactivation rationale moved to `#what-the-node-provides` (the
anchor exists and both facts are there), the blog's #301 bullet and link to the full list, the meta sentence replaced, "we believe was
a false alarm", and the `microvms.mdx` paragraph reflowed. No semicolons were added in prose, and the new text has no banned words.

### Remaining items (optional, not blocking)

- `node-local-volumes.mdx:87-91`: "a workload that has not started cannot start. It is not failing" is imprecise. The same state
  holds for a restart after a crash on a full node (`Launch::Restart` in `start_decision`), where the workload did fail earlier.
  Suggest: "a workload that is due to start or restart cannot start". The next sentence's "failing for another reason" already
  implies the distinction.
- `node-local-volumes.mdx:98`: "does not yet account" hints at future work, against principle 11. Suggest "does not account for
  node capacity across workloads", since the issue link already carries the direction.
