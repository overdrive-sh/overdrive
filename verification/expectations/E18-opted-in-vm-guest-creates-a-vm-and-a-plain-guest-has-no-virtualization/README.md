# E18 — an opted-in VM's guest creates a VM, and a plain VM's guest on the same node has no hardware virtualization

**Surface:** E (end-to-end through a real deployment) · **KPI:** none (AC-4 is the north star of the feature's outcome KPIs; AC-5 its guardrail) · **Status:** `satisfied` (authored 2026-11-29 in DISTILL; captured 2026-11-30 at SHA 815cb678; independent review 2026-11-30: SATISFIED)

<!-- Status rationale: authored before any implementation evidence exists. Do not set `satisfied` from the authoring or implementing agent; a different reviewer judges the captured evidence. -->

## Expectation

Ana Moreno runs a development box that must build and test a VMM. On the native-metal host
(AMD EPYC) she starts the node with `overdrive serve --node-config node.toml`, where `node.toml`
declares `[node] nested_virtualization = true`, and deploys two VM workloads with
`overdrive deploy`: `nested-probe.toml`, whose `[vm]` section sets `nested_virtualization = true`,
and `plain-probe.toml`, the same spec without it. Both run the same guest program as their operator
command: it prints its CPU's hardware-virtualization flag, opens `/dev/kvm`, reads the KVM API
version and creates a VM.

On the delivered product, one recorded run shows, each judged from the captured text:

1. **The opted-in guest can create a VM.** Its console shows the `svm` flag, API version 12 and a
   successful create-VM, and `overdrive workload describe nested-probe` shows the attempt
   `Terminated` (the state the control plane records when the guest program ends cleanly).
2. **The plain guest cannot, and does not hang.** On the same node its console shows neither `vmx`
   nor `svm`, no usable `/dev/kvm`, and `overdrive workload describe plain-probe` shows the attempt
   reaching a terminal state other than `Terminated` within the run's bound.
3. **Nothing was hand-installed.** The capture sets no CPU flag, module parameter or device node on
   the host or in either guest; the host's `kvm_amd` `nested` parameter is read and recorded as it
   was, and the capture's only inputs are the node file and the two specs.

This is one point-in-time capture with the two deliberately contrasting cases, not a matrix, not a
rate and not a performance claim. It does not claim the inner microVM boot (AC-4's second half), a
second nesting level, or Intel.

What would refute it: the opted-in guest lacking `svm`, `/dev/kvm` or a successful create-VM; the
plain guest showing `svm`/`vmx` or a working `/dev/kvm`; either run hanging past its bound; or
evidence that the capture installed a flag, parameter or device.

- Anchor: docs/feature/nested-virtualization-for-vm-workloads/feature-delta.md AC-4, AC-5 (DISCUSS US-NV-1)
- Anchor: docs/feature/nested-virtualization-for-vm-workloads/feature-delta.md P-5 (user ruling: one EDD expectation)
- Anchor: docs/product/architecture/adr-0364-a-vm-workload-opts-in-to-nested-virtualization-per-workload-default-off.md
- Anchor: docs/product/journeys/run-a-vm-workload.yaml step 8

## Verification

Evidence is captured at DELIVER against the built `overdrive` binary on the native-metal substrate
(`.claude/rules/testing.md` § "Native-metal expectation captures run with `--exclusive`"): one
`overdrive serve --node-config`, the two `overdrive deploy` commands and the two `describe` reads,
recording verbatim console lines, each attempt's state as `describe` renders it, the host's
`/sys/module/kvm_amd/parameters/nested`, `uname -r`, the SHA and the dirty state. The guest program
is the guest kit's `kvm-probe` subcommand (`overdrive-guest-peer kvm-probe`). The workload owns its guest
kernel's KVM (ADR-0364, ND-6): the kit's workload kernel ships KVM as modules and nothing loads them
for the guest, so `kvm-probe` loads `ccp`, `irqbypass`, `kvm` and `kvm-amd` itself from the workload
image before it opens `/dev/kvm`. The capture stages the same four `.ko` files into the guest image
and records the probe's module-load lines: on the opted-in guest they load, and on the plain guest
`kvm-amd` refuses (`SVM not supported by CPU 0`), no `/dev/kvm` appears and the probe exits non-zero.
The platform loads no module and creates no device node. If the kit's kernel ships none of these
modules the capture records that and the claim is not satisfied. A reviewer who did not
write the implementation judges the claims from the captured text and sets the status. The in-process
and guest-placed tests
(`crates/overdrive-cli/tests/integration/nested_virtualization_guest.rs`) hold the regression
protection; this expectation is the `why`.

## Evidence

Capture 2026-11-30T18:08:07Z, metal run `8301b41a739a6f0caf5ea14c` (`cargo xtask metal run --exclusive -- env verification/harness/run-expectation.sh E18`),
SHA `815cb678737c627a7025a33bb4655971b2cad0fc`, tree dirty (only `spike-scratch/nbp-v10-guest-boot/Cargo.lock` plus the new E18 files; see `evidence/dirty-status.txt`),
Linux 7.0.0-38-generic, `systemd-detect-virt` `none`, `/sys/module/kvm_amd/parameters/nested` = `1` (read, not set).
Binary sha256 `36f5b290...571f5`; guest-peer sha256 `39cf1309...0651`. Files are in `evidence/`: `capture.log`, `run.log`, `serve-*.log`,
`describe-nested-probe-*.txt`, `describe-plain-probe-*.txt`, `console-snapshots-20261130T180807Z/`.
Inputs: `node.toml`, `nested-probe.toml`, `plain-probe.toml`; `prepare.sh` stages the four host-shipped `.ko` files into the workload image (the same staging the in-process test does); `runner.sh` drives `serve --node-config`, two `deploy --detach`, `workload describe`.

- nested-probe: console `cpu-flags=svm`, `kvm_amd: Nested Virtualization enabled`, `kvm-probe: ok`; describe: `Terminated`, exit 0, verdict Succeeded.
- plain-probe: console `cpu-flags=none`, `kvm_amd: SVM not supported by CPU 0`, `kvm-probe: loading .../kvm-amd.ko: Not supported (os error 95)`, `kvm-probe: /dev/kvm cannot be opened`; describe: `Failed`, exit 70, verdict Failed (backoff exhausted).
- The console prints no explicit API-version line; `kvm-probe: ok` is printed only after API version 12 and a successful `KVM_CREATE_VM` (`crates/overdrive-testing/bin/guest_peer.rs`, `kvm_probe`).
