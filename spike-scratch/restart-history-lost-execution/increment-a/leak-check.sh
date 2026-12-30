#!/usr/bin/env bash
# Post-run hygiene: nothing of this spike (alloc ids spk-*) may be left on the box.
set -uo pipefail
echo "uname_r=$(uname -r)"
echo "--- scopes:";  ls /sys/fs/cgroup/overdrive.slice/workloads.slice 2>&1 | grep '^spk-' || echo none
echo "--- run dirs:"; ls /run/overdrive/vm 2>&1 | grep '^spk-' || echo none
echo "--- vmm processes naming spk-:"; pgrep -af 'cloud-hypervisor.*spk-' || echo none
