#!/usr/bin/env bash
# Probe 04: exploratory first contact with both routes on the generated 10 traces.
# Hypothesis A: `quint test` replays a generated run (init + 8..30 spec actions with params, Safety+obs-equality
#               after each) and passes for every real trace; one 10-run batch module typechecks in < 20 s.
# Predicted A:  10/10 pass, batch wall time ~ 2-6 s (quint startup dominates; the rust evaluator ~ms per run).
# Falsification A: any real trace fails (=> spec/owner mismatch or generator bug), or typecheck/translation errors.
# Hypothesis B: `quint compile --target tlaplus` accepts the trace module; TLC (via quint verify --backend tlc)
#               with --invariants Inv,NotDone reports NotDone violated (= trace accepted) for a real trace.
# Predicted B:  compile ok; verify reports a violation of NotDone at depth N+1 for each real trace.
# Falsification B: compile/typecheck error, TLC rejects, or TLC cannot take the compiled output unmodified.
set -u
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR=$PWD/target/spike-dst-quint
D=spike-scratch/dst-quint-trace-validation
G=$D/out/gen10
L=$G/logs
rm -rf $G; mkdir -p $L
cargo run -q --release --manifest-path $D/trace-gen/Cargo.toml -- --out $G --first-seed 1 --count 10 --steps 30 \
  --spec-import ../../../../../specs/quint/shared-guest-owner/shared_guest > $L/gen.log 2>&1 || { echo GEN FAILED; exit 1; }
grep "^seed\|^base\|^neg" $L/gen.log
t() { local name=$1; shift; local s=$(date +%s.%N); "$@" > $L/$name.log 2>&1; local rc=$?; echo "[time] $(echo "$(date +%s.%N) - $s" | bc) s rc=$rc :: $name :: $*"; }
echo "=== Route A: batch of 10"
t A_batch quint test --main batch_10 --match 't_' $G/routeA/batch_10.qnt
head -c 3000 $L/A_batch.log
echo "=== Route A: single seed 3"
head -c 1800 $G/routeA/single_3.qnt; echo
t A_single3 quint test --main single_3 --match 't_' $G/routeA/single_3.qnt
head -c 3000 $L/A_single3.log
echo "=== Route B: module seed 3"
head -c 3000 $G/routeB/tb_3.qnt; echo
t B_compile3 quint compile --target tlaplus --main tb_3 --init tinit --step tstep --invariant Inv $G/routeB/tb_3.qnt --out $G/routeB/tb_3.tla
cut -c1-300 $L/B_compile3.log | head -30
ls -la $G/routeB/tb_3.tla; grep -n "^q_\|MODULE\|^tb_3_pc" $G/routeB/tb_3.tla | head -20
echo "=== Route B: quint verify tlc seed 3"
t B_verify3 quint verify --backend tlc --main tb_3 --init tinit --step tstep --invariants Inv,NotDone $G/routeB/tb_3.qnt --out-itf $G/routeB/tb_3.itf.json
cut -c1-300 $L/B_verify3.log | grep -v "^Parsing\|^Semantic" | head -60
