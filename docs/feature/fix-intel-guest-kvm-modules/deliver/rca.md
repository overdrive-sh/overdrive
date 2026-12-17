# RCA: guest kit loads `kvm-amd` unconditionally; every `cgroup-default` guest fails on the Intel metal host

Read-only investigation. HEAD f25ed6e8a. No metal run taken. Kernel citations are from the vendored Linux tree (HEAD 028ef9c96e96, the pinned v7.0 submodule commit). This worktree's `vendors/linux` is not initialised, so I read the identical commit in the sibling workspace `little-rock-v1/vendors/linux`. `git describe` finds no tag in that shallow clone, so "= v7.0" rests on the pinned SHA.

## Problem statement

On the DatabaseMart host (2 x Xeon E5-2697A v4, VT-x, Ubuntu 26.04, 7.0.0-48-generic), every test placed in guest group `cgroup-default` fails before its body runs. The failing command is `overdrive-guest-peer run-with-modules ... kvm-amd.ko ... -- sh -c true`, which exits 65 (`MODULE_LOAD`). Console: `kvm_amd: CPU 4 isn't AMD or Hygon` and `loading kvm-amd.ko: Not supported (os error 95)`.

Scope: test-support / guest-kit only. I found no production code hardcoding AMD (Q2).

## Q1. Five whys (each level has evidence)

**WHY 1. The guest's setup command exits 65.**
- `run_with_modules` returns `exit::MODULE_LOAD` (65) on the first `load_module` error (`crates/overdrive-testing/bin/guest_peer.rs:1683-1687`). `load_module` is `finit_module`; only `EEXIST` is tolerated (`:66-80`).
- The failing argv is the setup command `run_cgroup_attempt_setup`: `command_with_modules(&guest.module_paths, "/usr/bin/sh", ["-c","true"])` (`crates/overdrive-testing/src/guest_suite.rs:1993-1997`). The "evidence command ... exited 65" text comes from `guest_suite.rs:769`.

**WHY 2. `finit_module(kvm-amd.ko)` returns `EOPNOTSUPP` on an Intel CPU.**
- `svm_init`: `if (!kvm_is_svm_supported()) return -EOPNOTSUPP;` (`arch/x86/kvm/svm/svm.c:5591-5592 @ v7.0`).
- `__kvm_is_svm_supported` rejects any vendor other than AMD or Hygon with `pr_err("CPU %d isn't AMD or Hygon\n")` (`svm.c:428-431`). It rejects a missing SVM flag separately with `SVM not supported by CPU %d` (`svm.c:434-435`).
- errno 95 = `EOPNOTSUPP`, matching "Not supported (os error 95)".
- The Intel counterpart is `vmx_init`: `if (!kvm_is_vmx_supported()) return -EOPNOTSUPP;` (`arch/x86/kvm/vmx/vmx.c:8928-8929`). It checks the VMX flag and FEAT_CTL (`vmx.c:2921-2936`), with no vendor-string check.
- The guest sees the host's vendor and flags. Cloud Hypervisor only clears VMX (Intel) or SVM (AMD) when `nested` is off (`vendors/cloud-hypervisor/arch/src/x86_64/mod.rs:1228-1246`). The kit always launches its outer guests with `nested_virtualization: true` (`crates/overdrive-testing/src/guest_kit.rs:717`). So the outer guest has VMX on this host and `kvm-amd` can never load.

**WHY 3. Every `cgroup-default` guest loads `kvm-amd`, not only nested-KVM tests.**
- `cgroup_default_module_specs()` starts from `KVM_MODULES.to_vec()` (`guest_suite.rs:247-249`). Its own doc says "this is the single definition every attempt stages, unconditionally for the group" (`:241-246`).
- `cgroup_attempt_files` stages that list for every non-nested `cgroup-default` plan (`guest_suite.rs:1898`, plan at `:2181-2200`). It is also used by `nested_vm_test_support` (`:1139`), so the nested profiles and `nested-boundary` get it too.
- Every `cgroup-default` attempt runs `run_cgroup_attempt_setup` (`:2271`, `:1993-1997`), and the nested profiles reach the same list via `prepare_nested_attempt` (`:1976-1979`). That is why all 13 pre-push failures look identical.
- The kvm modules are in the list because `cgroup-default` guests boot `serve`, which launches workload VMs inside the guest, and that needs `/dev/kvm` in the outer guest. The comment at `:241-246` records this reasoning. It is legitimate for VM-launching bodies. It is applied to the whole group, including bodies that never launch a VM (gateway ledger tests, and so on).

**WHY 4. The module list is a vendor-fixed const, and a load failure is fatal.**
- `KVM_MODULES` is a `pub const` with `ccp`, `irqbypass`, `kvm`, `kvm-amd` (`crates/overdrive-testing/src/guest_app.rs:316-321`). There is no vendor axis anywhere.
- `run-with-modules` treats every load error as fatal (`guest_peer.rs:1683-1687`). Only `kvm-probe` tolerates a refusal (`guest_peer.rs:139-146`), and it is a separate code path.
- `ccp` is staged because `kvm_amd`'s SEV code calls into the PSP driver (`arch/x86/kvm/svm/sev.c:15-16`, `:141`, `:340`; Kconfig `KVM_AMD_SEV depends on CRYPTO_DEV_SP_PSP`, `arch/x86/kvm/Kconfig:156-160`). `KVM_INTEL` depends only on `KVM && IA32_FEAT_CTL` (`Kconfig:96-98`), so no `ccp` is needed for Intel.
- The same AMD-only list already existed before the nested-virtualization feature as `NESTED_DEVICE_MODULES` (commit 28b337491, 2026-11-13). a3f6939ed (2026-11-29) only renamed and moved it into `guest_app::KVM_MODULES` and shared it with `kvm-probe` and the workload image.

**WHY 5. Root causes (two, independent).**
- **RC-A (design assumption).** The guest kit and the nested-virtualization feature were designed, spiked and verified only on AMD EPYC. `feature-delta.md:79` (grounding 9) says "Evidence is AMD only ... the nested module list loads `kvm-amd` only". P-1 (`feature-delta.md:387`) says "Intel is untested ... No issue". The feature declared itself "vendor-neutral" but the one place that names a vendor module was not made vendor-neutral. The knowledge was recorded as an evidence limit, not as a tracked work item. When the AMD-only host was replaced by an Intel one (commits 254674a47, f25ed6e8a), nothing connected the P-1 note to the host change.
- **RC-B (no CPU-vendor-sensitive check at the host swap).** Nothing in the host qualification covers the guest kit's vendor assumption. `provision.sh:78-88` accepts `vmx` or `svm` and prints which; `native-preflight.sh:43` likewise. Neither exercises the guest module list, so the first signal was 13 pre-push failures.

Backward check: AMD-only list + unconditional per-group load + fatal load + Intel host => `kvm_amd: CPU 4 isn't AMD or Hygon`, exit 65, every attempt of the group fails in setup. Matches the symptoms. No branch contradicts another. The 13 listed failures are all `cgroup-default`-placed tests.

## Q2. Every AMD hardcode

Consumers of `KVM_MODULES`:
1. `guest_suite.rs:248` — host side. Stage and load list for `cgroup-default`, the nested profiles and `nested-boundary` (via `cgroup_default_module_specs`, used at `:1139` and `:1898`). This is the failing path.
2. `guest_kit.rs:1214-1224` (`kvm_module_files`) — host side. Image files for the L2 workload image, consumed by `crates/overdrive-cli/tests/integration/vsock_support.rs:72,302`. Its sources are the L1 guest paths staged by (1).
3. `guest_peer.rs:141` (`kvm-probe`) — in-guest, tolerant. On Intel it would fail to load `kvm-amd` and the nested test would end `KVM_ABSENT` (`:146-150`).

Other AMD-specific items:
- `guest_app.rs:316-321` — the const itself, and its doc (`:309-315`).
- `guest_peer.rs:139` — a comment only.
- `verification/expectations/E18-*/prepare.sh:62` — hardcodes `arch/x86/kvm/kvm-amd` and `ccp`, and `runner.sh:136` records `/sys/module/kvm_amd/parameters/nested`. An EDD capture script, not a test lane. It is point-in-time evidence and need not change unless E18 is re-captured on Intel (it is not meant to be rerun, per `verification.md`).
- `infra/metal/provision.sh:87-88` — prints "Intel VT-x" or "AMD-V" and is vendor-neutral. `native-preflight.sh:43` accepts `vmx|svm`. `xtask/src/main.rs:1951,1993` and the `xtask/tests/acceptance/metal_run_isolation/*` fixtures use `vmx` or `svm` cpuinfo strings. These are all neutral; no change needed.
- `vm_fixture.rs:1287-1289` — an error string naming `kvm/kvm_intel/kvm_amd`. Neutral.
- `docs/feature/nested-virtualization-for-vm-workloads/feature-delta.md` (lines 79, 156, 182, 366, 387, 684, 889), spike logs and findings (AMD-only evidence), `roadmap.json`. These are documentation.
- `spike-scratch/nested-vm/*`, `spike-scratch/netns-density-295-*` mention kvm-amd. They are throwaway probes and historical evidence; leave them.
- Production: `overdrive-host/src/vmm.rs:320-326` (`cpus_arg` renders `nested=on`, a comment names VMX/SVM neutrally). `overdrive-worker`, `overdrive-core`, `overdrive-init` and the guest image builder have no vendor module reference (grep over `crates/`, `infra/`, `xtask/`, `specs/`, `verification/`). **No production AMD hardcode exists.** The fix is test-support only, as expected.

## Q3. Fix-shape options

The vendor discriminator is a fact the guest and the host already read: the `/proc/cpuinfo` `flags` line (`vmx` vs `svm`). `kvm-probe` already parses it (`guest_peer.rs:130-136`). `svm` implies the AMD/Hygon vendor check passes only on AMD or Hygon CPUs (`svm.c:428-436`). `vmx` is what `kvm-intel` checks (`vmx.c:2921-2936`).

**(a) Host-side selection from the L0 flags, one pure function (recommended).**
- Replace the fixed `KVM_MODULES` list by a pure selector in `guest_app.rs`. It takes the cpuinfo flags and returns the ordered list: `svm` gives `[ccp, irqbypass, kvm, kvm-amd]` (today's list); `vmx` gives `[irqbypass, kvm, kvm-intel]`; neither gives `[]`.
- The three consumers call it:
  - `guest_suite.rs:248` and `guest_kit.rs:1217` pass the host's flags. The guest is launched with `nested=on` and inherits L0's CPUID (`mod.rs:1228-1246`), so L0's flags are what the guest sees.
  - `kvm-probe` passes its own in-guest flags and loads the result. A plain guest then loads nothing and prints `cpu-flags=none`. The result is unchanged: no `/dev/kvm`, `KVM_ABSENT`.
- Files: `guest_app.rs` (selector), `guest_suite.rs`, `guest_kit.rs`, `bin/guest_peer.rs`, plus a small host-side `/proc/cpuinfo` flag read in `guest_kit.rs`. Possibly `vsock_support.rs` if the signature changes.
- Public API: `KVM_MODULES` is a `pub const` of `overdrive-testing` (test-support, `adapter-host`, dev-dependency only). Changing it to a function, and adding a flag reader, changes or adds pub items. **Flag: this is new/changed public surface in the test-support crate and needs user approval before implementation.** There are no new types if the selector takes `&[&str]` and returns `&'static [(&str, &str)]`.
- AMD correctness: on `svm` the selector returns the identical list in the identical order, so the AMD path is byte-identical.
- Test: a pure unit test of the selector in the default lane. Cases: svm gives ends-with `kvm-amd` and contains `ccp`; vmx gives ends-with `kvm-intel`, no `ccp`, no `kvm-amd`; neither gives empty; `kvm` always precedes the vendor module. It needs a placement declaration (`placement!(host_pure)` or `overdrive_test_default!(host_pure)`). A Metal guest test covers the end-to-end path: the 13 failing tests turn green on Intel, and `nested_virtualization_guest.rs` exercises `kvm-probe` and the L2 image.
- Mutation testing is disabled for this repo, so no gate applies.

**(b) Stage both vendors, choose in the guest.**
- Keep a larger const (both vendor modules) and have `run-with-modules` skip the module for the wrong vendor.
- This needs new `run-with-modules` semantics (a vendor-aware or skip-on-refusal entry), which is a new CLI contract. It also weakens fail-closed loading for the other modules, or needs a special case inside a generic subcommand. More surface than (a). The host-side flag is as accurate as the in-guest flag.

**(c) Make `run-with-modules` tolerant like `kvm-probe`.**
- Smallest diff, but it adds a "treat any load failure as OK" rule to a generic launcher. A real `finit_module` failure (a missing `nf_tables`, a corrupt `.ko`) would then surface much later as an unrelated test failure. `design.md` calls such fallbacks a design defect. It also leaves the L2 image with only `kvm-amd`, so the nested test would still fail. **Not recommended.**

**(d) Narrow the module load to VM-launching bodies only.**
- It removes the load from guests that never launch a VM. It changes group-wide staging semantics, and the `serve` composition in every `cgroup-default` guest may still want `/dev/kvm`. It is a scope change independent of vendor, and does not remove the Intel problem for the VM-launching tests. **Not recommended here.**

**Recommendation: (a).** One observable fact (CPU flags) selects the vendor module, in one pure function used by all three consumers. The AMD path is unchanged, and the logic is unit-testable in the default lane.

Open verification before implementing (not done here, needs host access): that the 7.0.0-48-generic modules package ships `arch/x86/kvm/kvm-intel.ko[.zst]`, and `modinfo -F depends` for `kvm-intel` (expected `kvm` only; I read only the Kconfig). A one-line check: `cargo xtask metal run --exclusive -- ...` is not needed; a plain `ls /lib/modules/$(uname -r)/kernel/arch/x86/kvm/` over ssh or `metal shell` suffices.

## Q4. AMD evidence

- E18 `verification/expectations/E18-*/` is `satisfied`, captured 2026-11-30 at SHA 815cb678 on native metal, AMD EPYC 8024P (console snapshots: `smpboot: CPU0: AMD EPYC 8024P`). It shows the opted-in guest creating a VM through `kvm-amd` and the plain guest refusing (`SVM not supported by CPU 0`). `execution_substrate: native-metal` (`evidence/verification.yaml`).
- Spike evidence: `docs/feature/nested-virtualization-for-vm-workloads/spike/evidence-nested-depth-run.log`, `evidence-nested-launch-run.log` and `findings-nested-fact.md` (L0/L1/L2 on `7.0.0-38-generic`, AMD EPYC 8024P; "Not tested: an Intel host", `findings-nested-fact.md:36`).
- `feature-delta.md:79,387,671,684` records AMD-only evidence (P-1).
- **AMD cannot be re-run now.** The only metal host is the Intel DatabaseMart box, so the post-fix AMD path is verified by reasoning only: the selector returns the identical list for `svm`, and `kvm-probe` and the image staging take the same list. This is an evidence limit to state in the commit or review. Historical AMD evidence stays valid only for its recorded SHA (`verification.md`).

## Q5. Nested-virtualization guest tests on Intel after the fix

Tests of this feature (guest placement, `cgroup-default` profile `nested`):
- `crates/overdrive-cli/tests/integration/nested_virtualization_guest.rs`: `an_opted_in_guest_creates_a_vm_and_a_plain_guest_on_the_same_node_cannot` and `sad_a_plain_guest_on_an_undeclared_node_has_no_virtualization_flag_and_does_not_hang`.
- `crates/overdrive-cli/tests/integration/nested_virtualization_restart.rs` (not read in detail).
- Launcher argument tests in `overdrive-host/src/vmm.rs` (`:1321-1343`) are host-pure and vendor-neutral.
- Metal-runner nested-qualification tests in `xtask/tests/acceptance/metal_run_isolation/nested_qualification.rs` use faked cpuinfo (`:56`, `svm`; `:185-190` "no vmx or svm"). Host-pure, vendor-independent.

Assertions (`nested_virtualization_guest.rs:79-88,109-112`):
- The opted-in guest must show `cpu-flags=svm` OR `cpu-flags=vmx`. Neutral by construction.
- The plain guest must show `cpu-flags=none` and `state != Terminated`. Neutral.
- I found no test that asserts `/sys/module/kvm_amd/parameters/nested` or a `kvm_amd` console line. The only such references are in the E18 runner and README, which are not tests.

Prediction on Intel after fix (a): the outer (L1) guest gets VMX from `nested=on` (CH clears VMX only when nested is off, `mod.rs:1233-1239`) and the host's `kvm_intel` nested=Y (the task states it; the kernel's Intel `nested` param defaults on, `vmx.c:122-127`). `kvm-intel` loads, `/dev/kvm` appears, and the opted-in L2 probe sees `vmx`, opens `/dev/kvm`, reads API 12 and creates a VM. The plain guest still has no flag and passes the same way. I expect both to pass, with these risks (not verifiable without a run):
- Depth: this is L0 -> L1 (outer guest) -> L2 (workload), two-level nested Intel on Broadwell. The AMD spike proved L1 -> L2 -> L3 on EPYC; there is no Intel evidence at all. Broadwell supports EPT and VMCS shadowing, but timeouts tuned on EPYC (probe waits, boot bounds) may be tighter on this 2016 CPU.
- `kvm-intel` module parameters on the L1 guest (for example `ept`, `unrestricted_guest`) depend on what CH exposes. The first Intel run is the evidence.

## Q6. Risk assessment

| Risk | Level | Note |
|---|---|---|
| Regression on AMD | Low | `svm` returns the identical list and order. Not re-runnable now (Q4). |
| `kvm-intel.ko` missing from the host's module package, or has extra deps | Low-medium | Check with `ls` / `modinfo` on the host before coding; Kconfig shows only `kvm` (`Kconfig:96-98`). |
| Host flags differ from the guest's flags | Low | CH passes host CPUID and clears the bit only when nested is off (`mod.rs:1228-1246`); the kit always sets nested on (`guest_kit.rs:717`). A mismatch would reproduce today's failure, not hide it. |
| New public surface in test-support | Process | Changing a `pub const` to a function and adding a flag reader needs explicit user approval (CLAUDE.md "never invent API surface"). Surface it as a proposal; no new types are required. |
| Intel nested (two-level) behaviour on E5 v4 | Medium | Untested anywhere in the repo. The 13 non-nested failures should fix cleanly; the nested-profile tests may expose Intel-specific issues the AMD spike never saw. |
| Untracked gap | Process | P-1 / grounding 9 record "Intel untested ... No issue". Under CLAUDE.md "scope limitations are deferrals too", this limitation had no tracking issue. Surface to the user; do not create one without approval. After the fix, P-1, grounding 9, `feature-delta.md:156,366,684,889` and the E18 README ("AMD EPYC") need updating to state Intel evidence. E18 itself need not be re-captured unless the user asks. |
| Unrelated: unconditional kvm load in non-VM `cgroup-default` bodies | Informational | It is why the failure was group-wide. Not a defect after (a). Option (d) would be a separate scope change. |

## Summary

Root cause: the guest kit's KVM module list is hardcoded to the AMD set (`ccp`, `kvm-amd`) in `guest_app.rs:316-321`. `cgroup_default_module_specs` applies it to every `cgroup-default` guest (`guest_suite.rs:247-249`). `run-with-modules` treats a load failure as fatal (`guest_peer.rs:1683-1687`). `kvm_amd` refuses non-AMD/Hygon CPUs with `EOPNOTSUPP` (`svm.c:428-431, 5591-5592 @ v7.0`). The Intel host exposes VMX, so `kvm-intel` is the module that fits. No production code is affected. The recommended fix is a single pure vendor selector driven by the CPU flags, used by the host staging and `kvm-probe`, with a default-lane unit test and the existing Metal guest tests as end-to-end cover.

---

## User decisions (2026-12-16)

1. **Fix shape approved:** replace `guest_app::KVM_MODULES` (pub const in the `overdrive-testing` test-support crate) with ONE pure selector keyed on CPU flags:
   - `svm` → `[ccp, irqbypass, kvm, kvm-amd]` (identical to today's list and order — AMD path unchanged)
   - `vmx` → `[irqbypass, kvm, kvm-intel]`
   - neither → empty (plain guest loads no KVM module)
   Callers: `guest_suite.rs` `cgroup_default_module_specs` and `guest_kit.rs` `kvm_module_files` pass the HOST's `/proc/cpuinfo` flags (the guest inherits them under nested); `bin/guest_peer.rs` `kvm-probe` passes its own in-guest flags (it already parses `/proc/cpuinfo`). No new types, no new tooling, no new test lane.
2. **Rejected refinements:** do NOT make `run-with-modules` tolerate a vendor-module refusal (a refusal after flag-based selection is a real fault — e.g. BIOS-locked VT-x — and must stay fatal, exit 65). Do NOT handle "both flags present" (unreachable on real CPUs).
3. **No tracking issue.** This change lifts the Intel limitation. Replace "Intel untested ... No issue" (nested feature-delta P-1, grounding item 9, and lines ~156, 366, 684, 889) with the Intel evidence from this fix's Metal run. Update `website/content/docs/how-to/run-vms-inside-a-vm-workload.mdx` (:10, :63) and the concepts page `nested-virtualization.mdx` limitations to cover both vendors, once the Intel run passes. Leave E18, spike evidence and the blog post untouched (historical records).
4. **AMD evidence:** E18 (2026-11-30, SHA 815cb678, AMD EPYC 8024P) and the nested spike logs. AMD cannot be re-run: the only Metal host is now Intel (DatabaseMart, Xeon E5-2697A v4). The `svm` branch returning the identical list is the AMD argument; say so in the commit.

## Research

`docs/research/infrastructure/vendor-kvm-module-selection-comprehensive-research.md` — the kernel autoloads the vendor module by the X86_FEATURE_VMX / X86_FEATURE_SVM CPU-feature alias (vmx.c:83-89, svm.c:62-68 @ v7.0), so flag-keyed selection matches the kernel's own rule and is correct for Hygon (svm) and Zhaoxin/Centaur (vmx). `KVM_INTEL` depends only on `KVM && IA32_FEAT_CTL` (no ccp).

## Acceptance

- Regression unit test of the selector (default lane, `host_pure` placement): svm list ends with kvm-amd and contains ccp; vmx list ends with kvm-intel with no ccp/kvm-amd; neither → empty; kvm precedes the vendor module.
- On the Intel Metal host: the 13 `cgroup-default` tests listed in the bug pass, e.g.
  `cargo xtask metal run -- cargo nextest run -p overdrive-cli --features integration-tests -E 'test(cluster_status_against_in_process_server)'`
  (run `cargo xtask metal run -- cargo xtask guest-kit-prepare` first in this workspace).
- The nested-virtualization guest tests (`overdrive-cli/tests/integration/nested_virtualization_guest.rs`, `nested_virtualization_restart.rs`, run with `--features integration-tests,kvm-tests`) pass, or any Intel-specific failure is reported honestly as a finding, not papered over.
- All builds/tests via `cargo xtask metal run -- ...` in the foreground; never pipe or redirect metal run output. No Lima.
