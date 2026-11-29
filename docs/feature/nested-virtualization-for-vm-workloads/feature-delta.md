# Feature-Delta — nested-virtualization-for-vm-workloads (DISCUSS)

> Source requirement: GH #347 (traceability reference only). Lean density,
> Tier-1 `[REF]` sections only. Produced by Luna (nw-product-owner) on
> 2026-11-29. No DISCOVER or DIVERGE artifacts exist (non-blocking risk; the
> direction comes from the issue and the herdr dev-box research). Slice briefs
> live under `slices/`. SSOT touched: `docs/product/jobs.yaml` (J-OPS-006
> minted), `docs/product/journeys/run-a-vm-workload.yaml` (step 8),
> `docs/product/personas/ana-platform-engineer.yaml` and
> `marcus-platform-verification-engineer.yaml` (trigger + related job).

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

1. **Production does not nest, and an opted-out guest cannot.** `build_confined_command` (`crates/overdrive-host/src/vmm.rs:268`) passes only `--cpus boot=N` (`:277-278`). Cloud Hypervisor clears the VMX bit (Intel) and the SVM bit (AMD) in CPUID unless `nested` is set (`arch/src/x86_64/mod.rs:1233-1245`), and its `CpusConfig.nested` defaults to `false` (`vmm/src/vm_config.rs:98,127`). So today `overdrive serve` + `overdrive deploy` of any VM produces a guest with no VMX/SVM. This confirms the issue's "not yet verified" item: the current launch path does NOT pass the extensions through.
2. **The option exists upstream and the node default already allows it.** CH parses `--cpus nested=on|off` (`vmm/src/config.rs:816,830,913-933`). Linux 7.0 defaults both vendors' `nested` module parameter on (`arch/x86/kvm/vmx/vmx.c:126-127`, `arch/x86/kvm/svm/svm.c:138-140`). So D-8 is a statement the image configuration must make and hold, not a missing capability.
3. **The only nested path today is test tooling.** `write_nested_virt_shim` (`crates/overdrive-testing/src/guest_kit.rs:444-466`) rewrites the VMM's `--cpus` argument for the outer *test* guest; `guest_suite.rs:194-202` loads only `kvm` and `kvm-amd`. The spec parser `VmInput` is `deny_unknown_fields` with fields `command`, `args`, `kernel`, `rootfs`, `volume` (`crates/overdrive-core/src/aggregate/workload_spec.rs:460-461`), so a nested opt-in cannot be declared today.
4. **Placement is capacity only.** `schedule` (`crates/overdrive-core/src/scheduler.rs:53-132`) is a first-fit over free capacity and returns `NoCapacity` or `NoHealthyNode`; it has no label, taint or capability handling. A node-capability model would be new surface (DESIGN question 2).
5. **The guest side has nothing for KVM.** `overdrive-init` has no `/dev/kvm` or `modprobe` handling; the `[vm]` kernel is bring-your-own. ADR-0068 does not mention `kvm`, `kvm_intel`, `kvm_amd` or `nested` (zero matches).
6. **The probe checks three signals, not one.** `infra/metal/native-preflight.sh:19-29` rejects a host when `systemd-detect-virt` is not `none`, when `/proc/cpuinfo` carries the `hypervisor` flag, or when `/sys/hypervisor/type` is non-empty. A nested guest trips all three (Cloud Hypervisor sets the CPUID hypervisor bit). `provision.sh:65-82` repeats the check for the box it provisions. This refines the issue, which names only `systemd-detect-virt`.
7. **The probe lives only on the Metal path.** No Rust under `crates/` or `xtask/` runs `systemd-detect-virt`; the check is shell on `cargo xtask metal run`'s remote side.
8. **The reachable "node cannot nest" states.** An opted-in deploy reaches a node that cannot nest when (a) the node itself runs on a host that does not expose VMX/SVM to it (an Overdrive node in a cloud VM, the herdr box running `serve`, a Lima VM), or (b) the node's KVM module has nested off because the image configuration is wrong. No foreign software mutating a module parameter is assumed (appliance threat model).
9. **Evidence is AMD only.** The Metal box is EPYC (`infra/metal/README.md:302`, `provision.sh:64` prints "AMD-V"), and the nested module list loads `kvm-amd` only. No repo evidence exercises Intel.

## Wave: DISCUSS / [REF] User stories

All stories trace to **J-OPS-006**. Data throughout: Ana deploys `nested-probe.toml`
(a `[job]` + `[vm]` spec carrying the nested opt-in, whose command is a probe that
exits 0 only when `KVM_GET_API_VERSION` returns 12 and `KVM_CREATE_VM` succeeds),
`plain-probe.toml` (the same spec without the opt-in), and `herdr-box.toml` (a
`[service]` + `[vm]` dev box). Marcus works in the `herdr-box` guest.

### US-NV-0 — `overdrive serve` loads the node configuration file (GH #327, folded in 2026-11-29, ruling ND-9)

**Job:** J-OPS-006 (it carries the node's nested declaration; the settings it loads are also ADR-0025/0049/0218's)

**Elevator Pitch:**
- **Before:** Ana writes `[node]`, `[dataplane]` and `[vsock]` settings and `overdrive serve` ignores them: no production path reads the file, so a typo or a bad port is never reported and a setting never applies.
- **After:** `overdrive serve --node-config node.toml` → the node boots with the file's region, dataplane and vsock ports; with `[vsock] beacon_port = 80` the boot is refused and the error names the `[vsock]` section and the `beacon_port` key.
- **Decision enabled:** Ana decides to configure a node in one file and trusts that a refused boot names what to fix.

**Problem:** ADR-0025, ADR-0049 and ADR-0218 define an operator node configuration file and parsers
exist, but `serve` boots on defaults (GH #327). The nested declaration (US-NV-3) has no
production surface until `serve` reads the file.

**Domain Examples:**
1. **Applied:** `node.toml` sets `[node] region = "eu-west-1"` and `[vsock]` ports; the booted node reports that region and those bound ports.
2. **Refused:** `[vsock] beacon_port = 80` (reserved range) refuses boot, naming `[vsock]` and `beacon_port`; nothing is bound.
3. **No file:** `serve` with no `--node-config` and no file at the default location boots on today's defaults.

**UAT Scenarios (BDD):**

```gherkin
Scenario: Settings in the node configuration file take effect
  Given Ana's node.toml sets a region and the three vsock ports
  When Ana runs "overdrive serve --node-config node.toml"
  Then the node boots with that region and those vsock ports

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
- [ ] AC-16: `overdrive serve` reads the node configuration file and applies `[node]`, `[dataplane]` (with `[dataplane.vip_allocator]`) and `[vsock]` through their parsers; a value in the file changes the booted node.
- [ ] AC-17: A malformed or invalid section, or a named file that cannot be read, refuses boot before any boot effect, and the error names the section (and key) or the path.
- [ ] AC-18: No second source sets a value the file sets (the `serve` vsock-port argument is replaced); with no file, defaults are today's.

**Technical Notes:** the file location, the flag and the refusal text are DESIGN's (feature-delta, "Node configuration file"). This story is a precondition of US-NV-1 and US-NV-3, not a nested-virtualization behaviour of its own; it is in the feature because the nested declaration has no other production surface.

### US-NV-1 — An opted-in VM gets a working `/dev/kvm`, and a plain VM does not (walking skeleton)

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** Ana's `herdr-box` reaches Running, but inside it `/dev/kvm` is missing or `KVM_CREATE_VM` fails because the guest CPU has no VMX/SVM; there is no way to ask for it.
- **After:** `overdrive serve`, then `overdrive deploy nested-probe.toml`, then `overdrive workload describe nested-probe` → sees `Terminated: Completed, exit_code 0` reported by the guest agent; `overdrive deploy plain-probe.toml` then `overdrive workload describe plain-probe` → sees a non-zero guest exit.
- **Decision enabled:** Ana decides whether a VM of hers can run its own VMs and that the other VMs on the node are unaffected.

**Problem:** Ana runs a dev box that must build and test a VMM. The guest's
CPU has the virtualization extensions masked, so the guest cannot create a VM.
Today there is no way to declare the need, and the platform cannot tell her the
box is the wrong shape.

**Domain Examples:**
1. **Opted in:** `nested-probe` on the AMD EPYC node deploys, its guest sees `svm` in `/proc/cpuinfo`, the probe opens `/dev/kvm`, reads API version 12, creates a VM, exits 0.
2. **Plain contrast:** `plain-probe` runs on the same node at the same time; its guest cpuinfo carries neither `svm` nor `vmx`, and its probe exits non-zero.
3. **Restart keeps the opt-in:** `nested-probe` is stopped and re-deployed; the fresh instance again passes the probe.

**UAT Scenarios (BDD):**

```gherkin
Scenario: An opted-in VM's guest can create a VM
  Given Ana has run "overdrive serve" on a node whose CPU exposes SVM to the node
  And Ana has run "overdrive deploy nested-probe.toml"
  When the probe in the guest opens /dev/kvm, reads the KVM API version and creates a VM
  Then "overdrive workload describe nested-probe" shows the guest exited 0

Scenario: A VM that did not opt in keeps the current CPU feature set
  Given Ana has run "overdrive deploy plain-probe.toml" on the same node
  When the guest lists its CPU flags
  Then neither "vmx" nor "svm" is present
  And the probe exits non-zero

Scenario: Opted-in and plain VMs run side by side
  Given "nested-probe" and "plain-probe" are both Running on one node
  When each guest lists its CPU flags
  Then only the "nested-probe" guest shows the virtualization flag

Scenario: A restarted opted-in VM still nests
  Given "nested-probe" completed with exit 0
  When Ana re-deploys it and the fresh instance runs
  Then the fresh guest also exits 0
```

**Acceptance Criteria:**
- [ ] AC-1: A VM workload that opts in, deployed through `overdrive serve` + `overdrive deploy <SPEC>`, has a guest whose `/dev/kvm` passes the KVM API and create-VM probe. (D-5, D-7)
- [ ] AC-2: A VM workload that did not opt in has a guest with no VMX/SVM flag and no working `/dev/kvm`; its CPU feature set equals today's. (D-5)
- [ ] AC-3: Both behaviours hold on one node at the same time.
- [ ] AC-4: The node's KVM modules have nested enabled, and ADR-0068's image configuration states it. (D-8)

**Technical Notes:** drives the production composition; no test installs a
CPU flag, module parameter or `/dev/kvm` node that production does not. The spec
field is DESIGN's, so the fixtures name "the opt-in" and no field. The guest kernel for the probe must carry KVM; where it comes from is DESIGN question 3. Evidence limit: AMD only (grounding 9).

### US-NV-2 — A guest runs Cloud Hypervisor and boots a microVM inside itself

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** even if `/dev/kvm` opens, nobody has shown that the inner VMM boots a microVM through the production launch path with a real `[vm]` kernel, so Ana cannot trust the dev box for VMM work.
- **After:** `overdrive deploy nested-vmm.toml` (command: launch Cloud Hypervisor with a tiny kernel and rootfs, exit with the inner guest's exit) then `overdrive workload describe nested-vmm` → sees `Terminated: Completed, exit_code 0`.
- **Decision enabled:** Marcus and Ana decide the dev box can do VM-driver and `vendors/cloud-hypervisor` work, or that it still needs the metal box.

**Problem:** passing the create-VM probe proves the device works, not that a VMM
can run a guest to completion. The existing nested evidence comes from the test
guest kit's kernel and shim (grounding 3), not the production launcher with a
bring-your-own kernel. A silent gap here would send Marcus into the dev box
and fail on his first VMM boot.

**Domain Examples:**
1. **Inner boot:** `nested-vmm` launches CH inside the guest with a 1 vCPU, 128 MiB inner guest; the inner guest's init exits 0; the outer exits 0.
2. **Inner failure is visible:** the inner guest exits 3; the outer exit is 3, not 0 (honesty carries across two boundaries).
3. **Plain contrast:** the same `nested-vmm` command in a VM that did not opt in fails fast with the inner VMM's own error, not a hang.

**UAT Scenarios (BDD):**

```gherkin
Scenario: A guest boots a microVM with its own Cloud Hypervisor
  Given "nested-vmm" opted in and is deployed on the node
  When its command launches Cloud Hypervisor with a 1 vCPU, 128 MiB inner guest and the inner guest exits 0
  Then "overdrive workload describe nested-vmm" shows the guest exited 0

Scenario: An inner guest failure is reported, not hidden
  Given the inner guest is built to exit 3
  When "nested-vmm" runs
  Then "overdrive workload describe nested-vmm" shows the guest exited 3

Scenario: A VM that did not opt in cannot boot an inner microVM
  Given "plain-vmm" is the same workload without the opt-in
  When it runs
  Then it ends non-zero with the inner VMM's error and does not hang
```

**Acceptance Criteria:**
- [ ] AC-5: An opted-in guest runs Cloud Hypervisor and boots a microVM to a reported exit through the production launch path. (D-7)
- [ ] AC-6: The inner guest's exit status is the opted-in workload's exit status in `workload describe`; a failing inner guest is never reported as success.
- [ ] AC-7: A non-opted guest ends non-zero without hanging.

**Technical Notes:** the fixture (inner kernel, rootfs, CH binary in the guest rootfs) is DISTILL's. Prior art (test kit shim, AMD) is evidence, not coverage. One guest level of nesting is exercised; a guest-in-guest-in-guest is not promised.

### US-NV-3 — An opted-in deploy on a node that does not offer nesting is refused with a named cause

*Reworded 2026-11-29 to the user's ruling ND-3 (reject at admission); original text quoted in CA-4 and `design/upstream-changes.md`.*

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
3. **Node that offers:** the same `nested-probe.toml` on a node declaring nested virtualization (the EPYC node) is US-NV-1's happy path.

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

Scenario: The refusal leaves nothing behind and repeats identically
  Given "nested-probe" was refused
  When Ana runs "overdrive deploy nested-probe.toml" again
  Then the same named cause is returned and no guest was started

Scenario: A restart that withdraws the declaration stops admitted opted-in workloads from launching
  Given "nested-probe" was admitted and is Running on a node whose file declared nested virtualization
  And Ana removes the declaration from the node configuration file and restarts the node
  When the node starts
  Then no guest of "nested-probe" is launched
  And "overdrive workload describe nested-probe" shows a failed allocation whose reason names that the node configuration does not declare nested virtualization
  And "plain-probe" on the same node still reaches Running
```

**Acceptance Criteria:**
- [ ] AC-8: On a node whose configuration does not declare nested virtualization, `overdrive deploy` of an opted-in workload is refused at deploy time and the error names the cause.
- [ ] AC-9: Workloads that did not opt in are unaffected on that node.
- [ ] AC-10: A refused deploy writes no intent and starts no guest.
- [ ] AC-19: After a restart whose configuration does not declare nested virtualization, an already-admitted opted-in workload launches no guest and `workload describe` names the cause (ruling ND-8, 2026-11-29).

**Technical Notes:** Phase 1 is single-node; multi-node placement against node nesting support is not in this story (see Scope limitations, P-3). No story defends an opted-in plus confidential-computing combination: no production path produces it today (no platform field exists in `VmConfig`).

### US-NV-4 — The `kvm-tests` lane runs inside a nested guest and says it did

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** Marcus, working in the `herdr-box` guest, runs the `kvm-tests` lane and the preflight aborts with `probe=virtualization`, so every VM-driver test waits for the metal box.
- **After:** run `cargo xtask metal run -- cargo nextest run -p overdrive-cli --features integration-tests,kvm-tests` against the guest as its target → sees the lane's tests start and report results, with the run record stating the substrate is nested; the same command against a virtualized host with no working `/dev/kvm` still refuses before any test runs.
- **Decision enabled:** Marcus decides to iterate on VM-driver work in the dev box, and he can tell a nested iteration run apart from native delivery evidence.

**Problem:** the lane fails closed unless the host is not virtualized, so a
guest with a perfectly working `/dev/kvm` can never run it. That rule exists so
native evidence is honest; the issue asks it to admit nested guests. The risk is
a nested result being mistaken for the native evidence the EDD catalogue and the
benchmarks depend on.

**Domain Examples:**
1. **Nested guest passes:** `herdr-box` (opted in, `/dev/kvm` passes the create-VM probe) runs the lane; the preflight classifies it nested and the tests run.
2. **Virtualized without KVM refuses:** a plain VM without a usable `/dev/kvm` is refused before any test, naming the failed probe.
3. **Native evidence unchanged:** a capture or a benchmark on a virtualized host is still refused, and the metal box's own provisioning still demands a native host.

**UAT Scenarios (BDD):**

```gherkin
Scenario: The lane runs in a nested guest whose /dev/kvm works
  Given "herdr-box" is Running with the nested opt-in and its /dev/kvm passes the create-VM probe
  When Marcus runs the kvm-tests lane against the guest
  Then the lane's tests run and report results
  And the retained run record states that the substrate is nested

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
Declare the VM with the opt-in → Deploy it → The guest creates a VM → The guest boots
a microVM → A node that does not offer nesting says so → The lane runs from the dev box.

| Configure node | Declare | Deploy | Guest creates VM | Guest boots microVM | Node without the declaration | Lane from dev box |
|---|---|---|---|---|---|---|
| `serve` loads the file (US-NV-0) | the opt-in (DESIGN) | `overdrive deploy` (exists) | **probe passes (US-NV-1)** | inner CH boots (US-NV-2) | named refusal (US-NV-3) | nested preflight (US-NV-4) |
| bad section refuses boot (US-NV-0) | | | plain VM unchanged (US-NV-1) | inner failure reported (US-NV-2) | plain VM unaffected; restart withdraws the launch (US-NV-3) | native evidence stays native (US-NV-4) |

| Slice | Stories | Hypothesis | Closes a loop through serve + deploy |
|---|---|---|---|
| 00 serve loads the node configuration | US-NV-0 | The existing section parsers, fed from one file `serve` reads, make an operator's `[node]`, `[dataplane]` and `[vsock]` settings real, and a bad section refuses boot by name. | yes (`serve` is the loop; a set value is observed on the booted node) |
| 01 opted-in guest gets /dev/kvm | US-NV-1 | A launch-time opt-in plus the image configuration gives an opted-in guest a create-VM-capable `/dev/kvm` and leaves every other guest untouched. | yes |
| 02 guest boots a microVM | US-NV-2 | Passing the create-VM probe is not enough; the production launch path with a bring-your-own kernel can also run an inner VMM to a reported exit. | yes |
| 03 node that does not offer nesting says so | US-NV-3 | A node whose file does not declare nesting can refuse honestly, at deploy and at launch, instead of starting a guest with no `/dev/kvm`. | yes |
| 04 the lane runs nested | US-NV-4 | The substrate probe can admit a nested guest with a working `/dev/kvm` without weakening native evidence. | yes (the lane runs in the guest slice 01 produces) |

**Walking skeleton:** slice 01. The feature is brownfield (spec parser, launcher,
deploy and describe exist), so slice 01 is the thin loop. The image-configuration
statement (D-8) lands inside slice 01 as a precursor, not a separate slice. Slice 00 is
the precondition that gives the node's declaration a production surface (it is not a
nested-virtualization behaviour).

### Priority Rationale

0. Slice 00 first (added 2026-11-29, ruling ND-9): the declaration the feature rests on has no production surface until `serve` reads the node file. Value 4 (it also makes `[node]`/`[dataplane]`/`[vsock]` real), urgency 5 (blocks 01 and 03), effort 2.
1. Slice 01 next: the walking skeleton and the issue's core behaviour; nothing else is observable without it. Value 5, urgency 5, effort 3.
2. Slice 02 second: the highest remaining uncertainty (a probe can pass and a real VMM boot still fail through the production kernel); failing here costs least early. Value 5, urgency 4, effort 2.
3. Slice 03 third: honesty on incapable nodes; a correctness hazard for operators but not for the motivating case. Value 4, urgency 3, effort 2.
4. Slice 04 last: it needs a nested guest (01), is more useful once inner boots are proven (02), and carries a rules ruling (O-1). Value 4, urgency 3, effort 2.

All five slices are in the Definition of Done; the ordering is for delivery sequencing.

## Wave: DISCUSS / [REF] Outcome KPIs

Measured at acceptance as pass/fail thresholds from one recorded run per case. No
percentile, rate or cohort claim is made (that would be a benchmark, per
`testing.md`) and no nested performance claim is made.

| KPI | Who | Does what | Target | Measured by | Baseline |
|---|---|---|---|---|---|
| K-NV-1 | A deployed opted-in VM guest | Creates a VM through `/dev/kvm` | probe exits 0 in 1 of 1 recorded run per cohort-free case | Guest-placed run through `serve` + `deploy`, exit read from `workload describe` | 0: VMX/SVM masked, create-VM impossible |
| K-NV-2 | A deployed VM that did not opt in | Keeps its CPU feature set | 0 virtualization flags in its guest; probe non-zero (guardrail) | Same run, contrast workload | Same as today (0) |
| K-NV-3 | An opted-in guest | Boots an inner microVM to a reported exit | inner exit 0 reported as 0; inner exit 3 reported as 3 | Slice 02 run | Not achievable today |
| K-NV-4 | An opted-in deploy on a node that does not declare nested virtualization | Is refused with a named cause | 0 intents written and 0 allocations; cause named in the deploy error; after a restart without the declaration, 0 guests launched for an admitted opted-in workload and the cause named in `describe` | Slice 03 run on a node without the declaration | Would start and fail inside the guest |
| K-NV-0 | `overdrive serve` given a node configuration file | Applies a set value and refuses a bad section by name | a set `[vsock]`/`[node]` value is observed on the booted node; a bad `[vsock]` key refuses boot naming section and key (1 of 1 recorded run per case) | Slice 00 run through `serve` | 0: the file is never read |
| K-NV-5 | Marcus in a nested guest | Runs the `kvm-tests` lane | lane tests start; 0 `probe=virtualization` refusals for a guest with working `/dev/kvm`; 100% of non-native expectation/benchmark runs refused | Slice 04 run | Every run aborts at the virtualization probe |

North star: K-NV-1. Guardrails: K-NV-2 and the native-evidence refusal in K-NV-5.

## Wave: DISCUSS / [REF] Definition of Done

- US-NV-0 to US-NV-4 pass their UAT scenarios through `overdrive serve` + `overdrive deploy`, with no test-installed CPU flag, module parameter, device node or hand-built `ServerConfig` standing in for the node file.
- GH #327 is closed by this feature once slice 00 lands (verified with `gh issue view 327 --comments`).
- A non-opted workload's guest CPU feature set is unchanged (K-NV-2).
- ADR-0068's image configuration states that the node's KVM modules run nested (D-8); the amendment goes through the architect with user approval.
- The `kvm-tests` probe change, `testing.md`, `native-preflight.sh` and `provision.sh` agree (AC-15).
- Operator docs state the opt-in, the node requirement, and every scope limitation with its tracking issue (Scope limitations, once approved).
- Each DESIGN question has a recorded ruling before DISTILL.
- One EDD expectation (approved, P-5) is authored in DISTILL, captured on the metal box against the built binary (an opted-in VM's guest creates a VM; a plain VM's guest has no VMX/SVM), and reviewed by a different agent.

## Wave: DISCUSS / [REF] Out of scope

- The persistent volume, the operator tunnel and guest resolver work (other herdr gaps).
- Confidential computing (#346) and a Firecracker migration (#305): neither is built, so no behaviour here defends their combination with nested.
- A kernel-matrix nested harness for CI (#152): different concern (CI tooling).
- Image factory contents (#259): only the guest kernel's KVM needs are asked of DESIGN.
- Any claim about nested performance.

## Wave: DISCUSS / [REF] Walking-skeleton strategy

Depends (brownfield). Slice 01 is the thin loop: `overdrive serve`, then
`overdrive deploy` of one opted-in VM and one plain VM, then the guest probe's exit
read through `workload describe`. Slices 02 to 04 each close their own loop through
the same entry points.

## Wave: DISCUSS / [REF] Driving ports

- `overdrive serve` (composition root, reading the node configuration file named by `--node-config`; slice 00) and `overdrive deploy <SPEC>`; `overdrive workload describe <id>` as the read surface.
- The guest's own `/dev/kvm` and CPU flags, driven by the workload's command.
- `cargo xtask metal run -- …` for US-NV-4 (the lane's driving surface).
- Not driving ports: the launcher's command line, the scheduler function, the preflight script's internals.

## Wave: DISCUSS / [REF] Pre-requisites

- Shipped: the Cloud Hypervisor VM driver and `[vm]` spec (GH #42 baseline), `overdrive deploy` and `workload describe`, the guest agent's exit reporting over vsock, the metal run grammar.
- A guest kernel with KVM for the probe fixture (DESIGN question 3; DISTILL fixture).
- A node whose CPU exposes SVM or VMX to the node (true on the metal box, AMD EPYC); an incapable node for US-NV-3 (Lima or the herdr box).
- The Cloud Hypervisor fork already accepts `--cpus nested=on` (upstream; the fork-only commits do not touch it).

## Wave: DISCUSS / [REF] Questions for DESIGN

All priorities (P1 and P2) are in scope for DESIGN. None is decided here.

**P1**
1. **Spec surface** for the opt-in: shape and name on the `[vm]` driver config, its type, and how it flows to the launch (`VmInput` is `deny_unknown_fields`; the validated `Vm`/`VmConfig` have no field).
2. **Capability and placement:** is "can nest" a node capability that placement must respect, or a launch-time check on the local node (Phase 1 is single node)? Where is it checked (admission or launch), what failure kind does it project, and how does the node learn its own state (for example the effective `nested` module parameter)? Any new gate needs the Lifecycle Gate Ownership section.
3. **Guest kernel and image:** which kernel options and modules the guest needs (`kvm`, `kvm_amd`/`kvm_intel`), who creates `/dev/kvm`, and who reports a bring-your-own kernel without KVM (the platform or the workload). Relates to #259.
4. **Security impact against #258:** what the opt-in widens (the guest drives the host's KVM through its own VMM), what the default-off opt-in already contains, and what the hardening checklist's device-node exposure review must now say. Appliance threat model: tenant workload code is in scope; foreign host software and root compromise are not.
5. **Image configuration (D-8):** how ADR-0068 states and holds nested enabled (the Linux 7.0 default is already on for both vendors), modules versus built-in, and how a wrong configuration shows up.

**P2**
6. **Launcher:** passes nested to the VMM only for opted-in guests; vendor handling; whether it affects other features that read CPU state.
7. **Probe contract:** which of the three signals a nested guest may fail, what "working `/dev/kvm`" means, and how a nested run is distinguished in the retained record.
8. **Rules text:** the `testing.md` wording; whether `provision.sh` keeps demanding a native host for the box it provisions.
9. **Interactions:** #346 (possibly mutually exclusive) and #305 (nested differs by VMM); informational only until those features exist.
10. **Intel:** how acceptance covers a vendor no repo evidence exercises.
11. **Formal protocol model:** this feature adds no concurrent or crash-sensitive protocol; DISCUSS records `Not applicable`. DESIGN confirms.

## Wave: DISCUSS / [REF] User rulings (2026-11-29)

- **O-1 — nested runs are not delivery evidence.** A nested-guest `kvm-tests` run is iteration signal. EDD captures and benchmarks stay on a native host (ADR-0325, guest-benchmark-substrate D9). AC-13 and AC-14 rest on this.
- **P-5 — one EDD expectation: approved.** See Definition of Done.
- **P-1 — Intel is untested.** Acceptance evidence is AMD only (the metal box is EPYC). The feature stays vendor-neutral; the operator docs state the evidence limit. No issue.
- **P-2 — x86_64 only.** Recorded on #302 (aarch64 microVM launch) by comment.
- **P-3 — no multi-node placement by nesting capability.** An issue is filed once DESIGN fixes the capability model, so it describes the platform's chosen direction.
- **P-4 — confidential computing vs nested.** Recorded on #346 by comment; no story here.
- **P-6 — dropped.** An in-guest execution mode for repo tooling is not part of this feature.
- **P-7 — one nesting level.** A property of the mechanism, not a scope limitation. No issue.

## Wave: DISCUSS / [REF] DoR validation (9 items plus J and E)

| # | Item | Status | Evidence |
|---|---|---|---|
| 1 | Problem statement in domain language | PASS | Each story opens from Ana's or Marcus's observed symptom (no `/dev/kvm`, abort at `probe=virtualization`) |
| 2 | Persona with specific characteristics | PASS | Ana Moreno (dev-box operator), Marcus (works in the box, runs the lane) |
| 3 | 3+ domain examples with real data | PASS | Three per story: `nested-probe`, `plain-probe`, `nested-vmm`, `herdr-box` on the EPYC node |
| 4 | UAT in Given/When/Then (3-7) | PASS | 4, 3, 3, 4 scenarios |
| 5 | AC derived from UAT | PASS | AC-1..15 map to scenarios |
| 6 | Right-sized | PASS | Each story one behaviour; estimated 1-3 days each |
| 7 | Technical notes | PASS | Per-story notes; grounding findings; Questions for DESIGN |
| 8 | Dependencies resolved or tracked | PASS | No open dependency blocks DISCUSS. O-1 and the proposals are ruled (User rulings) |
| 9 | Outcome KPIs with targets | PASS | K-NV-1..5, pass/fail at acceptance, no performance claim |
| J | `job_id` traceability | PASS | J-OPS-006 minted in `jobs.yaml` |
| E | Elevator Pitch on every story | PASS | All four carry Before/After/Decision enabled with real entry points |

## Wave: DISCUSS / [REF] Scope Assessment result

**PASS (borderline), re-checked 2026-11-29 after folding in #327** — 5 stories, 5 to 6
contexts touched across the feature (core spec, host launcher, node configuration and its
file loading, admission, image configuration, test tooling) but at most 3 per slice,
1 production composition, 5 slices, estimated 8 to 10 days. One oversize signal clearly
fires (more than 3 contexts across the feature). The second ("independent outcomes that
could ship separately") now partly fires: slice 00 (`serve` loads the file) is valuable
on its own and could ship as #327 alone. It stays in because slices 01 and 03 have no
production surface for the declaration without it (user ruling ND-9); a split into #327
first and the nested slices second is cheap if the user prefers it. No split proposed.

## Wave: DISCUSS / [REF] Wave decisions summary

- Job: minted J-OPS-006 (distinct progress and failure mode).
- Journey: extended `run-a-vm-workload.yaml` with step 8 (actor, lifecycle lens and VM guest context match).
- Persona: extended Ana and Marcus (no new persona).
- Slicing: 4 slices; the inner boot before the refusal path because it carries the most uncertainty; the lane last because it depends on a nested guest.
- Findings that refine the issue: the launch path does not pass VMX/SVM (verified); the probe checks three signals; the probe is shell on the Metal path only; placement is capacity-only; the evidence is AMD only.
- Constraints: no mutation testing (D-10); no spec field, capability model or security posture pinned (D-11).
- Risks: no DIVERGE artifacts; nested evidence so far is from the test guest kit, not the production launcher.
- Proposals were ruled by the user on 2026-11-29 (User rulings).

---

# DESIGN

> Status: **user rulings recorded 2026-11-29 (including the second set, ND-8 and ND-9); the revised design awaits independent DESIGN review.**
> Rulings: ND-1 approved; ND-2 and ND-3 rejected and redesigned (below); ND-4, ND-5, ND-6 approved; ND-8 and ND-9 ruled. No decision is open for the user.
> Contract-shaping validation items V-1 to V-4 ran on the metal box on 2026-11-29 and all held. Author: Morgan
> (nw-solution-architect), 2026-11-29, propose mode, application scope, all priorities (P1 + P2), revised the same day to the user's
> rulings. ADRs 0364, 0365, 0366, 0368 and 0369 are Accepted (user, 2026-11-29); the image requirement is ADR-0068 § 8 (ADR-0367 is
> merged into it and does not exist); ADR-0370 (serve loads the node configuration file) is Accepted under the user's ND-9 ruling. Each ADR records one decision; the exact contracts are here.

### User rulings, 2026-11-29

| ID | Ruling |
|---|---|
| ND-1 (a) | Approved: `[vm] nested_virtualization` bool, default false (ADR-0364). |
| ND-2 | **Rejected** the new `Vmm` port method probing `KVM_GET_SUPPORTED_CPUID`: "why would this need a new port? the node configuration itself should determine if it supports nested virtualization or not." Redesigned: the node configuration is the SSOT (ADR-0365). |
| ND-3 | **Rejected** the `VmDriver::start` refusal. Ruling: reject at admission, when the node configuration does not declare nested support (ADR-0366). |
| ND-4 (a) | Approved. The image requirement and its relation to the node configuration live in ADR-0068 § 8 (amended 2026-11-29); ADR-0367 is merged into it, so there is one home. |
| ND-5 (a) | Approved (ADR-0368, metal runner). |
| ND-6 (a) | Approved (ADR-0369, the workload owns its guest kernel and `/dev/kvm`). |
| ND-9 (1) | Ruled 2026-11-29: **no serve flag; the declaration lives in the node configuration file** (`[node] nested_virtualization`, ADR-0025). `--nested-virtualization` is deleted from the contract. GH #327 is **folded into this feature as slice 0**: `overdrive serve` loads the node TOML and applies `[node]`, `[dataplane]` and `[vsock]` through the existing parsers, refusing boot on a malformed section. This feature closes #327 (ADR-0370; file contract below). |
| ND-8 (2) | Ruled 2026-11-29: the node config is read at boot, so withdrawing the declaration takes a restart. On startup the node does not launch admitted opted-in workloads when its config does not offer nesting; new deploys are still refused at admission (409). Minimal mechanism on the existing start path and failure reporting (gate G-2, ADR-0366). |
| P-3, S-3 | Approved and created: P-3 is #389, S-3 is #390 (2026-11-29). |

## Wave: DESIGN / [REF] Reading checklist

- ✓ `docs/feature/nested-virtualization-for-vm-workloads/feature-delta.md` (DISCUSS, whole), slice briefs not re-read
- ✓ ADR-0068 (whole; § 8 added 2026-11-29), ADR-0082 (header and D2.2 only), ADR-0355 (decision), ADR-0325 (nested lines only)
- ✓ `crates/overdrive-host/src/vmm.rs` (`build_confined_command` 268-317, `probe` 375-387, `probe_kvm_reachable` 988-998), `crates/overdrive-core/src/traits/vmm.rs` (`probe` contract, `VmmError`, `VmmProbeError`), `crates/overdrive-core/src/vm/config.rs` (`VmConfig` 889-905), `crates/overdrive-core/src/aggregate/mod.rs` (`VmV1`/`VmV2`, `VmInput`, `to_payload`), `crates/overdrive-core/src/aggregate/workload_spec.rs` (`VmInput` 461), `crates/overdrive-core/src/transition_reason.rs` (start-time causes 231-276), `crates/overdrive-control-plane/src/lib.rs` (`compose_vm_driver` 3631-3710), `crates/overdrive-core/src/scheduler.rs` (`schedule`), `crates/overdrive-testing/src/guest_kit.rs` (shim 439-466, use 750-757), `infra/metal/native-preflight.sh` (whole)
- ✓ Revision (2026-11-29): `crates/overdrive-control-plane/src/lib.rs` (`ServerConfig` 834-944), `crates/overdrive-worker/src/node_health.rs` (`NodeConfig` 102-127), `crates/overdrive-control-plane/src/handlers.rs` (`submit_workload` 294-470), `crates/overdrive-control-plane/src/error.rs` (`ControlPlaneError`, `GatewayDisabled`, `to_response` 898-1000), `crates/overdrive-cli/src/commands/serve.rs` (`ServeArgs`, gateway flags), `crates/overdrive-cli/src/http_client.rs` (`CliError::HttpStatus`)
- ⊘ GH #267 (per-node component enablement) and #258: no shell in the revision dispatch. #267's direction (explicit enablement in node configuration instead of implicit capability inference; open, no comments) is taken from `docs/research/gateway/public-ingress-gateway-minimum-comprehensive-research.md:299` and `error.rs:723-724`; #258's open items are the orchestrator's summary. The orchestrator confirms both with `gh issue view <N> --comments`.
- ✓ `vendors/linux` @ v7.0: `arch/x86/kvm/svm/svm.c:139-140,5320-5321,5445`, `arch/x86/kvm/vmx/vmx.c:126-127,8194-8195`, `arch/x86/kvm/cpuid.c:857,1103`
- ✓ `vendors/cloud-hypervisor` (fork): `arch/src/x86_64/mod.rs:1233-1245`, `vmm/src/vm_config.rs:98,127`, `vmm/src/config.rs:816,830,913-933`, `vmm/src/acpi.rs:1143`
- ◐ `vm_driver.rs` `start` body (only the `VmConfig` construction 1563-1633 read); `provision.sh`, `testing.md` § native host (read through the DISCUSS delta and the preflight script, not re-read)
- ⊘ GH #347 / #258 / #346 / #305 / #152 bodies: no shell in this dispatch; DISCUSS summaries are the source. `gh issue list --state all --search` for duplicates was not run (see Scope limitations)
- ⊘ `docs/research/platform/herdr-dev-environment-in-microvm-research.md`: not re-read; DISCUSS quotes it
- ⊘ Vendored Cloud Hypervisor `--cpus nested` runtime behaviour on a host with nested off: **not read in source, measured in V-2**

## Wave: DESIGN / [REF] Changed Assumptions

These contradict DISCUSS text. Each is grounded in source, and each needs the user's acknowledgement with the decisions.

1. **CA-1. US-NV-3's example "a Lima VM / the herdr box without VMX/SVM" cannot reach a Running plain VM, and the "cannot nest" state is now the node configuration's declaration.** DISCUSS grounding 8(a), US-NV-3 domain examples 1-2 and AC-9 assume a node that cannot nest but still runs plain VMs. `compose_vm_driver` runs `vmm.probe()` unconditionally (`crates/overdrive-control-plane/src/lib.rs:3658-3668`), and the probe opens `/dev/kvm` (`vmm.rs:988-998`). A node whose host exposes no VMX/SVM has no `/dev/kvm`: the probe fails, the VM driver is `Refused` or `NotAvailable` (`:3663-3667`), and no VM, plain or opted-in, runs there; the node declaration is moot on such a node. Under the user's ruling the refusing state is a node whose configuration does not declare nested support (the default), which is a real, reachable production state on a node that runs plain VMs. **The DISTILL fixture for the refusing case is a node configuration file that does not declare nesting** (no `[node] nested_virtualization`, or `false`), loaded by `serve --node-config`; not a guest with `kvm_amd nested=0` and not a Lima VM. The positive fixtures declare `[node] nested_virtualization = true` on a node whose kernel has `nested` on (the 7.0 default). Quoted superseded text: "A node that is itself a VM ... may not receive VMX/SVM, so an opted-in guest there would boot without `/dev/kvm`" (US-NV-3 Problem).
2. **CA-2. AC-11 stands (V-4 held).** The lane run from the dev box (an L1 guest) boots its own test guests (L2, `nested=on`; the kit now sets it on `VmConfig`, `guest_kit.rs:750-757`), which in turn run workload VMs (L3). V-4 booted L1 to L2 to L3 and exited 0, so ND-7 resolved without narrowing. Ruling P-7 ("one nesting level") still bounds what the opt-in promises.
3. **CA-3. "Typed probe results" for the lane (D-9) are the preflight's stable `probe=` diagnostics plus one `substrate=` line, not Rust types.** The probe is shell on the Metal path only (DISCUSS grounding 7); no Rust runs it. Nothing in this design moves it into Rust.

4. **CA-4. US-NV-3 now ends in a refused deploy, not a failed allocation (user ruling ND-3, 2026-11-29).** Quoted superseded text: AC-8 "On a node that cannot provide nested virtualization, an opted-in workload does not reach Running, and `workload describe` names the cause"; AC-10 "No guest is started that was asked to nest and cannot"; elevator pitch "`overdrive workload describe nested-probe` → sees a failed allocation whose reason names that the node cannot provide nested virtualization, never `Running`"; K-NV-4 "0 allocations reach Running; cause named in `describe`". New wording (applied in place in the US-NV-3 section above, also recorded in `design/upstream-changes.md`): `overdrive deploy nested-probe.toml` is **refused** with a named cause; no intent is written, so there is no allocation and `workload describe` reports the workload as unknown (not found). K-NV-4: "0 intents written and 0 allocations for an opted-in deploy on a node that does not declare nesting; refusal names the cause". The named cause is read from the deploy command's error, not from `describe`.
5. **CA-5. The node fact is declared, not measured.** DISCUSS question 2 asked "how does the node learn its own state (for example the effective `nested` module parameter)". Ruling: the node configuration declares it and nothing probes the kernel (ADR-0365). DISCUSS grounding 8(b) ("the node's KVM module has nested off because the image configuration is wrong") is no longer a state the platform detects; ADR-0068 § 8 makes it unreachable on an Overdrive node, and the off-appliance residue is a stated exposure (§ "Node configuration contract").

6. **CA-6. A DISCUSS slice is added and US-NV-3 gains a launch outcome (user rulings ND-9 and ND-8, 2026-11-29).** The DISCUSS text had four slices and no loader: the declaration's production surface was assumed to be `serve`. The rulings add slice 00 / US-NV-0 (AC-16 to AC-18, K-NV-0), a restart scenario and AC-19 in US-NV-3, and move the slice-01 and slice-03 dependency onto slice 00. Quoted superseded text (revision of the same day): "`overdrive serve --nested-virtualization` (a boolean flag; absent is `NotOffered`)". Recorded in `design/upstream-changes.md`.

DISCUSS question 11 (Formal protocol model) is confirmed `Not applicable` below.

## Wave: DESIGN / [REF] DDD list

No new aggregate, entity or bounded context. Existing contexts touched:

| Context | Change |
|---|---|
| Workload intent (`overdrive-core::aggregate`) | `Vm` gains one input, the opt-in (persisted input, not derived state). |
| VM launch (`overdrive-core::vm`, `overdrive-host`) | Two value objects: `NestedRequest` (what the workload asked) and `NestedSupport` (what this node's configuration declares it offers), plus the pure admission check over them. No port. |
| Node configuration (`overdrive-worker::NodeConfig`, `overdrive-cli` serve surface) | One declared field, `nested_virtualization: NestedSupport`, read from `[node]`. |
| Node configuration file (`overdrive-cli` serve, section parsers in `overdrive-worker` and `overdrive-control-plane`) | `serve` reads the file and applies `[node]`, `[dataplane]`, `[vsock]` through the parsers; two new section parsers (`[node]`, `[vsock]`). No new aggregate. |
| Deploy admission (`overdrive-control-plane` `submit_workload`, `ControlPlaneError`) | One refusal. |
| VM start (`VmDriver::start`, `VmStartFailure`, `TransitionReason`) | One launch refusal (ND-8): one start-failure cause and its transition reason. |
| Metal runner (shell, `infra/metal`) | A substrate classification of the run. |

Ubiquitous language: **nested virtualization opt-in** (spec word `nested_virtualization`), **node nested support** (`Offered` / `NotOffered`, declared by the node configuration). "Capability" is not used as a placement term: P-3 is tracked separately, so no node-capability aggregate exists. The only start-time addition is the ND-8 cause (`VmStartFailure::NestedNotOffered`, `TransitionReason::VmNestedNotOffered`); there is no `Vmm` change.

## Wave: DESIGN / [REF] Component decomposition and C4

Style: the existing modular monolith with ports-and-adapters (ADR-0003, ADR-0082). No new crate, no new reconciler, no new observation row, no new dependency on an external service. Enforcement: the existing `cargo xtask dst-lint` keeps `overdrive-core` pure (the gate and the value objects live in core and do no I/O); the rest is covered by existing tooling. No new lint is proposed.

```mermaid
C4Context
  title System Context — nested virtualization for VM workloads
  Person(ana, "Ana, operator", "Deploys VM workloads")
  System(node, "Overdrive node", "overdrive serve, runs VM workloads in Cloud Hypervisor guests")
  System_Ext(ch, "Cloud Hypervisor fork", "The only VMM; hides or passes VMX/SVM to the guest CPU")
  System_Ext(kvm, "Linux 7.0 KVM", "Host kernel; the image runs it with nested on, so it offers VMX/SVM to guests")
  Rel(ana, node, "deploys a VM spec carrying the nested opt-in to")
  Rel(node, ana, "refuses an opted-in deploy when the node does not declare nesting, to")
  Rel(node, ch, "launches with nested=on for opted-in guests through")
  Rel(ch, kvm, "runs guest vCPUs on")
```

```mermaid
C4Container
  title Container view — the opt-in from deploy to launch
  Person(ana, "Ana")
  Container(cli, "overdrive-cli", "Rust", "serve (reads the node configuration file), deploy <SPEC>, workload describe")
  ContainerDb(nodefile, "Node configuration file", "TOML", "[node], [dataplane], [vsock]; operator-owned, read at boot")
  Container(cp, "overdrive-control-plane", "Rust", "Admission: parses the spec, refuses an opted-in spec when the node does not declare nesting, then persists it")
  Container(core, "overdrive-core", "Rust", "Spec types, NestedRequest, NestedSupport, pure admission check")
  Container(worker, "overdrive-worker", "Rust", "NodeConfig carries the declared nested support; VmDriver builds VmConfig and refuses an opted-in launch the node does not offer")
  Container(host, "overdrive-host CloudHypervisorVmm", "Rust", "Renders --cpus ...,nested=on for opted-in guests")
  Container(guest, "VM guest", "BYO kernel + rootfs", "Runs its own VMM when nested")
  Rel(ana, cli, "runs serve, deploy and describe through")
  Rel(cli, nodefile, "reads the node's declaration and settings from, at serve")
  Rel(cli, cp, "submits the spec to, and hands the parsed node configuration at serve to")
  Rel(cp, core, "validates the spec and checks the opt-in against the declaration with")
  Rel(cp, worker, "reads the declared NestedSupport from")
  Rel(worker, host, "creates the VMM through")
  Rel(host, guest, "boots with a CPU that may carry VMX/SVM")
```

## Wave: DESIGN / [REF] Driving ports and driven ports

**Driving (unchanged set):** `overdrive serve` (composition root), `overdrive deploy <SPEC>`, `overdrive workload describe <id>`, and for US-NV-4 `cargo xtask metal run -- …`. Nothing here is a new driving port.

**Driven ports:**

| Port | Adapter | Change |
|---|---|---|
| `Vmm` (`overdrive-core::traits::vmm`) | `CloudHypervisorVmm` (host), `SimVmm` (sim) | **No new method.** `create` takes the opt-in through `VmConfig`. |

There is no new driven port: the declared node fact comes from configuration, not from a driven adapter. The driving side gains one input (the `serve --node-config` file, which replaces the `ServeArgs` vsock-port argument) and one refusal (`POST /v1/workloads`). The start path gains one refusal inside `VmDriver::start`, before it touches any resource (G-2).

External integrations: none (no third-party API). No contract-test annotation is needed. The Cloud Hypervisor fork is vendored and pinned (ADR-0161); its `--cpus nested=on` option is upstream and unchanged by the fork.

## Wave: DESIGN / [REF] Technology choices

No new dependency. Licences: unchanged (Cloud Hypervisor Apache-2.0/BSD-3).

## Wave: DESIGN / [REF] Decisions

| ID | Decision | ADR | Status |
|---|---|---|---|
| ND-1 | The opt-in is `nested_virtualization = true` in `[vm]`: default off, persisted workload intent, realized only as `--cpus boot=N,nested=on` for that workload. | ADR-0364 | Accepted (user, 2026-11-29) |
| ND-2 | The node configuration declares whether the node offers nested virtualization; the declaration is the SSOT. No port, no probe. On an Overdrive node it cannot disagree with the kernel because the image writes both. | ADR-0365 | Accepted (user, 2026-11-29): the user's redirect; the contract below is the design's resolution |
| ND-3 | `overdrive deploy` of an opted-in spec is refused at admission (HTTP 409, typed error) when the node configuration does not declare nested support. No placement capability. (The launch check is the ND-8 backstop only.) | ADR-0366 | Accepted (user, 2026-11-29): the user's ruling; the contract below is the design's resolution |
| ND-4 | The image runs KVM with `nested` on, never sets `nested=0`, and ships `serve` with nested declared offered. Carried by ADR-0068 § 8 (amended 2026-11-29); the separate ADR-0367 is merged into it, so there is one home. | ADR-0068 § 8 | Accepted (user, 2026-11-29) |
| ND-5 | The metal runner admits a virtualized host for ordinary runs when its KVM works, records `substrate=virtualized`, and keeps exclusive runs (captures, benchmarks, maintenance) native-only. | ADR-0368 | Accepted (user, 2026-11-29) |
| ND-6 | The guest kernel and its `/dev/kvm` are the workload's: the platform ships no KVM in the guest, does not inspect a BYO kernel, and adds nothing to `overdrive-init`. | ADR-0369 | Accepted (user, 2026-11-29) |
| ND-7 | AC-11 narrows if an L3 workload VM cannot run in the dev box. | none (acceptance scope) | Resolved: V-4 held, AC-11 stands |
| ND-8 | A withdrawn declaration takes effect at the next node start: `VmDriver::start` refuses an opted-in launch when the node configuration does not offer nesting, with the named cause `VmNestedNotOffered`, through the existing failed-start path. | ADR-0366 | Accepted (user ruling, 2026-11-29) |
| ND-9 | `overdrive serve` loads the node configuration file named by `--node-config` (default `/etc/overdrive/node.toml`) and applies `[node]`, `[dataplane]`, `[vsock]`; the declaration is `[node] nested_virtualization`; no per-setting flag; the `ServeArgs` vsock-port argument is replaced by the file. Closes GH #327. | ADR-0370 | Accepted (user ruling, 2026-11-29, ND-9); the file path flag was the user's stated direction, and the location, flag name and default path are details within that ruling |

Rejected alternatives are recorded in each ADR. Benchmarking competing mechanisms: **not needed**. No choice here turns on a cost property (`nested=on` costs nothing for guests that do not run VMs; the declaration is read at boot and at admission); the choices turn on correctness and on one source of truth for the node's fact.

**ND-8, ruled by the user 2026-11-29.** The opt-in is persisted workload intent and the declaration is read at boot, so withdrawing the declaration takes a restart. Alternatives weighed: launching admitted workloads anyway (the guest nests while the node says it offers nothing); the launcher silently dropping `nested=on` (a fallback that hides the mismatch, rejected by design.md "A fallback is a design defect"); a new reconciler or sweep that stops admitted workloads (a second policy, more mechanism). Chosen: the one pure check at the start path (G-2), reusing the failed-start recording and the `describe` rendering. Bound: it applies to launches after the restart; a guest already running when the node is restarted is reclaimed at boot like any guest (ADR-0218 NO-SURVIVE), so none survives to keep nesting.

## Wave: DESIGN / [REF] Reuse Analysis

| Existing component | Overlap | Action | Contract shape, universe, assertion mechanism |
|---|---|---|---|
| `Vmm` trait + `CloudHypervisorVmm` (`traits/vmm.rs`, `host/vmm.rs`) | launch | **EXTEND** the `--cpus` rendering only. The trait is unchanged: no new method, no new probe error | `--cpus` rendering: pure over `VmConfig`; assert on the rendered argument vector. |
| `probe_kvm_reachable` (`vmm.rs:988`), `compose_vm_driver` | "KVM is usable"; boot composition | **REUSE** the probe AS-IS; **EXTEND** `compose_vm_driver` to pass the declaration to `VmDriver` | value pass-through, pure. |
| `VmConfig` (`vm/config.rs:889`) | launch value | **EXTEND**: one field | transient value, pure. |
| Spec types: `workload_spec::VmInput` (:461), `aggregate::VmInput` (:1190), `VmV2`, `VmPayload`, `to_payload` | opt-in carrier | **EXTEND** with a persisted version bump (ADR-0048 procedure) | persisted input; round-trip proptest + golden fixture per `testing.md`. |
| `overdrive_worker::NodeConfig` (`node_health.rs:102`), `ServerConfig.node` (`lib.rs:877`) | the node configuration (`[node]` block, ADR-0025) | **EXTEND**: one field, the declaration; **ADD** `parse_node_section` beside it (no `[node]` parser exists) | pure value, default `NotOffered`; the parser is pure over `&str`; assert by parsing text and by constructing the config. |
| `parse_dataplane_section` (`dataplane_config.rs:120`), `parse_vip_allocator_section` (`vip_allocator_config.rs:161`) | `[dataplane]`, `[dataplane.vip_allocator]` (ADR-0049) | **REUSE AS-IS**: `serve` becomes their first production caller | pure over `&str`; assert by parsing text (existing tests). |
| `NodeVsockPortConfig` and its validating constructor (`overdrive-core::guest_transport`), `ServerConfig.vsock_ports` | `[vsock]` (ADR-0218) | **REUSE** the constructor and the field; **ADD** `parse_vsock_section` in the control-plane beside the other section parsers | pure over `&str`; validation is the existing constructor's. |
| `ServeArgs` / `Serve` clap variant (`cli.rs:81`, `commands/serve.rs`) | operator surface of the node configuration | **EXTEND**: `node_config: Option<PathBuf>` and `--node-config`; **REMOVE** `ServeArgs.vsock_ports` (one source per value). No nested flag | the file read is the shell; the parsers are the pure core. Refusal precedes every boot effect: assert by booting with a bad file and observing no bind and no store open. |
| `VmDriver::start` (`overdrive-worker`), `VmStartFailure` (`traits/driver.rs:167`), `TransitionReason` / `From<&DriverStartFailure>` / `is_failure` / `human_readable` (`transition_reason.rs`) | start-time refusal with a named cause (ND-8) | **EXTEND**: one start-failure variant, one reason variant, one arm in each total match | the decision is the pure `admit`; `start` is the shell. Assert on the failed row's `reason` through the production start path, and that nothing was claimed or spawned. |
| `AppState` (`lib.rs`) | what handlers read | **EXTEND**: one required field, the declared `NestedSupport`, filled from `config.node` in `run_server` | value, no default; handler is a read-only consumer (capability injection: the handler sees a value, not `ServerConfig`). |
| `handlers::submit_workload` (`handlers.rs:294`), `ControlPlaneError` / `to_response` (`error.rs`) | admission | **EXTEND**: one check after validation, one variant, one `to_response` arm | the check is a pure core function over `(NestedRequest, NestedSupport)`; the handler is the shell. Refusal writes nothing: assert by reading the store and the allocator after the refused deploy. |
| `CliError::HttpStatus` rendering | operator-visible error | **REUSE AS-IS**: the 409 body renders through the existing path | n/a |
| `classify_vmm_error` / `VmHostLayout` / `SimVmm` / the action shim's failed-start recording | start-time causes | **REUSE AS-IS** (the ND-8 cause rides the existing start-failure recording; see the `VmDriver::start` row) | n/a |
| `scheduler::schedule` | placement | **REUSE AS-IS** (no change; P-3 is tracked separately) | n/a |
| `write_nested_virt_shim` (`guest_kit.rs:439-466`) and its use (`:750-757`) | appends `,nested=on` to `--cpus` by wrapping the VMM binary | **REPLACE**: the kit sets the opt-in on the `VmConfig` it already passes to `CloudHypervisorVmm::create`; the shim, its staging and its tests are deleted in the same change (deletion discipline). This also makes the kit exercise the production rendering. | n/a |
| `overdrive-init` | guest PID 1 | **REUSE AS-IS** (ND-6) | n/a |
| `native-preflight.sh`, `provision.sh`, `testing.md` § native host | substrate probe | **EXTEND** the preflight and the rules text; `provision.sh` keeps demanding native (the box it provisions is the evidence host; only its comment is checked for agreement, AC-15) | stable `probe=` names; one new `substrate=` line. |

Only two functions are new, each with no existing alternative: the `[node]` and `[vsock]` section parsers (none exists today). No new crate, port, reconciler or row.

## Wave: DESIGN / [REF] Interface contract

Pinned here; ADRs link to it and carry no signatures. Internal structure not listed is the crafter's.

### Spec field (Q1)

```toml
[vm]
command = "…"
nested_virtualization = true   # optional boolean; absent is the same as false
```

- Wire (JSON, both `workload_spec::VmInput` and `aggregate::VmInput`): `nested_virtualization: bool`, `#[serde(default)]`, omitted when `false`. `deny_unknown_fields` stays. A non-boolean value is a parse error.
- Persisted: `Vm` becomes `VmV3` (adds `nested_virtualization: bool`) and every enclosing versioned type forks per ADR-0048's version-bump procedure (`WorkloadDriver`, the workload aggregates, the intent envelope; golden fixtures for `V2` frozen). The upgrade path for existing redb files is the greenfield single-cut (`development.md` § rkyv schema evolution). A consequence worth knowing: a workload's `spec_digest` is a hash of the archived latest form, so it changes across the bump for every workload; the greenfield path (delete the file) makes that moot.
- `describe` (`From<&Job>` and the Service/Schedule describe projections) round-trips the field; a `false` renders as absent.
- Core value objects in `overdrive_core::vm::config`: `NestedRequest { Off, On }` (what a workload asked) and `NestedSupport { Offered, NotOffered }` (what a node's configuration declares it offers), each with `as_str` (`"off"`/`"on"`, `"offered"`/`"not_offered"`). `NestedSupport` defaults to `NotOffered`. `VmPayload` gains `nested: NestedRequest`, set by `VmV3::to_payload` (`true` is `On`). `VmConfig` gains `nested: NestedRequest`.

### Node configuration contract (ND-2, ND-4)

- **The declaration.** `overdrive_worker::NodeConfig` gains `nested_virtualization: NestedSupport`; `NodeConfig::default()` is `NotOffered`. It rides `ServerConfig.node` unchanged. Operator surface (user ruling ND-9, 2026-11-29): the node configuration file's `[node]` section, `nested_virtualization = true|false` (TOML boolean; absent or `false` is `NotOffered`, `true` is `Offered`). There is no `serve` flag for it. The file is loaded by `overdrive serve` (§ "Node configuration file" below); explicit enablement in node configuration is the direction GH #267 (open) sets for node components.
- **Who reads it.** `run_server` copies `config.node.nested_virtualization` into `AppState` at boot (required field, no default; every `AppState` constructor passes it); the deploy handler reads that value (G-1). `compose_vm_driver` passes the same value to `VmDriver` as a required constructor input (no default), and `VmDriver::start` reads it (G-2). Nothing else reads it (the launcher renders from the workload's request only, `VmConfig.nested`). The file is read once at boot, so withdrawing the declaration takes a node restart.
- **Relation to the kernel (by construction).** On an Overdrive node one image writes both: the kernel runs KVM with `nested` on and never sets `nested=0`, and the image's node configuration file carries `[node] nested_virtualization = true` (ADR-0068 § 8). The parameter is 0444 (`vmx.c:127`, `svm.c:140` @ v7.0), the appliance has no operator shell (CLAUDE.md) and no module unload (ADR-0068 § 7), so neither can change on a running node. A node configuration may withhold the offer (kernel nested on, declaration `NotOffered`: opted-in deploys are refused, plain VMs run); it cannot offer what the image lacks. The reverse is the only inconsistent pair, and the image makes it unreachable.
- **Stated exposure (not defended).** Declaration `Offered` with the kernel's `nested` off is reachable only off the appliance (an operator on a development or metal host sets `nested_virtualization = true` over a kernel or distribution setting that turned `nested` off). Cloud Hypervisor then accepts `nested=on` silently and the guest lacks `svm`/`vmx` (V-2, `spike/findings-nested-fact.md`), so the workload fails inside with its own KVM error. Bound: a workload that opted in on a node whose operator declared a capability the kernel lacks; no other workload is affected. No probe or fallback is added: the design owns one source of truth, and a second source would be the heuristic design.md calls a defect. A node without VMX/SVM at all has no `/dev/kvm` and no VM driver (CA-1), so the declaration is moot there.
- **No `Vmm` surface.** There is no `Vmm::nested_support` and no `VmmProbeError` variant. `compose_vm_driver` gains one value passed through (the declaration), not a probe.

### Node configuration file (ND-9, slice 00, GH #327; ADR-0370)

- **Flag and location.** `overdrive serve --node-config <PATH>` names the file. The `overdrive` binary resolves the file before calling `serve`: the flag if given; otherwise `/etc/overdrive/node.toml` if that file exists; otherwise none. `ServeArgs.node_config: Option<PathBuf>` carries the result (`None` = no file, defaults). The flag is a file path; there is no per-setting flag. The file is operator-owned and `serve` never writes it. It is not the operator trust triple `<config_dir>/.overdrive/config`, which `serve` writes. (ADR-0025 placed `[node]` inside the operator config TOML; the trust triple is server-written, which that placement could not coexist with, and no loader existed, so ADR-0370 places the node sections in their own file.)
- **Sections.** `[node]` (ADR-0025: `id`, `region`, `cpu_milli`, `memory_bytes`, plus `nested_virtualization`; all optional, an absent key takes `NodeConfig::default()`), `[dataplane]` with `[dataplane.vip_allocator]` (ADR-0049), `[vsock]` (ADR-0218: `beacon_port`, `flow_stream_port`, `flow_control_port`; `0` means kernel-assigned, an absent key takes the production default 1234 / 1240 / 1243). An absent section leaves the `ServerConfig::new()` default for it (`parse_dataplane_section` refuses an absent `[dataplane]`, so the loader calls it only when the table is present). Unknown keys in `[node]` and `[vsock]` are refused; a top-level table outside these three is refused by name, so a typo like `[vsok]` is never silently ignored. Re-reading while the node runs is not supported; a change takes effect at the next start.
- **Reuse (EXTEND the parsers).** `parse_dataplane_section` and `parse_vip_allocator_section` are used unchanged. Two section parsers are added beside them, in the same shape (`&str` in, typed value or typed error out, same `ControlPlaneError::Validation { field }` family): `[node]` in `overdrive_worker::node_health` (`parse_node_section(&str) -> Result<NodeConfig, …>`, absent section is `NodeConfig::default()`) and `[vsock]` in `overdrive-control-plane` (`parse_vsock_section(&str) -> Result<NodeVsockPortConfig, ControlPlaneError>`, validating through the existing `NodeVsockPortConfig` constructor: reserved range, `VMADDR_PORT_ANY`, pairwise distinct, all fixed or all kernel-assigned, refusal `Validation { field: "vsock.<key>" }` as ADR-0218 records). `serve` composes the results into `ServerConfig` (`node`, `dataplane`, `vip_range`, `vsock_ports`).
- **Refusal.** The file is the first thing `serve` reads, before the cgroup probe and any store or bind (the position of the gateway-argument check). Each failure is a typed `CliError::NodeConfiguration` (a dedicated variant, never flattened to `Transport`) whose operator text is `node configuration <path>: invalid [<section>] section: <cause>` (the cause names the key, for example `beacon_port`), `node configuration <path>: unknown section [<name>]`, or `node configuration <path>: cannot be read: <io cause>` (a file named with `--node-config` that is absent or unreadable is refused; only the default path may be absent). The vip-allocator parser's existing `health.startup.refused` event still fires for its own refusals.
- **One source per value (vsock choice).** `ServeArgs.vsock_ports` is removed; the file is the only operator source of the vsock ports (`ServerConfig.vsock_ports` remains the in-process value that `serve` fills and that harnesses build directly, ADR-0218). A `serve` test that needs kernel-assigned ports passes a node file with `[vsock]` ports `0`. No vsock flag is added.

### Admission refusal (ND-3, gate G-1)

- **Site.** `handlers::submit_workload` (`POST /v1/workloads`, the only route `overdrive deploy` writes through): immediately after step 1 (the per-kind `from_submit` validation, which is node-free), **before** step 2 (archive), the Service frontend assign (4a), the VIP allocate (4b) and the intent `put_if_absent`. The refusal precedes every durable write, so it strands nothing. It runs before the `Accept` branch, so one-shot and streaming submits refuse identically (a normal 4xx JSON body).
- **Core pieces.** `WorkloadIntent::nested_request(&self) -> NestedRequest` (pure; `On` iff the workload's `[vm]` sets the opt-in; `Off` for exec workloads and for any workload without a `[vm]`). `NestedSupport::admit(self, request: NestedRequest) -> Result<(), NestedNotOffered>`, pure: `Err` only for `(NotOffered, On)`. `NestedNotOffered` is a unit `thiserror` error in `overdrive_core::vm::config`.
- **Typed variant.** `ControlPlaneError::NestedNotOffered(#[from] NestedNotOffered)`. `Display` (and `ErrorBody.message`): `nested virtualization requested in [vm] (nested_virtualization = true), but this node's configuration does not declare nested virtualization support; deploy to a node that does, declare it in this node's configuration file ([node] nested_virtualization = true) and restart the node, or remove nested_virtualization from [vm]`.
- **HTTP.** `409 Conflict`, `ErrorBody { error: "nested_virtualization_not_offered", message: <Display above>, field: Some("vm.nested_virtualization") }`. 409 follows `GatewayDisabled` (a valid request refused on node state), not 400 `validation` (the spec is valid). The utoipa `responses` for `submit_workload` keep 409 and its description widens to "Conflict at an existing key, or the node does not offer a requested capability"; the OpenAPI document regenerates (`cargo openapi-gen`, checked by `openapi-check`).
- **CLI.** No CLI code change. `ApiClient` returns `CliError::HttpStatus { status: 409, body }`, whose existing `Display` is `control plane returned HTTP 409: nested_virtualization_not_offered (<message>)`; the binary boundary prints it through `eyre` and exits non-zero. Nothing is created, so `overdrive workload describe <id>` for the refused workload returns the existing not-found response.
- **Client-side validation** (`Job::from_submit` run locally by the CLI, ADR-0011) is unchanged and cannot refuse: the client holds no node configuration, so the refusal is server-only.

### Launch refusal after a withdrawn declaration (ND-8, gate G-2)

The declaration is read at boot, so a workload admitted while it was `Offered` can meet a node whose file no longer declares it. The same pure decision, `NestedSupport::admit(request)`, is applied once more where the workload would start.

- `VmDriver::start` calls `admit(config.nested)` as its first step, before any artifact check, allocation claim, directory, volume or process. `Err` returns the existing `DriverStartFailure` with class `DriverStartClass::Vm(VmStartFailure::NestedNotOffered)` (a unit variant added to the `#[non_exhaustive]` `VmStartFailure`); `detail` is the operator text below.
- `TransitionReason::VmNestedNotOffered` (unit variant, appended after `LaunchLostWithControlPlane` so existing rkyv discriminants stay stable; a unit variant adds no archived size) is selected by one new arm of the total `From<&DriverStartFailure>`; `is_failure` is `true`. Named cause, shown by `overdrive workload describe` through the existing failed-start rendering: `VM requested nested virtualization, but this node's configuration does not declare nested virtualization; declare it ([node] nested_virtualization = true) and restart the node, or redeploy without nested_virtualization`.
- The existing path does the rest: the action shim records the `Failed` row with the reason, the restart budget charges it like any start failure (ADR-0083), and no launch resource exists to clean up. Nothing new is polled, probed or scheduled.
- `VmDriver` takes `NestedSupport` as a required constructor input, filled by `compose_vm_driver` from `config.node.nested_virtualization`.

### Launcher (Q6)

`build_confined_command` renders `--cpus boot={vcpus}` when `nested` is `Off` (byte-identical to today, AC-2) and `--cpus boot={vcpus},nested=on` when `On`. No other argument, rule, seccomp or Landlock input changes. CH's `nested=on` is read at `vmm/src/config.rs:913-933` @ fork; `kvm_hyperv` stays false (never passed), so the legacy-PM1a branch in `acpi.rs:1143` is not reached. Vendor handling is inside CH (`cpu_vendor`, `mod.rs:1232-1245`); the launcher branches on nothing.

### Probe contract for the lane (Q7)

`infra/metal/native-preflight.sh` receives the run's execution class from the runner (`OVERDRIVE_METAL_EXECUTION_CLASS`, already set for the wrapper; the runner passes it to the preflight).

| Class | Required | Result |
|---|---|---|
| `exclusive` (captures, benchmarks, maintenance) | all of today's checks, unchanged | `substrate=native` |
| ordinary | `arch`, `cpu` (a `vmx` or `svm` flag), `kvm_device`, `kvm_api` (API version 12 **and** `KVM_CREATE_VM` succeeds, as lines 34-52 already do), `cgroup_v2`, `vmm`, `guest_kernel`, `guest_rootfs`, `owner`, `source`. The three virtualization signals (`systemd-detect-virt`, the `hypervisor` cpuinfo flag, `/sys/hypervisor/type`) are classified, not failed | `substrate=native` if all three are clean; `substrate=virtualized` otherwise |

- A "working `/dev/kvm`" is exactly the existing `kvm_api` probe. A host without one is still refused before any test with `probe=cpu`, `probe=kvm_device` or `probe=kvm_api` (AC-12). A missing `systemd-detect-virt` stays `probe=virtualization`.
- The preflight prints one line, `OVERDRIVE_METAL_SUBSTRATE substrate=<native|virtualized>`, into the run's combined log, which `collect` retains (AC-13). No run-record schema changes (`phase.v1`/`terminal.v1` untouched).
- `provision.sh` is unchanged in behaviour: it still demands a native host.
- `testing.md` § "native x86_64 bare-metal KVM host" text (applied in DELIVER, not here): ordinary runs are accepted on a virtualized host whose `/dev/kvm` passes the API and create-VM probe and are recorded `substrate=virtualized`; such results are iteration signal, never delivery evidence; expectation captures, benchmarks and maintenance run `--exclusive` and require `substrate=native`.

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| Allocation `Running` (READY beacon + command dispatched, ADR-0082 §D4) | `VmDriver` / guest agent | the guest booted and its command was delivered | boot beacon, dispatch | nested support (unchanged) |
| Allocation `Failed` row with a start-time reason | `VmDriver::start` result, written by the action shim | the launch did not happen, for the named cause | `VmStartFailure` classes (ADR-0083 §D5); **new (G-2): the node's declared nested support, for an opted-in launch only** | `Running`, plain launches, the node's VM capability |
| Node VM capability (`VmCapability::Required/Optional`, `compose_vm_driver`) | composition root | the node can run VMs | the `Vmm::probe()` checks | nested support (a `NotOffered` declaration is not a probe failure) |
| Probe `startup`/`readiness`/`liveness` | probe runner | service health | probe results | nested support |
| Deploy admission (`submit_workload`: validation, then intent commit) | control plane admission | the spec is valid and the node can accept it, before any durable write | per-kind `from_submit` validation; **new: the node's declared nested support** | allocation lifecycle, probes, the node's VM capability |

### Gate G-1 — nested admission gate

- **Existing evidence:** ADR-0366; `submit_workload` (`handlers.rs:294`): step 1 per-kind validation, then archive, Service frontend assign (4a), VIP allocate (4b), `put_if_absent`; precedent for a node-state refusal at a handler, `GatewayDisabled` (`error.rs:427`, `handlers.rs:1524`, 409). Production path: `overdrive deploy <SPEC>` → `POST /v1/workloads` → `submit_workload`. The fact the gate reads comes from `serve`: the node configuration file's `[node] nested_virtualization` (`serve --node-config`) → `NodeConfig` → `ServerConfig.node` → `AppState` (read at boot).
- **Owner:** control-plane admission (`submit_workload`), the one component that decides whether a spec becomes intent. The pure decision is `NestedSupport::admit(NestedRequest)`.
- **Promise:** no intent exists for a workload that asked for nested virtualization on a node whose configuration does not declare it (AC-8, AC-10). It does not promise the guest kernel has KVM (ND-6), and it does not promise the kernel agrees with the declaration off the appliance (exposure in § "Node configuration contract").
- **Affected state:** the deploy request (refused) and, through it, the intent commit (not performed). Nothing else.
- **Failure projection:** *unavailable* (declaration `NotOffered`) → `ControlPlaneError::NestedNotOffered`, 409 `nested_virtualization_not_offered`. *Timeout:* none; the gate reads a boot-time value and waits on nothing, so it consumes no timeout budget. *Malformed:* not applicable; the declaration is a two-valued type, the spec was validated one step earlier. *Duplicate:* a repeated deploy refuses identically and writes nothing. *Cancelled:* a request cancelled before the gate leaves nothing; the gate precedes every durable write. *Disconnected:* the response is lost, the effect (none) is the same.
- **Explicitly unaffected:** plain workloads on the same node (`NestedRequest::Off` is admitted whatever the declaration); exec workloads; allocation lifecycle, `Running`, probes and the restart budget (no allocation exists for a refused deploy, and an admitted one runs as today); node boot and the node's VM capability (a `NotOffered` node boots and runs plain VMs); already-admitted workloads, which G-2 governs at launch.
- **Ordering:** after per-kind validation, before archive, frontend assign, VIP allocate and `put_if_absent`; before the `Accept` branch (one-shot and streaming submits refuse alike). It runs once per request.
- **Counterexamples** (why not elsewhere): (a) at node boot (refuse to start the node when nesting is not declared) would stop plain VMs on a node that legitimately does not offer nesting; (b) at `VmDriver::start` as the only gate (the rejected first proposal, and the user's ruling) leaves a committed intent and a charged, retrying `Failed` allocation for a request that cannot succeed, and can run after a Service VIP and frontend address were durably assigned; (c) after the VIP allocate (4b) would strand a durable VIP for an intent that is never written, which is why the gate precedes 4a.
- **Evidence lane:** pure/unit (`admit` over the 2×2 of request × support; `nested_request` over exec, VM off, VM on); handler-level in-process (`submit_workload` through the production router with `AppState` holding `NotOffered` and `Offered`: opted-in refused 409 with the typed body and an unchanged store, allocator and frontend allocator; plain admitted; opted-in admitted under `Offered`, for Job and Service); CLI in-process (`deploy` returns `CliError::HttpStatus` 409 with the pinned text); seeded `overdrive-sim` composition for the admitted-and-launched path (opted-in under `Offered` reaches `Running` with `nested=on` in the rendered arguments, plain without). The one planned EDD expectation covers the positive case on native metal (P-5). Each is DISTILL's to author. No Tier-3 fixture is needed for the refusal: it has no kernel effect.

### Gate G-2 — nested launch gate (ND-8)

- **Existing evidence:** ADR-0366; the start path `action shim → VmDriver::start → DriverStartFailure → TransitionReason::from → AllocStatusRow` (ADR-0083 §D5, ADR-0032 §4); `compose_vm_driver` (`lib.rs:3631-3710`) builds the driver from `ServerConfig`. Production path: `overdrive serve --node-config` (restart with the changed file) → admitted workload re-started by `WorkloadLifecycle` → `start`.
- **Owner:** `VmDriver::start`, the one component that decides whether a guest launches. The decision is the same pure `NestedSupport::admit`; there is no second policy, only a second site for the one check, needed because the declaration can change between admission and launch only through a node restart.
- **Promise:** no guest is launched with `nested=on` on a node whose configuration does not declare nested virtualization.
- **Affected state:** the start result of an opted-in launch (`Failed`, cause `VmNestedNotOffered`). Nothing else.
- **Failure projection:** *unavailable* (declaration `NotOffered`, request `On`) → `VmStartFailure::NestedNotOffered` → `TransitionReason::VmNestedNotOffered`, a `Failed` row charged like any start failure. *Timeout:* none (a boot-time value, no wait). *Malformed:* not applicable (two-valued). *Duplicate:* each attempt refuses identically. *Cancelled:* a superseding stop or restart ends the attempt as `LaunchSuperseded`, as for any launch (ADR-0355). *Disconnected:* no connection state.
- **Explicitly unaffected:** plain launches on the same node; `Running` and probes (no guest exists for a refused launch); the node's VM capability and boot; admission (G-1 is unchanged and runs earlier for new deploys).
- **Ordering:** first step of `start`, before any claim, artifact check, directory, volume or process; consumes no timeout budget. Admission (G-1) precedes it for a new deploy; a workload admitted earlier meets only G-2.
- **Counterexample:** making G-2 the only gate is the first proposal the user rejected (an intent, VIP and charged retries for a request that can never succeed); G-2 does not replace G-1 and does not run for a deploy G-1 refused. Making G-2 a node-boot refusal would stop plain VMs on a node that legitimately withdrew nesting.
- **Evidence lane:** pure/unit (`admit`, the `From<&DriverStartFailure>` arm, `human_readable`); seeded `overdrive-sim` composition with `SimVmm`: an opted-in workload admitted under `Offered`, then the node restarted with `NotOffered`, reaches a `Failed` row with `VmNestedNotOffered`, never calls `Vmm::create`, and a plain workload on the same node reaches `Running` (Tier 1; the failure is control-plane logic, so it has no kernel effect to prove at Tier 3). The restart goes through the production boot with a changed node file.

### Required boundary scenarios (design.md)

1. declaration `Offered`, opted-in: admitted, guest launches with `nested=on`; 2. `NotOffered`, opted-in: refused 409, nothing written; 3. plain workload on a `NotOffered` node: admitted, `Running`, argument vector has no `nested`; 4. late success: not applicable (no async result; the gate is synchronous and precedes every write, so nothing can resurrect or overwrite a state); 5. disconnect/reconnect: not applicable (no connection state; the declaration is fixed per process and the kernel parameter is 0444, `svm.c:140`, `vmx.c:127` @ v7.0, the appliance has no module unload, ADR-0068 § 7); a node restart that withdraws the declaration refuses the launch of admitted opted-in workloads with `VmNestedNotOffered` (G-2) and leaves plain workloads running; a restart that restores the declaration launches them again (the restart budget and `WorkloadLifecycle` re-evaluate as for any failed start); 6. feature disabled (no workload opts in, declaration absent): `--cpus boot=N` byte-identical, admission unchanged, the declaration never consulted for a non-opted workload.

## Wave: DESIGN / [REF] Formal protocol model

`Not applicable` (re-checked after the 2026-11-29 redesign): the feature adds no concurrent, ordered or crash-sensitive protocol. The gate reads one immutable value fixed at boot (the declaration) in one synchronous step of an existing handler, and the opt-in is a persisted scalar. There is no probe, no shared state and no new multi-step sequence; the one ordering (gate before the durable writes) is a single-function sequence checked by the handler-level test above.
## Wave: DESIGN / [REF] Security impact against #258 (Q4)

GH #258 tracks Cloud Hypervisor jailer-equivalent hardening. The #258 body was not readable in this dispatch (no shell); this section reconciles against the orchestrator's summary of its open items: a mount namespace, a PID namespace, a device-node exposure review ("what `/dev/kvm` access the VMM retains"), a written guest → VMM → host threat model, runtime verification of seccomp and Landlock, and virtiofsd hardening. The orchestrator re-checks the wording with `gh issue view 258 --comments`.

**What nested opt-in changes in the guest → VMM → host threat model.** Today a guest's CPU has no VMX/SVM, so the guest cannot execute virtualization instructions and the host's nested-virtualization code is unreachable from it. For an opted-in guest (both the node declares the offer and the workload asked): the guest gains VMX/SVM and can run its own KVM, whose VM-entry, VMCS/VMCB and nested-page-table handling the *host* kernel emulates for it (`arch/x86/kvm/vmx/nested.c`, `arch/x86/kvm/svm/nested.c` @ v7.0). That is additional host-kernel attack surface (guest → host KVM), reachable only from opted-in guests. It is a kernel surface, not a VMM surface: the guest's route to it is its own CPU instructions, not a VMM interface.

**What does not change (V-1, `spike/findings-nested-launch.md`).**
- The VMM's seccomp filter, Landlock rules, uid drop and cgroup are unchanged: under the production confinement an opted-in guest booted its inner VMM with no `SIGSYS` and no `EACCES`. The launch differs from a plain launch by one argument, `nested=on` in `--cpus`, which changes the guest's CPUID and nothing in the VMM's own sandbox (`arch/src/x86_64/mod.rs:1233-1245` @ fork).
- The guest receives no host device node and no process gains `/dev/kvm` access: the VMM opens `/dev/kvm` exactly as before and the guest's `/dev/kvm` is its own kernel's device over its virtual CPU (ADR-0369).
- virtiofsd, the mount and PID namespace items, and the rootfs/volume paths are untouched.

**What #258's deliverables must now say.**
- *Written threat model:* add "nested virtualization: host-kernel nested KVM code reachable from guests that opted in; default off; two controls (the node must declare the offer, ADR-0365; the workload must ask, ADR-0364)".
- *Device-node exposure review:* "Nested opt-in adds no host device node to any process and no `/dev/kvm` access to the VMM or the guest beyond today's. It makes the host kernel's nested virtualization code reachable from guests that declare `nested_virtualization = true`."
- *Runtime verification of seccomp/Landlock:* the verification must include an opted-in launch (the filter and Landlock ruleset are the same; V-1 is evidence for one kernel and VMM build, not coverage, per `spike.md`).
- *Mount/PID namespace and virtiofsd items:* no nested-specific requirement.

**What contains it:** default off at two levels (node declaration default `NotOffered`; workload default off); the appliance pins the kernel and the VMM (ADR-0068, ADR-0161); opted-out guests keep today's CPU feature set (AC-2); a refused deploy writes nothing (AC-10).

**Not contained, stated plainly:** an opted-in workload's escape through a nested-KVM bug reaches the host kernel, and no policy beyond "may deploy" decides who may opt in (S-3, #390). The node declaration is a node-wide control, not a per-tenant one. A workload admitted before a declaration was withdrawn does not launch after the restart that withdrew it (G-2).

Foreign software changing the module parameter and root compromise are not modelled (appliance threat model).

## Wave: DESIGN / [REF] Answers to the DISCUSS questions

| Q | Answer |
|---|---|
| 1 Spec surface | ND-1; Interface contract § Spec field |
| 2 Capability and placement | The node configuration declares the fact (ND-2, ADR-0365); admission on the local node refuses an opted-in deploy that the declaration does not cover (ND-3, ADR-0366); not a placement capability (P-3, #389). Gate G-1. |
| 3 Guest kernel and image | ND-6: the workload's kernel needs `CONFIG_KVM` plus `CONFIG_KVM_AMD` or `CONFIG_KVM_INTEL` (built in, or loaded by the workload's own command) and `devtmpfs` so `/dev/kvm` appears; the platform reports nothing about it; a missing `/dev/kvm` shows as the workload's own failure. Relates to #259 (image contents); no `overdrive-init` change. |
| 4 Security | § Security impact |
| 5 Image configuration (D-8) | ND-4, ADR-0068 § 8. The image runs KVM with `nested` on, never sets `nested=0`, and ships `serve` with the declaration on; Linux 7.0 defaults on (`vmx.c:126`, `svm.c:139` @ v7.0), so the requirement keeps a later image change from removing it. "Modules versus built-in" is the image's choice. Nothing measures the parameter at runtime; the image is the single writer of both the kernel setting and the declaration, so a wrong pair is not representable on an Overdrive node (off-appliance exposure stated in § "Node configuration contract"). |
| 6 Launcher | Interface contract § Launcher |
| 7 Probe contract | Interface contract § Probe contract for the lane |
| 8 Rules text | `testing.md` wording above; `provision.sh` keeps demanding native |
| 9 Interactions | #346 (confidential computing): CH's SNP path takes `nested` as an input (`vmm/src/igvm/igvm_loader.rs:615-624` @ fork), so the combination is an open question for #346; this feature adds no platform field, so no state exists to defend. #305 (Firecracker): the opt-in is VMM-neutral at the spec, VMM-specific at the adapter; a different VMM would render its own flag. Informational only. |
| 10 Intel | Vendor-neutral by construction: the launcher branches on no vendor and the declaration names no vendor. Evidence is AMD only (P-1); operator docs state it. |
| 11 Formal model | `Not applicable` (above) |

## Wave: DESIGN / [REF] Validation items

**Contract-shaping (all run 2026-11-29 on the metal box, Linux 7.0.0-38, AMD EPYC 8024P, CH fork `35ef6fe7e`; all held):**

| ID | Item | Why contract-shaping | Result |
|---|---|---|---|
| V-1 | Under the production confinement, does an opted-in guest get a working `/dev/kvm` and boot an inner VMM, and do the READY beacon and `--guest-reset-action exit-vmm` still work? | Falsified means a launcher or fork change (seccomp allowance) and a different launcher contract. | **Held** — production confinement + `nested=on`: `svm`, API 12, `KVM_CREATE_VM` ok, inner VM exit 0, no SIGSYS/EACCES, reboot ends VMM; control without opt-in has no `svm`/`/dev/kvm` (`spike/findings-nested-launch.md`) |
| V-2 | Does `KVM_GET_SUPPORTED_CPUID` report VMX/SVM exactly when the vendor module's `nested` is on, and what does Cloud Hypervisor do with `nested=on` when it is off? | Decided whether the node fact is needed at all. | **Held** — ioctl SVM bit tracks `nested` exactly; with `nested=0` CH accepts `nested=on` silently (exit 0, empty stderr), so a node fact is needed, and it is declared by node configuration (ADR-0365). The measurement also bounds the stated exposure (declaration `Offered` over a kernel with `nested` off). No runtime component reads it (`spike/findings-nested-fact.md`) |
| V-3 | Does `/sys/module/kvm_amd/parameters/nested` report `1`/`0` as the effective state on 7.0? | Evidence only. Not contract-shaping. | **Held** — parameter reads 1/0 matching the ioctl; evidence that the image's single setting is what the kernel runs (`spike/findings-nested-fact.md`) |
| V-4 | Can the lane's guest-placed tests run from a virtualized dev box (L3)? | Falsified changes AC-11 (ND-7). | **Held** — L1 → L2 (`nested=on`) → L3 boots and exits 0; AC-11 stands, ND-7 resolved without narrowing (`spike/findings-nested-depth.md`) |

Probes: `spike-scratch/nested-vm/increment-{a,b,c}`.

**Non-contract-shaping (may stay open; each blocks only its own step):** the devtmpfs/KVM contents of the BYO test kernel for the probe fixture (DISTILL fixture); the exact `AppState` field name and constructor threading for the declaration (crafter); whether `spec_digest` consumers other than the allocator memo are sensitive to the version bump (greenfield single-cut makes it moot).

## Wave: DESIGN / [REF] Handoff to DISTILL

- Scenarios to specify (Contract/invariant → owner path → fault stimulus → oracle → tier): G-1's 2×2 at unit and handler level; AC-1..AC-3 and AC-5..AC-7 on the real kernel through `serve --node-config` (a file with `[node] nested_virtualization = true`) + `deploy` (AMD only, on guest-placed groups; nested runs are not delivery evidence, O-1); AC-16..AC-18 through `serve` in-process with node files (set values observed on the booted node, including the bound vsock ports; a bad `[vsock]`, an unknown section, a missing named file each refuse before any bind, with the pinned text); AC-8..AC-10 through the in-process control plane booted from a node file that does not declare nesting (CA-1; no kernel fixture needed), asserting the typed 409 body, the CLI text, and that the store, VIP allocator and frontend allocator are unchanged; AC-19 through a seeded `overdrive-sim` boot, restart with a changed file, asserting the failed row's `VmNestedNotOffered` reason and no `Vmm::create` (G-2); AC-11..AC-15 for the preflight (shell fixtures over `OVERDRIVE_PREFLIGHT_*` overrides already present in the script, plus the class input). One EDD expectation (P-5): an opted-in VM's guest creates a VM, a plain VM's guest has no VMX/SVM; captured on the native metal box.
- Test-kit follow-through: the kit sets the opt-in on `VmConfig`; shim deleted.
- Open for DISTILL: the inner-VMM fixture (kernel, rootfs, CH binary in the guest rootfs); how the preflight receives the class (argument versus the existing env var).
- Architecture enforcement: no new tooling (see Component decomposition).

## Wave: DESIGN / [REF] Scope limitations and deferrals

The user approved creating issues for P-3 and S-3 (2026-11-29): P-3 is #389 and S-3 is #390. GH #327 is not a deferral here: this feature lands it (slice 00, ND-9) and closes it. #267 (per-node component enablement) and #299 (heterogeneous per-node capacity as a schedulable resource) are related placement-input work that #389 builds on.

| ID | Limitation | Pinned where | Tracking |
|---|---|---|---|
| P-3 | Admission checks the local node's declared nested support only. There is no placement by node nesting support: in a multi-node cluster a spec admitted by one node can be placed on a node that does not offer nesting (G-2 then refuses the launch there with `VmNestedNotOffered`). | ADR-0366, G-1, G-2, § Node configuration contract | #389 |
| S-3 | No policy decides which workloads or tenants may opt in; anyone who may deploy may opt in, on any node that declares the offer. | § Security | #390 |
| S-2 | The opt-in is a boolean; no limit on nested vCPU, memory or nesting depth is declared. One level only is a property of the mechanism (P-7). | ND-1 | None (a property of the mechanism, not something left out of the feature). |

Ruled elsewhere and already tracked: x86_64 only on #302 (P-2), #346 and #305 interactions (P-4, informational), Intel untested (P-1, no issue by ruling).
