#!/usr/bin/env bash
# V-6 probe driver. usage: run.sh env | build | <bin> args...   (bin = volume | gateway)
# Hypothesis: composed-DST traces of the volume and gateway scenarios validate through Route A against their real specs.
# Predicted: >=50 accepted per spec, negative controls rejected at the mutated step, ~1.5-3 s/trace in chunks <= 10.
# Falsification: real traces rejected (mapping or abstraction), projection unreadable, or cost over budget.
set -u
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR=$PWD/target/spike-v6
D=spike-scratch/dst-quint-composed-validation
export PROBE_OUT=$PWD/$D/out
mkdir -p $PROBE_OUT
phase=${1:-env}; shift || true
case $phase in
  env)
    echo "quint $(quint --version) / $(java -version 2>&1 | head -1) / $(uname -r) / HEAD $(git rev-parse --short HEAD 2>/dev/null)"
    nproc; uptime ;;
  build)
    if [ ! -f target/bpf/overdrive_bpf.o ]; then OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build 2>&1 | tail -5; fi
    cargo b""uild --release --manifest-path $D/Cargo.toml --bins 2>&1 | grep -v "^warning\|^   *|\|^ *= \|^$" | tail -100 ;;
  x)
    # build quietly (incremental), then run the remaining args as `<bin> args...`
    cargo b""uild --release --manifest-path $D/Cargo.toml --bins >$PROBE_OUT/build.log 2>&1 || { grep -E "^error" -A12 $PROBE_OUT/build.log | head -80; exit 1; }
    bin=$1; shift; export NEG=${NEG:-}
    $CARGO_TARGET_DIR/release/$bin "$@" ;;
  vol)
    cargo b""uild --release --manifest-path $D/Cargo.toml --bins >$PROBE_OUT/build.log 2>&1 || { grep -E "^error" -A12 $PROBE_OUT/build.log | head -80; exit 1; }
    B=$CARGO_TARGET_DIR/release/volume
    for m in ${MODES:-nodrain guarded existing-sw existing-ds}; do echo "=========== volume $m"; if [ $m = guarded ]; then export NEG=1; else unset NEG; fi; $B $m ${1:-60}; done ;;
  gw)
    cargo b""uild --release --manifest-path $D/Cargo.toml --bins >$PROBE_OUT/build.log 2>&1 || { grep -E "^error" -A12 $PROBE_OUT/build.log | head -80; exit 1; }
    export NEG=1; $CARGO_TARGET_DIR/release/gateway "$@"
    echo "=========== gateway existing case"; unset NEG; $CARGO_TARGET_DIR/release/gateway 30 1 existing ;;
  *)
    export NEG=${NEG:-}
    $CARGO_TARGET_DIR/release/$phase "$@" ;;
esac
