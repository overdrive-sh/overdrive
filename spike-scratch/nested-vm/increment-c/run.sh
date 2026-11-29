#!/bin/bash
# V-4 driver. Runs on the metal box as root via
#   cargo xtask metal run -- bash spike-scratch/nested-vm/increment-c/run.sh
set -u
cd "$(dirname "$0")"
echo "# uname -r: $(uname -r)"
cargo build -q --release --target x86_64-unknown-linux-musl --manifest-path kvmprobe/Cargo.toml 2>&1 || exit 1
cargo build -q --release --bin launch 2>&1 || exit 1
timeout 1500 ./target/release/launch > launch.log 2>&1
echo "# launch exit=$?"
cat launch.log
