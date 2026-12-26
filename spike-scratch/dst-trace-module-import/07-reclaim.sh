#!/usr/bin/env bash
# The one slow run (CpCrash then Reclaim) at NA = 3..8 (FB = 6), run alone and with a Reclaim-free sibling run.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
c=volume-1798294805042841075-chunk-4.qnt
echo "label,variant,run,seconds,exit"
quint --version
now() { date +%s.%N; }
for na in 4 5 6 7 8 9 10; do
  sed "s/NA = [0-9]*, FB = [0-9]*/NA = $na, FB = 6/" "$HERE/out/work/volume/dyn-$c" > "$HERE/out/work/volume/n$na-$c"
  for run in 1 4; do
    s=$(now); quint test --main dst_chunk --match "^trace_$run\$" "$HERE/out/work/volume/n$na-$c" >/dev/null 2>&1; ex=$?; e=$(now)
    echo "volume,NA$na-FB6,trace_$run,$(echo "$e - $s" | bc),$ex"
  done
done
