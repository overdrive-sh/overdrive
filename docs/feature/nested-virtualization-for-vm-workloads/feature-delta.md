# Feature-Delta — nested-virtualization-for-vm-workloads (DISCUSS)

> Source requirement: GH #347 (traceability reference only). Lean density,
> Tier-1 `[REF]` sections only. Produced by Luna (nw-product-owner) on
> 2026-11-29. No DISCOVER or DIVERGE artifacts exist (non-blocking risk; the
> direction comes from the issue and the herdr dev-box research). Slice briefs
> live under `slices/`. SSOT touched: `docs/product/jobs.yaml` (J-OPS-006
> minted), `docs/product/journeys/run-a-vm-workload.yaml` (step 8),
> `docs/product/personas/ana-platform-engineer.yaml` and
> `marcus-platform-verification-engineer.yaml` (trigger + related job).
> Revised in place 2026-11-29 to the DESIGN rulings; the changed assumptions are listed in
> "Wave: DESIGN / Changed Assumptions". Story and slice IDs are stable: US-NV-2 and slice 02
> were merged into US-NV-1 and slice 01 and their IDs are not reused.

## Wave: DISCUSS / [REF] Reading checklist

- ✓ GH #347 body (no comments exist), read through a delegated `gh` fetch
- ✓ `docs/product/vision.md`, `docs/product/jobs.yaml` (lines 1-895 read; later lines read only by grep for ids)
- ✓ `docs/product/journeys/run-a-vm-workload.yaml`
- ✓ personas: `ana-platform-engineer.yaml`, `marcus-platform-verification-engineer.yaml`, `devon-platform-engineer.yaml` (Devon not relevant to this actor); ⊘ `maya-agent-developer`, `priya-evaluator`, `sam-platform-security-engineer` (not read; not this actor)
- ✓ `docs/research/platform/herdr-dev-environment-in-microvm-research.md` (sections 2, 5.4 gaps 8/14, 5.5; not the whole document)
- ✓ house format: `docs/feature/guest-public-dns-resolution/feature-delta.md` and its slice 02 brief
- ◐ `adr-0068-pinned-appliance-kernel-floor.md`, `adr-0325-…`, `guest-benchmark-substrate/feature-delta.md` D9, `testing.md` L1764-1784, `native-preflight.sh`, `provision.sh`, `vmm.rs`, `workload_spec.rs`, `guest_kit.rs`, `guest_suite.rs`: read through a delegated source check, with `guest_kit.rs` 425-470 read directly
- ◐ `vendors/linux` and `vendors/cloud-hypervisor`: the worktree submodules are empty; the checked-out copy at `/Users/marcus/conductor/workspaces/helios/antananarivo/vendors/` was read (via the delegate) at `vmx.c:126`, `svm.c:138-140`, CH `arch/src/x86_64/mod.rs:1233-1245`, `vmm/src/config.rs`
- ⊘ `docs/project-brief.md`, `docs/stakeholders.yaml` (not found)
- ⊘ `docs/feature/nested-virtualization-for-vm-workloads/discover/` and `diverge/` (not found)

## Wave: DISCUSS / [REF] Persona

**Ana Moreno** (`ana-platform-engineer.yaml`), operator of VM workloads, through
a *the guest is my dev machine* lens: she deploys the herdr dev box and needs the
box to do what any developer machine does, including running virtual machines.
**Marcus** (`marcus-platform-verification-engineer.yaml`) is the engineer who
works inside that box and runs the `kvm-tests` lane from it (US-NV-4). Both act
on a VM she or he did not hand-build kernel features into: the guest runs
programs she does not control.

## Wave: DISCUSS / [REF] JTBD one-liner

**J-OPS-006 (minted, `relates_to: [J-OPS-003, J-OPS-005, J-PLAT-006]`):** *When a
program inside a VM I deployed must run virtual machines itself (a dev box that
builds and tests a VMM, a CI runner that boots microVMs), I want the VM to offer
working hardware virtualization when I ask for it and only then, so the workload
does what it would on an ordinary host without my giving every VM that ability.*

Mint rationale: the progress (a guest runs its own VMs) and the failure mode
(`/dev/kvm` absent or unusable in a Running guest) differ from J-OPS-003
(lifecycle honesty) and J-OPS-005 (public names). No existing job contract changed.

## Wave: DISCUSS / [REF] Locked decisions

| ID | Decision | Source |
|---|---|---|
| D-1 | Feature type: cross-cutting infrastructure. | User, orchestrator decision 1 |
| D-2 | Walking skeleton "Depends": the existing structure is brownfield, so slice 01 is itself the thin end-to-end loop. | User, decision 2 |
| D-3 | Research depth is lightweight: happy path and key error paths. | User, decision 3 |
| D-4 | JTBD is on; every story traces to a `job_id` in `jobs.yaml`. | User, decision 4 |
| D-5 | Nested virtualization is opt-in per workload. A workload that did not request it keeps the current CPU feature set. | GH #347 "Required behavior" |
| D-6 | A VM-driver Job or Service can opt in. | GH #347 |
| D-7 | Inside an opted-in guest, `/dev/kvm` passes the KVM API and create-VM probe, and Cloud Hypervisor can boot a microVM. | GH #347 |
| D-8 | The node's KVM modules run with nested enabled and ADR-0068's image configuration states it. | GH #347 |
| D-9 | The `kvm-tests` probe changes so a nested guest with a working `/dev/kvm` can run the lane, and the `testing.md` text classifying nested hosts as non-signal changes with it. | GH #347 "Test tooling" |
| D-10 | No mutation testing for this feature, per user ruling. | User |
| D-11 | Stories state observable behaviour only. The spec field name and shape, the capability and placement model, and the security posture are DESIGN's (see Questions for DESIGN). | User; CLAUDE.md |
| D-12 | Driving ports are `overdrive serve` and `overdrive deploy <SPEC>` (the verb is `deploy`; `job submit` does not exist). | CLAUDE.md |

## Wave: DISCUSS / [REF] Grounding findings

Each state this feature defends has a named production producer.

1. **Production does not nest, and an opted-out guest cannot.** `build_confined_command` (`crates/overdrive-host/src/vmm.rs:268`) passes only `--cpus boot=N` (`:277-278`). Cloud Hypervisor clears the VMX bit (Intel) and the SVM bit (AMD) in CPUID unless `nested` is set (`arch/x86_64/mod.rs:1233-1245`), and its `CpusConfig.nested` defaults to `false` (`vmm/src/vm_config.rs:98,127`). So today `overdrive serve` + `overdrive deploy` of any VM produces a guest with no VMX/SVM. This confirms the issue's "not yet verified" item: the current launch path does NOT pass the extensions through.
2. **The option exists upstream and the node default already allows it.** CH parses `--cpus nested=on|off` (`vmm/src/config.rs:816,830,913-933`). Linux 7.0 defaults both vendors' `nested` module parameter on (`arch/x86/kvm/vmx/vmx.c:126-127`, `arch/x86/kvm/svm/svm.c:138-140`). So D-8 is a statement the image configuration must make and hold, not a missing capability.
3. **The only nested path today is test tooling.** `write_nested_virt_shim` (`crates/overdrive-testing/src/guest_kit.rs:444-466`) rewrites the VMM's `--cpus` argument for the outer *test* guest; the guest suite selects the KVM vendor module from the CPU's `svm` / `vmx` flag (`svm`: `ccp`, `irqbypass`, `kvm`, `kvm-amd`; `vmx`: `irqbypass`, `kvm`, `kvm-intel`; commit `18db4c29`). The spec parser `VmInput` is `deny_unknown_fields` with fields `command`, `args`, `kernel`, `rootfs`, `volume` (`crates/overdrive-core/src/aggregate/workload_spec.rs:460-461`), so a nested opt-in cannot be declared today.
4. **Placement is capacity only.** `schedule` (`crates/overdrive-core/src/scheduler.rs:53-132`) is a first-fit over free capacity and returns `NoCapacity` or `NoHealthyNode`; it has no label, taint or capability handling. A node-capability model would be new surface (DESIGN question 2).
5. **The guest side has nothing for KVM.** `overdrive-init` has no `/dev/kvm` or `modprobe` handling; the `[vm]` kernel is bring-your-own. ADR-0068 does not mention `kvm`, `kvm_intel`, `kvm_amd` or `nested` (zero matches).
6. **The probe checks three signals, not one.** `infra/metal/native-preflight.sh:19-29` rejects a host when `systemd-detect-virt` is not `none`, when `/proc/cpuinfo` carries the `hypervisor` flag, or when `/sys/hypervisor/type` is non-empty. A nested guest trips all three (Cloud Hypervisor sets the CPUID hypervisor bit). `provision.sh:65-82` repeats the check for the box it provisions. This refines the issue, which names only `systemd-detect-virt`.
7. **The probe lives only on the Metal path.** No Rust under `crates/` or `xtask/` runs `systemd-detect-virt`; the check is shell on `cargo xtask metal run`'s remote side.
8. **The reachable "node cannot nest" state is the node's configuration.** An opted-in deploy reaches a node that does not offer nesting when the node's configuration does not declare it (the default). A node on a host that exposes no VMX/SVM has no `/dev/kvm` and no VM driver at all (CA-1). No foreign software mutating a module parameter is assumed (appliance threat model).
9. **Both vendors are evidenced.** AMD: the original E18 capture and the spike ran on AMD EPYC (`infra/metal/README.md:302`, `provision.sh:64` prints "AMD-V"). Intel: on 2026-12-16 the nested-virtualization guest and restart tests passed 10 of 10 on the Intel Metal host (2 × Intel Xeon E5-2697A v4, VT-x, `nested=Y`, kernel 7.0.0-48-generic) via `cargo xtask metal run -- cargo nextest run -p overdrive-cli --features integration-tests,kvm-tests -E 'test(/nested_virtualization/)'`, proving L0→L1→L2 nesting on Intel through `serve` + `deploy` (commit `18db4c29`; `docs/feature/fix-intel-guest-kvm-modules/deliver/rca.md`). The guest kit now picks the module list from the CPU's `svm` / `vmx` flag: `svm` loads `ccp`, `irqbypass`, `kvm`, `kvm-amd`; `vmx` loads `irqbypass`, `kvm`, `kvm-intel`. Intel needs no `ccp`: `KVM_INTEL` depends only on `KVM && IA32_FEAT_CTL` (`arch/x86/kvm/Kconfig:96-98 @ v7.0`). The AMD path could not be re-run after that change because the only Metal host is now Intel; the `svm` module list is unchanged.

## Wave: DISCUSS / [REF] User stories

All stories trace to **J-OPS-006**. Data throughout: Ana deploys `nested-probe.toml`
(a `[job]` + `[vm]` spec carrying the nested opt-in, whose command runs a probe that
exits non-zero unless `KVM_GET_API_VERSION` returns 12 and `KVM_CREATE_VM` succeeds, then boots a
1 vCPU, 128 MiB inner guest with Cloud Hypervisor and exits with the inner guest's exit),
`plain-probe.toml` (the same spec without the opt-in), and `herdr-box.toml` (a
`[service]` + `[vm]` dev box). Marcus works in the `herdr-box` guest.

### US-NV-0 — `overdrive serve` loads the node configuration file (GH #327, folded in 2026-11-29, ruling ND-9)

**Job:** J-OPS-006 (it carries the node's nested declaration; the settings it loads are also ADR-0025/0049/0218's)

**Elevator Pitch:**
- **Before:** Ana writes `[node]`, `[dataplane]` and `[vsock]` settings and `overdrive serve` ignores them: no production path reads the file, so a typo or a bad port is never reported and a setting never applies.
- **After:** `overdrive serve --node-config node.toml` → the node boots with the file's id, region, dataplane and vsock ports; with `[vsock] beacon_port = 80` the boot is refused and the error names the `[vsock]` section and the `beacon_port` key.
- **Decision enabled:** Ana decides to configure a node in one file and trusts that a refused boot names what to fix.

**Problem:** ADR-0025, ADR-0049 and ADR-0218 define an operator node configuration file and parsers
exist, but `serve` boots on defaults (GH #327). The nested declaration (US-NV-3) has no
production surface until `serve` reads the file.

**Domain Examples:**
1. **Applied:** `node.toml` sets `[node] region = "eu-west-1"` and `[vsock]` ports; the booted node reports that region and those bound ports.
2. **Node id:** `[node] id = "edge-1"`; the node's id is `edge-1` everywhere it appears. With no `id`, it is `local`.
3. **Refused:** `[vsock] beacon_port = 80` (reserved range) refuses boot, naming `[vsock]` and `beacon_port`; nothing is bound.
4. **No flag:** `serve` with no `--node-config` boots on today's defaults.

**UAT Scenarios (BDD):**

```gherkin
Scenario: Settings in the node configuration file take effect
  Given Ana's node.toml sets a region, a capacity and the three vsock ports
  When Ana runs "overdrive serve --node-config node.toml"
  Then the node boots with that region, that capacity and those vsock ports

Scenario: The node id in the file is the node's id everywhere
  Given Ana's node.toml sets [node] id = "edge-1"
  When the node boots and a workload is deployed
  Then the node-health row, the observation rows the node writes and the control plane's own node id all read "edge-1"
  And with no [node] id they all read "local"

Scenario: A malformed section refuses boot and names the section
  Given node.toml has an invalid [vsock] beacon_port
  When Ana runs "overdrive serve --node-config node.toml"
  Then boot is refused before anything is bound
  And the error names the "[vsock]" section and the "beacon_port" key

Scenario: A named file that is missing refuses boot
  Given no file exists at the path Ana names
  When Ana runs "overdrive serve --node-config missing.toml"
  Then boot is refused and the error names the path
```

**Acceptance Criteria:**
- [ ] AC-1: `overdrive serve --node-config <PATH>` reads the node configuration file and applies `[node]`, `[dataplane]` (with `[dataplane.vip_allocator]`) and `[vsock]` through their parsers; a value in the file changes the booted node. The file is the only operator source of those values (the `serve` vsock-port argument is removed); without the flag the defaults are today's.
- [ ] AC-2: `[node] id` is the node's one id: the control plane's node id, the observation rows' writer and the node-health row all use it; absent, it is `local` (ruling ND-10).
- [ ] AC-3: A malformed or invalid section, or a named file that cannot be read, refuses boot before any boot effect, and the error names the section (and key) or the path.

**Technical Notes:** the flag and the refusal text are DESIGN's (feature-delta, "Node configuration file"). This story is a precondition of US-NV-1 and US-NV-3, not a nested-virtualization behaviour of its own; it is in the feature because the nested declaration has no other production surface.

### US-NV-1 — An opted-in VM gets a working `/dev/kvm` and boots a microVM; a plain VM does not (walking skeleton)

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** Ana's `herdr-box` reaches Running, but inside it `/dev/kvm` is missing or `KVM_CREATE_VM` fails because the guest CPU has no VMX/SVM; there is no way to ask for it, and nobody has shown the inner VMM boots a microVM through the production launch path.
- **After:** `overdrive serve --node-config node.toml`, then `overdrive deploy nested-probe.toml`, then `overdrive workload describe nested-probe` → sees `Terminated: Completed, exit_code 0` reported by the guest agent; `overdrive deploy plain-probe.toml` then `overdrive workload describe plain-probe` → sees a non-zero guest exit.
- **Decision enabled:** Ana and Marcus decide whether a VM of hers can run its own VMs (VM-driver and `vendors/cloud-hypervisor` work in the dev box) and that the other VMs on the node are unaffected.

**Problem:** Ana runs a dev box that must build and test a VMM. The guest's
CPU has the virtualization extensions masked, so the guest cannot create a VM.
Today there is no way to declare the need. Passing the create-VM probe proves the device works, not that a VMM can run a guest to completion; the existing nested evidence comes from the test guest kit's kernel and shim (grounding 3), not the production launcher with a bring-your-own kernel.

**Domain Examples:**
1. **Opted in:** `nested-probe` on a nested-capable node deploys, its guest sees `svm` (AMD) or `vmx` (Intel) in `/proc/cpuinfo`, the probe opens `/dev/kvm`, reads API version 12, creates a VM, exits 0.
2. **Plain contrast:** `plain-probe` runs on the same node; its guest cpuinfo carries neither `svm` nor `vmx`, and it exits non-zero at the probe without hanging.

**UAT Scenarios (BDD):**

```gherkin
Scenario: An opted-in VM's guest can create a VM
  Given Ana has run "overdrive serve --node-config node.toml" on a node whose CPU exposes SVM and whose file declares nested virtualization
  And Ana has run "overdrive deploy nested-probe.toml"
  When the guest opens /dev/kvm, reads the KVM API version, creates a VM
  Then "overdrive workload describe nested-probe" shows the attempt Terminated

Scenario: A VM that did not opt in keeps the current CPU feature set
  Given Ana has run "overdrive deploy plain-probe.toml" on the same node
  When the guest lists its CPU flags
  Then neither "vmx" nor "svm" is present
  And the probe exits non-zero without hanging
```

**Acceptance Criteria:**
- [ ] AC-4: A VM workload that opts in, deployed through `overdrive serve` + `overdrive deploy <SPEC>`, has a guest whose `/dev/kvm` passes the KVM API and create-VM probe. (D-5, D-7; inner-boot half dropped by user ruling B-1, 2026-11-29: the V-1/V-4 spikes are the evidence that an inner microVM boots)
- [ ] AC-5: A VM workload that did not opt in has a guest with no VMX/SVM flag and no working `/dev/kvm`; its CPU feature set equals today's, and it ends non-zero without hanging. (D-5)
- [ ] AC-6: The node's KVM modules have nested enabled, and ADR-0068's image configuration states it. (D-8)

**Technical Notes:** drives the production composition; no test installs a
CPU flag, module parameter or `/dev/kvm` node that production does not. The spec
field is DESIGN's, so the fixtures name "the opt-in" and no field. The guest kernel for the probe must carry KVM and the fixture (inner kernel, rootfs, CH binary in the guest rootfs) is DISTILL's (ADR-0364). Evidence: AMD and Intel (grounding 9). One guest level of nesting is exercised; a guest-in-guest-in-guest is not promised.

### US-NV-3 — An opted-in deploy on a node that does not offer nesting is refused with a named cause

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** an opted-in workload placed on a node that does not offer nesting would start, reach Running, and fail inside the guest with a bare KVM error, which looks like a broken program.
- **After:** `overdrive deploy nested-probe.toml` on such a node → the command fails with a named cause (the node's configuration does not declare nested virtualization), no workload is created, and `overdrive workload describe nested-probe` reports it unknown; `overdrive deploy plain-probe.toml` on the same node still reaches Running.
- **Decision enabled:** Ana decides to deploy to a node that declares nesting, or to declare it in this node's configuration, instead of debugging inside the guest.

**Problem:** nodes differ in what they offer. A node whose configuration does not declare
nested virtualization must not accept a workload that depends on it, and the operator should
learn that at the deploy command, before anything is created.

**Domain Examples:**
1. **Node that does not offer:** Ana runs `serve` without declaring nested virtualization and deploys `nested-probe`; the deploy is refused and names the missing declaration.
2. **Plain workloads unaffected:** `plain-probe` on the same node reaches Running.
3. **Node that offers:** the same `nested-probe.toml` on a node declaring nested virtualization (the Metal node) is US-NV-1's happy path.

**UAT Scenarios (BDD):**

```gherkin
Scenario: An opted-in deploy on a node that does not offer nesting is refused with the cause
  Given Ana runs "overdrive serve" on a node whose configuration does not declare nested virtualization
  When Ana runs "overdrive deploy nested-probe.toml"
  Then the command fails and the error names that this node does not declare nested virtualization
  And no workload "nested-probe" exists

Scenario: A plain VM on the same node is unaffected
  Given the same node
  When Ana runs "overdrive deploy plain-probe.toml"
  Then "plain-probe" reaches Running and completes as before

Scenario: A restart that withdraws the declaration stops admitted opted-in workloads from launching
  Given "nested-probe" was admitted and is Running on a node whose file declared nested virtualization
  And Ana removes the declaration from the node configuration file and restarts the node
  When the node starts
  Then no guest of "nested-probe" is launched
  And "overdrive workload describe nested-probe" shows a failed allocation whose reason names that the node configuration does not declare nested virtualization
  And "plain-probe" on the same node still reaches Running
```

**Acceptance Criteria:**
- [ ] AC-7: On a node whose configuration does not declare nested virtualization, `overdrive deploy` of an opted-in workload is refused at deploy time and the error names the cause.
- [ ] AC-8: Workloads that did not opt in are unaffected on that node.
- [ ] AC-9: A refused deploy writes no intent and starts no guest.
- [ ] AC-10: After a restart whose configuration does not declare nested virtualization, an already-admitted opted-in workload launches no guest and `workload describe` names the cause (ruling ND-8).

**Technical Notes:** Phase 1 is single-node; multi-node placement against node nesting support is not in this story (see Scope limitations, P-3). No story defends an opted-in plus confidential-computing combination: no production path produces it today (no platform field exists in `VmConfig`).

### US-NV-4 — The `kvm-tests` lane runs inside a nested guest and says it did

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** Marcus, working in the `herdr-box` guest, runs the `kvm-tests` lane and the preflight aborts with `probe=virtualization`, so every VM-driver test waits for the metal box.
- **After:** run `cargo xtask metal run -- cargo nextest run -p overdrive-cli --features integration-tests,kvm-tests` against the guest as its target → sees the lane's tests start and report results, with the run record stating the substrate is virtualized; the same command against a virtualized host with no working `/dev/kvm` still refuses before any test runs.
- **Decision enabled:** Marcus decides to iterate on VM-driver work in the dev box, and he can tell a nested iteration run apart from native delivery evidence.

**Problem:** the lane fails closed unless the host is not virtualized, so a
guest with a perfectly working `/dev/kvm` can never run it. That rule exists so
native evidence is honest; the issue asks it to admit nested guests. The risk is
a nested result being mistaken for the native evidence the EDD catalogue and the
benchmarks depend on.

**Domain Examples:**
1. **Nested guest passes:** `herdr-box` (opted in, `/dev/kvm` passes the create-VM probe) runs the lane; the preflight classifies it virtualized and the tests run.
2. **Virtualized without KVM refuses:** a plain VM without a usable `/dev/kvm` is refused before any test, naming the failed probe.
3. **Native evidence unchanged:** a capture or a benchmark on a virtualized host is still refused, and the metal box's own provisioning still demands a native host.

**UAT Scenarios (BDD):**

```gherkin
Scenario: The lane runs in a nested guest whose /dev/kvm works
  Given "herdr-box" is Running with the nested opt-in and its /dev/kvm passes the create-VM probe
  When Marcus runs the kvm-tests lane against the guest
  Then the lane's tests run and report results
  And the retained run record states that the substrate is virtualized

Scenario: A virtualized host without a working /dev/kvm is still refused before any test
  Given a VM that did not opt in and has no usable /dev/kvm
  When Marcus runs the kvm-tests lane against it
  Then the run is refused before any test starts
  And the refusal names the failed probe

Scenario: Native evidence runs still demand a native host
  Given the guest is nested
  When Marcus runs an expectation capture or a benchmark against it
  Then the run is refused as not native

Scenario: The rules text matches the behaviour
  Given the lane now runs in nested guests
  When Marcus reads testing.md's native-host section
  Then it states which runs are accepted nested and that nested results are not delivery evidence
```

**Acceptance Criteria:**
- [ ] AC-11: A nested guest with a working `/dev/kvm` passes the lane's substrate probe and runs the lane. (D-9)
- [ ] AC-12: A virtualized host without a working `/dev/kvm` is refused before any test, naming the failed probe.
- [ ] AC-13: A nested run's retained record states its substrate so it cannot be read as native.
- [ ] AC-14: Expectation captures and benchmarks still require a native host.
- [ ] AC-15: `testing.md`, `native-preflight.sh` and `provision.sh` text agree with the new behaviour.

**Technical Notes:** the probe is test tooling, attached to this value story. It
checks three signals, not one (grounding 6). A nested result does not count as delivery evidence (ruling O-1).

## Wave: DISCUSS / [REF] Story map, slices, prioritization

**Backbone (Ana and Marcus, left to right):** Configure the node from its file →
Declare the VM with the opt-in → Deploy it → The guest creates a VM →
A node that does not offer nesting says so → The lane runs from the dev box.

| Configure node | Declare | Deploy | Guest creates a VM | Node without the declaration | Lane from dev box |
|---|---|---|---|---|---|
| `serve` loads the file (US-NV-0) | the opt-in (DESIGN) | `overdrive deploy` (exists) | **probe passes: the guest creates a VM (US-NV-1)** | named refusal (US-NV-3) | nested preflight (US-NV-4) |
| node id and bad section (US-NV-0) | | | plain VM unchanged (US-NV-1) | plain VM unaffected; restart withdraws the launch (US-NV-3) | native evidence stays native (US-NV-4) |

| Slice | Stories | Hypothesis | Closes a loop through serve + deploy |
|---|---|---|---|
| 00 serve loads the node configuration | US-NV-0 | The existing section parsers, fed from one file `serve` reads, make an operator's `[node]`, `[dataplane]` and `[vsock]` settings real, and a bad section refuses boot by name. | yes (`serve` is the loop; a set value is observed on the booted node) |
| 01 opted-in guest gets /dev/kvm and boots a microVM | US-NV-1 | A launch-time opt-in plus the image configuration gives an opted-in guest a create-VM-capable `/dev/kvm` on which its own Cloud Hypervisor boots a microVM, and leaves every other guest untouched. | yes |
| 03 node that does not offer nesting says so | US-NV-3 | A node whose file does not declare nesting can refuse honestly, at deploy and at launch, instead of starting a guest with no `/dev/kvm`. | yes |
| 04 the lane runs nested | US-NV-4 | The substrate probe can admit a nested guest with a working `/dev/kvm` without weakening native evidence. | yes (the lane runs in the guest slice 01 produces) |

**Walking skeleton:** slice 01. The feature is brownfield (spec parser, launcher,
deploy and describe exist), so slice 01 is the thin loop. The image-configuration
statement (D-8) lands inside slice 01 as a precursor, not a separate slice. Slice 00 is
the precondition that gives the node's declaration a production surface (it is not a
nested-virtualization behaviour).

### Priority Rationale

0. Slice 00 first (ruling ND-9): the declaration the feature rests on has no production surface until `serve` reads the node file. Value 4, urgency 5 (blocks 01 and 03), effort 2.
1. Slice 01 next: the walking skeleton and the issue's core behaviour, the guest's create-VM probe, the highest remaining uncertainty; nothing else is observable without it. Value 5, urgency 5, effort 4.
2. Slice 03 third: honesty on nodes that do not offer nesting; a correctness hazard for operators but not for the motivating case. Value 4, urgency 3, effort 2.
3. Slice 04 last: it needs a nested guest (01) and carries a rules ruling (O-1). Value 4, urgency 3, effort 2.

All four slices are in the Definition of Done; the ordering is for delivery sequencing.

## Wave: DISCUSS / [REF] Outcome KPIs

Each AC is a pass/fail threshold at acceptance from one recorded run per case. No
percentile, rate or cohort claim is made (that would be a benchmark, per
`testing.md`) and no nested performance claim is made. North star: AC-4. Guardrails:
AC-5 and AC-14.

## Wave: DISCUSS / [REF] Definition of Done

- US-NV-0, US-NV-1, US-NV-3 and US-NV-4 pass their UAT scenarios through `overdrive serve` + `overdrive deploy`, with no test-installed CPU flag, module parameter, device node or hand-built `ServerConfig` standing in for the node file.
- GH #327 is closed by this feature once slice 00 lands (verified with `gh issue view 327 --comments`).
- A non-opted workload's guest CPU feature set is unchanged (AC-5).
- ADR-0068's image configuration states that the node's KVM modules run nested (D-8): ADR-0068 § 8, approved 2026-11-29.
- The `kvm-tests` probe change, `testing.md`, `native-preflight.sh` and `provision.sh` agree (AC-15).
- Operator docs state the opt-in, the node requirement, and every scope limitation with its tracking issue (Scope limitations).
- Each DESIGN question has a recorded ruling before DISTILL.
- One EDD expectation (approved, P-5) is authored in DISTILL, captured on the metal box against the built binary (an opted-in VM's guest creates a VM; a plain VM's guest has no VMX/SVM), and reviewed by a different agent.

## Wave: DISCUSS / [REF] Out of scope

- The persistent volume, the operator tunnel and guest resolver work (other herdr gaps).
- Confidential computing (#346) and a Firecracker migration (#305): neither is built, so no behaviour here defends their combination with nested.
- A kernel-matrix nested harness for CI (#152): different concern (CI tooling).
- Image factory contents (#259): only the guest kernel's KVM needs are asked of DESIGN.
- Any claim about nested performance.

## Wave: DISCUSS / [REF] Walking-skeleton strategy

Depends (brownfield). Slice 01 is the thin loop: `overdrive serve --node-config`, then
`overdrive deploy` of one opted-in VM and one plain VM, then the guest probe's exit
read through `workload describe`. Slices 03 and 04 each close their own loop through
the same entry points.

## Wave: DISCUSS / [REF] Driving ports

- `overdrive serve` (composition root, reading the node configuration file named by `--node-config`; slice 00) and `overdrive deploy <SPEC>`; `overdrive workload describe <id>` as the read surface.
- The guest's own `/dev/kvm` and CPU flags, driven by the workload's command.
- `cargo xtask metal run -- …` for US-NV-4 (the lane's driving surface).
- Not driving ports: the launcher's command line, the scheduler function, the preflight script's internals.

## Wave: DISCUSS / [REF] Pre-requisites

- Shipped: the Cloud Hypervisor VM driver and `[vm]` spec (GH #42 baseline), `overdrive deploy` and `workload describe`, the guest agent's exit reporting over vsock, the metal run grammar.
- A guest kernel with KVM for the probe fixture (ADR-0364; DISTILL fixture).
- A node whose CPU exposes SVM or VMX to the node (true on the metal box, AMD EPYC for the original capture and Intel Xeon with VT-x today); a node file without the declaration for US-NV-3.
- The Cloud Hypervisor fork already accepts `--cpus nested=on` (upstream; the fork-only commits do not touch it).

## Wave: DISCUSS / [REF] Questions for DESIGN

All priorities (P1 and P2) are in scope for DESIGN. Answers: the pointer list at the end of the DESIGN section.

**P1**
1. **Spec surface** for the opt-in.
2. **Capability and placement:** node capability versus a local check; where checked; how the node learns its own state.
3. **Guest kernel and image:** kernel options, who creates `/dev/kvm`, who reports a BYO kernel without KVM.
4. **Security impact against #258.**
5. **Image configuration (D-8).**

**P2**
6. **Launcher.** 7. **Probe contract.** 8. **Rules text.** 9. **Interactions** (#346, #305). 10. **Intel.** 11. **Formal protocol model** (DISCUSS recorded `Not applicable`; DESIGN confirms).

## Wave: DISCUSS / [REF] User rulings (2026-11-29)

- **O-1 — nested runs are not delivery evidence.** A nested-guest `kvm-tests` run is iteration signal. EDD captures and benchmarks stay on a native host (ADR-0325, guest-benchmark-substrate D9). AC-13 and AC-14 rest on this.
- **P-5 — one EDD expectation: approved.** See Definition of Done.
- **P-1 — Vendor evidence (closed).** The feature is vendor-neutral. AMD is evidenced by the E18 capture and spike (AMD EPYC); Intel by the 2026-12-16 Metal run, 10 of 10 nested-virtualization tests (commit `18db4c29`, `docs/feature/fix-intel-guest-kvm-modules/deliver/rca.md`). The AMD path was not re-run after the module-selection change because the only Metal host is Intel; the `svm` module list is unchanged. No tracking issue (user ruling: this change addresses the limitation).
- **P-2 — x86_64 only.** Recorded on #302 (aarch64 microVM launch) by comment.
- **P-3 — no multi-node placement by nesting capability.** Filed as #389 (Scope limitations).
- **P-4 — confidential computing vs nested.** Recorded on #346 by comment; no story here.
- **P-6 — dropped.** An in-guest execution mode for repo tooling is not part of this feature.
- **P-7 — one nesting level.** A property of the mechanism, not a scope limitation. No issue.

## Wave: DISCUSS / [REF] DoR validation

| # | Item | Status | Evidence |
|---|---|---|---|
| 1 | Problem statement in domain language | PASS | Each story opens from Ana's or Marcus's observed symptom (no `/dev/kvm`, abort at `probe=virtualization`) |
| 2 | Persona with specific characteristics | PASS | Ana Moreno (dev-box operator), Marcus (works in the box, runs the lane) |
| 3 | Real data in examples | PASS | `nested-probe`, `plain-probe`, `herdr-box`, `node.toml` on the EPYC node |
| 4 | UAT in Given/When/Then | PASS | 4, 2, 3, 4 scenarios; duplicates removed in DESIGN review |
| 5 | AC derived from UAT | PASS | AC-1..15 map to scenarios |
| 6 | Right-sized | PASS | Each story one behaviour; estimated 1-3 days each |
| 7 | Technical notes | PASS | Per-story notes; grounding findings; Questions for DESIGN |
| 8 | Dependencies resolved or tracked | PASS | O-1 and the proposals are ruled (User rulings) |
| 9 | Pass/fail targets | PASS | One recorded run per AC; no performance claim |
| J | `job_id` traceability | PASS | J-OPS-006 minted in `jobs.yaml` |
| E | Elevator Pitch on every story | PASS | All four carry Before/After/Decision enabled with real entry points |

## Wave: DISCUSS / [REF] Scope Assessment result

**PASS (borderline)** — 4 stories, 4 slices, estimated 7 to 9 days, 5 to 6 contexts across the feature
(core spec, host launcher, node configuration and its file loading, admission, image configuration,
test tooling) but at most 3 per slice, 1 production composition. Slice 00 is valuable on its own and
could ship as #327 alone; it stays in because slices 01 and 03 have no production surface for the declaration
without it (user ruling ND-9). No split proposed.

## Wave: DISCUSS / [REF] Wave decisions summary

- Job: minted J-OPS-006. Journey: extended `run-a-vm-workload.yaml` with step 8. Persona: extended Ana and Marcus.
- Findings that refine the issue: the launch path does not pass VMX/SVM (verified); the probe checks three signals; the probe is shell on the Metal path only; placement is capacity-only; the evidence was AMD only at DISCUSS (Intel added 2026-12-16; grounding 9).
- Constraints: no mutation testing (D-10); no spec field, capability model or security posture pinned in DISCUSS (D-11).
- Risks: no DIVERGE artifacts; nested evidence so far is from the test guest kit, not the production launcher.

---

# DESIGN

> Status: **user rulings recorded 2026-11-29; the revised design awaits independent DESIGN review.** No decision is open for the user.
> Contract-shaping validation items V-1 to V-4 ran on the metal box on 2026-11-29 and all held. Author: Morgan
> (nw-solution-architect), propose mode, application scope, all priorities (P1 + P2). Each ADR records one decision; the exact contracts are here.

### User rulings, 2026-11-29

| ID | Ruling |
|---|---|
| ND-1 | Approved: `[vm] nested_virtualization` bool, default false (ADR-0364). |
| ND-2 | **Rejected** a new `Vmm` port method probing `KVM_GET_SUPPORTED_CPUID`: "why would this need a new port? the node configuration itself should determine if it supports nested virtualization or not." The node configuration is the SSOT (ADR-0365). |
| ND-3 | **Rejected** the `VmDriver::start` refusal as the only mechanism. Reject at admission when the node configuration does not declare nested support (ADR-0366). |
| ND-4 | Approved. The image requirement lives in ADR-0068 § 8. |
| ND-5 | Approved (ADR-0368, metal runner). |
| ND-6 | Approved: the guest kernel and its `/dev/kvm` are the workload's (folded into ADR-0364). |
| ND-8 | Ruled: the node config is read at boot, so withdrawing the declaration takes a restart; on startup the node does not launch admitted opted-in workloads when its config does not offer nesting (ADR-0371). |
| ND-9 | Ruled: no serve flag for the declaration; it lives in the node configuration file (`[node] nested_virtualization`). GH #327 is **folded in as slice 0**: `overdrive serve` loads the node TOML and applies `[node]`, `[dataplane]` and `[vsock]` through the parsers, refusing boot on a malformed section (ADR-0370). |
| ND-10 | Ruled 2026-11-29: **`[node] id` drives `run_server`'s node id.** One source; the default stays `"local"`; it replaces the hard-coded `NodeId::new("local")` at `crates/overdrive-control-plane/src/lib.rs:4151`, so `AppState.node_id`, the SVID and shim writers, the observation rows and the node-health row all use the resolved id (ADR-0370; ADR-0025 amended). |
| P-3, S-3 | Approved and created: P-3 is #389, S-3 is #390. |

## Wave: DESIGN / [REF] Reading checklist

- ✓ DISCUSS (whole); ADR-0068 (§ 8), ADR-0082 (D2.2), ADR-0325, ADR-0025 (§ 1, § 5), ADR-0218
- ✓ `crates/overdrive-host/src/vmm.rs` (`build_confined_command`, `probe_kvm_reachable`), `crates/overdrive-core/src/traits/vmm.rs`, `vm/config.rs` (`VmConfig`), `aggregate/mod.rs` (`VmV2`, `VmInput`, `to_payload`), `transition_reason.rs`, `crates/overdrive-control-plane/src/lib.rs` (`compose_vm_driver` 3631, node id 4151, `ServerConfig` 834-944), `handlers.rs` (`submit_workload`), `error.rs`, `crates/overdrive-worker/src/node_health.rs` (`NodeConfig`, id resolution), `vm_driver.rs` (`start` 1466-1484, `VmConfig` 1617), `guest_transport/mod.rs` (`NodeVsockPortConfig::new`, `NodeVsockPortConfigError`), `crates/overdrive-cli/src/commands/serve.rs`, `infra/metal/native-preflight.sh`, `guest_kit.rs` (shim 439-466)
- ✓ `vendors/linux` @ v7.0 and `vendors/cloud-hypervisor` (fork): the citations are in ADR-0365 and the Security section.
- ⊘ GH #267 and #258 bodies: no shell; summaries from the orchestrator (the orchestrator confirms both with `gh issue view <N> --comments`).

## Wave: DESIGN / [REF] Changed Assumptions

DISCUSS text changed in place; the superseded wording, one line each:

1. **CA-1.** DISCUSS grounding 8 and US-NV-3's examples said an opted-in deploy reaches "a node that is itself a VM ... may not receive VMX/SVM, so an opted-in guest there would boot without `/dev/kvm`" and that a Lima VM or the herdr box is such a node that still runs plain VMs. A host with no VMX/SVM has no `/dev/kvm`: `compose_vm_driver`'s `vmm.probe()` (`lib.rs:3658-3668`, `vmm.rs:988-998`) fails and no VM runs there. The reachable "does not offer" state is a node file that does not declare nesting (the default); the refusing DISTILL fixture is that file, not a guest with `nested=0` and not Lima.
2. **CA-2.** US-NV-3 said "an opted-in workload does not reach Running, and `workload describe` names the cause" (former AC-8), "No guest is started that was asked to nest and cannot" (former AC-10) and "0 allocations reach Running; cause named in `describe`" (former K-NV-4). Now the deploy is refused with a named cause, no intent is written, and `describe` reports the workload unknown; `describe` names the cause only for a workload admitted earlier and refused at launch after a restart (ND-8).

## Wave: DESIGN / [REF] DDD list and components

No new aggregate, entity, crate, port, reconciler or observation row. Style: the existing modular monolith with ports-and-adapters (ADR-0003, ADR-0082); `cargo xtask dst-lint` keeps `overdrive-core` pure. No new lint is proposed.

| Context | Change |
|---|---|
| Workload intent (`overdrive-core::aggregate`) | `Vm` gains one persisted input, `nested_virtualization: bool`. |
| VM launch (`overdrive-core::vm`, `overdrive-host`) | `VmConfig` and `VmPayload` carry the bool; the launcher renders it. |
| Node configuration (`overdrive-worker::NodeConfig`) | Two fields read from `[node]`: `nested_virtualization: bool` and the existing `id_override` (now the node's id). |
| Node configuration file (`overdrive-control-plane`, `overdrive-cli` serve) | A loader applying `[node]`, `[dataplane]`, `[vsock]` through the parsers. |
| Deploy admission (`submit_workload`) | One refusal. |
| VM start (`VmDriver::start`) | One launch refusal with a named cause. |
| Metal runner (shell) | A substrate classification. |

Ubiquitous language: **nested virtualization opt-in** (spec word `nested_virtualization`), **node nested declaration** (`[node] nested_virtualization`). "Capability" is not a placement term here (P-3, #389).

```mermaid
C4Context
  title System Context — nested virtualization for VM workloads
  Person(ana, "Ana, operator", "Deploys VM workloads")
  System(node, "Overdrive node", "overdrive serve, runs VM workloads in Cloud Hypervisor guests")
  System_Ext(ch, "Cloud Hypervisor fork", "The only VMM; hides or passes VMX/SVM to the guest CPU")
  System_Ext(kvm, "Linux 7.0 KVM", "Host kernel; the image runs it with nested on")
  Rel(ana, node, "deploys a VM spec carrying the nested opt-in to")
  Rel(node, ana, "refuses an opted-in deploy when the node does not declare nesting, to")
  Rel(node, ch, "launches with nested=on for opted-in guests through")
  Rel(ch, kvm, "runs guest vCPUs on")
```

```mermaid
C4Container
  title Container view — the opt-in from deploy to launch
  Person(ana, "Ana")
  Container(cli, "overdrive-cli", "Rust", "serve (loads the node configuration file), deploy <SPEC>, workload describe")
  ContainerDb(nodefile, "Node configuration file", "TOML", "[node], [dataplane], [vsock]; operator-owned, read at boot")
  Container(cp, "overdrive-control-plane", "Rust", "Node file loader; admission refuses an opted-in spec when the node does not declare nesting")
  Container(worker, "overdrive-worker", "Rust", "NodeConfig carries the declaration; VmDriver refuses an opted-in launch the node does not declare")
  Container(host, "overdrive-host CloudHypervisorVmm", "Rust", "Renders --cpus ...,nested=on for opted-in guests")
  Container(guest, "VM guest", "BYO kernel + rootfs", "Runs its own VMM when nested")
  Rel(ana, cli, "runs serve, deploy and describe through")
  Rel(cli, nodefile, "reads the node's declaration and settings from, at serve")
  Rel(cli, cp, "loads the file with and submits the spec to")
  Rel(cp, worker, "passes the declaration to")
  Rel(worker, host, "creates the VMM through")
  Rel(host, guest, "boots with a CPU that may carry VMX/SVM")
```

**Driving ports** (unchanged set): `overdrive serve`, `overdrive deploy <SPEC>`, `overdrive workload describe <id>`, `cargo xtask metal run -- …`. **Driven ports:** `Vmm` (no new method; `create` takes the opt-in through `VmConfig`). External integrations: none. The Cloud Hypervisor fork is vendored (ADR-0161); `--cpus nested=on` is upstream and unchanged by the fork. No new dependency; licences unchanged.

## Wave: DESIGN / [REF] Decisions

| ID | Decision | Home | Status |
|---|---|---|---|
| ND-1, ND-6 | `[vm] nested_virtualization`, default off, persisted intent, rendered only as `--cpus boot=N,nested=on`; the guest kernel's KVM is the workload's. | ADR-0364 | Accepted (user, 2026-11-29) |
| ND-2 | The node configuration declares whether the node offers nested virtualization; no port, no probe. | ADR-0365 | Accepted (user, 2026-11-29) |
| ND-3 | An opted-in deploy is refused at admission (409) when the node does not declare nesting. | ADR-0366 | Accepted (user, 2026-11-29) |
| ND-4 | The image runs KVM with `nested` on and ships the node file with the declaration. | ADR-0068 § 8 | Accepted (user, 2026-11-29) |
| ND-5 | The metal runner admits a virtualized host for ordinary runs, records the substrate, keeps exclusive runs native. | ADR-0368 | Accepted (user, 2026-11-29) |
| ND-7 | AC-11 narrows if an L3 workload VM cannot run in the dev box. | none | Resolved: V-4 held |
| ND-8 | A withdrawn declaration refuses the launch of admitted opted-in workloads at the next node start. | ADR-0371 | Accepted (user, 2026-11-29) |
| ND-9, ND-10 | `serve` loads the node file named by `--node-config` (no default path); `[node] id` is the node's id. Closes GH #327. | ADR-0370 | Accepted (user, 2026-11-29) |

Benchmarking competing mechanisms: **not needed**; no choice here turns on a cost property. Rejected alternatives are in each ADR.

## Wave: DESIGN / [REF] Reuse Analysis

Shape: **pure** (return-only), **bounded** (declared mutation set over a closed universe). Where a preservation property is claimed it is made structural: the check is a pure predicate that runs before the first effect of its function, so nothing exists to assert-around.

| Existing component | Action | Shape, universe, assertion |
|---|---|---|
| `Vmm` + `CloudHypervisorVmm` (`traits/vmm.rs`, `host/vmm.rs`) | **EXTEND** the `--cpus` rendering only; no new method or probe error | pure over `VmConfig`; assert on the rendered argument vector |
| `probe_kvm_reachable`, `compose_vm_driver` | **REUSE** the probe; **EXTEND** `compose_vm_driver` with one parameter | value pass-through |
| `VmConfig` (`vm/config.rs:889`), `VmPayload` (`traits/driver.rs`) | **EXTEND**: one bool each | transient values |
| Spec types `workload_spec::VmInput`, `aggregate::VmInput`, `VmV2`, `to_payload` | **EXTEND** with a persisted version bump (ADR-0048) | persisted input; round-trip proptest and golden fixtures per `testing.md` |
| `NodeConfig` (`node_health.rs:102`), `ServerConfig.node` (`lib.rs:877`) | **EXTEND**: one field; **ADD** `parse_node_section` | pure over `&str`; assert by parsing text |
| node id: `resolve_node_id`, `write_node_health_row`, `start_local_node`, `lib.rs:4151` | **EXTEND**: one resolver, made `pub`; hostname fallback, its test `write_without_id_override_falls_back_to_hostname` (`node_health.rs:242`) and the `"local"` literal deleted (ND-10) | resolver pure; `write_node_health_row` is **bounded**: one `NodeHealthRow` keyed by the resolved id in the observation store |
| `parse_dataplane_section`, `parse_vip_allocator_section` | **REUSE AS-IS**: the loader is their first production caller | pure over `&str` |
| `NodeVsockPortConfig::new` and `ServerConfig.vsock_ports` | **REUSE** the constructor and field; **ADD** `parse_vsock_section` | pure over `&str`; validation is the existing constructor's |
| Node file loader (new, one function; no existing alternative) | **ADD** `load_node_config` in `overdrive-control-plane` | **pure but for one file read**; it returns a `ServerConfig` before any boot effect, so "refusal precedes every boot effect" is structural: no effect can precede a returned value, except the existing `health.startup.refused` log event the vip parser emits on refusal |
| `ServeArgs` / `Serve` variant (`cli.rs:81`, `commands/serve.rs`) | **EXTEND**: `node_config: Option<PathBuf>`; **REMOVE** `ServeArgs.vsock_ports` | shell around the loader |
| `VmDriver::new`, `VmDriver::start`, `VmStartFailure`, `TransitionReason` and its total matches | **EXTEND**: one constructor bool, one `start` check, one variant in each of the two enums and the existing total matches | the check is a **pure predicate before the claim** (`vm_driver.rs:1484`), the first effect of `start`; assert on the failed row's `reason` through the production start path |
| `AppState` (`lib.rs`) | **EXTEND**: one required `bool` | value, no default |
| `handlers::submit_workload`, `ControlPlaneError`, `to_response` | **EXTEND**: one check, one variant, one arm | the check is a **pure predicate before the first write**; a refused deploy writes nothing because no write precedes it |
| `CliError`, `CliError::HttpStatus` | **EXTEND**: one variant for the node file; **REUSE AS-IS** `HttpStatus` for the 409 | n/a |
| `scheduler::schedule`, `overdrive-init`, `classify_vmm_error`, `SimVmm`, the action shim's failed-start recording | **REUSE AS-IS** | n/a |
| `write_nested_virt_shim` (`guest_kit.rs:439-466`) and its use (`:750-757`) | **REPLACE**: the kit sets the bool on the `VmConfig` it already passes to `CloudHypervisorVmm::create`; the shim, its staging and its tests are deleted in the same change | n/a |
| `native-preflight.sh`, `provision.sh`, `testing.md` § native host | **EXTEND** the preflight and the rules text; `provision.sh` keeps demanding native | stable `probe=` names; one new `substrate=` line |

## Wave: DESIGN / [REF] Interface contract

Pinned here; ADRs link to it and carry no signatures. Internal structure not listed is the crafter's.

### Spec field and carriers (ADR-0364)

```toml
[vm]
command = "…"
nested_virtualization = true   # optional boolean; absent is the same as false
```

- Wire (both `workload_spec::VmInput` and `aggregate::VmInput`): `nested_virtualization: bool`, `#[serde(default)]`, omitted when `false`; `deny_unknown_fields` stays; a non-boolean is a parse error. `describe` renders it through the shared `VmInput`; there is no separate obligation.
- Persisted: `VmV2` becomes `VmV3` (adds the bool). The enclosing versioned types fork per ADR-0048's procedure: `WorkloadDriverV2`→`V3`, `JobV2`→`V3`, `ServiceV2`→`V3`, `ScheduleV2`→`V3`, `WorkloadIntentV2`→`V3` and a new `WorkloadIntentEnvelope` variant; the golden fixtures for `V1`/`V2` in `crates/overdrive-core/tests/schema_evolution/workload_intent.rs` stay frozen. Upgrade is the greenfield single-cut. `spec_digest` changes for every workload across the bump; moot under the single-cut. Compile fallout: every `VmInput { .. }`/`VmV2` struct literal (`rg 'VmInput|VmV2' crates`: about 112 files at HEAD, mostly control-plane acceptance and integration tests, sim, gateway, `overdrive-cli` `deploy.rs`) gains `nested_virtualization: false`.
- `VmV3::to_payload` sets `VmPayload.nested_virtualization: bool` (the field on `DriverPayload::Vm`, read at `vm_driver.rs:1466`); `VmConfig.nested_virtualization: bool` is the transient copy built at `vm_driver.rs:1617`, **after** the claim (`:1484`), the run dir (`:1516`), the kernel preflight, the cgroup scope and the rootfs stat; the launch check does not read it.
- `WorkloadIntent::requests_nested_virtualization(&self) -> bool`: pure; true iff the workload's `[vm]` sets the bool.

### Node configuration (ADR-0365)

- `overdrive_worker::NodeConfig` gains `nested_virtualization: bool`, default `false`; it rides `ServerConfig.node`. `[node] nested_virtualization = true|false`; absent is `false`. There is no `serve` flag for it.
- `run_server` copies it into `AppState.nested_virtualization: bool` (required, no default; every `AppState` constructor passes it). `compose_vm_driver` gains a trailing `nested_virtualization: bool` parameter (after `beacon_port`), and `VmDriver::new` a trailing required `nested_virtualization: bool` (no default); fallout is every `VmDriver::new` call site (approximately 30, in `overdrive-control-plane`, `overdrive-worker` and `overdrive-sim` src and tests) and the three `compose_vm_driver` test callers. Nothing else reads it; the launcher renders from the workload's bool only.
- Relation to the kernel and the stated off-appliance exposure: ADR-0365 and ADR-0068 § 8.

### Node configuration file (ADR-0370, ND-9, ND-10, slice 00)

- **Flag.** `overdrive serve --node-config <PATH>`; `ServeArgs.node_config: Option<PathBuf>`. No default path: without the flag `serve` reads no file and boots on defaults; the appliance image's unit passes the flag (ADR-0068 § 8). The file is operator-owned and never written by `serve`; it is not the trust triple `<config_dir>/.overdrive/config`.
- **Sections.** `[node]` (`id`, `region`, `cpu_milli`, `memory_bytes`, `nested_virtualization`; all optional, absent takes `NodeConfig::default()`), `[dataplane]` with `[dataplane.vip_allocator]` (ADR-0049), `[vsock]` (ADR-0218: `beacon_port`, `flow_stream_port`, `flow_control_port`; `0` kernel-assigned, absent takes 1234 / 1240 / 1243). An absent section leaves the `ServerConfig::new()` value (`parse_dataplane_section` refuses an absent `[dataplane]`, so the loader calls it only when the table is present). Unknown keys inside `[node]` and `[vsock]` are refused (`deny_unknown_fields`, as the existing dataplane parsers do); other top-level tables are ignored like today. The file is read once; a change takes effect at the next start.
- **Parsers (pure over `&str`).**
  - `overdrive_worker::parse_node_section(&str) -> Result<NodeConfig, NodeSectionError>`. `NodeSectionError` is a worker `thiserror` enum (the worker cannot return `ControlPlaneError`: `overdrive-control-plane` depends on `overdrive-worker`, not the reverse) with `Malformed { cause: String }` (TOML error, unknown key, wrong type) and `InvalidValue { key: &'static str, cause: String }` (`key` is `"id"` or `"region"`, validated through `NodeId::new` and `Region::new` at parse time so a bad value refuses at the loader, not at the late observation write).
  - `overdrive_control_plane::parse_vsock_section(&str) -> Result<NodeVsockPortConfig, ControlPlaneError>`, in the same module family as `parse_dataplane_section`, always `ControlPlaneError::Validation { field, message }` with `message` the `NodeVsockPortConfigError` `Display`. Mapping: `Reserved` and `PortAny` → `field = "vsock.<listener key>"`; `Collision` → `field = "vsock.<second listener's key>"` (the message names both listeners); `Mixed` → `field = "vsock"` (no single key). Listener keys: Beacon `beacon_port`, FlowStream `flow_stream_port`, FlowControl `flow_control_port`.
- **Loader (library, in-process testable).** `overdrive_control_plane::load_node_config(path: Option<&Path>, base: ServerConfig) -> Result<ServerConfig, NodeConfigError>`, an `async fn` that reads the named file with `tokio::fs`, applies the four sections over `base` and returns it; `None` returns `base` unchanged. `NodeConfigError { path: PathBuf, section: Option<String>, key: Option<String>, cause: String }` is a control-plane `thiserror` struct; a read failure has `section = None`. The vip-allocator parser's existing `health.startup.refused` event still fires for its own refusals. `serve` calls the loader first, at the position of the gateway-argument check, before the cgroup probe and any store or bind; tests call it directly, so the boot refusal and the no-flag behaviour are tested in-process (tests never spawn the binary).
- **CLI error.** `CliError::NodeConfiguration { path: PathBuf, section: Option<String>, key: Option<String>, cause: String }`, built from `NodeConfigError`, never flattened to `Transport`. Text: `node configuration <path>: invalid [<section>] section, key <key>: <cause>` (the `key <key>` clause is omitted when `key` is `None`) or `node configuration <path>: cannot be read: <io cause>`. A TOML type error carries the key in `cause`.
- **Node id (ND-10).** `overdrive_worker::resolve_node_id(&NodeConfig) -> Result<NodeId, NodeSectionError>` becomes the one resolver: `Some(raw)` → `NodeId::new(raw)`, `None` → `NodeId::new("local")`; the hostname fallback is deleted. `run_server` resolves once from `config.node` where it consumes `ServerConfig`, replacing the literal at `lib.rs:4151`, and uses the result for `AppState.node_id`, the SVID and shim writers, the observation rows' writer and the node-health row; `write_node_health_row` and `start_local_node` take the resolved `NodeId` instead of resolving it. A `ServerConfig` built in a test with an invalid override fails boot with `ControlPlaneError::Validation { field: Some("node.id") }`.
- **One source per value.** `ServeArgs.vsock_ports` is removed (`ServerConfig.vsock_ports` stays the in-process value harnesses build, ADR-0218). A `serve` test needing kernel-assigned ports passes a node file with `[vsock]` ports `0`. Fallout: `crates/overdrive-cli/src/commands/serve.rs`, `src/main.rs`, `src/http_client.rs` (names `ServeArgs`), `tests/integration/serve_fixture.rs`, `tests/acceptance/service_kind_vm_workloads.rs`, `tests/acceptance/public_ingress_gateway.rs`, `crates/overdrive-bench-families/src/families/vm_lifecycle.rs`, and `crates/overdrive-control-plane/tests/acceptance/required_serve_ports_source_scan.rs`. The five `spike-scratch` probes that name `ServeArgs` are preserved evidence outside the workspace and are not touched.
- **Bound ports on the CLI handle (ruling L-6, 2026-11-29).** `ServeHandle::vsock_ports(&self) -> BoundVsockPorts` is a straight delegation to `ServerHandle::vsock_ports()` (ADR-0218); it is the accessor the `[vsock]` through-`serve` assertion reads.
- **`[dataplane]` observable (AC-1).** The loader's returned `ServerConfig.dataplane` equals the section's parsed value (asserted in-process); the effect of that field on the booted node is covered by the existing tests that boot with `ServerConfig.dataplane` set (`crates/overdrive-control-plane/tests/common/dataplane_lo.rs`, `tests/integration/backend_discovery_bridge/boot_composition.rs`), so no new `[dataplane]` boot test is added.

### Admission refusal (ND-3, gate G-1, ADR-0366)

- **Site.** `handlers::submit_workload`, immediately after step 1 (the node-free per-kind `from_submit` validation) and **before** step 2 (archive), the Service frontend assign (4a), the VIP allocate (4b) and the intent `put_if_absent`. The check is `workload.requests_nested_virtualization() && !state.nested_virtualization`; it runs before the `Accept` branch, so one-shot and streaming submits refuse alike. Refusal writes nothing because no write precedes the check.
- **Typed variant.** `ControlPlaneError::NestedNotOffered`, a unit variant whose `#[error]` text is: `nested_virtualization = true requested in [vm], but this node's configuration does not declare it ([node] nested_virtualization); appliance nodes ship it declared, on a development host set it in the --node-config file and restart serve`.
- **HTTP.** `409 Conflict`, `ErrorBody { error: "nested_virtualization_not_offered", message: <the text above>, field: Some("vm.nested_virtualization") }`; 409 follows `GatewayDisabled` (a valid request refused on node state). The utoipa `responses` for `submit_workload` keep 409 and widen its description; the OpenAPI document regenerates (`cargo openapi-gen`, checked by `openapi-check`).
- **CLI.** No code change: `ApiClient` returns `CliError::HttpStatus { status: 409, body }`. Nothing is created, so `describe` returns the existing not-found. Client-side validation (`Job::from_submit`, ADR-0011) cannot refuse: the client holds no node configuration.

### Launch refusal (ND-8, gate G-2, ADR-0371)

- `VmDriver::start` checks `payload.nested_virtualization && !self.nested_virtualization` **after the transport check (`vm_driver.rs:1469-1471`) and before the supersession check (`:1476`) and the claim (`:1484`)**. On failure it returns the existing `start_rejected` failure with `DriverStartClass::Vm(VmStartFailure::NestedNotOffered)` (a unit variant added to the `#[non_exhaustive]` `VmStartFailure`).
- `TransitionReason::VmNestedNotOffered` (unit variant appended after `LaunchLostWithControlPlane`, so existing rkyv discriminants stay stable) is selected by one new arm of the total `From<&DriverStartFailure>`; `is_failure` is `true`; `human_readable`: `VM requested nested virtualization, but this node's configuration does not declare it ([node] nested_virtualization); declare it and restart the node, or redeploy without nested_virtualization`.
- The action shim records the `Failed` row and the restart budget charges it like any start failure (ADR-0083); retrying until the budget is spent is intended, since every retry repeats the same named cause and the operator fix is a node-configuration change plus restart; nothing is claimed, created or spawned because the check precedes the first effect.

### Launcher (Q6)

`build_confined_command` renders `--cpus boot={vcpus}` when `nested_virtualization` is false (byte-identical to today, AC-5) and `--cpus boot={vcpus},nested=on` when true. No other argument, seccomp or Landlock input changes. CH reads `nested=on` at `vmm/src/config.rs:913-933` @ fork; `kvm_hyperv` stays false, so the legacy-PM1a branch (`acpi.rs:1143`) is not reached. Vendor handling is inside CH (`mod.rs:1232-1245`).

### Probe contract for the lane (Q7, ADR-0368)

`infra/metal/native-preflight.sh` receives the run's execution class from the runner (`OVERDRIVE_METAL_EXECUTION_CLASS`).

| Class | Required | Result |
|---|---|---|
| `exclusive` (captures, benchmarks, maintenance) | all of today's checks, unchanged | `substrate=native` |
| ordinary | `arch`, `cpu` (a `vmx` or `svm` flag), `kvm_device`, `kvm_api` (API version 12 **and** `KVM_CREATE_VM` succeeds, as lines 34-52 already do), `cgroup_v2`, `vmm`, `guest_kernel`, `guest_rootfs`, `owner`, `source`. The three virtualization signals are classified, not failed | `substrate=native` if all three are clean; `substrate=virtualized` otherwise |

- A "working `/dev/kvm`" is exactly the existing `kvm_api` probe; a host without one is refused before any test with `probe=cpu`, `probe=kvm_device` or `probe=kvm_api` (AC-12). A missing `systemd-detect-virt` stays `probe=virtualization`.
- The preflight prints `OVERDRIVE_METAL_SUBSTRATE substrate=<native|virtualized>` into the run's combined log, which `collect` retains (AC-13); no run-record schema changes.
- `provision.sh` keeps demanding a native host. `testing.md` § native host (applied in DELIVER): ordinary runs are accepted on a virtualized host whose `/dev/kvm` passes the API and create-VM probe and are recorded `substrate=virtualized`; such results are iteration signal, never delivery evidence; captures, benchmarks and maintenance run `--exclusive` and require `substrate=native`.

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| Allocation `Running` (ADR-0082 §D4) | `VmDriver` / guest agent | the guest booted and its command was delivered | boot beacon, dispatch | nested support (unchanged) |
| Allocation `Failed` row with a start-time reason | `VmDriver::start` result, written by the action shim | the launch did not happen, for the named cause | `VmStartFailure` classes (ADR-0083 §D5); **new (G-2): the node's declaration, for an opted-in launch** | `Running`, plain launches, the node's VM capability |
| Node VM capability (`compose_vm_driver`) | composition root | the node can run VMs | the `Vmm::probe()` checks | nested support |
| Probe `startup`/`readiness`/`liveness` | probe runner | service health | probe results | nested support |
| Deploy admission (`submit_workload`) | control plane admission | the spec is valid and the node can accept it, before any durable write | per-kind `from_submit` validation; **new (G-1): the node's declaration** | allocation lifecycle, probes, the node's VM capability |

### Gate G-1 — nested admission gate (ADR-0366)

- **Existing evidence:** `submit_workload` (`handlers.rs:294`): step 1 validation, then archive, frontend assign (4a), VIP allocate (4b), `put_if_absent`; precedent `GatewayDisabled` (`error.rs:427`, `handlers.rs:1524`, 409). Path: `overdrive deploy <SPEC>` → `POST /v1/workloads` → `submit_workload`; the declaration comes `serve --node-config` → `NodeConfig` → `AppState`.
- **Owner:** control-plane admission. **Promise:** no intent exists for a workload that asked for nested virtualization on a node whose configuration does not declare it (AC-7, AC-9). It does not promise the guest kernel has KVM (ADR-0364) or that the kernel agrees with the declaration off the appliance (ADR-0365).
- **Affected state:** the deploy request and, through it, the intent commit. **Failure projection:** declaration absent → `ControlPlaneError::NestedNotOffered`, 409; timeout, malformed, duplicate, cancelled and disconnected are not applicable (a boot-time bool read in one synchronous step before any write; a repeat refuses identically).
- **Explicitly unaffected:** plain workloads, allocation lifecycle, probes, the restart budget, node boot and VM capability, and already-admitted workloads (G-2).
- **Ordering:** after validation, before archive, 4a, 4b and `put_if_absent`; before the `Accept` branch; consumes no timeout budget.
- **Counterexamples:** (a) refusing node boot would stop plain VMs on a node that legitimately does not offer nesting; (b) `VmDriver::start` as the only gate (the rejected first proposal) leaves a committed intent and a charged, retrying `Failed` allocation, and can run after a VIP and frontend address were durably assigned; (c) after 4b would strand a durable VIP.
- **Evidence lane:** pure/unit (`requests_nested_virtualization` over VM off and on); handler-level in-process through the production router with `AppState` false and true: opted-in refused 409 with the typed body and an unchanged store, allocator and frontend allocator; plain admitted; opted-in admitted when true, for Job and Service. The EDD expectation (P-5) covers the positive case on native metal. No Tier-3 fixture is needed for the refusal.

### Gate G-2 — nested launch gate (ADR-0371)

- **Existing evidence:** the start path `action shim → VmDriver::start → DriverStartFailure → TransitionReason::from → AllocStatusRow` (ADR-0083 §D5, ADR-0032 §4). Path: `overdrive serve --node-config` restarted with a changed file → admitted workload re-started by `WorkloadLifecycle` → `start`.
- **Owner:** `VmDriver::start`. **Promise:** no guest is launched with `nested=on` on a node whose configuration does not declare nested virtualization. **Affected state:** the start result of an opted-in launch (`Failed`, `VmNestedNotOffered`).
- **Failure projection:** declaration absent and the workload opted in → `VmNestedNotOffered`, a `Failed` row charged like any start failure; timeout and malformed are not applicable (a boot-time bool); a superseding stop or restart ends the attempt as `LaunchSuperseded` as for any launch (ADR-0355).
- **Explicitly unaffected:** plain launches, `Running` and probes, the node's VM capability and boot, and admission.
- **Ordering:** after the transport check, before the supersession check and the claim; consumes no timeout budget.
- **Counterexample:** G-2 as the only gate is the rejected first proposal; G-2 does not run for a deploy G-1 refused; a node-boot refusal would stop plain VMs.
- **Evidence lane:** seeded `overdrive-sim` composition with `SimVmm`: an opted-in workload admitted with the declaration true, the node restarted through the production boot with a file that does not declare it, reaches a `Failed` row with `VmNestedNotOffered`, never calls `Vmm::create`, and a plain workload on the same node reaches `Running` (Tier 1; control-plane logic with no kernel effect). The pure arms (`From<&DriverStartFailure>`, `human_readable`) are unit tests.

### Required boundary scenarios (design.md)

1. declaration true, opted-in: admitted, the guest launches with `nested=on`; 2. declaration absent, opted-in: refused 409, nothing written; 3. plain workload on a node without the declaration: admitted, `Running`, no `nested` in the argument vector; 4. late success: not applicable (no async result; the gate is synchronous and precedes every write); 5. disconnect/reconnect: not applicable (no connection state; the declaration is fixed per process); a restart that withdraws the declaration refuses the launch of admitted opted-in workloads with `VmNestedNotOffered` (G-2) and leaves plain workloads running; 6. feature disabled (no workload opts in, no declaration): `--cpus boot=N` byte-identical, admission unchanged.

## Wave: DESIGN / [REF] Formal protocol model

`Not applicable`: the feature adds no concurrent, ordered or crash-sensitive protocol. The gates read one immutable boot-time bool in one synchronous step of an existing function, and the opt-in is a persisted scalar. The one ordering (check before the first effect) is a single-function sequence.

## Wave: DESIGN / [REF] Security impact against #258 (Q4)

For an opted-in guest (the node declares the offer and the workload asked) the guest gains VMX/SVM and can run its own KVM, whose VM-entry, VMCS/VMCB and nested-page-table handling the *host* kernel emulates for it (`arch/x86/kvm/vmx/nested.c`, `arch/x86/kvm/svm/nested.c` @ v7.0). That is additional host-kernel attack surface reachable only from opted-in guests: a kernel surface, not a VMM surface.

**What does not change (V-1, `spike/findings-nested-launch.md`):** the VMM's seccomp filter, Landlock rules, uid drop and cgroup (an opted-in guest booted its inner VMM with no `SIGSYS` and no `EACCES`; the launch differs by one `--cpus` argument, `arch/src/x86_64/mod.rs:1233-1245` @ fork); no host device node or `/dev/kvm` access is added for any process; virtiofsd and the mount and PID namespace items are untouched.

**What contains it:** default off at two levels (the node declaration, the workload opt-in); the appliance pins the kernel and the VMM (ADR-0068, ADR-0161); opted-out guests keep today's CPU feature set (AC-5); a refused deploy writes nothing (AC-9). **Not contained:** an opted-in workload's escape through a nested-KVM bug reaches the host kernel, and no policy beyond "may deploy" decides who may opt in (S-3, #390). The declaration is node-wide, not per-tenant. Foreign software changing the module parameter and root compromise are not modelled (appliance threat model).

**#258 must say:** nested opt-in adds no host device node or `/dev/kvm` access to the VMM or guest and makes the host's nested-KVM code reachable from opted-in guests, and its seccomp and Landlock verification must include an opted-in launch (V-1 is evidence for one build, not coverage).

## Wave: DESIGN / [REF] Answers to the DISCUSS questions

Q1: ADR-0364, § Interface contract. Q2: ADR-0365 and ADR-0366 (P-3, #389). Q3: ADR-0364 (the workload's kernel needs `CONFIG_KVM` plus `CONFIG_KVM_AMD` or `CONFIG_KVM_INTEL` and `devtmpfs`; the platform reports nothing; relates to #259). Q4: § Security. Q5: ADR-0068 § 8. Q6: § Launcher. Q7, Q8: § Probe contract (ADR-0368). Q9: informational (#346: CH's SNP path takes `nested` as an input, `vmm/src/igvm/igvm_loader.rs:615-624` @ fork; #305: the opt-in is VMM-neutral at the spec). Q10: vendor-neutral by construction; evidence AMD and Intel (P-1). Q11: `Not applicable`.

## Wave: DESIGN / [REF] Validation items

**Contract-shaping (all run 2026-11-29 on the metal box, Linux 7.0.0-38, AMD EPYC 8024P, CH fork `35ef6fe7e`; all held):**

| ID | Item | Result |
|---|---|---|
| V-1 | Under the production confinement, does an opted-in guest get a working `/dev/kvm` and boot an inner VMM, and do the READY beacon and `--guest-reset-action exit-vmm` still work? | **Held**: `svm`, API 12, `KVM_CREATE_VM` ok, inner VM exit 0, no SIGSYS/EACCES; control without opt-in has no `svm`/`/dev/kvm` (`spike/findings-nested-launch.md`) |
| V-2 | Does `KVM_GET_SUPPORTED_CPUID` report VMX/SVM exactly when `nested` is on, and what does CH do with `nested=on` when it is off? | **Held**: the ioctl SVM bit tracks `nested`; with `nested=0` CH accepts `nested=on` silently, so the node fact is needed and is declared (ADR-0365) (`spike/findings-nested-fact.md`) |
| V-3 | Does `/sys/module/kvm_amd/parameters/nested` report the effective state on 7.0? | **Held** (evidence only) |
| V-4 | Can the lane's guest-placed tests run from a virtualized dev box (L3)? | **Held**: L1 → L2 (`nested=on`) → L3 booted and exited 0; AC-11 stands (`spike/findings-nested-depth.md`) |

Probes: `spike-scratch/nested-vm/increment-{a,b,c}`. **Non-contract-shaping:** the devtmpfs/KVM contents of the BYO test kernel for the probe fixture (DISTILL).

## Wave: DESIGN / [REF] Handoff to DISTILL

- G-1 at unit and handler level; AC-4 to AC-6 on the real kernel through `serve --node-config` (a file with `[node] nested_virtualization = true`) + `deploy` (AMD evidence from the spike, Intel from the 2026-12-16 Metal run; guest-placed groups; nested runs are not delivery evidence, O-1); AC-1 to AC-3 through the loader and `serve` in-process with node files (set values observed on the returned `ServerConfig` and the booted node, including the bound vsock ports and the node id; a bad `[vsock]`, a bad `[node] id` and a missing named file each refuse with the pinned text); AC-7 to AC-9 through the in-process control plane booted from a node file that does not declare nesting (no kernel fixture); AC-10 through a seeded `overdrive-sim` boot restarted with a changed file (G-2); AC-11 to AC-15 for the preflight (shell fixtures over the existing `OVERDRIVE_PREFLIGHT_*` overrides plus the class input). One EDD expectation (P-5): an opted-in VM's guest creates a VM, a plain VM's guest has no VMX/SVM, captured on the native metal box.
- Test-kit follow-through: the kit sets the bool on `VmConfig`; shim deleted.
- Open for DISTILL: how the preflight receives the class (argument versus the existing env var).

## Wave: DESIGN / [REF] Scope limitations and deferrals

P-3 is #389 and S-3 is #390 (user-approved 2026-11-29). GH #327 is not a deferral: this feature lands and closes it. #267 and #299 are related placement-input work that #389 builds on.

| ID | Limitation | Pinned where | Tracking |
|---|---|---|---|
| P-3 | Admission checks the local node's declaration only. In a multi-node cluster a spec admitted by one node can be placed on a node that does not offer nesting (G-2 then refuses the launch there). | ADR-0366, ADR-0371 | #389 |
| S-3 | No policy decides which workloads or tenants may opt in. | § Security | #390 |
| S-2 | The opt-in is a boolean; no limit on nested vCPU, memory or depth. One level only is a property of the mechanism (P-7). | ADR-0364 | None (a property of the mechanism). |

Ruled elsewhere and already tracked: x86_64 only on #302 (P-2), #346 and #305 interactions (P-4, informational), Intel evidence added 2026-12-16 (P-1, closed; no issue by ruling).


---

# DISTILL

> Status: authored 2026-11-29 by the acceptance designer (nw-acceptance-designer), HEAD 679d7a89c. Rust, no `.feature` files; project rules (CLAUDE.md, `testing.md`, `verification.md`) override the nWave skill wherever they conflict. Every pending test has a complete body marked `#[should_panic(expected = ..)]` with the failing assertion's text; DELIVER removes the marker. No mutation targets (D-10). Not committed (the orchestrator commits).

## Wave: DISTILL / [REF] Reading checklist and reconciliation

- Read: DISCUSS, DESIGN (interface contract, G-1, G-2, handoff, CA-1/CA-2, rulings), slices 00/01/03/04, `spike/findings-nested-launch.md` and `findings-nested-depth.md` (nested-fact/evidence logs by pointer only), ADR-0364/0365/0366/0368/0370/0371, ADR-0068 § 8, `run-a-vm-workload.yaml`, `testing.md` and the other rules. `docs/product/kpi-contracts.yaml`: not relevant (no KPI contract names this feature; outcome KPIs are the AC thresholds). DEVOPS artifacts: none (warning; project defaults: the `testing.md` lanes and placement groups). `distill/at-completeness-extensions.yaml`: none (no overlay).
- **Wave-decision reconciliation: passed, 0 contradictions.** This feature keeps its wave decisions in this one file. D-5..D-9 (DISCUSS) agree with ND-1..ND-10 and ADR-0364..0371; the CA-1/CA-2 rewrites are already applied to the DISCUSS stories; DESIGN's evidence-lane wording for G-2 ("seeded `overdrive-sim` composition") is narrower than what this wave authored (see Proposals, P-D2) and is a choice of lane, not a contradiction.

## Wave: DISTILL / [REF] Test placement and WS strategy

- **Placement.** The owning crate's `tests/acceptance/*.rs` (default lane, pure) or `tests/integration/*.rs` (`integration-tests`; `kvm-tests` where a real guest or the VM fixture is provisioned), following each crate's existing entrypoint: `overdrive-worker`, `overdrive-core`, `overdrive-control-plane`, `overdrive-cli`, and `xtask` (the preflight fixtures live beside the existing `metal_run_isolation/qualification.rs`, precedent for the same script). Every new test carries its placement in the same change: `placement!(host_pure)` per module, the entrypoint's `overdrive_test_default!(host_pure)` where one exists, and `#[overdrive_test(guest = "cgroup-default"[, profile = ..])]` for every body that boots `serve` (existing profiles only: `nested` for the real guest, `nested-launch` for the `VmFixture` composition). No product test is `native_launcher`. `cargo xtask placement-lint`: clean.
- **WS strategy.** One walking skeleton, as DISCUSS D-2 ruled: `nested_virtualization_guest::an_opted_in_guest_creates_a_vm_and_a_plain_guest_on_the_same_node_cannot` (US-NV-1) through `serve --node-config` + `deploy` + `workload describe`. Port treatment follows the Architecture of Reference through `testing.md`: driving ports real (`run_with_adapters`, the deploy and describe handlers, the preflight script); driven-internal real (the node file on disk, the intent store, the observation store); driven-external replaced only where `testing.md` already replaces them (`SimVmm` at the `Vmm` port for G-2, `SimDataplane` and `SimKek` as in every `serve` fixture). `docs/architecture/atdd-infrastructure-policy.md` does not exist and is not created: it is the nWave Python-pilot artefact and `testing.md` is this project's policy (no unrequested scope).
- **Mandates that do not apply as written.** Mandate 8 (`assert_state_delta`, Python port), Mandate 12 (`domain_types.py`, step-reuse ratio) and the Gherkin `.feature` layer are nWave-Python mechanisms; the project replaces them with the oracles named in the fault table, `CONTRACT_SHAPE` declarations, and Rust test functions. Mandate 9 holds: proptest appears only in layer-1 pure tests (`node_section_parser`, `node_vsock_section_parser`, `vm_nested_virtualization_spec_field`); every layer-3+ sad path is a named example test (Mandate 11). Tier B: not applicable (config- and gate-shaped; the journey is 1-2 scenarios per slice).

## Wave: DISTILL / [REF] Scenario list

66 tests: 50 RED (pending, `should_panic` passes today for its semantic reason, each with its own `expected` text), 16 GUARD (pass today and must keep passing). Revised 2026-11-29 after DISTILL review: every sad-path `for` loop over a production effect is one test per case; every test carries a `CONTRACT_SHAPE` line. Slice: S00 = US-NV-0, S01 = US-NV-1, S03 = US-NV-3, S04 = US-NV-4 (US-NV-2 does not exist). Tier numbers: 1 pure, 2 in-memory composition, 3 real file / script, 4 in-process `serve`, 5 real guest.

| # | Test | File | Placement | Tier | AC / gate | State today |
|---|---|---|---|---|---|---|
| S00 | `a_node_section_sets_every_declared_value` | `node_section_parser.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-1 | RED |
| S00 | `property_every_valid_node_section_parses_to_the_values_written` | `node_section_parser.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-1 | RED |
| S00 | `a_node_without_declarations_takes_the_defaults_and_does_not_offer_nesting` | `node_section_parser.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-1, ADR-0365 | GUARD |
| S00 | `other_sections_in_the_file_do_not_disturb_the_node_section` | `node_section_parser.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-1 | RED |
| S00 | `sad_a_malformed_node_section_is_refused_with_the_cause` | `node_section_parser.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-3 | RED |
| S00 | `sad_an_invalid_node_id_or_region_is_refused_naming_the_key` | `node_section_parser.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-3 | RED |
| S00 | `an_absent_vsock_section_takes_the_default_ports` | `node_vsock_section_parser.rs` | host_pure | 1 pure/PBT | AC-1 | GUARD |
| S00 | `a_vsock_section_sets_the_listener_ports` | `node_vsock_section_parser.rs` | host_pure | 1 pure/PBT | AC-1 | RED |
| S00 | `property_any_three_distinct_fixed_ports_round_trip` | `node_vsock_section_parser.rs` | host_pure | 1 pure/PBT | AC-1 | RED |
| S00 | `sad_each_refused_vsock_section_names_the_key_at_fault` | `node_vsock_section_parser.rs` | host_pure | 1 pure/PBT | AC-3 | RED |
| S00 | `sad_a_vsock_port_of_the_wrong_type_is_refused` | `node_vsock_section_parser.rs` | host_pure | 1 pure/PBT | AC-3 | RED |
| S00 | `the_file_sets_the_node_the_dataplane_and_the_vsock_ports` | `node_config_loader.rs` | host_pure | 3 real file | AC-1 | RED |
| S00 | `without_a_node_configuration_file_the_base_configuration_is_returned_unchanged` | `node_config_loader.rs` | host_pure | 3 real file | AC-1 | GUARD |
| S00 | `a_file_without_the_declaration_does_not_offer_nesting` | `node_config_loader.rs` | host_pure | 3 real file | ADR-0365 (G-1 input) | GUARD |
| S00 | `a_file_declaring_nested_virtualization_offers_it` | `node_config_loader.rs` | host_pure | 3 real file | ADR-0365 (AC-4 input) | RED |
| S00 | `sad_a_reserved_vsock_port_refuses_naming_the_section_and_key` | `node_config_loader.rs` | host_pure | 3 real file | AC-3 | RED |
| S00 | `sad_an_invalid_node_id_refuses_naming_the_section_and_key` | `node_config_loader.rs` | host_pure | 3 real file | AC-3 | RED |
| S00 | `sad_a_wrongly_typed_nested_declaration_refuses_naming_the_section` | `node_config_loader.rs` | host_pure | 3 real file | AC-3 | RED |
| S00 | `sad_an_incomplete_dataplane_section_refuses_naming_the_section` | `node_config_loader.rs` | host_pure | 3 real file | AC-3 | RED |
| S00 | `sad_a_file_that_is_not_toml_refuses_naming_the_path` | `node_config_loader.rs` | host_pure | 3 real file | AC-3 | RED |
| S00 | `sad_a_missing_file_refuses_naming_the_path` | `node_config_loader.rs` | host_pure | 3 real file | AC-3 | RED |
| S00 | `serve_with_node_config_parses_the_path` | `serve_node_config_flag.rs` | host_pure | 1 argv | AC-1 | GUARD |
| S00 | `serve_without_node_config_names_no_file` | `serve_node_config_flag.rs` | host_pure | 1 argv | AC-1 | GUARD |
| S00 | `sad_serve_node_config_without_a_path_is_refused_by_argv_parsing` | `serve_node_config_flag.rs` | host_pure | 1 argv | AC-1 | GUARD |
| S00 | `the_node_id_and_region_in_the_file_are_the_booted_nodes` | `node_configuration.rs` | guest cgroup-default | 4 in-process serve | AC-1, AC-2 | RED |
| S00 | `without_a_node_id_in_the_file_the_nodes_id_is_local` | `node_configuration.rs` | guest cgroup-default | 4 in-process serve | AC-2 | RED |
| S00 | `sad_a_reserved_vsock_port_refuses_boot_naming_the_section_and_key` | `node_configuration.rs` | guest cgroup-default | 4 in-process serve | AC-3 | RED |
| S00 | `sad_an_invalid_node_id_refuses_boot_naming_the_section_and_key` | `node_configuration.rs` | guest cgroup-default | 4 in-process serve | AC-3 | RED |
| S00 | `sad_an_incomplete_dataplane_section_refuses_boot_naming_the_section` | `node_configuration.rs` | guest cgroup-default | 4 in-process serve | AC-3 | RED |
| S00 | `sad_a_missing_node_file_refuses_boot_naming_the_path` | `node_configuration.rs` | guest cgroup-default | 4 in-process serve | AC-3 | RED |
| S00 | `the_vsock_ports_in_the_file_are_the_ports_the_node_bound` | `node_configuration.rs` | guest cgroup-default | 4 in-process serve | AC-1 | RED |
| S00 | `a_deployed_workloads_allocation_is_placed_on_the_nodes_configured_id` | `node_configuration.rs` | guest cgroup-default | 4 in-process serve | AC-2 | RED |
| S01 | `the_opt_in_is_accepted_and_carried_for_a_job_and_a_service` | `vm_nested_virtualization_spec_field.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-4 | RED |
| S01 | `an_absent_field_and_an_explicit_false_are_the_same_plain_spec` | `vm_nested_virtualization_spec_field.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-5 | RED |
| S01 | `property_the_flag_is_carried_exactly_when_it_is_true` | `vm_nested_virtualization_spec_field.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-4 | RED |
| S01 | `sad_a_non_boolean_opt_in_is_refused_as_a_type_error` | `vm_nested_virtualization_spec_field.rs` | host_pure (entrypoint default) | 1 pure/PBT | AC-7 (spec shape) | RED |
| S01 | `an_opted_in_guest_creates_a_vm_and_a_plain_guest_on_the_same_node_cannot` | `nested_virtualization_guest.rs` | guest cgroup-default, profile nested | 5 real guest | AC-4 (probe half), AC-5 | RED |
| S01 | `sad_a_plain_guest_on_an_undeclared_node_has_no_virtualization_flag_and_does_not_hang` | `nested_virtualization_guest.rs` | guest cgroup-default, profile nested | 5 real guest | AC-5 | GUARD |
| S03 | `sad_an_opted_in_job_is_refused_on_a_node_that_does_not_declare_nesting` | `nested_virtualization_admission.rs` | guest cgroup-default | 4 in-process serve | AC-7, AC-9, G-1 | RED |
| S03 | `sad_an_opted_in_service_is_refused_on_a_node_that_does_not_declare_nesting` | `nested_virtualization_admission.rs` | guest cgroup-default | 4 in-process serve | AC-7, AC-9, G-1 | RED |
| S03 | `sad_an_explicit_false_declaration_refuses_like_an_absent_one` | `nested_virtualization_admission.rs` | guest cgroup-default | 4 in-process serve | AC-7, G-1 | RED |
| S03 | `plain_vms_are_unaffected_on_a_node_that_does_not_declare_nesting` | `nested_virtualization_admission.rs` | guest cgroup-default | 4 in-process serve | AC-8, AC-9 | RED |
| S03 | `an_opted_in_workload_is_admitted_on_a_node_that_declares_nesting` | `nested_virtualization_admission.rs` | guest cgroup-default | 4 in-process serve | AC-4 input, G-1 boundary 1 | RED |
| S03 | `sad_a_string_nested_virtualization_is_refused_as_an_invalid_spec` | `nested_virtualization_spec_refusal.rs` | host_pure | 1 argv/client | AC-7 (client-side refusal) | GUARD |
| S03 | `sad_an_integer_nested_virtualization_is_refused_as_an_invalid_spec` | `nested_virtualization_spec_refusal.rs` | host_pure | 1 argv/client | AC-7 (client-side refusal) | GUARD |
| S03 | `a_restart_that_withdraws_the_declaration_stops_admitted_opted_in_workloads_launching` | `nested_virtualization_restart.rs` | guest cgroup-default, profile nested-launch | 2/3 SimVmm composition | AC-10, G-2 | RED |
| S04 | `an_ordinary_run_on_a_nested_guest_with_a_working_kvm_runs_and_says_it_is_virtualized` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `an_ordinary_run_is_admitted_as_virtualized_when_only_the_detection_tool_reports_a_hypervisor` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `an_ordinary_run_is_admitted_as_virtualized_when_only_the_cpu_hypervisor_flag_is_set` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `an_ordinary_run_is_admitted_as_virtualized_when_only_the_hypervisor_type_is_set` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `an_ordinary_run_on_a_native_host_says_it_is_native` | `nested_qualification.rs` | host_pure | 3 real script | AC-13 | RED |
| S04 | `sad_a_virtualized_ordinary_host_whose_cpu_has_no_virtualization_extension_is_refused` | `nested_qualification.rs` | host_pure | 3 real script | AC-12 | RED |
| S04 | `sad_a_virtualized_ordinary_host_without_a_kvm_device_is_refused` | `nested_qualification.rs` | host_pure | 3 real script | AC-12 | RED |
| S04 | `sad_a_virtualized_ordinary_host_whose_kvm_probe_fails_is_refused` | `nested_qualification.rs` | host_pure | 3 real script | AC-12 | RED |
| S04 | `sad_an_ordinary_run_without_the_detection_tool_is_refused_as_virtualization` | `nested_qualification.rs` | host_pure | 3 real script | AC-12 | GUARD |
| S04 | `sad_an_exclusive_run_on_a_virtualized_host_is_refused_for_each_signal` | `nested_qualification.rs` | host_pure | 3 real script | AC-14 | GUARD |
| S04 | `sad_an_absent_execution_class_fails_closed_as_exclusive` | `nested_qualification.rs` | host_pure | 3 real script | AC-14 | GUARD |
| S04 | `sad_an_unknown_execution_class_fails_closed_as_exclusive` | `nested_qualification.rs` | host_pure | 3 real script | AC-14 | GUARD |
| S04 | `sad_the_architecture_check_still_refuses_an_ordinary_run_on_a_nested_guest` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | GUARD |
| S04 | `sad_a_missing_cgroup_v2_still_refuses_an_ordinary_run_on_a_nested_guest` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `sad_a_missing_vmm_still_refuses_an_ordinary_run_on_a_nested_guest` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `sad_a_missing_guest_kernel_still_refuses_an_ordinary_run_on_a_nested_guest` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `sad_a_missing_guest_rootfs_still_refuses_an_ordinary_run_on_a_nested_guest` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `sad_a_foreign_run_owner_still_refuses_an_ordinary_run_on_a_nested_guest` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `sad_a_mismatched_source_still_refuses_an_ordinary_run_on_a_nested_guest` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-13 | RED |
| S04 | `text_agreement_the_rules_text_states_which_runs_are_accepted_nested_and_that_they_are_not_delivery_evidence` | `nested_qualification.rs` | host_pure | 3 real script | AC-15 (text-agreement check) | RED |
| S04 | `provisioning_the_metal_box_still_demands_a_native_host` | `nested_qualification.rs` | host_pure | 3 real script | AC-14, AC-15 | GUARD |
| S04 | `the_runner_forwards_the_execution_class_to_the_remote_preflight_for_ordinary_and_exclusive_runs` | `nested_qualification.rs` | host_pure | 3 real script | AC-11, AC-14 (B-3, P-D3) | RED |

**Counts per slice and error-path ratio** (sad / refusal / fault scenarios over all): S00 15 of 30; S01 2 of 7 (the slice is the happy path and its contrast); S03 5 of 7 (the two client-side refusals are GUARDs); S04 14 of 22; **feature 36 of 66 (55%)**.

Files (all under the repository root): `crates/overdrive-worker/tests/acceptance/node_section_parser.rs`; `crates/overdrive-control-plane/tests/acceptance/node_vsock_section_parser.rs`; `crates/overdrive-control-plane/tests/integration/node_config_loader.rs`; `crates/overdrive-cli/tests/acceptance/serve_node_config_flag.rs`; `crates/overdrive-cli/tests/integration/{node_configuration,nested_virtualization_admission,nested_virtualization_restart,nested_virtualization_guest}.rs`; `crates/overdrive-core/tests/acceptance/vm_nested_virtualization_spec_field.rs`; `xtask/tests/acceptance/metal_run_isolation/nested_qualification.rs`; `crates/overdrive-cli/tests/acceptance/nested_virtualization_spec_refusal.rs`; wired in each crate's `acceptance.rs` / `integration.rs` entrypoint (and `metal_run_isolation.rs`).

## Wave: DISTILL / [REF] Composed-system fault table

Contract, owner path, stimulus, oracle and tier per cross-boundary criterion (`testing.md` § "DISTILL — prove composed system behavior"). Faults enter at existing driven ports or as the operator's own edit of the node file; none is a hand-installed production effect.

| Contract / invariant | Production owner path | Fault stimulus (bound) | Outcome oracle | Tier / test |
|---|---|---|---|---|
| G-1: no intent exists for a nested workload on a node that does not declare it (AC-7, AC-9) | `deploy` -> `POST /v1/workloads` -> `submit_workload` -> typed 409 | the default node file (no declaration, or `false`), then a plain sibling on the same node; one deploy each, node shut down after | 409 `nested_virtualization_not_offered`, field `vm.nested_virtualization`, text names `[node] nested_virtualization`; `describe` 404; no intent key for the refused id, keys for the plain ids (read after shutdown); a refused Service allocates no VIP (the next plain Service's VIP read through `describe` is the very next address); a repeated refused deploy refuses identically | 4 / admission file (3 refusals, plain) |
| G-1 boundary 1: declared + opted-in is admitted, Job and Service | same path, file declares | one deploy each | `Inserted` | 4 / `an_opted_in_workload_is_admitted_on_a_node_that_declares_nesting` |
| G-2: a withdrawn declaration refuses the launch of an admitted opted-in workload, plain unaffected (AC-10) | `serve --node-config` twice over one data dir -> `WorkloadLifecycle` -> `VmDriver::start` -> `Failed` row -> `describe` | file edited to drop the declaration between boots (one restart; 60 s bounds per wait) | opted-in: a `Failed` row whose rendered `describe` names `does not declare it ([node] nested_virtualization)`; `Vmm::create` count 0 for it, 1 for `plain-probe` on the restarted node | 2/3 / restart file (`SimVmm` recording decorator at the `Vmm` port; real boot, no seeded invariant, P-D2) |
| US-NV-0: a refused file boots nothing (AC-3) | `serve --node-config` -> `load_node_config` (first step of `run`) | bad `[vsock]` port, bad `[node] id`, incomplete `[dataplane]`, missing file; one boot each | the typed error names path, section and key (text per the CLI contract); no trust triple is written (the boot bound nothing) | 4 / `node_configuration`; loader matrix 3 / `node_config_loader` |
| US-NV-0: the file's values are the booted node's (AC-1, AC-2) | same, then `node list` | `[node] id`/`region`; no id (default `local`) | node-health row id and region read through `node list` | 4 / `node_configuration` |
| AC-5: a plain guest keeps today's CPU feature set and cannot create a VM, with and without a declaration on the node | `deploy` of a plain VM -> production launcher | none (the control case beside the opted-in guest on the same node; plain on an undeclared node) | guest console `cpu-flags=none`, probe exit non-zero, bounded (120 s) | 5 / guest file (WS control inside the WS test; the undeclared-node case is a GUARD) |
| AC-4: an opted-in guest creates a VM | `deploy` of the opted-in spec -> launcher `--cpus boot=N,nested=on` | none (one guest level under the test guest) | console `cpu-flags=svm`, `kvm-probe: ok`, `describe` `Terminated` (exit 0) | 5 / WS (RED today at admission) |
| AC-11..AC-14: the metal runner's substrate classification | `native-preflight.sh` run as the box runs it | each of three virtualization signals alone and together; no `/dev/kvm`, failing KVM probe, no vmx/svm; absent and unknown class; missing detection tool | exit status, `probe=` name in the typed refusal, `OVERDRIVE_METAL_SUBSTRATE substrate=` line | 3 / `nested_qualification` |
| AC-11, AC-14 (B-3): the runner hands its execution class to the remote preflight | `bootstrap.sh --run` -> remote `native-preflight.sh` command over the fixture transport | one ordinary run and one exclusive run over a prepared fixture checkout | the logged remote preflight command carries `OVERDRIVE_METAL_EXECUTION_CLASS=ordinary` / `=exclusive` | 3 / `the_runner_forwards_the_execution_class_...` (pending until DELIVER) |

Evidence-tier notes. Real-kernel evidence for AC-4/AC-5 is the Tier-3 guest test above (nested iteration signal, never delivery evidence: O-1) and the native-metal EDD expectation E18 (captured at DELIVER). Model-checked protocol: none (`Formal protocol model` is `Not applicable`), so no conformance driver exists.

## Wave: DISTILL / [REF] Adapter coverage

| Driven adapter | Real-I/O scenario | Covered by |
|---|---|---|
| Node configuration file (`tokio::fs` read in `load_node_config`) | yes | `node_config_loader` (real files), `node_configuration` (real file through `serve`) |
| `Vmm` -> `CloudHypervisorVmm` rendering `--cpus ...,nested=on` | yes | the WS guest test (real launch; AC-4 RED today) and its plain control; the argument vector itself is a blocked unit test (B-2) |
| `Vmm` -> `SimVmm` (port boundary) | n/a (simulation at the port) | `nested_virtualization_restart` |
| Observation store (`node_health` row) | yes | `node_configuration` (read through `node list`) |
| Intent store (`LocalIntentStore`) | yes | admission tests read the redb file after shutdown |
| `native-preflight.sh` external probes (`systemd-detect-virt`, `/proc/cpuinfo`, `/sys/hypervisor/type`, `/dev/kvm`, the KVM probe) | partly | fixture inputs model the probes (`qualification.rs`'s own rule: no native credit); the real probes run in every Metal run and in E18's capture |
| Metal runner forwarding the execution class to the preflight | yes (fixture transport) | `the_runner_forwards_the_execution_class_to_the_remote_preflight_for_ordinary_and_exclusive_runs` (B-3, P-D3) |

## Wave: DISTILL / [REF] Driving-adapter coverage

| Entry point (DESIGN) | Scenario | How |
|---|---|---|
| `overdrive serve --node-config` | argv: `serve_node_config_flag` (3); behaviour: `node_configuration` (6), `nested_virtualization_*` (boot through `run_with_adapters`, the production entry the CLI crate's rule requires; tests never spawn the binary) | `ServeArgs.node_config` |
| `overdrive deploy <SPEC>` | admission (6), restart, guest WS | `commands::deploy::deploy` handler |
| `overdrive workload describe <id>` | admission (404), restart (rendered cause) | `commands::workload::describe` + `render::workload_describe` |
| `cargo xtask metal run -- ...` | `nested_qualification` (22) | the preflight script it runs; the runner's own forwarding is `the_runner_forwards_the_execution_class_...` (B-3) |

## Wave: DISTILL / [REF] Scaffolds

Only surface pinned by the feature-delta interface contract; each is inert (returns the no-op value) so a test fails on the asserted behaviour, never on a panic placeholder. Marked `SCAFFOLD: true`.

| Scaffold | Where | Inert behaviour |
|---|---|---|
| `NodeConfig.nested_virtualization: bool` (default `false`) | `crates/overdrive-worker/src/node_health.rs` | field exists, nothing reads it (the 3 in-file `NodeConfig` literals updated) |
| `NodeSectionError`, `parse_node_section(&str)` | same, re-exported from `overdrive-worker` | returns `NodeConfig::default()` for every input, never refuses |
| `NodeConfigError { path, section, key, cause }`, `load_node_config(Option<&Path>, ServerConfig)`, `parse_vsock_section(&str)` | new `crates/overdrive-control-plane/src/node_config.rs`, re-exported at the crate root | the loader returns `base`; the vsock parser returns the default ports and never refuses |
| `ServeArgs.node_config: Option<PathBuf>` and the clap flag `--node-config` | `crates/overdrive-cli/src/{commands/serve.rs,cli.rs,main.rs}` | parsed and carried; `serve` does not read it (5 `ServeArgs` literals gained `node_config: None`/the parsed value) |
| guest-peer subcommand `kvm-probe`, `CPU_FLAGS_LINE_PREFIX`, `KVM_PROBE_OK_LINE`, exit codes 70-72 | `crates/overdrive-testing/{src/guest_app.rs,bin/guest_peer.rs}` | test support (the guest program), implemented in full, not a scaffold |
| `Lane::boot_with_node_file`, `Lane::try_deploy_nested_job` | `crates/overdrive-cli/tests/integration/vsock_support.rs` | test support; `boot` delegates |

Not scaffolded, because the contract surface needs the large mechanical fallout DESIGN assigns to DELIVER (counts at HEAD): `VmConfig.nested_virtualization` (27 sites / 13 files), `VmPayload.nested_virtualization` (64 / 62), `VmInput` + `VmV3` (164 / 111), `AppState.nested_virtualization` (`AppState::new` 108 sites / 95 files), `VmDriver::new` trailing bool (36 / 27), plus `VmStartFailure::NestedNotOffered`, `TransitionReason::VmNestedNotOffered`, `ControlPlaneError::NestedNotOffered`, `CliError::NodeConfiguration`, `WorkloadIntent::requests_nested_virtualization`. Tests that can observe their effect through the parser's wire form, the CLI's error text, the HTTP body and `describe` are written against those (they compile today); the rest are blockers (B-2).

## Wave: DISTILL / [REF] RED classification

Run on the metal box, Linux 7.0.0-38, AMD EPYC, 2026-11-29. Commands (each foreground, full output):

1. `cargo xtask metal run -- cargo check -q --message-format short --workspace --all-targets --features integration-tests` and `... -p overdrive-cli --all-targets --features integration-tests,kvm-tests`: exit 0 (every file compiles).
2. `cargo xtask metal run -- cargo nextest run -p overdrive-worker -p overdrive-core -p overdrive-control-plane -p xtask --features integration-tests --no-fail-fast -E 'test(/node_section_parser|vm_nested_virtualization_spec_field|node_vsock_section_parser|node_config_loader|nested_qualification/)'`: **36 run, 36 passed** (the 36 host-pure tests: 27 RED whose `should_panic` matched, 9 GUARD).
3. `cargo xtask metal run -- cargo nextest run -p overdrive-cli --features integration-tests,kvm-tests --no-fail-fast -E 'test(/serve_node_config_flag|node_configuration|nested_virtualization_admission/)'`: **15 run, 15 passed** (12 RED, 3 GUARD; guest-placed bodies ran inside the `cgroup-default` guest, 70 s).
4. After `cargo xtask metal run -- cargo xtask guest-kit-prepare` (the new `kvm-probe` subcommand needs a fresh kit): `... -E 'test(/nested_virtualization_restart|nested_virtualization_guest/)'`: **3 run, 3 passed** (2 RED, 1 GUARD; the guard saw `cpu-flags=none` and a non-zero probe exit in a real plain guest). The first attempt before the kit rebuild failed the guard with the stale guest program's usage line, and `guest-kit-prepare` itself exposed a musl `ioctl` request-type error, fixed (`libc::Ioctl`).
5. `cargo xtask metal run -- cargo xtask placement-lint`: exit 0. `cargo xtask metal run -- cargo clippy -q ... --all-targets --features integration-tests,kvm-tests -- -D warnings` over the six touched crates: exit 0.

(Totals: 54 = 36 + 15 + 3; 41 RED + 13 GUARD. After the lint-driven edits of step 5 both groups were re-run: 36 of 36 and 18 of 18 passed.)

**Revision run after the 2026-11-29 review fixes** (same box and kernel, foreground): `cargo check --workspace --all-targets --features integration-tests` and `-p overdrive-cli ... integration-tests,kvm-tests`: exit 0; `cargo xtask placement-lint`: exit 0; `cargo clippy ... -D warnings` over `overdrive-cli`, `overdrive-core`, `overdrive-control-plane`, `overdrive-worker`, `xtask`, `overdrive-testing`: exit 0; `nextest -p overdrive-worker -p overdrive-core -p overdrive-control-plane -p xtask`: **47 run, 47 passed**; `nextest -p overdrive-cli --features integration-tests,kvm-tests` over the admission, restart, guest, node configuration, spec-refusal and `--node-config` tests: **19 run, 19 passed**. Total 66 = 47 + 19; 50 RED (each `should_panic` matched its own text) and 16 GUARD. The bodies behind each RED's first assertion (the restart test's alloc-id and plain-probe assertions, the Service refusal's VIP-adjacency assertion, the class-forwarding test's exclusive half) are complete and compile but cannot run until DELIVER lands the behaviour in front of them.

Classification (all RED are MISSING_FUNCTIONALITY; none is IMPORT/FIXTURE/SETUP or WRONG_ASSERTION):

- **Slice 00 RED (the file is ignored today):** `parse_node_section` ignores every key; the loader returns `base`; `parse_vsock_section` never refuses; `serve` ignores `ServeArgs.node_config`, so the node id is not `edge-1` and no boot is refused. Each `should_panic` names that assertion (for example "the [node] id in the file must be the booted node's id", "boot must be refused for a reserved [vsock] beacon_port").
- **Slice 01 RED:** the spec parser refuses `nested_virtualization` as an unknown field, so "a [vm] nested_virtualization = true must parse and be carried" and, in the guest WS, "an opted-in deploy on a node that declares nested virtualization must be admitted" fail first.
- **Slice 03 RED:** the same unknown-field refusal means the opted-in deploy never reaches the node, so the 409 assertions ("must be refused 409 with the named cause") and the restart's admission fail; once the field parses, the first failing assertion becomes the gate itself.
- **Slice 04 RED:** the script refuses on `probe=virtualization` before reading any class ("an ordinary run on a nested guest with a working KVM must pass the preflight"); no substrate line exists; `testing.md` lacks the new text.
- **GUARDs (13, active, pass today):** an absent or empty `[node]` takes the defaults and does not offer nesting (worker parser); an absent `[vsock]` takes the default ports; the loader with no path returns the base unchanged; a node file without the declaration does not offer nesting; the three `--node-config` argv tests; the plain-guest probe on an undeclared node; and in slice 04 the exclusive run on a virtualized host stays refused for each signal, an absent class and an unknown class fail closed, a missing detection tool stays `probe=virtualization`, and `provision.sh` keeps demanding a native host.

**Two-state RED fix (roadmap-order review, 2026-11-29):** every pending `should_panic` whose first failing assertion changes between roadmap steps now matches the contract assertion's own prefix, which holds both today (masked `InvalidSpec` or unparsed field) and in the intermediate state (admitted / launched / loaded without the gate): the four admission refusals and the plain-VM test, the restart test, the guest walking skeleton, and the `node_config_loader` and `node_configuration` refusal tests (later assertions carry the same prefix).

## Wave: DISTILL / [REF] DISTILL decisions

- **How the preflight receives the class (open item from DESIGN):** the environment variable `OVERDRIVE_METAL_EXECUTION_CLASS` (`ordinary` | `exclusive`); the runner already names it. **An absent or unrecognised value is treated as `exclusive`** (fail closed), so a runner that does not forward it can never admit a virtualized host, and the existing `qualification.rs` test, which sets no class, stays valid. Pinned by `sad_an_absent_execution_class_fails_closed_as_exclusive` and `sad_an_unknown_execution_class_...`.
- **AC-9 as asserted.** The tests assert "a refused deploy writes no intent" (and, for a Service, allocates no VIP); they do not assert "starts no guest", because the admission node composes no VM driver. No intent means no allocation, which is what would start a guest.
- **Review round 2026-11-29.** (1) Sad-path `for` loops over production effects are one test per case, each with its own `expected` text; a case that already holds today (`arch` ordering, the client-side non-boolean refusal) is a GUARD. Loops over pure parser cases (`node_section_parser`, `node_vsock_section_parser`, the spec-field parser) stay and name the failing case in their message. (2) The non-boolean opt-in at the deploy lane moved to the host-pure `nested_virtualization_spec_refusal`. The deploy lane reports any `[job]` or `[service]` parse failure through the flat-spec fall-through in `commands/deploy.rs` ("missing field `id`"), so it cannot say "expected a boolean"; the wording is pinned at the parser (`vm_nested_virtualization_spec_field`) and the CLI tests pin only the client-side `InvalidSpec` refusal. The same fall-through is why the pending admission tests' `expected` text names `invalid job spec: field `toml`` (today's masked cause). (3) The AC-15 test is a text-agreement check, not behaviour (`text_agreement_...`). (4) The exit code is not read through `describe` (`exit_code` is `None` in Phase 1); the guest test and E18 claim state plus console only, and E18 no longer anchors AC-6. (5) The C4a gap is closed: the Job refusal test deploys the refused spec twice.
- **Substrate line:** asserted on stdout plus stderr combined; the script may print it to either, because the runner's combined log carries both.
- **ADR-0048 fixtures for `VmV3`:** authored by DELIVER in the version-bump commit (ADR-0048 step 5-6 requires the new variant and its fixture to land together; the type does not exist). The existing `V1`/`V2` fixtures stay frozen. Before that commit the only observable of the new field is the parser's wire form, covered in `vm_nested_virtualization_spec_field`.
- **`ServeArgs.vsock_ports` is not removed here** (DELIVER's, per the contract's fallout list); the node file's `[vsock]` is observed on the loader's returned `ServerConfig` (an in-process port-level oracle), not on the booted node, because `serve` still has the argument until DELIVER removes it.
- **DELIVER obligation (`[vsock]` through `serve`).** When `ServeArgs.vsock_ports` is removed, a `[vsock]` file value must reach the bound listeners through `serve`; that becomes observable then. No serve-booted test can assert it today: `ServeHandle` exposes no bound-port accessor and adding one is API the contract does not name. DELIVER adds the assertion with the removal (a node file with fixed `[vsock]` ports, read back through the accessor the contract pins for the bound ports). Ruling L-6 (2026-11-29) pins that accessor as `ServeHandle::vsock_ports()` and DELIVER's slice 00 review fix adds it, with `the_vsock_ports_in_the_file_are_the_ports_the_node_bound` (`node_configuration.rs`, guest `cgroup-default`, fixed ports 47201..47203). The placement proof `a_deployed_workloads_allocation_is_placed_on_the_nodes_configured_id` sits beside it.
- **`[dataplane.vip_allocator]` is not asserted** (its parser's own tests exist; the loader's returned `ServerConfig.dataplane` equals the parsed value, per DESIGN's note).

## Wave: DISTILL / [REF] Pre-requisites

- Metal box prepared as in `testing.md`: `cargo xtask metal run -- env OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build`; `cargo xtask metal run -- cargo xtask guest-kit-prepare` (rebuild after this wave: the guest program gained `kvm-probe`); `cargo xtask metal run --exclusive -- cargo xtask kmod-load` (physical-maintenance step, run by the box owner, not for a test).
- Real-guest tests assume the guest kit's workload kernel provides `/dev/kvm` for an opted-in guest (`CONFIG_KVM`, `CONFIG_KVM_AMD` or `CONFIG_KVM_INTEL` to match the host CPU, devtmpfs: ADR-0364 makes it the workload's). Unverified until DELIVER runs the WS: if the kit kernel lacks it the WS fails at `kvm-probe` (exit 70) and the finding goes to the crafter as a fixture gap, not a product defect.
- Nested guest tests need a host whose KVM modules run nested (ADR-0068 § 8; `kvm_amd nested` was read on the AMD box during V-3, and `kvm_intel nested` reads `Y` on the Intel box).

## Wave: DISTILL / [REF] DELIVER activation order

One scenario at a time, removing only the `should_panic` marker, in this order: S00 parsers (`parse_node_section`, `parse_vsock_section`), the loader, `serve` wiring + node id (`node_configuration`), then S01 spec field -> `VmV3` bump (with its fixtures) -> launcher -> WS guest, then S03 gate G-1 (admission file), gate G-2 (restart), then S04 preflight (and `bootstrap.sh` class forwarding, B-3), `testing.md` text last (`text_agreement_the_rules_text_...`).

## Wave: DISTILL / [REF] AT completeness audit

15-item checklist: **14 of 15 pass, COMPLETE**. C1a (empty node file, empty `[node]`), C1b (reserved range edge 1023, `0`, `u32::MAX`; upper edge covered by the property's range only), C2a/b (G-1/G-2 states; withdrawn declaration is the illegal event), C3 (workload count 0/1/2 in the admission files), C4b (n/a), C5a (declaration x opt-in: all four cells exercised), C5b (the opt-in changes nothing for a plain spec: absent == false), C6a (wrong types for every typed key), C6b (each declared error: 409, `VmNestedNotOffered` text, loader error), C7a (missing and non-TOML file), C7b (restart mid-life), C7c (single-actor claim). **Gaps:** C6c (no assertion that the error set is closed): `AT_GAP_IN_DELIVERY_SCOPE`, low severity, left as a documented gap. C4a (a repeated refused deploy refuses identically) was closed 2026-11-29: the Job refusal test deploys the refused spec twice; no `SPECIFICATION_AMBIGUITY` was found, so nothing routes upstream. Telemetry: (.., C6c, 1, LOW).

## Wave: DISTILL / [REF] Blockers

- **B-1 — inner microVM boot (AC-4, second half).** Needs an inner kernel (with virtio and the root device), an inner rootfs and a Cloud Hypervisor binary staged inside the opted-in workload's image, plus a guest-program subcommand that boots it and reports its exit. The artefact source is an open decision (ADR-0364: the guest kernel and its KVM are the workload's; the guest kit's image contains no Cloud Hypervisor). Not written; AC-4's probe half (API 12, create-VM) is covered by the WS test and by E18, and V-4 evidence shows L1 to L3 boots work. **Ruled 2026-11-29 (user): option (a)** — the inner-boot half is dropped from AC-4; no inner-boot fixture, no lane (P-D1 lapses).
- **B-2 — unit tests that cannot compile until the field/variant lands, because adding it is the fallout DESIGN assigns to DELIVER:** (1) the launcher argument vector for plain (byte-identical to today, AC-5) and for opted-in (`--cpus boot=N,nested=on`): `build_confined_command` is private and `VmConfig.nested_virtualization` does not exist; (2) `VmV3::to_payload` carries the bool; (3) `WorkloadIntent::requests_nested_virtualization` over VM off and on; (4) ADR-0048 `VmV3` round-trip proptest and golden fixtures (single-commit rule); (5) `TransitionReason::VmNestedNotOffered` (`From<&DriverStartFailure>` arm, `is_failure`, `human_readable` exact text) and `VmStartFailure::NestedNotOffered`; (6) `VmDriver::start`'s check order (before the claim, after the transport check) with a `SimVmm` (no `create`, no run dir): observable through `Vmm` only with the new constructor parameter. Their behaviour is covered end to end above (G-1 and G-2 acceptance, the WS), but a pure arm is only a unit test of the pinned shape. **Ruled 2026-11-29 (user): option (a)** — the crafter writes these six as per-step unit tests in DELIVER; the `VmV3` round-trip proptest and golden fixtures land in the version-bump commit (ADR-0048 single-commit rule). Reviewers check each is present.
- **B-3 — the runner forwarding of the class.** `infra/metal/bootstrap.sh` builds the remote preflight command with a closed `env` list (`REMOTE_PREFLIGHT_CMD`) that does not include `OVERDRIVE_METAL_EXECUTION_CLASS`. With the fail-closed default above, an ordinary run would keep being refused until DELIVER adds the variable. **Approved 2026-11-29 (user, P-D3):** one pending test asserts the logged remote preflight command carries the class for an ordinary and an exclusive run (`nested_qualification`).

## Wave: DISTILL / [REF] Proposals (unrequested scope considered, not added)

- ~~**P-D1 — an E2E lane for the inner boot.**~~ Lapsed: B-1 was ruled option (a) on 2026-11-29 (the inner-boot half is dropped from AC-4); no lane is added.
- **P-D2 — a seeded `overdrive-sim` invariant for G-2.** **Ruled 2026-11-29 (user): skip.** DESIGN's evidence lane names one; the gate reads a boot-time bool in one synchronous step, so no schedule can change its outcome, and the real-boot restart test (`nested_virtualization_restart`) covers G-2. No invariant is authored.
- **P-D3 — a runner fixture test for the class forwarding (B-3).** **Approved 2026-11-29 (user).** One test, `the_runner_forwards_the_execution_class_to_the_remote_preflight_for_ordinary_and_exclusive_runs` in `xtask/tests/acceptance/metal_run_isolation/nested_qualification.rs`, drives the full `bootstrap.sh --run` over the existing fixture transport (`NativeController`) and asserts the logged remote preflight command carries `OVERDRIVE_METAL_EXECUTION_CLASS=ordinary` for an ordinary run and `=exclusive` for an exclusive one. Pending (`should_panic`) until DELIVER adds the forwarding; no new lane.
- **P-D4 — AC-6 (the image states `nested`):** a statement in ADR-0068 § 8 and an image configuration that lives outside this repository's tests; E18 records `/sys/module/kvm_amd/parameters/nested` at capture as context but does not claim AC-6. No automated test home exists; not added.

## Wave: DISTILL / [REF] Observations on DESIGN

None found wrong. Three points DESIGN left open and this wave pinned or surfaced: (1) the class-passing mechanism (decided above); (2) `bootstrap.sh` must forward the class (B-3; DESIGN's "receives the run's execution class from the runner" did not name the edit); (3) DESIGN's G-2 evidence lane wording (P-D2). The `VmV3` fallout counts in the contract (about 112 files) match HEAD (111 files for `VmInput`).

## Wave: DISTILL / [REF] EDD expectation

`verification/expectations/E18-opted-in-vm-guest-creates-a-vm-and-a-plain-guest-has-no-virtualization/` (README with `- Anchor:` lines to AC-4, AC-5, P-5, ADR-0364 and the journey step; `execution-substrate: native-metal`), indexed in `verification/expectations/INDEX.md`. Status `pending`, uncaptured; capture, runner script and the different-fox review are DELIVER's. It claims only that an opted-in guest creates a VM and that a plain guest on the same node has no `vmx`/`svm` (judged from console text and the allocation's state, not a guest-reported exit code), not the inner boot.
