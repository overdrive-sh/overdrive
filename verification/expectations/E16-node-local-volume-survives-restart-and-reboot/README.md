# E16 — a VM workload's node-local volume keeps its data through a node reboot, and `describe` shows the volume and a typed reason when the pool is too small

**Surface:** E (end-to-end) and O (operator CLI) · **KPI:** — · **Status:** `satisfied` at examples/infra SHA `f71e70bf0cfccf51be9fcbeab62490ff3871c808` with the `overdrive` binary built at `05c74afb1b3776580d4b0c46ff6d3b1089e00761` (no crate changed between them), native metal, kernel 7.0.0-44-generic: `evidence/attempt-3/`, reviewed in `evidence/attempt-3/REVIEW.md`

- Anchor: VD-2 — the volume belongs to the workload and outlives stop and restart (`docs/product/architecture/adr-0311-a-volume-belongs-to-its-workload-and-outlives-stop-and-restart.md`; `docs/feature/node-local-persistent-volume/feature-delta.md` § Slice and decision index)
- Anchor: VD-8 — a replacement waits for the volume claim to clear (30 s), not for process exit (`docs/product/architecture/adr-0317-a-replacement-waits-for-the-volume-claim-not-for-the-vmm-process.md`)
- Anchor: VD-9 — the launch path creates or activates the volume; there is no volume reconciler (`docs/product/architecture/adr-0318-the-launch-path-creates-and-activates-the-volume-no-volume-reconciler-in-this-slice.md`)

This is a point-in-time feature-verification record (`.claude/rules/verification.md`), not a test. It does
**not** duplicate the recurring test S-VOL-T3-07
(`crates/overdrive-cli/tests/integration/volume_survives.rs`), which re-proves restart and stop/resume inside a test
guest on every run; reactivation of an inactive volume is covered by S-VOL-T3-05 and the in-process tests. What no test can do is reboot the node the product runs on.
This expectation records, once, what an operator sees across a real node reboot.

## The claim

An operator deploys the checked-in example `examples/node-local-volume/volume-service.toml` with `overdrive deploy`: a
single-replica VM Service declaring `[vm.volume] size = "1GiB"`. Its guest appends one note to its second disk (virtio serial
`ovd-volume`) on every start and reads the earlier notes back, so each start's note records how many predecessors it verified.
Restart and stop/resume are not re-claimed here: S-VOL-T3-07 proves them on every run. This record claims only what a test
cannot show:

1. A real node reboot: after the node boots, the volume is present but inactive; the next launch activates it (no operator
   action, no manual `lvchange`), and the guest reads the records written before the reboot.
2. What the operator sees on `overdrive workload describe`: `Volume  <n>GiB (guest disk: virtio serial ovd-volume)` before and
   after the reboot; and, for the example's second spec `examples/node-local-volume/volume-oversized.toml` (a `1000TiB`
   volume, larger than the pool's free space), a typed reason that names the volume, the cause (`InsufficientSpace`, with
   the requested and free figures) and the remedy, rather than a generic failure.

## Substrate

`native-metal` (see `execution-substrate`): a KVM-capable x86_64 node provisioned with the volume pool (the partition
labelled `overdrive-volumes`, the physical volume and the `overdrive` volume group) and a built default-feature `overdrive`
binary. Lima, a virtualized host and a nested guest are not substitutes: the claim is about a node that really reboots.

**The node reboot needs the owner's authorisation.** Rebooting the shared metal host is physical maintenance, the same class
as module loading and provisioning (`.claude/rules/testing.md` § "Running tests — native x86_64 bare-metal KVM host"). A
capture must not reboot a host that other worktrees' runs share without its owner's explicit approval, and a reboot kills the
capture's own session, so the runner records the pre-reboot state, the reboot is triggered under that approval, and a second
invocation after the node is back records the post-reboot state against the same pinned SHA. Sub-claim 2's typed-reason half does not
need a reboot and can be captured before sub-claim 1 is authorised; an unauthorised or failed reboot leaves sub-claim 1
`pending`, never `satisfied`.

## Edge cases the capture must include

- The workload is running when the node reboots (its intent still says run): the volume is inactive after the boot, and the
  relaunch `serve` makes activates it with no operator step. The volume is inactive after a boot only because node
  provisioning turns LVM autoactivation off for the `overdrive` group (`infra/metal/provision.sh`, f71e70bf0); a host that
  autoactivates volume groups never exercises the activation (attempt 2).
- The volume is larger than the guest's first write: the data written is a few records, not the whole device, so the claim
  does not rest on a zero-filled device reading back as zero.
- The oversized example spec is deployed beside the first workload: the first workload's notes and `describe` are unchanged
  by the refusal, and the pool gains no logical volume for the oversized one.
- A workload declared **without** `[vm.volume]` (any existing example Service, for instance
  `examples/service-kind-vm-workloads/service.toml`, which shares the preparation directory and so is deployed after the
  volume example's workloads are stopped, not beside them) launches and runs stably with no second disk and no volume line in
  `describe`. No run from before the feature was captured, so this records its behaviour with the feature present, not a
  comparison with a baseline.

## Non-effects (what must not happen)

- No operator action between `deploy` and the data being readable: no `lvchange`, no `mkfs` on the host, no re-deploy.
- The volume is never recreated or blanked: the logical volume count in the `overdrive` group does not grow across the
  reboot, and the first record is byte-identical after each step.
- Neither the reboot nor the oversized second workload deletes or erases an existing volume (nothing in this slice does;
  deleting a workload is a later slice).
- The data is not read back from guest-reported state alone: the capture also reads the volume's device node from the host
  with direct I/O while no VMM holds it.

## What would refute it

Any one of these observed in the captured output refutes the claim:

- the post-reboot allocation reads no data, or a different first record, than was written;
- a post-reboot launch reaches `Failed` with a volume cause, or never reaches `Running`, when the node has free pool space;
- the post-reboot launch needs an operator step to activate the volume;
- `describe` omits the volume, shows another size or serial than declared, or shows a volume line for the workload declared
  without one;
- the oversized second workload's `describe` shows no typed volume reason (a generic failure, an empty reason, or a reason
  that omits the cause or the figures);
- the number of logical volumes for the workload is not exactly one at every step.

## Capture steps

The capture deploys the checked-in example specs by path; it uses no ad hoc spec. `examples/node-local-volume/README.md`
documents the commands, and `examples/node-local-volume/run-example.sh` has one step per command (`prepare`, `serve`,
`cleanup`) so that the journey can span the reboot.

1. `run-example.sh prepare`, then `run-example.sh serve`; record `lvs overdrive`. Deploy
   `examples/node-local-volume/volume-service.toml` with `overdrive deploy`; when `describe` shows the readiness probe
   passing, record `describe` and `lvs`. Stop the workload, read the volume's device node from the host with direct I/O and
   record the notes; resume with `overdrive workload restart`.
2. Deploy `examples/node-local-volume/volume-oversized.toml`; record its `describe` (the typed reason) and `lvs`.
3. With the first workload running and the owner's authorisation, reboot. On return record `lvs`, run `run-example.sh serve`
   against the same preparation directory (confirm it is still present first), record the first workload's `describe` once its readiness probe passes (its newest
   note shows `prior_verified` equal to the notes written before the reboot), stop it and read the device node from the host
   again.

`run-example.sh run restart-survives` and `run oversized` run the reboot-free parts of steps 1 and 2 in one invocation. They
are aids to the capture, not the capture: the reboot half has no scripted form.

## Capture plan (DELIVER or DEVOPS, not authored here)

Evidence is captured after the feature is delivered, against the built `overdrive` binary, by someone other than the
implementation author, then reviewed by a different reviewer (`.claude/rules/verification.md` § "The different fox audit").
A native-metal capture runs `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh <ID>`
with the reboot authorisation above. The deployed specs are the ones checked in under `examples/node-local-volume/`, pinned
by the capture's recorded SHA; the example deploys successfully only once the volume launch path is delivered. The captures are under `evidence/`:
attempt 1 was blocked by a false forwarder-audit fail-stop (GH #374), attempt 2 left two edge cases open (`attempt-2/REVIEW.md`),
attempt 3 satisfies the claim (`attempt-3/REVIEW.md`).
