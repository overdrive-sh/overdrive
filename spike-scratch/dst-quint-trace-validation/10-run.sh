#!/usr/bin/env bash
# Probe 10: the measured runs. usage: 10-run.sh <N traces> <steps-ok: routes to run: A|B|AB|neg>
#
# Hypothesis A: every real OwnerCore trace replays as a Quint `run` against shared_guest.qnt (enabled at every step,
#               observed projection == spec state, Safety holds); a spec-illegal step and a wrong observed state are
#               rejected naming the step. Per-batch wall ~ 2-6 s for 10 and < 20 s for 100 (one quint process).
# Hypothesis B: the same traces, as a Quint trace module compiled to TLA+ and run through TLC unmodified, are
#               accepted (NotDone violated at pc=N with ObsMatch and Safety holding); the two negative controls are
#               rejected (Deadlock at the illegal step; ObsMatch violated at the wrong state). Per trace ~ 7 s
#               (quint compile + JVM startup dominates), so ~ 70 s per 10 and ~ 12 min per 100.
# Falsification: any real trace rejected; any negative control accepted; step not named.
set -u
cd "$(dirname "$0")/../.."
N=${1:-10}
MODE=${2:-AB}
SINGLES=${3:-$N}
export CARGO_TARGET_DIR=$PWD/target/spike-dst-quint
D=spike-scratch/dst-quint-trace-validation
G=$D/out/gen$N
L=$G/logs
JAR=/opt/quint-toolchain/quint-home/apalache-dist-0.56.1/apalache/lib/apalache.jar
now() { date +%s.%N; }
el() { echo "$(now) - $1" | bc; }
rm -rf $G; mkdir -p $L
cargo run -q --release --manifest-path $D/trace-gen/Cargo.toml -- --out $G --first-seed 1 --count $N --steps 30 \
  --spec-import ../../../../../specs/quint/shared-guest-owner/shared_guest > $L/gen.log 2>&1 || { echo GEN FAILED; cat $L/gen.log; exit 1; }
echo "env: $(quint --version) / $(java -version 2>&1 | head -1) / TLC 2.19 in apalache.jar / $(uname -r)"
echo "generated $N traces; step counts: $(grep -c '^seed' $L/gen.log) lines"; grep "^seed" $L/gen.log | awk '{s+=$3; if($3>m)m=$3; if(mi==0||$3<mi)mi=$3} END{print "steps/trace avg", s/NR, "min", mi, "max", m}'

coverage() {
  echo "action coverage over $N traces (step counts):"
  cat $G/traces/trace_*.json | grep '"action"' | sort | uniq -c | sort -rn
}
coverage

routeA_batch() {
  local s=$(now)
  quint test --main batch_$N --match '^trace_' $G/routeA/batch_$N.qnt > $L/A_batch.log 2>&1
  local rc=$?
  echo "[Route A batch of $N] wall $(el $s) s rc=$rc"
  cat $L/A_batch.log | cut -c1-200 | head -${2:-25}
}

routeA_singles() {
  local tot=0 s e
  for seed in $(seq 1 ${SINGLES:-$N}); do
    s=$(now)
    quint test --main single_$seed --match '^trace_' $G/routeA/single_$seed.qnt > $L/A_single_$seed.log 2>&1
    rc=$?
    e=$(el $s); echo "A single seed=$seed rc=$rc wall=${e}s"
  done
}

# classify a TLC log: ACCEPT / REJECT(reason, step)
classify() {
  local log=$1 n=$2
  local last=$(grep -o "pc = [0-9]*" $log | tail -1 | grep -o "[0-9]*$")
  if grep -q "Invariant NotDone is violated" $log; then echo "ACCEPT (trace completed: pc=$last = N=$n, ObsMatch+Safety held on every state)"
  elif grep -q "Invariant ObsMatch is violated" $log; then echo "REJECT observed-state mismatch: state after step $last"
  elif grep -q "_Safety is violated" $log; then echo "REJECT spec invariant (Safety) violated: state after step $last"
  elif grep -q "Deadlock reached" $log; then echo "REJECT step $((last+1)) not enabled by the spec (TLC deadlock at pc=$last)"
  else echo "UNKNOWN (see log)"; fi
}

routeB_one() {
  local m=$1 W=$G/routeB2/$1
  mkdir -p $W/meta
  quint compile --target tlaplus --main $m --init tinit --step tstep --invariant Inv $G/routeB/$m.qnt > $W/$m.tla 2> $W/compile.err
  local crc=$?
  cp $G/routeB/$m.cfg $W/$m.cfg
  java -Xmx2G -Xss515m -XX:+UseParallelGC -cp $JAR tlc2.TLC -workers 2 -metadir $W/meta -config $W/$m.cfg $W/$m.tla > $W/tlc.log 2>&1
  local trc=$?
  local nsteps=$(grep -c '[{] a: "' $G/routeB/$m.qnt)
  echo "compile_rc=$crc tlc_rc=$trc :: $(classify $W/tlc.log $nsteps)"
}

routeB_all() {
  local tot_s=$(now) s
  for seed in $(seq 1 $N); do
    s=$(now)
    r=$(routeB_one tb_$seed)
    echo "B seed=$seed wall=$(el $s)s $r"
  done
  echo "[Route B total for $N traces] wall $(el $tot_s) s"
}

case "$MODE" in
  A)   routeA_batch; routeA_singles ;;
  Abatch) routeA_batch x 30 ;;
  B)   routeB_all ;;
  AB)  routeA_batch; routeA_singles; routeB_all ;;
  neg)
    for label in neg_illegal neg_state; do
      echo "================ $label: $(grep -h mutation $G/traces/$label.json | head -1)"
      echo "---- Route A"
      s=$(now)
      quint test --main $label --match '^(full|prefix_[0-9]+|inv_only)$' $G/routeA/$label.qnt > $L/A_$label.log 2>&1
      rc=$?; echo "[wall $(el $s) s] rc=$rc"
      cut -c1-220 $L/A_$label.log | head -60
      echo "---- Route B"
      s=$(now); r=$(routeB_one $label); echo "wall=$(el $s)s $r"
    done ;;
esac
