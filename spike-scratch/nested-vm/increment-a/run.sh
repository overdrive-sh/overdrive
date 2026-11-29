#!/bin/bash
# V-1 driver. Runs on the metal box as root via
#   cargo xtask metal run -- bash spike-scratch/nested-vm/increment-a/run.sh
set -u
cd "$(dirname "$0")"
OUT=out; mkdir -p $OUT
echo "# uname -r: $(uname -r)"
echo "# vendors/cloud-hypervisor: $(git -C ../../../vendors/cloud-hypervisor rev-parse HEAD 2>&1)"
cargo build -q --release --target x86_64-unknown-linux-musl --manifest-path kvmprobe/Cargo.toml 2>&1 || exit 1
cargo build -q --release --bin launch 2>&1 || exit 1
for mode in ${MODES:-nested control}; do
  echo "################ MODE $mode ################"
  timeout 900 ./target/release/launch $mode > $OUT/$mode.log 2>&1
  echo "# launch $mode exit=$?"
  cat $OUT/$mode.log
done
