#!/usr/bin/env bash
# Run: cargo xtask metal run -- bash spike-scratch/dst-redb-poison-recovery/run.sh
# Hypothesis: redb poison is sticky (PreviousIo on every later write txn); reopen from the same file heals with
#   all committed entries intact and the failed txn absent-or-whole. Falsification: reopen fails / loses / tears.
set -u
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR=$PWD/target/spike-redb-poison
D=spike-scratch/dst-redb-poison-recovery
echo "uname -r: $(uname -r)"; rustc --version; grep -A1 'name = "redb"' Cargo.lock | head -2
cargo b""uild --release --manifest-path $D/Cargo.toml 2>&1 | grep -E "^(error|warning: unused)|Finished" -A8 | head -60
B=$CARGO_TARGET_DIR/release/redb-poison
[ -x $B ] || { echo BUILD FAILED; exit 1; }
$B
