#!/usr/bin/env bash
# Probe 03: run trace-gen against the production crate (by path) and generate 10 traces + controls.
# Hypothesis:        OwnerCore under a seeded schedule yields real traces; generator output is well-formed Quint.
# Predicted outcome: cargo compiles trace-gen on metal; 10 traces, most with 15-40 steps; Quint files emitted.
# Falsification:     the spike crate cannot depend on overdrive-testing by path, or all traces are tiny.
set -eu
cd "$(dirname "$0")/../.."
D=spike-scratch/dst-quint-trace-validation
export CARGO_TARGET_DIR=$PWD/target/spike-dst-quint
rm -rf $D/out/gen10
cargo run --release --manifest-path $D/trace-gen/Cargo.toml -- --out $D/out/gen10 --first-seed 1 --count 10 --steps 30 \
  --spec-import ../../../../../specs/quint/shared-guest-owner/shared_guest
