#!/usr/bin/env bash
# Run on metal: cargo xtask metal run -- bash spike-scratch/restart-history-lost-execution/increment-a/run.sh [scenario...]
# Prereq: OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build (overdrive-dataplane build.rs), guest base image staged.
set -euo pipefail
export PATH=$HOME/.cargo/bin:$PATH
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
out="$here/evidence"; mkdir -p "$out"
T=${LOST_EXEC_TARGET:-/home/administrator/.cache/lost-exec-probe-target}
[ -f "$here/probe/Cargo.lock" ] || cp "$repo/Cargo.lock" "$here/probe/Cargo.lock"
export OVERDRIVE_BPF_OBJECT="${OVERDRIVE_BPF_OBJECT:-$repo/target/bpf/overdrive_bpf.o}"
CARGO_TARGET_DIR=$T cargo build --release --manifest-path "$here/probe/Cargo.toml"
ts=$(date -u +%Y%m%dT%H%M%SZ)
log="$out/run-$ts.log"
{
  echo "SUBSTRATE uname_r=$(uname -r) machine=$(uname -m) virt=$(systemd-detect-virt || true) date=$(date -u +%FT%TZ)"
  echo "CH $(/usr/local/bin/cloud-hypervisor --version) sha256=$(sha256sum /usr/local/bin/cloud-hypervisor | cut -d' ' -f1)"
  echo "KERNEL=$OVERDRIVE_METAL_KERNEL sha256=$(sha256sum "$OVERDRIVE_METAL_KERNEL" | cut -d' ' -f1)"
  echo "ROOTFS=$OVERDRIVE_METAL_ROOTFS sha256=$(sha256sum "$OVERDRIVE_METAL_ROOTFS" | cut -d' ' -f1)"
  echo "REPO_HEAD=$(git -C "$repo" rev-parse HEAD 2>/dev/null || echo unknown)"
  "$T/release/lost-exec-probe" "$@"
} 2>&1 | tee "$log"
exit "${PIPESTATUS[0]}"
