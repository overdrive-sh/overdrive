# Node-local persistent volume for VM workloads (GH #348)

Finalized 2026-12-02. Feature directory (preserved history): `docs/feature/node-local-persistent-volume/`.

## Summary

A VM workload can declare one persistent disk, `[vm.volume] size = "40GiB"`, and `overdrive deploy` creates it, attaches it to the guest as a
second raw disk (virtio serial `ovd-volume`), and keeps it across crash, `workload restart`, stop/resume and a node reboot. `overdrive workload
describe` shows the declared volume, a typed reason when the pool cannot provide it, and a `Waiting` line when guest-network capacity is full.

The volume belongs to the workload, keyed by its workload id. There is no volume record and no volume verb: the workload intent is the desired
state. Each launch runs an idempotent `ensure` (create if absent, activate if inactive). The backing is a raw `dm-linear` logical volume in the
`overdrive` volume group, on a dedicated GPT partition labelled `overdrive-volumes`, outside the reflink filesystem. A second launch waits (at most
30 s) for the previous VMM's kernel claim on the device to clear, not for the process to exit, and the Cloud Hypervisor fork opens a writable block
device with `O_EXCL` so two writers cannot attach.

The feature also fixed, on the way, the launch and restart paths a volume depends on: a superseding stop or restart now ends an in-flight launch
cleanly, a restart generation counts as handled only when its successor is observed, a launch failure before the driver is a recorded and charged
`Failed` row, and a VM that will not die no longer blocks a stop, a boot or the guest-address pool.

## Business context

GH #348 asked for persistent storage for VM workloads, the missing piece for stateful workloads (databases, dev boxes) on a single node. The user
scoped the first slice to what `overdrive deploy` can drive today (VD-10): create, attach, restart, stop, reboot and describe. Workload deletion does
not exist (GH #211), so reclamation, erasure and a volume status row have no production trigger; each distinct workload id keeps its volume's space
until the node is re-provisioned. Replication, snapshots and an object-backed tier are separate work (#97, #43, #96).

## Key decisions

All were surfaced to the user and approved on the recorded date; the table is `design/wave-decisions.md`, the contracts are
`feature-delta.md`, and each ADR holds one decision.

| Decision | Outcome | ADR | Approved |
|---|---|---|---|
| VD-1 | One volume, `[vm.volume] size = "40GiB"` (GiB or TiB), `replicas = 1`, immutable spec (intent envelope V2) | 0310 | 2026-11-17 |
| VD-2 | Volume belongs to the workload id, survives stop/restart/crash, no volume record or verb | 0311 | 2026-11-17 |
| VD-3 | Raw `dm-linear` LV, extents reserved at creation, named from a hash of the workload id | 0312 | 2026-11-17 |
| VD-4 | Node provisioning provides the pool (labelled partition, PV, VG `overdrive`, `lvm` tools, built-in dm); Overdrive only verifies | 0313 | 2026-11-17 |
| VD-5 | Boot probe: absent partition is soft, a present but broken pool refuses startup | 0314 | 2026-11-17 |
| VD-6 | Second `--disk`: `image_type=raw`, `direct=on`, write-back, fixed serial; Overdrive never formats it | 0315 | 2026-11-17 |
| VD-7a/7b/7c | Failed write-through fsync is an I/O error; writable block device opened `O_EXCL` (the only fork change left); explicit image type skips sniffing | 0316, 0319, 0320 | 2026-11-17 |
| VD-8 | Replacement waits for the volume claim (30 s bound), not for process exit | 0317 | 2026-11-17 |
| VD-9 | Launch path creates and activates the volume; no volume reconciler, status row or lifecycle gate | 0318 | 2026-11-17 |
| VD-10 | Slice scope as above; deletion entry contract E1 to E3 recorded on #211 | none | 2026-11-17 |
| SD-1 to SD-6, SD-6b, J-1, DE-1, D-1, H1, H2 | A superseding stop or restart interrupts an in-flight launch; restart generation handled when its successor is observed; pre-driver failure is a charged `Failed` row; capacity refusal charges nothing and shows in `describe` | 0334 to 0338 | 2026-11-18 / 2026-11-19 |
| H3 | An operator-stopped Job row counts as finished for the restart rule, whichever writer recorded the stop | 0335 | 2026-11-28 |
| H4 | `WorkloadLifecycle::reconcile` and `start_blocked_only_by_capacity` derive from one pure start decision over the newest row that ran | 0336 | 2026-11-29 |
| RB-1 to RB-14, B-1 to B-3, P-6, P-7 | The stuck-VM design: bounded reap and scope kill, one scope remover, the VMM born inside its scope (`clone3` + `CLONE_INTO_CGROUP`), the guest address on the `Pending` row, boot proceeds past a stuck VM, a launch that never ran does not count | 0348 to 0355 | 2026-11-23 and after |
| VB-1, VB-2 | Validation budget: `vol-safety-tlc` (about 19 min) is the only Quint check outside CI | none (model) | 2026-11-18, 2026-11-23 |

Scope limitations and their tracking issues (L1 to L9): one volume per workload #364, size fixed at creation #365, no multi-node pin #366,
no deletion or erasure until workload deletion exists #211, no appliance image #75, `Waiting` has no start time #265, covers guest-network
capacity only #261, visible only in `describe` #367, `workload restart` of a finished Job is a no-op #301.

Evidence behind the decisions: `spike/findings.md` (block path, single writer, confinement, backing; V-1 LVM on a minimal node without udev),
`spike/findings-cgroup-events.md` (waiting on `cgroup.events`), run logs under `spike/evidence/`. The Cloud Hypervisor fork patches F1 and F3 became
upstream behaviour on 2026-11-20; only F2 remains a fork change.

## Work completed

Mutation testing was disabled for this feature (roadmap commit `7cd092b1e`). Every roadmap step has an executed COMMIT record in
`deliver/execution-log.json`.

| Phase | What landed | Completed |
|---|---|---|
| Prerequisites | Guest-kit volume-pool profile (partition, PV/VG, LVM tools) for Tier-3 guests; Cloud Hypervisor fork carries the `O_EXCL` change with its regression test, pin and checksums bumped | 2026-11-20, 2026-11-28 |
| Spec surface and describe | `VolumeSize` / `ByteCount` grammars; `[vm.volume]` and workload intent envelope V2; typed `VmVolumeUnavailable` reason with remedies an operator can perform; `describe` prints the Volume section | 2026-11-20 to 2026-11-21 |
| Volume port | `VolumeBacking` port, `SimVolumeBacking`, `LvmVolumePoolProbe` and `LvmVolumeBacking` against the real pool | 2026-11-21 |
| Launch path | `compose_volume_backing` refuses startup on a broken pool; `VmDriver` ensures the volume, waits for its claim, attaches the second disk; volume survives restart, kill, stop and a draining writer through `serve` + `deploy` on the real pool | 2026-11-21 to 2026-11-22 |
| Launch supersession | Superseded launch ends cleanly at six observation points; lane table, stop and restart producers and node shutdown raise the signal | 2026-11-22 to 2026-11-23 |
| Stuck-VM design | Bounded reap and scope kill; one scope remover; lease released only once the scope is absent; the VMM born inside its scope; the launch on record from hand-out; boot proceeds past a stuck VM; abandoned launches do not count (eight steps) | 2026-11-24 to 2026-11-27 |
| Restart generation and pre-driver outcomes | Generation handled when its successor is observed; pre-driver failure is a recorded, charged `Failed` row | 2026-11-28 |
| Capacity wait | `start_blocked_only_by_capacity` as the single predicate; `describe` shows the wait | 2026-11-29 to 2026-11-30 |
| Conformance and closure | Node-volume conformance driver replays every named run and randomized traces against production; randomized restart-generation traces; whole feature green on metal (no file change in the closing steps) | 2026-11-30 |
| Metal host pool | `infra/metal/{partitions.json,provision.sh}` provision the pool and the data filesystem from one command | 2026-12-02 |

Formal models: `specs/quint/node-local-volume/` and `specs/quint/restart-generation/` (verdicts in each `evidence/summary.md`).

## Issues encountered

- **Early blocks.** The first pass at the prerequisites step was blocked because the guest kit could not attach the pool disk and `vmm.rs` ignored the
  volume until the attach step; it was redone after the user decided the order. The claim-wait step stopped for a user decision because the fork gave
  no typed EBUSY signal (exit 1 plus stderr text); the fork was changed to exit 111 when a volume disk is held (`3755dad17`).
- **Stuck VM discovered in review.** A killed VMM that is not reaped can hold its scope, its lease and the volume claim indefinitely. This grew the
  feature by the stuck-VM design (eight more ADRs), run before the restart-generation work it unblocked.
- **False forwarder audit fail-stop (GH #374).** On the metal host `overdrive serve` fail-stopped about a minute after boot with a typed
  `Forwarder` postcondition mismatch whose expected and observed counts were equal. The audit compared the kernel inventory (live pairs, watches
  and queued ends) with the owner's count, which omits queued ends. Fixed by dropping the owner-versus-forwarder inventory comparison from the shared
  audit (`a42438201`), removing the unconstructed `Forwarder` fact (`13bc29cff`), and amending ADR-0124, ADR-0151 and ADR-0169 so Forwarder damage is
  the context `Io` failure alone (`75d03897e`). RCA: `docs/analysis/root-cause-analysis-serve-forwarder-audit-fail-stop.md`.
- **Example guest exit 101 on probe reset.** The service-kind VM example guests exited 101 when the startup probe connected and reset; fixed so the
  guest servers survive a peer that connects and resets (`5cc08417c`). RCA: `docs/analysis/root-cause-analysis-service-kind-vm-example-exit-101.md`.
  The example also read the volume notes with an unaligned `O_DIRECT` read, fixed in `da6a99e80`.
- **Ubuntu LVM autoactivation.** The first reboot capture could not show an inactive volume because Ubuntu autoactivates the volume group at boot, so
  activation by the next launch was never exercised. Provisioning now creates and converges the pool with autoactivation off (`f71e70bf0`), which is
  the intended node state.
- **Metal box reinstall and provisioning gaps.** The metal box was reinstalled and provisioned from scratch on 2026-12-01 and 2026-12-02, which exposed
  what provisioning had never recorded: the second disk's pool label had to be set before `/srv/vm` is mounted and a blank data partition formatted
  (`09461bda7`); `vhost_vsock` and then `vsock_loopback` had to load at every boot (`a847bf0d6`, `5fdcaaab7`); the `io` controller had to be enabled at the
  cgroup root across reboots (`5fdcaaab7`); keyutils was missing (`783b2377f`); the BPF build toolchain and the guest kernel were not staged
  (`2f217b612`, `9b7de53bd`); user-mode provisioning built the guest base image as the wrong user and left root-owned cargo caches (`8c255cc91`);
  `ovd_fwd` was not reloaded at boot and NVMe device names swapped across reboots, so the second disk is now named by its stable id (`05c74afb1`).
  E16 attempt 1 was blocked by the first three gaps and the fail-stop above; its record is kept.
- **Review-found fixes during DELIVER.** Each slice had an adversarial and a subtractive review (diffs under `deliver/reviews/`); findings were fixed in
  the slice, for example the operator-stopped Job rule (H3) and the one-start-decision refactor (H4).

## Lessons learned

- A claim about a node reboot needs a node that really reboots with the production provisioning; three capture attempts were needed because the
  host's own defaults (autoactivation, missing modules) hid or blocked the claim. Provisioning that is not committed is not provisioning.
- A fail-stop that fires on an audit should be checked against the audit's own inventory definition first; the false mismatch cost one capture attempt.
- Spiking the single-writer and drain behaviour before choosing the claim mechanism (VD-7b, VD-8) removed a fork exit status and a second claim path from
  the design.
- Recording which row a derivation reads (the newest row that ran) in one pure start decision removed three inline copies of the restart rule and closed
  the disagreement between the reconciler and `describe`.
- The bounded wait with a typed outcome (`KilledNotReaped`, `ResourceBusy`) is the pattern for any effect the kernel may not complete.

## Verification and documentation (finalization record)

- E16 expectation: `verification/expectations/E16-node-local-volume-survives-restart-and-reboot/`, status **satisfied** at attempt 3 (SHA `f71e70bf0`,
  binary built at `05c74afb1`, native metal, kernel 7.0.0-44-generic); different-fox review `evidence/attempt-3/REVIEW.md`. Attempt 1 (blocked) and
  attempt 2 (partially satisfied) are retained. Recurring regression coverage: S-VOL-T3-07 (`crates/overdrive-cli/tests/integration/volume_survives.rs`).
- Documentation: `website/content/docs/concepts/node-local-volumes.mdx`, `website/content/docs/how-to/keep-data-in-a-vm-volume.mdx`, edits to
  `website/content/docs/reference/workload-spec.mdx` and `website/content/docs/concepts/microvms.mdx`.
- Blog post: `website/content/blog/a-disk-that-outlives-the-vm.mdx`.
- Website validation (as of `3dd11d243` / `0df2a32c2`): typecheck, lint, build, `assert:one-index` and `test:blog` all pass.
- Independent review verdict: **APPROVED** after one round of changes (`67a6d2d11`, `be72f1cd8`, `d40862524`); artifact
  `docs/feature/node-local-persistent-volume/deliver/reviews/docs-and-blog-review.md`.
- Closed issues: #348 (closed with a comment listing what shipped and the issues tracking what did not: #211, #366, #364, #365, #75) and #374 (the forwarder audit comparison, removed in this delivery).
- Metal cleanup (2026-12-02): removed this workspace's checkout and build outputs, the capture and investigation scratch directories under `/srv/vm`, the provisioning build caches, and the 1 GiB test volume left in VG `overdrive` (now 0 volumes). The provisioned pool, `/srv/vm`, the guest base image and the boot-time module setup stay, since every workspace uses them. E16 evidence was pulled and committed first.

## Permanent artifacts

- ADRs: `docs/product/architecture/adr-0310-*.md` to `adr-0320-*.md`, `adr-0334-*.md` to `adr-0338-*.md`, `adr-0348-*.md` to `adr-0355-*.md`; amendments to
  ADR-0073, ADR-0102, ADR-0124, ADR-0151, ADR-0156, ADR-0161, ADR-0169.
- Design record: `docs/feature/node-local-persistent-volume/feature-delta.md`, `design/wave-decisions.md`, `distill/`, `spike/`, `deliver/roadmap.json`,
  `deliver/execution-log.json`.
- Quint specs: `specs/quint/node-local-volume/`, `specs/quint/restart-generation/`.
- Research: `docs/research/platform/vm-persistent-volume-block-path-and-backing-research.md`, `vm-volume-copy-on-write-clone-prior-art-research.md`,
  `docs/research/orchestration/stop-during-start-comprehensive-research.md`.
- Analyses: `docs/analysis/root-cause-analysis-serve-forwarder-audit-fail-stop.md`, `root-cause-analysis-service-kind-vm-example-exit-101.md`.
- Examples: `examples/node-local-volume/`. Provisioning: `infra/metal/provision.sh`, `infra/metal/partitions.json`.
