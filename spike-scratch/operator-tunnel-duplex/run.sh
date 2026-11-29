#!/usr/bin/env bash
# Run: cargo xtask metal run -- spike-scratch/operator-tunnel-duplex/run.sh <evidence-subdir> [all|early|bulk]
set -uo pipefail
umask 022
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
out="$here/evidence/${1:?evidence subdir}"
mkdir -p "$out"
exec > >(tee -a "$out/run.log") 2>&1
echo "== env"; echo "uname -r: $(uname -r)"; uname -a; date -u
echo "sha: $(git -C "$root" rev-parse HEAD 2>/dev/null)"; nproc
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
cargo b --release --manifest-path "$here/Cargo.toml" --bins || { echo "BUILD FAILED"; exit 10; }
"$CARGO_TARGET_DIR/release/harness" "$CARGO_TARGET_DIR/release/guestside" "${2:-all}"
echo "harness exit: $?"
