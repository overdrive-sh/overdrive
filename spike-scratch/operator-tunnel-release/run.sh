#!/usr/bin/env bash
# cargo xtask metal run -- spike-scratch/operator-tunnel-release/run.sh
set -euo pipefail
export PATH=$HOME/.cargo/bin:$PATH
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
src="$repo/crates/overdrive-control-plane/src/guest_network.rs"
out="$here/src/pool_extract.rs"
# Byte-faithful extraction of the PRODUCTION pool source (no edits): the plan type and the
# pool (struct .. guest_pool_occupancy). Operations are pub(crate) in production, so the probe
# compiles the real text into its own crate rather than re-implementing it.
awk '/^\/\/\/ Opaque allocation-scoped network plan/{p=1} /^\/\/\/ Allocation-scoped awaited network effects/{p=0} p' "$src" > "$out"
awk '/^\/\/\/ The server.s process-local guest-address lease owner/{p=1} /^\/\/\/ The production \[`GuestAttachmentView`\]/{p=0} p' "$src" >> "$out"
echo "extracted $(wc -l < "$out") lines; sha256(guest_network.rs)=$(sha256sum "$src" | cut -d' ' -f1)"
echo "uname -r: $(uname -r)"
echo "git HEAD: $(git -C "$repo" rev-parse HEAD 2>/dev/null || echo n/a)"
mkdir -p "$here/evidence"
CARGO_TARGET_DIR=/tmp/tunnel-release-probe-target \
  cargo run --release --manifest-path "$here/Cargo.toml" --bin probe 2>&1 | tee "$here/evidence/run-$(date +%s).log"
