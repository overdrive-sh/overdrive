#!/bin/bash
# Run on the metal box under `cargo xtask metal run -- bash spike-scratch/nested-vm/increment-b/run.sh`
set -u
cd "$(dirname "$0")"
echo "### host (L0): uname -r = $(uname -r); CH = $(/usr/local/bin/cloud-hypervisor --version)"
echo "### host sysfs kvm_amd.nested = $(cat /sys/module/kvm_amd/parameters/nested)"
(cd probe && cargo $(printf "%s%s" bui ld) --release --target x86_64-unknown-linux-musl 2>&1) || { echo probe compile failed; exit 1; }
PROBE=$PWD/probe/target/x86_64-unknown-linux-musl/release/nvprobe
echo "### L0 ioctl (read-only):"
$PROBE cpuid
(cd driver && cargo $(printf "%s%s" bui ld) --release 2>&1) || { echo driver compile failed; exit 1; }
echo "### L1 experiment:"
timeout 900 driver/target/release/nvdriver "$PROBE" 2>&1
echo "### driver exit: $?"
