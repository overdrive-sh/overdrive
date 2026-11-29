#!/bin/bash
echo "uname: $(uname -r)"; grep -m1 'model name' /proc/cpuinfo; grep -m1 -o -w 'svm\|vmx' /proc/cpuinfo
echo "kvm_amd nested: $(cat /sys/module/kvm_amd/parameters/nested 2>&1)"
ls -l /dev/kvm /dev/vhost-vsock
which busybox; file $(which busybox) 2>&1; ls /usr/bin/busybox
ls /lib/modules/$(uname -r)/kernel/arch/x86/kvm/
ls /lib/modules/$(uname -r)/kernel/drivers/crypto/ccp/ /lib/modules/$(uname -r)/kernel/virt/lib/ 2>&1
systemd-detect-virt; id; echo OVERDRIVE_METAL_RUN_ID=$OVERDRIVE_METAL_RUN_ID; env | grep OVERDRIVE
df -h /home/ubuntu /tmp /var/tmp | cat
cargo --version; rustup target list --installed 2>&1
