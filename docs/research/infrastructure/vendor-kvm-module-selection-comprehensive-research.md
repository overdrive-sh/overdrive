# Research: Selecting the vendor KVM module (kvm_intel / kvm_amd) in guests, test VMs and CI

**Date**: 2026-12-16 | **Researcher**: nw-researcher (Nova) | **Confidence**: Medium-High | **Sources**: in progress

## Executive Summary
The kernel autoloads kvm_intel/kvm_amd from x86cpu aliases keyed on the VMX/SVM CPU feature bit, so selecting by /proc/cpuinfo `vmx`/`svm` flags is equivalent to what udev does. Others either build both vendor modules in (Talos), only check flags and /dev/kvm (libvirt, Cloud Hypervisor), or check flags plus vendor string (Kata). Vendor-string checks are less correct (Hygon, Zhaoxin). The approved flags-based approach is validated; kvm_intel needs no ccp-like dependency. No precedent was found for a module-less guest with an explicit loader list.

## Research Methodology
**Search Strategy**: vendored Linux v7.0 source (sibling checkout `little-rock-v1/vendors/linux`, tag v7.0 per project rule), then upstream project source on GitHub.
**Source Selection**: official kernel source (authoritative) and project source code. Claims about third-party projects are marked UNVERIFIED when the file could not be fetched.
**Quality Standards**: kernel claims cited path:line @ v7.0 (read 2026-12-16).

## Findings

### Finding 1: Kernel autoload keys on the CPU feature flag, not the vendor
**Evidence**: `arch/x86/kvm/vmx/vmx.c:83-89 @ v7.0`: `X86_MATCH_FEATURE(X86_FEATURE_VMX, NULL)` + `MODULE_DEVICE_TABLE(x86cpu, vmx_cpu_id)`. `arch/x86/kvm/svm/svm.c:62-68 @ v7.0`: same with `X86_FEATURE_SVM`. Both inside `#ifdef MODULE`.
`scripts/mod/file2alias.c:1086-1103 @ v7.0` turns an entry into `cpu:type:x86,<ven/fam/mod wildcards>:feature:*XXXX*`; vendor/family/model are emitted only when not ANY, so these aliases carry only the feature number. `arch/x86/kernel/cpu/match.c:64-79 @ v7.0` (`x86_match_cpu`) matches boot CPU, feature via `cpu_has`. `drivers/base/cpu.c:358-366 @ v7.0` exposes `/sys/devices/system/cpu/modalias` (CONFIG_GENERIC_CPU_AUTOPROBE).
Feature names: `cpufeatures.h:111` `X86_FEATURE_VMX ... "vmx"`; `:153` `X86_FEATURE_SVM ... "svm"` @ v7.0 (these are the /proc/cpuinfo flag names).
**Confidence**: High (primary source)
**Analysis**: udev/modprobe autoload of kvm_intel/kvm_amd is flag-driven. Selecting by `vmx`/`svm` in /proc/cpuinfo flags is therefore the same predicate the kernel's own autoload uses (same X86_FEATURE bit; /proc/cpuinfo flags are printed from the same cpu_has bits). Caveat: modalias is the boot CPU only; cpuinfo flags list per CPU, assume homogeneous.

### Finding 2: The module's own init applies a stricter check than the alias
**Evidence**: `svm.c:423-437 @ v7.0` `__kvm_is_svm_supported`: rejects `x86_vendor` not AMD/Hygon ("CPU %d isn't AMD or Hygon"), then `!cpu_has(X86_FEATURE_SVM)`, and refuses under SEV guests (:439). `vmx.c:2921-2936 @ v7.0` `__kvm_is_vmx_supported`: CPUID.1:ECX VMX bit, then `X86_FEATURE_MSR_IA32_FEAT_CTL` and VMX (BIOS lock). No vendor check on Intel path (so Zhaoxin/Centaur with VMX work).
`x86.c:10051-10053 @ v7.0` `kvm_x86_vendor_init`: second vendor module fails `-EEXIST` "already loaded vendor module".
**Confidence**: High
**Analysis**: Only one vendor module may be live; a refusing module is harmless to kvm.ko but fails finit_module with an error that a strict loader treats as fatal.

### Finding 3: kvm_intel needs nothing like ccp
**Evidence**: `arch/x86/kvm/Kconfig:96-99 @ v7.0` KVM_INTEL depends on `KVM && IA32_FEAT_CTL`; `:146-148` KVM_AMD depends on `KVM && (CPU_SUP_AMD||CPU_SUP_HYGON)`; `:156-160` KVM_AMD_SEV depends on `CRYPTO_DEV_SP_PSP && !(KVM_AMD=y && CRYPTO_DEV_CCP_DD=m)`. `svm/sev.c:16,141,494 @ v7.0` includes `linux/psp-sev.h` and calls `sev_do_cmd`, `sev_platform_init` (exported by ccp), hence the symbol dependency kvm-amd -> ccp. No equivalent in vmx.
**Confidence**: High (symbol dependency inferred from calls; depmod would confirm: UNVERIFIED on the target kernel).

### Finding 4: Kernel selftests detect vendor via CPUID, assume module already loaded
**Evidence**: `tools/testing/selftests/kvm/lib/x86/processor.c:1426-1427 @ v7.0`: `host_cpu_is_intel = this_cpu_is_intel(); host_cpu_is_amd = this_cpu_is_amd();` (defined `include/x86/processor.h:707,715`). Param reads are `get_kvm_intel_param_bool("ept")` / `get_kvm_amd_param_bool("npt")` (:157-159). No modprobe logic in lib.
**Confidence**: High

### Finding 5: libvirt virt-host-validate uses flags, never loads modules
**Evidence**: reads /proc/cpuinfo `flags`; SVM tested first then VMX; sets Intel/AMD for IOMMU from those flags; module appears only in a hint: "Check that the 'kvm-intel' or 'kvm-amd' modules are loaded & the BIOS has enabled virtualization"; checks `/dev/kvm` existence.
**Source**: [virt-host-validate-common.c](https://raw.githubusercontent.com/libvirt/libvirt/master/tools/virt-host-validate-common.c), [virt-host-validate-qemu.c](https://raw.githubusercontent.com/libvirt/libvirt/master/tools/virt-host-validate-qemu.c) - Accessed 2026-12-16 (summarised by fetch tool; quotes UNVERIFIED verbatim)
**Confidence**: Medium

### Finding 6: Cloud Hypervisor dev_cli.sh does no module selection
**Evidence**: `scripts/dev_cli.sh` references only `/dev/kvm` / `/dev/mshv`; no kvm_intel/kvm_amd/vmx/svm.
**Source**: [dev_cli.sh](https://raw.githubusercontent.com/cloud-hypervisor/cloud-hypervisor/main/scripts/dev_cli.sh) - Accessed 2026-12-16
**Confidence**: Medium

### Finding 7: Kata Containers checks both flags and vendor_id, and requires the vendor module
**Evidence**: `kata-check_amd64.go` requires `vmx` (Intel) or `svm` (AMD) flags, derives CPU type by searching /proc/cpuinfo for `GenuineIntel` / `AuthenticAMD`, and lists `kvm_intel` / `kvm_amd` as required kernel modules (plus `unrestricted_guest` param for Intel). It checks, it does not select-and-load in this file.
**Source**: [kata-check_amd64.go](https://raw.githubusercontent.com/kata-containers/kata-containers/main/src/runtime/cmd/kata-runtime/kata-check_amd64.go) - Accessed 2026-12-16 (fetch-tool summary; not read verbatim)
**Confidence**: Medium

### Finding 8: Distro-kernel appliances build both vendor modules in (pattern a)
**Evidence**: Talos kernel config: `CONFIG_KVM=y`, `CONFIG_KVM_INTEL=y`, `CONFIG_KVM_AMD=y`, `CONFIG_KVM_AMD_SEV=y`.
**Source**: [siderolabs/pkgs kernel/build/config-amd64](https://raw.githubusercontent.com/siderolabs/pkgs/main/kernel/build/config-amd64) - Accessed 2026-12-16
**Analysis**: With =y, each vendor init runs at boot and the non-matching one fails harmlessly (`__kvm_is_svm_supported` / `__kvm_is_vmx_supported` return false). No loader logic needed. Flatcar and Bottlerocket configs: NOT VERIFIED (Flatcar URL 404; Bottlerocket not fetched). Not available to Overdrive (stock Ubuntu kernel, KVM_AMD=m).
**Confidence**: Medium (one project)

### Finding 9: Docs and orchestrators key on flags; module names differ only by vendor
**Evidence**: Ubuntu nested-virt doc: Intel hosts need `kvm_intel`, AMD hosts `kvm_amd`; in the L1 guest check `egrep "svm|vmx" /proc/cpuinfo` ("vmx indicates Intel, svm AMD"). KubeVirt/Red Hat bugzilla: VMX/SVM flag on the node is the support check; `cpu-vendor` labels were applied to nodes without vmx/svm (bug 2081133).
**Source**: [Ubuntu](https://ubuntu.com/server/docs/how-to/virtualisation/enable-nested-virtualisation/), [RH Bug 2081133](https://bugzilla.redhat.com/show_bug.cgi?id=2081133) - Accessed 2026-12-16 (bugzilla is not on the trusted list; used as corroboration only)
**Confidence**: Medium

### Finding 10: Vendor-string tests are wrong for module choice on Hygon
**Evidence**: selftests `this_cpu_is_amd()` matches only `"AuthenticAMD"` (`include/x86/processor.h:715-718 @ v7.0`), yet svm.c accepts AMD *and* Hygon (`svm.c:428-429`), and Intel path (`vmx.c:2921-2936`) has no vendor check (Zhaoxin/Centaur use VMX; Kconfig help "Intel (and compatible)" `Kconfig:97`). Kata's GenuineIntel/AuthenticAMD test has the same blind spot.
**Confidence**: High (inference from source)

## Source Analysis
| Source | Domain | Reputation | Type | Access | Cross-verified |
|---|---|---|---|---|---|
| Linux v7.0 source (vendors/linux) | kernel.org | High | official | 2026-12-16 | Y (multiple files) |
| libvirt virt-host-validate | github.com | Medium-High | source | 2026-12-16 | Y (2 files) |
| Kata kata-check | github.com | Medium-High | source | 2026-12-16 | N |
| Talos pkgs config | github.com | Medium-High | source | 2026-12-16 | N |
| Cloud Hypervisor dev_cli.sh | github.com | Medium-High | source | 2026-12-16 | N (negative finding) |
| Ubuntu docs | ubuntu.com | Medium-High | docs | 2026-12-16 | Y with libvirt |

## Knowledge Gaps
### Gap 1: cilium/little-vm-helper, virtme-ng, Firecracker CI
**Issue**: README/run.py/dev-machine-setup contain no vendor-module logic (they use `--qemu-disable-kvm`, `--disable-kvm`, `grep vmx`); kernel configs and any CI scripts not found. **Attempted**: raw README, run.py, dev-machine-setup.md. **Recommendation**: absence in those files is not proof of absence elsewhere.
### Gap 2: Flatcar, Bottlerocket kernel configs; KubeVirt nested handling in source
**Attempted**: Flatcar URL 404; KubeVirt virt-handler.go has none. 
### Gap 3: No project found that explicitly hand-loads a vendor module list in a module-less guest
Searched the sources above. Overdrive's situation (stock kernel, no /lib/modules, explicit finit_module) appears uncommon; no precedent found.
### Gap 4: kvm-amd -> ccp dependency not verified with depmod on Ubuntu 7.0.0-xx
Inferred from source; check `modinfo kvm-amd` depends line.

## Recommendations for Further Research
1. Run `modinfo -F depends kvm-amd kvm-intel` on the Ubuntu guest kernel to confirm the exact dependency list (ccp, irqbypass).

## Full Citations
[1] Linux v7.0 source, paths cited inline. Read 2026-12-16 from sibling checkout little-rock-v1/vendors/linux.
[2] libvirt tools/virt-host-validate-common.c, -qemu.c. https://github.com/libvirt/libvirt. 2026-12-16.
[3] Kata Containers src/runtime/cmd/kata-runtime/kata-check_amd64.go. https://github.com/kata-containers/kata-containers. 2026-12-16.
[4] siderolabs/pkgs kernel/build/config-amd64. https://github.com/siderolabs/pkgs. 2026-12-16.
[5] Ubuntu Server docs, Enable nested virtualisation. https://ubuntu.com/server/docs/how-to/virtualisation/enable-nested-virtualisation/. 2026-12-16.
[6] Cloud Hypervisor scripts/dev_cli.sh. https://github.com/cloud-hypervisor/cloud-hypervisor. 2026-12-16.

## Answer to Question 5 (Recommendation)
Validate the approved flags-based approach, with refinements:
1. Key on `vmx` / `svm` flags, not vendor_id. This is the exact predicate the kernel's own autoload uses (Finding 1) and is correct for Hygon (svm) and Zhaoxin/Centaur (vmx), which vendor-string checks mishandle (Finding 10). libvirt does the same (Finding 5).
2. Neither flag: load nothing beyond optionally kvm; report "no hardware virtualisation" rather than fail. If both flags appear (not real hardware), prefer the first and do not load the other (`-EEXIST`, Finding 2).
3. Lists: svm -> [ccp, irqbypass, kvm, kvm-amd]; vmx -> [irqbypass, kvm, kvm-intel]. kvm_intel needs no ccp analogue (Finding 3). Keep dependency order.
4. Optional hardening: treat EOPNOTSUPP/ENODEV from the vendor module as "virtualisation unavailable" (e.g. BIOS-locked VMX, `vmx.c:2930-2933`) distinct from other load errors; the flag is necessary but not sufficient.
5. Do not copy "build both =y" (Talos): unavailable on the stock kernel. No project was found that does better than flag selection for an explicit loader.

