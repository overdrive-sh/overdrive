# Findings: depth L0 → L1 → L2 → L3 (V-4)

**Verdict: WORKS.** Metal run `ef9b4071fb679f4a9cd74058`, using the same host, kernel `7.0.0-38-generic` and CH fork `35ef6fe7e` as V-1. Probe: `spike-scratch/nested-vm/increment-c/`. Raw output: `evidence-nested-depth-run.log`.

## Method

- L1 is a test-kit guest, nested through the kit.
- L2 is started inside L1 with `--cpus boot=2,nested=on`.
- L3 is started inside L2 with plain `cloud-hypervisor`, without `nested=on`.
- Each launch is bounded by `timeout`: 300 s for L2, 150 s for L3.

## Predicted vs actual

Predicted: L3 boots and exits 0. Actual:

```
== L1 uname -r: 7.0.0-38-generic   hwvirt flags: [svm ]   KVM_GET_API_VERSION=12   KVM_CREATE_VM ok vmfd=4
== L2 uname -r: 7.0.0-38-generic   hwvirt flags: [svm ]   kvm_amd: Nested Virtualization enabled
   kvmprobe: KVM_GET_API_VERSION=12   KVM_CREATE_VM ok vmfd=4
== L3 uname -r: 7.0.0-38-generic   hwvirt flags: []
== L3 VMM exit code=0
== L2 VMM exit code=0
== L1 script done          # whole L1 exec returned Ok(0) after 19.3 s
```

Kernel-clock time to the guest's init grew with depth: L1 about 0.5–1 s, L2 about 2.2 s, L3 about 7.6 s. This is one run and not a measurement.

## Limits

AMD only, one run, and L3 was a trivial busybox guest.

## Design implications

- The dev box at L1 can run the lane, whose test guests are at L2 and whose workload VMs are at L3. AC-11 stands as written, which resolves ND-7 and CA-2 without narrowing AC-11.
- At each level the guest needs only `kvm` and `kvm-amd`, plus `nested=on` from its parent.

Gate recommendation: PROMOTE.
