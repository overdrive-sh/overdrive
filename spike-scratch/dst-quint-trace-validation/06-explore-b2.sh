#!/usr/bin/env bash
# Probe 06: Route B direct TLC on `quint compile --target tlaplus` stdout (TLA+ is on stdout; --out is the JSON IR).
# Hypothesis: TLC 2.19 accepts the compiled TLA+ unmodified with a 3-line generated cfg; the compiled module also
#             defines Inv and NotDone under their own names so one cfg can list both invariants.
# Predicted:  rc=0 compile; TLC: NotDone violated at State 10/11 (accepted); Inv holds until then.
# Falsification: TLC parse error; names not present.
set -u
cd "$(dirname "$0")/../.."
D=spike-scratch/dst-quint-trace-validation
G=$D/out/gen10
L=$G/logs
JAR=/opt/quint-toolchain/quint-home/apalache-dist-0.56.1/apalache/lib/apalache.jar
t() { local name=$1; shift; local s=$(date +%s.%N); "$@" > $L/$name.log 2>&1; local rc=$?; echo "[time] $(echo "$(date +%s.%N) - $s" | bc) s rc=$rc :: $name :: $*"; }
W=$G/routeB2/tb_3; mkdir -p $W
s=$(date +%s.%N)
quint compile --target tlaplus --main tb_3 --init tinit --step tstep --invariant Inv $G/routeB/tb_3.qnt > $W/tb_3.tla 2> $L/B2_compile.err
echo "[time] $(echo "$(date +%s.%N) - $s" | bc) s :: quint compile (stdout -> tla)"
ls -la $W/tb_3.tla; head -c 600 $L/B2_compile.err
echo "--- definitions in compiled TLA+"
grep -n "^[A-Za-z_0-9]* ==" $W/tb_3.tla | awk -F'==' '{print $1}' | tr '\n' ' ' | cut -c1-2500; echo
printf 'INIT q_init\nNEXT q_step\nINVARIANT q_inv\n' > $W/tb_3.cfg
mkdir -p $W/meta
t B2_tlc java -Xmx2G -Xss515m -cp $JAR tlc2.TLC -workers 4 -metadir $W/meta -config $W/tb_3.cfg $W/tb_3.tla
grep -v "^Parsing\|^Semantic" $L/B2_tlc.log | cut -c1-200 | head -60
