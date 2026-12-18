#!/usr/bin/env bash
# Spike dst-loopback-settle driver. Run: cargo xtask metal run -- bash spike-scratch/dst-loopback-settle/run.sh [stage]
# stages: build | k | p1 | p2 | all (default). See src/bin/{kprobe,p1,p2}.rs headers for Hypothesis/Prediction/Falsification.
set -u
cd "$(dirname "$0")/../.."
D=spike-scratch/dst-loopback-settle
STAGE=${1:-all}
mkdir -p $D/results
exec > >(tee $D/results/$STAGE.log) 2>&1  # evidence retained beside the probe; pull with `cargo xtask metal pull`
N1=${N1:-400}
export CARGO_TARGET_DIR=$PWD/target/spike-loopback
UT=$PWD/target/spike-loopback-unstable
echo "stage=$STAGE uname -r: $(uname -r)  nproc=$(nproc)"; rustc --version; grep -A1 'name = "tokio"' $D/Cargo.lock | head -2
if [ ! -f target/bpf/overdrive_bpf.o ]; then OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build 2>&1 | tail -3; fi
# stable = no tokio_unstable: an EMPTY RUSTFLAGS overrides .cargo/config.toml's target.'cfg(unix)'.rustflags (--cfg tokio_unstable).
RUSTFLAGS="" cargo b""uild --release --manifest-path $D/Cargo.toml --bins 2>&1 | grep -E "^(error|warning: unused)|Finished" -A8 | head -60
RUSTFLAGS="--cfg tokio_unstable" CARGO_TARGET_DIR=$UT cargo b""uild --release --manifest-path $D/Cargo.toml --bins 2>&1 | grep -E "^error|Finished" -A8 | head -30
S=$CARGO_TARGET_DIR/release; U=$UT/release
[ -x $S/kprobe ] && [ -x $U/p1 ] || { echo "BUILD FAILED"; exit 1; }
[ "$STAGE" = build ] && exit 0
NCPU=$(nproc)
load_start() { # flood + burn pinned to CPU 0 (the CPU the probe is pinned to) and burn on every other CPU
  $S/kprobe flood 0 16 $1 & LP1=$!
  $S/kprobe burn 0 6 $1 & LP2=$!
  $S/kprobe burn - $((NCPU * 2)) $1 & LP3=$!
  sleep 1
}
load_stop() { kill $LP1 $LP2 $LP3 2>/dev/null; wait $LP1 $LP2 $LP3 2>/dev/null; }

if [ "$STAGE" = all ] || [ "$STAGE" = k ]; then
  echo; echo "################ K-probe (raw syscalls, no tokio), UNLOADED, unpinned"; $S/kprobe run 20000 -
  echo; echo "################ K-probe UNLOADED, pinned cpu 0"; $S/kprobe run 20000 0
  echo; echo "################ K-probe LOADED (16 loopback flood threads + 6 burn threads pinned to cpu 0, 2x ncpu burn threads elsewhere); probe pinned cpu 0"
  load_start 120; $S/kprobe run 20000 0; load_stop
fi

if [ "$STAGE" = all ] || [ "$STAGE" = p1 ]; then
  for b in $S $U; do
    echo; echo "################ P1 [$b] UNLOADED N=$N1"; $b/p1 all $N1
    sleep 65  # let TIME_WAIT 4-tuples from the FIN stimuli drain before the next run
  done
  echo; echo "################ P1 [stable] LOADED (same load as K-probe), p1 pinned cpu 0"
  load_start 600; PIN_CPU=0 $S/p1 s1 200; PIN_CPU=0 $S/p1 s2 200; PIN_CPU=0 $S/p1 s4 1000; load_stop; sleep 65
  echo; echo "################ P1 [unstable] LOADED"
  load_start 600; PIN_CPU=0 $U/p1 s1 200; PIN_CPU=0 $U/p1 s2 200; load_stop
fi

if [ "$STAGE" = all ] || [ "$STAGE" = s6 ]; then
  for b in $S $U; do echo; echo "################ P1 S6 [$b]"; $b/p1 s6 1; done
  echo; echo "################ P1 S4 only, N=1000, stable then unstable"; $S/p1 s4 1000; $U/p1 s4 1000
fi

if [ "$STAGE" = all ] || [ "$STAGE" = p2 ]; then
  for b in $S $U; do
    echo; echo "################ P2 [$b] legacy (unpaused enable_all) 10 seeds"; $b/p2 legacy 10
    echo; echo "################ P2 [$b] paused, unchanged scenario text, 100 seeds x twin"; $b/p2 paused 100
    echo; echo "################ P2 [$b] paused + settle after every SimClock tick, 100 seeds x twin"; $b/p2 settle 100
  done
  echo; echo "################ P2 [stable] paused+settle LOADED, pinned cpu 0"
  load_start 900; PIN_CPU=0 $S/p2 settle 100; PIN_CPU=0 $S/p2 paused 100; load_stop
fi
exit 0
