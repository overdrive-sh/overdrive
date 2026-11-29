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

### US-NV-3 — An opted-in deploy on a node that cannot nest fails with a named cause

**Job:** J-OPS-006

**Elevator Pitch:**
- **Before:** an opted-in workload placed on a node that cannot nest would start, reach Running, and fail inside the guest with a bare KVM error, which looks like a broken program.
- **After:** `overdrive deploy nested-probe.toml` on such a node, then `overdrive workload describe nested-probe` → sees a failed allocation whose reason names that the node cannot provide nested virtualization, never `Running`; `overdrive deploy plain-probe.toml` on the same node still reaches Running.
- **Decision enabled:** Ana decides to move the workload to a node that can nest, or to fix the node, instead of debugging inside the guest.

**Problem:** nodes differ. A node that is itself a VM (a cloud instance, the
herdr box, a Lima VM) may not receive VMX/SVM, so an opted-in guest there would
boot without `/dev/kvm`. The platform's honesty rule applies: Running must not
be reported for a guest that cannot do what the operator asked.

**Domain Examples:**
1. **Incapable node:** Ana runs `serve` inside a Lima VM without VMX/SVM and deploys `nested-probe`; `describe` names the missing capability.
2. **Plain workloads unaffected:** `plain-probe` on the same Lima node reaches Running.
3. **Capable node:** the same `nested-probe.toml` on the EPYC node is US-NV-1's happy path.

**UAT Scenarios (BDD):**

```gherkin
Scenario: An opted-in deploy on a node that cannot nest names the cause
  Given Ana runs "overdrive serve" on a node whose CPU does not expose virtualization extensions to it
  When Ana runs "overdrive deploy nested-probe.toml"
  Then "overdrive workload describe nested-probe" shows a failure that names missing nested virtualization on this node
  And the allocation never reaches Running

Scenario: A plain VM on the same node is unaffected
  Given the same node
  When Ana runs "overdrive deploy plain-probe.toml"
  Then "plain-probe" reaches Running and completes as before

Scenario: The failure is not retried into a loop of silent restarts
  Given "nested-probe" failed because the node cannot nest
  When Ana reads "overdrive workload describe nested-probe" a minute later
  Then the same named cause is still shown and no guest was started without /dev/kvm
```

**Acceptance Criteria:**
- [ ] AC-8: On a node that cannot provide nested virtualization, an opted-in workload does not reach Running, and `workload describe` names the cause. (honesty; DESIGN question 2 decides where the check lives)
- [ ] AC-9: Workloads that did not opt in are unaffected on that node.
- [ ] AC-10: No guest is started that was asked to nest and cannot.

**Technical Notes:** admission-time rejection versus a typed launch failure is DESIGN's; the AC pins only the observable outcome. Phase 1 is single-node; multi-node placement against node capability is not in this story (see Scope limitations). No story defends an opted-in plus confidential-computing combination: no production path produces it today (no platform field exists in `VmConfig`).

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

**Backbone (Ana and Marcus, left to right):** Declare the VM with the opt-in →
Deploy it → The guest creates a VM → The guest boots a microVM → A node that
cannot nest says so → The lane runs from the dev box.

| Declare | Deploy | Guest creates VM | Guest boots microVM | Cannot-nest node | Lane from dev box |
|---|---|---|---|---|---|
| the opt-in (DESIGN) | `overdrive deploy` (exists) | **probe passes (US-NV-1)** | inner CH boots (US-NV-2) | named failure (US-NV-3) | nested preflight (US-NV-4) |
| | | plain VM unchanged (US-NV-1) | inner failure reported (US-NV-2) | plain VM unaffected (US-NV-3) | native evidence stays native (US-NV-4) |

| Slice | Stories | Hypothesis | Closes a loop through serve + deploy |
|---|---|---|---|
| 01 opted-in guest gets /dev/kvm | US-NV-1 | A launch-time opt-in plus the image configuration gives an opted-in guest a create-VM-capable `/dev/kvm` and leaves every other guest untouched. | yes |
| 02 guest boots a microVM | US-NV-2 | Passing the create-VM probe is not enough; the production launch path with a bring-your-own kernel can also run an inner VMM to a reported exit. | yes |
| 03 node that cannot nest says so | US-NV-3 | An incapable node can be told apart from a capable one in time to refuse honestly instead of starting a guest with no `/dev/kvm`. | yes |
| 04 the lane runs nested | US-NV-4 | The substrate probe can admit a nested guest with a working `/dev/kvm` without weakening native evidence. | yes (the lane runs in the guest slice 01 produces) |

**Walking skeleton:** slice 01. The feature is brownfield (spec parser, launcher,
deploy and describe exist), so slice 01 is the thin loop. The image-configuration
statement (D-8) lands inside slice 01 as a precursor, not a separate slice.

### Priority Rationale

1. Slice 01 first: the walking skeleton and the issue's core behaviour; nothing else is observable without it. Value 5, urgency 5, effort 3.
2. Slice 02 second: the highest remaining uncertainty (a probe can pass and a real VMM boot still fail through the production kernel); failing here costs least early. Value 5, urgency 4, effort 2.
3. Slice 03 third: honesty on incapable nodes; a correctness hazard for operators but not for the motivating case. Value 4, urgency 3, effort 2.
4. Slice 04 last: it needs a nested guest (01), is more useful once inner boots are proven (02), and carries a rules ruling (O-1). Value 4, urgency 3, effort 2.

All four slices are in the Definition of Done; the ordering is for delivery sequencing.

## Wave: DISCUSS / [REF] Outcome KPIs

Measured at acceptance as pass/fail thresholds from one recorded run per case. No
percentile, rate or cohort claim is made (that would be a benchmark, per
`testing.md`) and no nested performance claim is made.

| KPI | Who | Does what | Target | Measured by | Baseline |
|---|---|---|---|---|---|
| K-NV-1 | A deployed opted-in VM guest | Creates a VM through `/dev/kvm` | probe exits 0 in 1 of 1 recorded run per cohort-free case | Guest-placed run through `serve` + `deploy`, exit read from `workload describe` | 0: VMX/SVM masked, create-VM impossible |
| K-NV-2 | A deployed VM that did not opt in | Keeps its CPU feature set | 0 virtualization flags in its guest; probe non-zero (guardrail) | Same run, contrast workload | Same as today (0) |
| K-NV-3 | An opted-in guest | Boots an inner microVM to a reported exit | inner exit 0 reported as 0; inner exit 3 reported as 3 | Slice 02 run | Not achievable today |
| K-NV-4 | An opted-in deploy on a node that cannot nest | Ends with a named cause | 0 allocations reach Running; cause named in `describe` | Slice 03 run on an incapable node | Would start and fail inside the guest |
| K-NV-5 | Marcus in a nested guest | Runs the `kvm-tests` lane | lane tests start; 0 `probe=virtualization` refusals for a guest with working `/dev/kvm`; 100% of non-native expectation/benchmark runs refused | Slice 04 run | Every run aborts at the virtualization probe |

North star: K-NV-1. Guardrails: K-NV-2 and the native-evidence refusal in K-NV-5.

## Wave: DISCUSS / [REF] Definition of Done

- US-NV-1 to US-NV-4 pass their UAT scenarios through `overdrive serve` + `overdrive deploy`, with no test-installed CPU flag, module parameter or device node.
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

- `overdrive serve` (composition root) and `overdrive deploy <SPEC>`; `overdrive workload describe <id>` as the read surface.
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

**PASS (borderline)** — 4 stories, 4 to 5 contexts touched across the feature
(core spec, host launcher, node capability if DESIGN adds one, image configuration,
test tooling) but at most 3 per slice, 1 production composition, 4 slices, estimated
6 to 8 days. One oversize signal clearly fires (more than 3 contexts across the
feature); the second ("independent outcomes that could ship separately") does not,
because US-NV-4 has no value without a nested guest from slice 01. No split proposed.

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

> Status of everything below: **PROPOSED**. Decisions ND-1 to ND-6 are surfaced to the user as numbered decisions and
> are not accepted until the user rules (design.md § "Surface material design decisions"). Contract-shaping
> validation items V-1 to V-4 (below) ran on the metal box on 2026-11-29 and all held. Author: Morgan
> (nw-solution-architect), 2026-11-29, propose mode, application scope, all priorities (P1 + P2). ADRs
> 0364 to 0369 (all Proposed) each record one decision; the exact contracts are here.

## Wave: DESIGN / [REF] Reading checklist

- ✓ `docs/feature/nested-virtualization-for-vm-workloads/feature-delta.md` (DISCUSS, whole), slice briefs not re-read
- ✓ ADR-0068 (whole), ADR-0082 (header and D2.2 only), ADR-0355 (decision), ADR-0325 (nested lines only)
- ✓ `crates/overdrive-host/src/vmm.rs` (`build_confined_command` 268-317, `probe` 375-387, `probe_kvm_reachable` 988-998), `crates/overdrive-core/src/traits/vmm.rs` (`probe` contract, `VmmError`, `VmmProbeError`), `crates/overdrive-core/src/vm/config.rs` (`VmConfig` 889-905), `crates/overdrive-core/src/aggregate/mod.rs` (`VmV1`/`VmV2`, `VmInput`, `to_payload`), `crates/overdrive-core/src/aggregate/workload_spec.rs` (`VmInput` 461), `crates/overdrive-core/src/transition_reason.rs` (start-time causes 231-276), `crates/overdrive-control-plane/src/lib.rs` (`compose_vm_driver` 3631-3710), `crates/overdrive-core/src/scheduler.rs` (`schedule`), `crates/overdrive-testing/src/guest_kit.rs` (shim 439-466, use 750-757), `infra/metal/native-preflight.sh` (whole)
- ✓ `vendors/linux` @ v7.0: `arch/x86/kvm/svm/svm.c:139-140,5320-5321,5445`, `arch/x86/kvm/vmx/vmx.c:126-127,8194-8195`, `arch/x86/kvm/cpuid.c:857,1103`
- ✓ `vendors/cloud-hypervisor` (fork): `arch/src/x86_64/mod.rs:1233-1245`, `vmm/src/vm_config.rs:98,127`, `vmm/src/config.rs:816,830,913-933`, `vmm/src/acpi.rs:1143`
- ◐ `vm_driver.rs` `start` body (only the `VmConfig` construction 1563-1633 read); `provision.sh`, `testing.md` § native host (read through the DISCUSS delta and the preflight script, not re-read)
- ⊘ GH #347 / #258 / #346 / #305 / #152 bodies: no shell in this dispatch; DISCUSS summaries are the source. `gh issue list --state all --search` for duplicates was not run (see Scope limitations)
- ⊘ `docs/research/platform/herdr-dev-environment-in-microvm-research.md`: not re-read; DISCUSS quotes it
- ⊘ Vendored Cloud Hypervisor `--cpus nested` runtime behaviour on a host with nested off: **not read in source, measured in V-2**

## Wave: DESIGN / [REF] Changed Assumptions

These contradict DISCUSS text. Each is grounded in source, and each needs the user's acknowledgement with the decisions.

1. **CA-1. US-NV-3's example "a Lima VM / the herdr box without VMX/SVM" cannot reach a Running plain VM.** DISCUSS grounding 8(a), US-NV-3 domain examples 1-2 and AC-9 assume a node that cannot nest but still runs plain VMs. `compose_vm_driver` runs `vmm.probe()` unconditionally (`crates/overdrive-control-plane/src/lib.rs:3658-3668`), and the probe opens `/dev/kvm` (`vmm.rs:988-998`). A node whose host exposes no VMX/SVM has no `/dev/kvm`: the probe fails, the VM driver is `Refused` or `NotAvailable` (`:3663-3667`), and no plain VM runs there either. **The only reachable "KVM works, nesting does not" state is a KVM module with `nested` off** (image misconfiguration, or a non-appliance host whose distro or cmdline turns it off). US-NV-3 and AC-8/9/10 keep their observable meaning on that state. The DISTILL fixture for the incapable node is a guest whose `kvm_amd` is loaded with `nested=0` (the kit already loads `kvm-amd`, `guest_suite.rs:194-202`), not a Lima VM. Quoted superseded text: "A node that is itself a VM ... may not receive VMX/SVM, so an opted-in guest there would boot without `/dev/kvm`" (US-NV-3 Problem).
2. **CA-2. AC-11 may narrow (conditional on V-4).** The lane run from the dev box (an L1 guest) boots its own test guests (L2, `nested=on` through the shim, `guest_kit.rs:750-757`), which in turn run workload VMs (L3). Whether L3 works on the AMD host is unmeasured. Ruling P-7 ("one nesting level") already bounds what the opt-in promises. If V-4 falsifies L3, AC-11 reads "the lane starts and runs host-placed tests and tests whose guests need no further nesting", and decision ND-7 asks the user to accept that.
3. **CA-3. "Typed probe results" for the lane (D-9) are the preflight's stable `probe=` diagnostics plus one `substrate=` line, not Rust types.** The probe is shell on the Metal path only (DISCUSS grounding 7); no Rust runs it. Nothing in this design moves it into Rust.

DISCUSS question 11 (Formal protocol model) is confirmed `Not applicable` below.

## Wave: DESIGN / [REF] DDD list

No new aggregate, entity or bounded context. Existing contexts touched:

| Context | Change |
|---|---|
| Workload intent (`overdrive-core::aggregate`) | `Vm` gains one input, the opt-in (persisted input, not derived state). |
| VM launch (`overdrive-core::vm`, `overdrive-host`) | Two value objects: `NestedRequest` (what the workload asked) and `NestedSupport` (what this node's KVM offers). One port method. |
| Allocation start failure (`overdrive-core::transition_reason`, `overdrive-worker`) | One new start-time cause. |
| Metal runner (shell, `infra/metal`) | A substrate classification of the run. |

Ubiquitous language: **nested virtualization opt-in** (spec word `nested_virtualization`), **node nested support** (`Offered` / `NotOffered`). "Capability" is not used as a placement term: P-3 is ruled out of scope, so no node-capability aggregate exists.

## Wave: DESIGN / [REF] Component decomposition and C4

Style: the existing modular monolith with ports-and-adapters (ADR-0003, ADR-0082). No new crate, no new reconciler, no new observation row, no new dependency on an external service. Enforcement: the existing `cargo xtask dst-lint` keeps `overdrive-core` pure (the gate and the value objects live in core and do no I/O); the rest is covered by existing tooling. No new lint is proposed.

```mermaid
C4Context
  title System Context — nested virtualization for VM workloads
  Person(ana, "Ana, operator", "Deploys VM workloads")
  System(node, "Overdrive node", "overdrive serve, runs VM workloads in Cloud Hypervisor guests")
  System_Ext(ch, "Cloud Hypervisor fork", "The only VMM; hides or passes VMX/SVM to the guest CPU")
  System_Ext(kvm, "Linux 7.0 KVM", "Host kernel; offers VMX/SVM to guests only when its nested parameter is on")
  Rel(ana, node, "deploys a VM spec carrying the nested opt-in to")
  Rel(node, ch, "launches with nested=on for opted-in guests through")
  Rel(node, kvm, "asks which CPU features it offers guests of")
  Rel(ch, kvm, "runs guest vCPUs on")
```

```mermaid
C4Container
  title Container view — the opt-in from deploy to launch
  Person(ana, "Ana")
  Container(cli, "overdrive-cli", "Rust", "deploy <SPEC>, workload describe")
  Container(cp, "overdrive-control-plane", "Rust", "Parses and persists the spec; composes the VM driver at boot")
  Container(core, "overdrive-core", "Rust", "Spec types, NestedRequest, NestedSupport, Vmm port, start-failure cause")
  Container(worker, "overdrive-worker VmDriver", "Rust", "Refuses an opted-in start when the node does not offer nesting; builds VmConfig")
  Container(host, "overdrive-host CloudHypervisorVmm", "Rust", "Asks KVM at boot; renders --cpus ...,nested=on")
  Container(guest, "VM guest", "BYO kernel + rootfs", "Runs its own VMM when nested")
  Rel(ana, cli, "runs deploy and describe through")
  Rel(cli, cp, "submits the spec to")
  Rel(cp, core, "validates the opt-in with")
  Rel(cp, host, "asks nested support of, at boot, through the Vmm port")
  Rel(cp, worker, "gives the node's NestedSupport to")
  Rel(worker, host, "creates the VMM through")
  Rel(host, guest, "boots with a CPU that may carry VMX/SVM")
```

## Wave: DESIGN / [REF] Driving ports and driven ports

**Driving (unchanged set):** `overdrive serve` (composition root), `overdrive deploy <SPEC>`, `overdrive workload describe <id>`, and for US-NV-4 `cargo xtask metal run -- …`. Nothing here is a new driving port.

**Driven ports:**

| Port | Adapter | Change |
|---|---|---|
| `Vmm` (`overdrive-core::traits::vmm`) | `CloudHypervisorVmm` (host), `SimVmm` (sim) | One new method `nested_support`; `create` takes the opt-in through `VmConfig`. |
| Guest KVM (kernel) | `/dev/kvm` through `KVM_GET_SUPPORTED_CPUID` | Read-only ioctl behind `nested_support`. |

External integrations: none (no third-party API). No contract-test annotation is needed. The Cloud Hypervisor fork is vendored and pinned (ADR-0161); its `--cpus nested=on` option is upstream and unchanged by the fork.

## Wave: DESIGN / [REF] Technology choices

No new dependency expected: `rustix` is already used by `overdrive-host` (`vmm.rs`, `ioctl_ficlone`); the crafter picks the ioctl mechanism inside the existing dependency set (a new crate would need a user ruling). Licences: unchanged (Cloud Hypervisor Apache-2.0/BSD-3, Linux GPL-2.0 syscall boundary).

## Wave: DESIGN / [REF] Decisions

| ID | Decision | ADR | Status |
|---|---|---|---|
| ND-1 | The opt-in is `nested_virtualization = true` in `[vm]`: default off, persisted workload intent, realized only as `--cpus boot=N,nested=on` for that workload. | ADR-0364 | Proposed |
| ND-2 | The node learns whether its KVM offers nesting by asking KVM (`KVM_GET_SUPPORTED_CPUID`) once at boot, through a new `Vmm` port method; it does not read a module parameter and does not infer from CPU flags. | ADR-0365 | Proposed |
| ND-3 | An opted-in launch on a node that does not offer nesting ends as a failed start with its own named cause, decided by the VM driver before it stages anything. No admission check, no placement capability in this feature. | ADR-0366 | Proposed |
| ND-4 | The appliance image states that KVM is present and runs nested-enabled (a proposed amendment to ADR-0068; ADR-0068's text is NOT edited). | ADR-0367 | Proposed |
| ND-5 | The metal runner admits a virtualized host for ordinary runs when its KVM works, records `substrate=virtualized`, and keeps exclusive runs (captures, benchmarks, maintenance) native-only. | ADR-0368 | Proposed |
| ND-6 | The guest kernel and its `/dev/kvm` are the workload's: the platform ships no KVM in the guest, does not inspect a BYO kernel, and adds nothing to `overdrive-init`. | ADR-0369 | Proposed |
| ND-7 | Conditional on V-4: AC-11 narrows if an L3 workload VM cannot run in the dev box. | none (acceptance scope) | Pending V-4 |

Rejected alternatives are recorded in each ADR. Benchmarking competing mechanisms: **not needed**. No choice here turns on a cost property (the ioctl runs once at boot; `nested=on` costs nothing for guests that do not run VMs); the choices turn on correctness and on what the node can observe.

## Wave: DESIGN / [REF] Reuse Analysis

| Existing component | Overlap | Action | Contract shape, universe, assertion mechanism |
|---|---|---|---|
| `Vmm` trait + `CloudHypervisorVmm` (`traits/vmm.rs`, `host/vmm.rs`) | node-facing KVM facts, launch | **EXTEND**: `nested_support`; `--cpus` rendering | `nested_support`: read-only (bounded-change, empty change set): opens and closes `/dev/kvm`, mutates nothing; assert with the sim/host equivalence test (same inputs, same `NestedSupport`). `--cpus` rendering: pure over `VmConfig`; assert on the rendered argument vector. |
| `probe_kvm_reachable` (`vmm.rs:988`) | "KVM is usable" | **REUSE AS-IS**; `nested_support` is separate because it answers a different question (what KVM offers, not whether it opens) and its `NotOffered` result is not a failure | n/a |
| `VmConfig` (`vm/config.rs:889`) | launch value | **EXTEND**: one field | transient value, pure. |
| Spec types: `workload_spec::VmInput` (:461), `aggregate::VmInput` (:1190), `VmV2`, `VmPayload`, `to_payload` | opt-in carrier | **EXTEND** with a persisted version bump (ADR-0048 procedure) | persisted input; round-trip proptest + golden fixture per `testing.md`. |
| `VmStartFailure` / `TransitionReason` / `classify_vmm_error` | start-time causes | **EXTEND**: one appended variant each | total pure conversion; compile-time exhaustiveness is the assertion. |
| `VmDriver::start`, `VmHostLayout`, `compose_vm_driver` | launch gate, boot composition | **EXTEND**: layout carries `NestedSupport`; `start` gates first | gate is pure `(NestedRequest, NestedSupport) -> Ok / Err(cause)`; the shell is `start`. Capability injection: the driver holds a value, not the `Vmm`. |
| `SimVmm` | sim of the port | **EXTEND**: scripted `NestedSupport` | adapter-sim; a Sim at a port boundary, not a production seam. |
| `scheduler::schedule` | placement | **REUSE AS-IS** (no change; P-3 is out) | n/a |
| `write_nested_virt_shim` (`guest_kit.rs:439-466`) and its use (`:750-757`) | appends `,nested=on` to `--cpus` by wrapping the VMM binary | **REPLACE**: the kit sets the opt-in on the `VmConfig` it already passes to `CloudHypervisorVmm::create`; the shim, its staging and its tests are deleted in the same change (deletion discipline). This also makes the kit exercise the production rendering. | n/a |
| `overdrive-init` | guest PID 1 | **REUSE AS-IS** (ND-6) | n/a |
| `native-preflight.sh`, `provision.sh`, `testing.md` § native host | substrate probe | **EXTEND** the preflight and the rules text; `provision.sh` keeps demanding native (the box it provisions is the evidence host; only its comment is checked for agreement, AC-15) | stable `probe=` names; one new `substrate=` line. |

No component is justified as new: nothing new is created.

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
- Core value objects in `overdrive_core::vm::config`: `NestedRequest { Off, On }` (what a workload asked) and `NestedSupport { Offered, NotOffered }` (what the node's KVM offers), each with `as_str`. `VmPayload` gains `nested: NestedRequest`, set by `VmV3::to_payload` (`true` is `On`). `VmConfig` gains `nested: NestedRequest`. `VmHostLayout` gains `nested_support: NestedSupport` (required field, no default).

### Port method (Q2, Q7)

`Vmm::nested_support(&self) -> Result<NestedSupport, VmmProbeError>` (async). Contract, to be written into the trait rustdoc:

- **Precondition:** `probe()` returned `Ok` (so `/dev/kvm` opens `O_RDWR`).
- **Postcondition `Offered`:** the list `KVM_GET_SUPPORTED_CPUID` returns on `/dev/kvm` has `CPUID.1:ECX` bit 5 (VMX) or `CPUID.0x80000001:ECX` bit 2 (SVM) set. Those are the two bits Cloud Hypervisor clears when `nested` is off (`arch/src/x86_64/mod.rs:1233-1245` @ fork). KVM advertises them only when the vendor module's `nested` is on: `VENDOR_F(VMX)` / `VENDOR_F(SVM)` (`arch/x86/kvm/cpuid.c:857,1103` @ v7.0) and the vendor sets the capability only under `if (nested)` (`vmx.c:8194-8195`, `svm.c:5320-5321` @ v7.0). Checking both bits needs no CPU-vendor branch.
- **`NotOffered`:** neither bit set. This is a result, not a failure. On a non-x86_64 target the adapter returns `NotOffered` (P-2; aarch64 is GH #302).
- **Errors:** an ioctl failure returns the new `VmmProbeError::KvmSupportedCpuidUnreadable { source: io::Error }`, `Display`: `KVM did not report the guest CPU features it supports (KVM_GET_SUPPORTED_CPUID on /dev/kvm failed): {source}`. An error is never folded into `NotOffered` (rust.md § Errors). `compose_vm_driver` handles it exactly as it handles a `probe()` failure (`VmComposeError::Refused` or `NotAvailable` by the capability declaration).
- **Idempotent; no residue.** The buffer is sized to the kernel maximum the way Cloud Hypervisor does (`hypervisor/src/kvm/mod.rs:1585-1588` @ fork), so `E2BIG` is not an outcome.
- **Fault scenarios the probe must survive** (Earned Trust): nested on gives `Offered`; nested off gives `NotOffered`; ioctl error gives the typed error. The sim/host equivalence test drives the first two; V-2 measures the first two on a real kernel.
- **Composition:** `compose_vm_driver` calls it right after `probe()` and `cgroup_accounting.probe()`, before the layout is built, and stores the value in `VmHostLayout`. Wire → probe → use.

### Launcher (Q6)

`build_confined_command` renders `--cpus boot={vcpus}` when `nested` is `Off` (byte-identical to today, AC-2) and `--cpus boot={vcpus},nested=on` when `On`. No other argument, rule, seccomp or Landlock input changes. CH's `nested=on` is read at `vmm/src/config.rs:913-933` @ fork; `kvm_hyperv` stays false (never passed), so the legacy-PM1a branch in `acpi.rs:1143` is not reached. Vendor handling is inside CH (`cpu_vendor`, `mod.rs:1232-1245`); the launcher branches on nothing.

### Gate and failure (Q2)

- `VmStartFailure::NestedVirtualizationUnavailable` (unit variant) maps through the total `From<&DriverStartClass>` conversion to `TransitionReason::VmNestedVirtualizationUnavailable` (unit variant, appended after `LaunchLostWithControlPlane` to keep rkyv discriminants stable). It is a start-time cause: the allocation row is `Failed` (charged under the existing start-failure rules; the retry budget behaves as for `VmKernelNotFound`). It is not `LaunchSuperseded`.
- Operator-facing text (`Display` of the reason, shown by `workload describe`): `nested virtualization requested, but this node's KVM does not offer it to guests; enable nested virtualization in the node's KVM (the node image does, ADR-0068) or remove nested_virtualization from [vm]`.
- Observed by: `workload describe` shows the failed allocation with that reason; no VMM process, cgroup scope, rootfs clone, volume claim or guest address lease exists for it.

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
| Allocation `Failed` row with a start-time reason | `VmDriver::start` result, written by the action shim | the launch did not happen, for the named cause | `VmStartFailure` classes (ADR-0083 §D5) | exits of a running guest |
| Node VM capability (`VmCapability::Required/Optional`, `compose_vm_driver`) | composition root | the node can run VMs | the `Vmm::probe()` checks | nested support (`NotOffered` is not a probe failure) |
| Probe `startup`/`readiness`/`liveness` | probe runner | service health | probe results | nested support |

### Gate G-1 — nested launch gate

- **Existing evidence:** ADR-0083 §D5 start-time cause classes; `transition_reason.rs:231-276`. Production path: `overdrive deploy <SPEC>` → admission parses and persists the spec (no node knowledge) → `WorkloadLifecycle` places (`schedule`, capacity only) and emits `Action::StartAllocation` → action shim → `VmDriver::start` → `Vmm::create` → launcher. The fact the gate reads comes from `serve`: `compose_vm_driver` → `Vmm::nested_support` (once, at boot).
- **Owner:** `VmDriver::start`, the narrowest owner of "this allocation's guest is launched". It evaluates `(spec.nested, layout.nested_support)`.
- **Promise:** a launched guest that was asked to nest sits on a node whose KVM offers VMX/SVM to guests (AC-10). It does not promise the guest kernel has KVM (ND-6).
- **Affected state:** the result of `start` for this allocation (`Err` gives a `Failed` row with `VmNestedVirtualizationUnavailable`).
- **Failure projection:** *unavailable* → the typed cause above. *Timeout:* none; the fact is read at boot, the gate waits on nothing. *Malformed:* the ioctl error is refused at boot (`Refused`/`NotAvailable`), never at a launch. *Duplicate:* each start evaluates the same constant and refuses identically. *Cancelled* (stop, restart or shutdown supersedes the launch before the gate): the existing superseded-launch path writes `LaunchSuperseded` (ADR-0355); the gate is the first step, so there is nothing to clean up. *Disconnected:* no connection is involved.
- **Explicitly unaffected:** `Running` and its READY gate; startup, readiness and liveness probes; plain allocations on the same node (`NestedRequest::Off` never consults the support value); volume ensure and claim wait (the gate precedes them); the restart budget rules (charged as any start failure); node boot (a `NotOffered` node boots and runs plain VMs).
- **Ordering:** first step of `start`, before the cgroup scope, rootfs clone, volume ensure, guest address lease and VMM spawn. It consumes no timeout budget.
- **Counterexamples** (why not elsewhere): (a) at node boot (refuse to start the node when nesting is off) would stop plain VMs on a legitimate non-appliance host with nested off, and `NotOffered` is not a failure of the node's contract; (b) at the READY beacon would start a guest that cannot nest and report the miss as a guest program error, which AC-10 forbids; (c) at admission would reject a valid spec on node state in a control plane that holds no node facts today and make the same spec valid or invalid by where it is submitted, which is placement's job (P-3).
- **Evidence lane:** pure/unit (the gate over the 2×2 of request × support); seeded `overdrive-sim` composition (`SimVmm` scripted `NotOffered`, `overdrive deploy` of an opted-in and a plain workload through the in-process control plane: opted-in ends `Failed` with the named reason and no VMM spawn, plain reaches `Running`); Tier-3 guest-placed real-kernel test (a guest whose `kvm_amd` loads with `nested=0` runs `serve`, then deploy as above); the one planned EDD expectation covers the positive case on native metal (P-5). Each is DISTILL's to author.

### Required boundary scenarios (design.md)

1. support `Offered`, opted-in: guest launches with `nested=on`; 2. `NotOffered`, opted-in: `Failed`, named cause, nothing staged; 3. plain workload on a `NotOffered` node: `Running`, argument vector has no `nested`; 4. late success: not applicable (no async result) — a stop arriving during the gate yields `LaunchSuperseded`, never overwritten by the cause; 5. disconnect/reconnect: not applicable (no connection; the value is fixed per process, and the module parameter is 0444 so it cannot change at runtime, `svm.c:140`, `vmx.c:127` @ v7.0; the appliance has no module unload, ADR-0068 §7); 6. feature disabled (no workload opts in): `--cpus boot=N` byte-identical, `nested_support` still runs once at boot and changes nothing else.

## Wave: DESIGN / [REF] Formal protocol model

`Not applicable`: the feature adds no concurrent, ordered or crash-sensitive protocol. The gate reads one immutable value fixed at boot and consults it in one synchronous step of an existing launch; the opt-in is a persisted scalar. The one ordering (gate before staging) is a single-function sequence checked by the seeded composition test above.

## Wave: DESIGN / [REF] Security impact against #258 (Q4)

The #258 body was not read (no shell); this section states the facts for the hardening checklist and the orchestrator reconciles its wording.

- **What the opt-in widens:** guest code can execute VMX/SVM instructions that the host kernel emulates (the nested code in `arch/x86/kvm/vmx/nested.c` and `svm/nested.c`). That is additional host-kernel attack surface, reachable only from opted-in guests.
- **What it does not widen:** the guest receives no host device node; no Overdrive process opens `/dev/kvm` on its behalf; the VMM's seccomp filter, Landlock rules, uid drop and cgroup are unchanged (V-1 checks the filter in practice). `nested=on` changes the guest's CPUID only (`arch/src/x86_64/mod.rs:1233-1245`).
- **What contains it:** default off per workload; the appliance pins the kernel and the VMM (ADR-0068, ADR-0161); opted-out guests keep today's CPU feature set (AC-2).
- **Not contained, stated plainly:** an opted-in workload's escape through a nested-KVM bug reaches the host kernel, and no policy beyond "may deploy" decides who may opt in (see Scope limitations, S-3).
- **Checklist wording for "device-node exposure":** "Nested opt-in adds no host device node to any process. It makes the host kernel's nested virtualization code reachable from guests that declare `nested_virtualization = true`. It is off by default."
- Foreign software changing the module parameter and root compromise are not modelled (appliance threat model).

## Wave: DESIGN / [REF] Answers to the DISCUSS questions

| Q | Answer |
|---|---|
| 1 Spec surface | ND-1; Interface contract § Spec field |
| 2 Capability and placement | Launch-time check on the local node (ND-3); the fact is learned by an executed KVM query at boot (ND-2); not a placement capability (P-3). Gate G-1. |
| 3 Guest kernel and image | ND-6: the workload's kernel needs `CONFIG_KVM` plus `CONFIG_KVM_AMD` or `CONFIG_KVM_INTEL` (built in, or loaded by the workload's own command) and `devtmpfs` so `/dev/kvm` appears; the platform reports nothing about it; a missing `/dev/kvm` shows as the workload's own failure. Relates to #259 (image contents); no `overdrive-init` change. |
| 4 Security | § Security impact |
| 5 Image configuration (D-8) | ND-4. States KVM present and nested-enabled; Linux 7.0 defaults on (`vmx.c:126`, `svm.c:139` @ v7.0), so the requirement keeps a later image change from removing it. "Modules versus built-in" is the image's choice (both give the same `/sys/module/<vendor>/parameters/nested` and the same KVM query). A wrong configuration shows as `NotOffered` at boot and as G-1 refusals; it is not an image-build assertion because the value is a runtime parameter. |
| 6 Launcher | Interface contract § Launcher |
| 7 Probe contract | Interface contract § Probe contract for the lane |
| 8 Rules text | `testing.md` wording above; `provision.sh` keeps demanding native |
| 9 Interactions | #346 (confidential computing): CH's SNP path takes `nested` as an input (`vmm/src/igvm/igvm_loader.rs:615-624` @ fork), so the combination is an open question for #346; this feature adds no platform field, so no state exists to defend. #305 (Firecracker): the opt-in is VMM-neutral at the spec, VMM-specific at the adapter; a different VMM would render its own flag. Informational only. |
| 10 Intel | Vendor-neutral by construction: the launcher branches on no vendor and the support query tests both bits. Evidence is AMD only (P-1); operator docs state it. |
| 11 Formal model | `Not applicable` (above) |

## Wave: DESIGN / [REF] Validation items

**Contract-shaping (all run 2026-11-29 on the metal box, Linux 7.0.0-38, AMD EPYC 8024P, CH fork `35ef6fe7e`; all held):**

| ID | Item | Why contract-shaping | Result |
|---|---|---|---|
| V-1 | Under the production confinement, does an opted-in guest get a working `/dev/kvm` and boot an inner VMM, and do the READY beacon and `--guest-reset-action exit-vmm` still work? | Falsified means a launcher or fork change (seccomp allowance) and a different launcher contract. | **Held** — production confinement + `nested=on`: `svm`, API 12, `KVM_CREATE_VM` ok, inner VM exit 0, no SIGSYS/EACCES, reboot ends VMM; control without opt-in has no `svm`/`/dev/kvm` (`spike/findings-nested-launch.md`) |
| V-2 | Does `KVM_GET_SUPPORTED_CPUID` report VMX/SVM exactly when the vendor module's `nested` is on, and what does Cloud Hypervisor do with `nested=on` when it is off? | Falsified changes ND-2's mechanism and the `Vmm` method's contract; the CH behaviour decides whether the node fact is needed at all. | **Held** — ioctl SVM bit tracks `nested` exactly; with `nested=0` CH accepts `nested=on` silently (exit 0, empty stderr), so the node fact is needed (`spike/findings-nested-fact.md`) |
| V-3 | Does `/sys/module/kvm_amd/parameters/nested` report `1`/`0` as the effective state on 7.0? | Evidence only now that ND-2 does not read it; it decides whether the rejected sysfs alternative was viable. Not contract-shaping (classified so for completeness). | **Held** — parameter reads 1/0 matching the ioctl (`spike/findings-nested-fact.md`) |
| V-4 | Can the lane's guest-placed tests run from a virtualized dev box (L3)? | Falsified changes AC-11 (ND-7). | **Held** — L1 → L2 (`nested=on`) → L3 boots and exits 0; AC-11 stands, ND-7 resolved without narrowing (`spike/findings-nested-depth.md`) |

Probes: `spike-scratch/nested-vm/increment-{a,b,c}`.

**Non-contract-shaping (may stay open; each blocks only its own step):** the devtmpfs/KVM contents of the BYO test kernel for the probe fixture (DISTILL fixture); the exact `KVM_GET_SUPPORTED_CPUID` ioctl mechanism inside the existing dependency set (crafter); whether `spec_digest` consumers other than the allocator memo are sensitive to the version bump (greenfield single-cut makes it moot).

## Wave: DESIGN / [REF] Handoff to DISTILL

- Scenarios to specify (Contract/invariant → owner path → fault stimulus → oracle → tier): G-1's 2×2 at unit and seeded-sim level; AC-1..AC-3 and AC-5..AC-7 on the real kernel through `serve` + `deploy` (AMD only, on guest-placed groups; nested runs are not delivery evidence, O-1); AC-8..AC-10 with a guest whose `kvm_amd` is loaded `nested=0` (CA-1); AC-11..AC-15 for the preflight (shell fixtures over `OVERDRIVE_PREFLIGHT_*` overrides already present in the script, plus the class input). One EDD expectation (P-5): an opted-in VM's guest creates a VM, a plain VM's guest has no VMX/SVM; captured on the native metal box.
- Test-kit follow-through: the kit sets the opt-in on `VmConfig`; shim deleted.
- Open for DISTILL: the inner-VMM fixture (kernel, rootfs, CH binary in the guest rootfs); how the preflight receives the class (argument versus the existing env var); which guest group hosts the incapable-node test.
- Architecture enforcement: no new tooling (see Component decomposition).

## Wave: DESIGN / [REF] Scope limitations and deferrals (proposed; none created)

Surfaced to the user in the return message; no issue exists or was created. Existing-issue search was not possible in this dispatch (no shell), so each needs `gh issue list --state all --search` plus `gh issue view <N> --comments` before filing.

| ID | Limitation | Pinned where | Proposed tracking |
|---|---|---|---|
| S-1 | Nested support is checked on the local node at launch; there is no placement by node nesting support, so a multi-node cluster can place an opted-in workload on a node that cannot nest and see it fail (P-3). | ADR-0366, G-1 | New issue (text in the return message) once ND-2/ND-3 are ruled. |
| S-2 | The opt-in is a boolean; no limit on nested vCPU, memory or nesting depth is declared. One level only is a property of the mechanism (P-7), not tracked. | ND-1 | None (not a limitation: nothing was left out of the asked feature). |
| S-3 | No policy decides which workloads or tenants may opt in; anyone who may deploy may opt in. | § Security | Ask the user whether to track; search operator-authorization issues first. |

Ruled elsewhere and already tracked: x86_64 only on #302 (P-2), #346 and #305 interactions (P-4, informational), Intel untested (P-1, no issue by ruling).
