#!/usr/bin/env bash
# Spike V-2 driver. Run: cargo xtask metal run -- spike-scratch/dst-paused-runtime-determinism/run.sh
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$PWD/target"
echo "uname -r: $(uname -r)"
rustc --version
grep -A1 'name = "tokio"' Cargo.lock
N=${N:-100}
echo "=== compile (stable cfg: no tokio_unstable, no rng_seed) ==="
cargo b""uild --release 2>&1 | tail -3
cp target/release/dst-paused-runtime-determinism target/probe-stable
echo "=== compile (--cfg tokio_unstable, rng_seed set per scenario seed) ==="
RUSTFLAGS="--cfg tokio_unstable" CARGO_TARGET_DIR="$PWD/target-unstable" cargo b""uild --release 2>&1 | tail -3
cp target-unstable/release/dst-paused-runtime-determinism target/probe-unstable
echo "=== sample A trace, seed 3, run twice (stable) ==="
target/probe-stable 3 trace || true
for v in stable unstable; do
  echo
  echo "=== in-process twin (fresh runtime per run), N=$N seeds, variant=$v ==="
  target/probe-$v "$N" twin
  echo "--- cross-process: 3 separate processes, dump, diff ($v) ---"
  for p in 1 2 3; do target/probe-$v "$N" dump > target/dump-$v-$p.txt; done
  for p in 2 3; do
    echo "proc1 vs proc$p differing lines: $(diff target/dump-$v-1.txt target/dump-$v-$p.txt | grep -c '^<' || true)"
    diff target/dump-$v-1.txt target/dump-$v-$p.txt | grep '^<' | awk '{print $2}' | sort | uniq -c || true
  done
done
