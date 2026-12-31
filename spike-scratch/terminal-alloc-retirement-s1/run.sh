#!/usr/bin/env bash
# Run on metal: env OVERDRIVE_METAL_LEASE_TIMEOUT_SECONDS=1700 cargo xtask metal run -- spike-scratch/terminal-alloc-retirement-s1/run.sh [iters]
set -euo pipefail
export PATH=$HOME/.cargo/bin:$PATH
here="$(cd "$(dirname "$0")" && pwd)"
iters="${1:-1000}"
T=/tmp/tar-s1-target
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
out="$here/evidence/run-$stamp"; mkdir -p "$out"
work="$(mktemp -d /tmp/tar-s1-work.XXXXXX)"
CARGO_TARGET_DIR=$T cargo build --release --manifest-path "$here/Cargo.toml"

# disposable cgroup parent, production layout beneath it: <root>/overdrive.slice/workloads.slice/<alloc>.scope
own="$(cut -d: -f3 /proc/self/cgroup)"
root=""
for base in /sys/fs/cgroup "/sys/fs/cgroup$own"; do
  cand="$base/ovd-spike-s1-$$"
  if mkdir "$cand" 2>/dev/null; then root="$cand"; break; fi
done
cleanup() {
  if [ -n "$root" ] && [ -d "$root" ]; then find "$root" -depth -type d -exec rmdir {} + 2>/dev/null || true; fi
  rm -rf "$work"
  chown -R "${SUDO_UID:-0}:${SUDO_GID:-0}" "$here" 2>/dev/null || true
}
trap cleanup EXIT
{
  echo "date: $stamp"; echo "uname -r: $(uname -r)"; echo "systemd-detect-virt: $(systemd-detect-virt 2>&1 || true)"
  echo "id: $(id)"; echo "self cgroup: $(cat /proc/self/cgroup)"; echo "cgroup mount: $(grep ' /sys/fs/cgroup ' /proc/mounts)"
  echo "cgroup root used: ${root:-NONE}"; echo "strace: $(command -v strace || echo absent)"
  echo "work fs: $(df -T "$work" | tail -1)"
  echo "git: $(cd "$here" && git rev-parse HEAD) dirty-files: $(cd "$here" && git status --porcelain | wc -l)"
} | tee "$out/env.txt"
[ -n "$root" ] || { echo "could not create a disposable cgroup"; exit 1; }
"$T/release/s1" run "$root" "$work" "$out" "$iters"
echo "cgroup dirs under the disposable root before cleanup: $(find "$root" -type d | wc -l)"
