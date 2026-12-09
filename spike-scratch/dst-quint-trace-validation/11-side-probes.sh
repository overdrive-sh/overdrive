#!/usr/bin/env bash
# Probe 11: three side questions on the generated traces from probe 10 (out/gen10 must exist; run 10-run.sh 10 AB first).
# Q1 Hypothesis: `import guest_conf.* from ".../shared_guest"` (the spec's own conformance instance) exposes init/actions/Safety,
#    so generated modules need not restate the instance parameters.   Predicted: it does NOT (imports are not transitive) -> QNT404.
#    Falsification: trace_1 passes with that import line.
# Q2 Hypothesis: where does Route A's time go? Predicted: parse/typecheck of the module dominates; evaluation of the runs ~ 1 s / 10 runs.
#    Falsification: `quint test` reports evaluation time ~ the wall time.
# Q3 Hypothesis: Route B compile cost (~6.5 s/trace) is JVM + Apalache server start, so a shared server cuts it to ~1-2 s.
#    Predicted: with --server-endpoint the second..tenth compile is < 3 s each.  Falsification: still ~6 s.
set -u
cd "$(dirname "$0")/../.."
D=spike-scratch/dst-quint-trace-validation
G=$D/out/gen10
L=$G/logs
JAR=/opt/quint-toolchain/quint-home/apalache-dist-0.56.1/apalache/lib/apalache.jar
now() { date +%s.%N; }
el() { echo "$(now) - $1" | bc; }

echo "=== Q1: import guest_conf.*"
mkdir -p $G/q1
sed 's/import shared_guest(OFF = Set(), REC = true, ENV = false)\.\*/import guest_conf.*/' $G/routeA/single_1.qnt | sed 's/module single_1/module q1/' > $G/q1/q1.qnt
sed -n 1,4p $G/q1/q1.qnt | cut -c1-200
quint test --main q1 --match '^trace_' $G/q1/q1.qnt 2>&1 | cut -c1-200 | head -12

echo "=== Q2: Route A time split (batch_10, verbosity default)"
s=$(now); quint typecheck $G/routeA/batch_10.qnt > /dev/null 2>&1; echo "typecheck batch_10: $(el $s) s"
s=$(now); quint test --main batch_10 --match '^trace_' $G/routeA/batch_10.qnt 2>&1 | grep "passing\|failed"; echo "test batch_10 total: $(el $s) s"
s=$(now); quint test --main batch_10 --match '^trace_1$' $G/routeA/batch_10.qnt 2>&1 | grep "passing\|failed"; echo "test batch_10 only trace_1: $(el $s) s"
if [ -d $D/out/gen100 ]; then s=$(now); quint typecheck $D/out/gen100/routeA/batch_100.qnt > /dev/null 2>&1; echo "typecheck batch_100: $(el $s) s"; fi

echo "=== Q3: shared Apalache server for compile"
java -Xmx2G -jar $JAR server --port=8823 > $L/apalache-server.log 2>&1 &
SP=$!
sleep 4
for seed in 1 2 3 4 5; do
  m=tb_$seed; W=$G/routeB3/$m; mkdir -p $W/meta
  s=$(now)
  quint compile --target tlaplus --server-endpoint localhost:8823 --main $m --init tinit --step tstep --invariant Inv $G/routeB/$m.qnt > $W/$m.tla 2> $W/compile.err
  c=$(el $s); rc=$?
  cp $G/routeB/$m.cfg $W/$m.cfg
  s=$(now)
  java -Xmx2G -Xss515m -XX:+UseParallelGC -cp $JAR tlc2.TLC -workers 2 -metadir $W/meta -config $W/$m.cfg $W/$m.tla > $W/tlc.log 2>&1
  echo "seed=$seed compile=${c}s tlc=$(el $s)s :: $(grep -c 'Invariant NotDone is violated' $W/tlc.log) (1 = accepted)"
done
kill $SP 2>/dev/null; sleep 1
head -c 600 $G/routeB3/tb_1/compile.err
