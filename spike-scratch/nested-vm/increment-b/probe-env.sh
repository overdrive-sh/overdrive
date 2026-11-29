#!/bin/bash
uname -r; uname -m; systemd-detect-virt; echo "KERNEL=$OVERDRIVE_METAL_KERNEL ROOTFS=$OVERDRIVE_METAL_ROOTFS"
grep -m1 'model name' /proc/cpuinfo; grep -m1 -o -w 'svm\|vmx' /proc/cpuinfo
for m in kvm_amd kvm_intel; do cat /sys/module/$m/parameters/nested 2>&1; done
ls -la /opt/overdrive-testing /lib/overdrive-testing 2>&1 | head -30
which cloud-hypervisor; ls /usr/local/bin | head -30
ls -la "$OVERDRIVE_METAL_KERNEL" "$OVERDRIVE_METAL_ROOTFS"
ls /var/lib/overdrive-metal 2>&1 | head
