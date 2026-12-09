#!/usr/bin/env bash
# Spike V-8 driver. Run: cargo xtask metal run -- bash spike-scratch/dst-settle/run.sh
# Hypothesis: on stable tokio, current_thread + start_paused, gateway traces (a) as the rig runs may diverge;
#             (b) with a 1ns-sleep settle after every SimClock tick and Route apply/withdraw are 0/N divergent.
# Predicted: (b) 0/100 twin mismatches, 0 cross-process differing lines. Falsification: (b) diverges.
set -u
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR=$PWD/target/spike-settle
D=spike-scratch/dst-settle
N=${N:-100}
echo "uname -r: $(uname -r)"; rustc --version; grep -A1 'name = "tokio"' $D/Cargo.lock | head -2
if [ ! -f target/bpf/overdrive_bpf.o ]; then OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build 2>&1 | tail -3; fi
cargo b""uild --release --manifest-path $D/Cargo.toml --bins 2>&1 | grep -E "^error|Finished" -A6 | head -40
B=$CARGO_TARGET_DIR/release/settle
RUSTFLAGS="--cfg tokio_unstable" CARGO_TARGET_DIR=$PWD/target/spike-settle-unstable cargo b""uild --release --manifest-path $D/Cargo.toml --bins 2>&1 | grep -E "^error|Finished" -A6 | head -20
U=$PWD/target/spike-settle-unstable/release/settle
[ -x $B ] || { echo "BUILD FAILED"; exit 1; }
echo "=== sample trace seed 3 (settle=1)"; $B trace 1 1 3 | head -70
echo "=== barrier probes"; $B barrier $N 1
for st in 0 1 2; do
  echo; echo "=== gateway in-process twin, fresh runtime per run, settle=$st"
  $B twin $N $st
  echo "--- cross-process (3 procs) settle=$st"
  for p in 1 2 3; do $B dump 40 $st > /tmp/settle-dump-$st-$p.txt; done
  for p in 2 3; do echo "proc1 vs proc$p differing seeds (semantic digest): $(diff <(awk '{print $1,$2}' /tmp/settle-dump-$st-1.txt) <(awk '{print $1,$2}' /tmp/settle-dump-$st-$p.txt) | grep -c '^<')"; done
done
for st in 0 1; do echo; echo "=== control (unbiased select! timer-vs-event, tick then event), settle-between=$st"; $B control $N $st; done

for st in 0 1; do
  echo; echo "=== UNSTABLE build (--cfg tokio_unstable + rng_seed from seed): gateway twin settle=$st"; $U twin $N $st
  echo "--- control settle-between=$st (unstable, rng_seed=i)"; $U control $N $st
done
echo; echo "=== UNSTABLE cross-process settle=1"
for p in 1 2 3; do $U dump 40 1 > /tmp/settle-udump-$p.txt; done
for p in 2 3; do echo "proc1 vs proc$p differing seeds: $(diff <(awk '{print $1,$2}' /tmp/settle-udump-1.txt) <(awk '{print $1,$2}' /tmp/settle-udump-$p.txt) | grep -c '^<')"; done
