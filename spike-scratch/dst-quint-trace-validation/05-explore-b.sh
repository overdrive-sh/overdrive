#!/usr/bin/env bash
# Probe 05: Route B mechanics.
# Hypothesis: the compiled TLA+ (quint compile --target tlaplus) is accepted by TLC unmodified when driven by
#             `java -cp apalache.jar tlc2.TLC` with a generated cfg (INIT q_init / NEXT q_step / INVARIANT ...);
#             compiled names for Inv / NotDone are addressable (prefixed) so both can be listed in the cfg.
# Predicted:  TLC runs; with INVARIANT NotDone it reports "Invariant ... is violated" at depth 10 for seed 3 (accepted);
#             with INVARIANT Inv it reports no error.
# Falsification: TLC parse/semantic error on the compiled file, or q_inv/other names not emitted.
set -u
cd "$(dirname "$0")/../.."
D=spike-scratch/dst-quint-trace-validation
G=$D/out/gen10
L=$G/logs
JAR=/opt/quint-toolchain/quint-home/apalache-dist-0.56.1/apalache/lib/apalache.jar
t() { local name=$1; shift; local s=$(date +%s.%N); "$@" > $L/$name.log 2>&1; local rc=$?; echo "[time] $(echo "$(date +%s.%N) - $s" | bc) s rc=$rc :: $name :: $*"; }
echo "--- names in compiled TLA (tb_3)"
grep -n "^[A-Za-z_0-9]* ==" $G/routeB/tb_3.tla | cut -c1-120 | awk -F'==' '{print $1}' | tr '\n' ' ' | cut -c1-3000; echo
grep -n "Inv\b\|NotDone\|q_inv" $G/routeB/tb_3.tla | cut -c1-160 | head -20
echo "--- biggest definitions (line count by def)"
awk '/^[A-Za-z_0-9]+ ==/{if(name)print n, name; name=$1; n=0} {n++} END{print n,name}' $G/routeB/tb_3.tla | sort -rn | head -8
echo "--- direct TLC on compiled output, NotDone"
t B2_compile_notdone quint compile --target tlaplus --main tb_3 --init tinit --step tstep --invariant NotDone $G/routeB/tb_3.qnt --out $G/routeB/tb_3_notdone.tla
printf 'INIT q_init\nNEXT q_step\nINVARIANT q_inv\n' > $G/routeB/tb_3_notdone.cfg
mkdir -p $G/tlc_meta1
t B2_tlc_notdone java -Xmx2G -Xss515m -cp $JAR tlc2.TLC -deadlock -workers 4 -metadir $G/tlc_meta1 -config $G/routeB/tb_3_notdone.cfg $G/routeB/tb_3_notdone.tla
grep -v "^Parsing\|^Semantic" $L/B2_tlc_notdone.log | cut -c1-250 | head -70
echo "--- direct TLC on compiled output, Inv"
t B2_compile_inv quint compile --target tlaplus --main tb_3 --init tinit --step tstep --invariant Inv $G/routeB/tb_3.qnt --out $G/routeB/tb_3_inv.tla
printf 'INIT q_init\nNEXT q_step\nINVARIANT q_inv\n' > $G/routeB/tb_3_inv.cfg
mkdir -p $G/tlc_meta2
t B2_tlc_inv java -Xmx2G -Xss515m -cp $JAR tlc2.TLC -deadlock -workers 4 -metadir $G/tlc_meta2 -config $G/routeB/tb_3_inv.cfg $G/routeB/tb_3_inv.tla
grep -v "^Parsing\|^Semantic" $L/B2_tlc_inv.log | cut -c1-250 | head -30
echo "--- quint verify (tlc) NotDone, file first"
t B1_verify_notdone quint verify $G/routeB/tb_3.qnt --backend tlc --main tb_3 --init tinit --step tstep --invariant NotDone
cut -c1-250 $L/B1_verify_notdone.log | grep -v "^Parsing\|^Semantic" | head -40
