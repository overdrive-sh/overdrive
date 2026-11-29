# Findings: nested=on through the production launch path (V-1)

**Verdict: WORKS.** Metal run `2058d81b89ce5dfb75c27014`. Host: AMD EPYC 8024P, `uname -r` = `7.0.0-38-generic`, `kvm_amd nested=1`. Cloud Hypervisor v56.0.0, fork `35ef6fe7e87b1e5d24f362ba941f13d12e667a34`. Probe: `spike-scratch/nested-vm/increment-a/`. Raw output: `evidence-nested-launch-run.log`. (The `git rev-parse` line in the raw log, `745db68…`, is the superproject HEAD; the submodule was not synced to the box.)

## Method

The L1 guest is launched through `CloudHypervisorVmm::create` with a real `VmConfig`. The VMM binary is a shim that appends `,nested=on` to `--cpus`, so the argv matches what the proposed launcher produces. A wrapper logs the argv the real VMM receives. Control run: a wrapper strips `,nested=on`.

## Predicted vs actual

Predicted: the guest has `svm`; API version 12; `KVM_CREATE_VM` succeeds; an inner microVM exits 0; vsock works; a reboot ends the VMM.

Actual argv the VMM received:

```
--cpus boot=4,nested=on  --memory size=2147483648  --kernel …  --cmdline console=ttyS0 panic=1 root=/dev/vda rw overdrive.testpeer=…
--disk path=…,image_type=raw  --serial file=…  --console off  --vsock cid=16785408,backend=vhost-kernel
--api-socket …  --guest-reset-action exit-vmm  --seccomp true  --landlock  --landlock-rules path=…,access=rw
```

VMM `/proc/<pid>/status`: `Uid: 4200 4200 4200 4200`, `NoNewPrivs: 1`, `Seccomp: 2`.

Inside L1:

```
== L1 hwvirt cpu flags: [svm ]
kvm_amd: Nested Virtualization enabled
kvmprobe: KVM_GET_API_VERSION=12
kvmprobe: KVM_CREATE_VM ok vmfd=4
== INNER-GUEST booted: uname=7.0.0-38-generic hwvirt-flags=[]
== INNER VMM exit code=0
# L0 VMM after guest reboot: Ok(Some(ExitStatus(unix_wait_status(0))))
```

The log has no `SIGSYS`, `Bad system call`, `EACCES` or `Permission denied`. The scripted peer connected over vhost-vsock, and `reboot -f` ended the VMM with exit status 0.

Control run (argv `--cpus boot=4`):

```
== L1 hwvirt cpu flags: []
kvm_amd: SVM not supported by CPU 1   → insmod kvm-amd rc=95
ls: /dev/kvm: No such file or directory
cloud-hypervisor: Fatal error: CreateHypervisor(HypervisorCreate(no supported hypervisor))   → INNER VMM exit code=1
```

## Edge cases and limits

- The production `overdrive-init` READY beacon was not run. The guest was the kit's scripted peer, and its vsock connect is the evidence.
- Intel (`vmx`) is untested.
- In the guest, `/dev/kvm` is `root:root 0600`. The guest image has to load `kvm`, `kvm-amd`, `irqbypass` and `ccp`, all of which are modules on this kernel.
- The first attempts failed because of bugs in the probe, not in the product: `KVM_GET_API_VERSION` rejects a non-zero argument, CH v56 requires `image_type=` on `--disk`, and busybox `init=` started a shell instead of running the script.

## Design implications

- The VMM-side change is only `,nested=on` on `--cpus`. It needs no new seccomp or Landlock allowance, and it works with vhost-vsock and `exit-vmm`. This confirms ND-1 and ND-3's launcher contract.
- Without the opt-in, the guest has neither `svm` nor `/dev/kvm`. This is the K-NV-2 observable.
- Loading the modules and setting the `/dev/kvm` mode belong to the guest image. This confirms ND-6.

Gate recommendation: PROMOTE.
