# Findings: how a node learns whether its KVM offers nesting (V-2, V-3)

**Verdict: H1 WORKS, H2 WORKS.** Metal run `555e6c1f39f9962acf735df8`. `uname -r` = `7.0.0-38-generic` at L0, L1 and L2. AMD EPYC 8024P (SVM, no VMX); `systemd-detect-virt` = `none` on L0. CH v56.0.0, fork `35ef6fe7e87b1e5d24f362ba941f13d12e667a34`. Probe: `spike-scratch/nested-vm/increment-b/`. Raw output: `spike-scratch/nested-vm/increment-b/results/run-4-full-raw.log`, extract in `run-4-evidence.log`. No host module was reloaded: the `nested=0` half ran inside an L1 guest that loads its own `kvm_amd`.

## Hypotheses

- **H1:** `KVM_GET_SUPPORTED_CPUID` reports SVM exactly when `kvm_amd`'s `nested` parameter is on.
- **H2:** with `nested=0`, Cloud Hypervisor accepts `--cpus nested=on` without error, and the guest simply has no `svm`.

## Evidence

| Level / setting | param | leaf 0x80000001 ECX | SVM bit | L2 cpuinfo |
|---|---|---|---|---|
| L0 metal, default | 1 | `0x00c003f7` | 1 | not run (read-only) |
| L1, `nested=1` | 1 | `0x00c003f7` | 1 | `has svm=true`, CH exit 0 |
| L1, `nested=0` | 0 | `0x00c003f3` | 0 | `has svm=false`, CH exit 0, empty stderr |
| Control: L1 `nested=1`, CH without `nested=on` | 1 | `0x00c003f7` | 1 | `has svm=false` |

On the metal host, `/sys/module/kvm_intel/parameters/nested` does not exist (ENOENT).

## Kernel citations (@ v7.0)

- `arch/x86/kvm/svm/svm.c:138-140`: the `nested` parameter, default true, mode 0444.
- `arch/x86/kvm/svm/svm.c:5319-5321`: `X86_FEATURE_SVM` is set only `if (nested)`.
- `arch/x86/kvm/vmx/vmx.c:122-127`: the Intel parameter.
- `arch/x86/kvm/vmx/vmx.c:8194-8195`: VMX is set only `if (nested)`.
- `arch/x86/kvm/x86.c:5075-5084` and `arch/x86/kvm/cpuid.c:1976`: the system ioctl needs only an open `/dev/kvm`, with no VM and no vCPU.
- Cloud Hypervisor fork, `arch/src/x86_64/mod.rs:1233-1245`: clears the VMX or SVM bit when nested is off and never returns an error.

## Edge cases

- The bit to read depends on the vendor: VMX is leaf 1 ECX[5], SVM is leaf 0x80000001 ECX[2]. The other vendor's bit is always clear.
- Reading sysfs needs the vendor's module path, and a missing module is not the same as `nested=0`. The ioctl has no such branch.
- If `/dev/kvm` will not open or the ioctl fails, that is a probe error, not "nesting off", and it needs its own typed outcome.
- CH gives no signal that it ignored `nested=on`. The only way to see it is the L2 guest's cpuinfo.
- Not tested: an Intel host, a host with `npt=0` (`svm.c:209 @ v7.0` gates on NPT; not read in depth).

## Design implications

- **ND-2:** the ioctl is the right fact. It needs no vendor branch, and it reports what is left after all of KVM's own gates. The parameter is mode 0444, so a single read at boot cannot go stale.
- **ND-3:** CH cannot be the one that refuses. On a `nested=0` node an opted-in launch starts cleanly, exits 0 with empty stderr, and the guest lacks `svm`. The refusal has to come from the boot-time node fact, before launch.

Gate recommendation: PROMOTE.
