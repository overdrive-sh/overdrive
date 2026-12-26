#!/usr/bin/env bash
# Per-run timing of the two slow chunks, and the gateway chunks and the volume chunks 02-time.sh did not reach.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
WORK="$HERE/out/work"; CSV="$HERE/out/timing2.csv"
echo "label,chunk,variant,run,seconds,exit" > "$CSV"
now() { date +%s.%N; }
t() { # label chunk variant run file
  local s e ex
  s=$(now); quint test --main dst_chunk --match "$4" "$5" >/dev/null 2>&1; ex=$?; e=$(now)
  echo "$1,$2,$3,$4,$(echo "$e - $s" | bc),$ex" >> "$CSV"
}
for c in volume-1798294805042841075-chunk-4.qnt volume-1798294930205458018-chunk-3.qnt; do
  for na in 6 8 12; do
    f="$WORK/volume/fix-$na-6-$c"
    for k in 1 2 3 4 5 6 7 8 9 10; do t volume "$c" "NA$na-FB6" "^trace_$k\$" "$f"; done
  done
done
for f in "$WORK"/gateway/dyn-*.qnt; do t gateway "$(basename "$f")" dynamic "^trace_" "$f"; done
for f in "$WORK"/volume/dyn-*.qnt; do
  b="$(basename "${f#*dyn-}")"
  grep -q ",$b," "$HERE/out/timing.csv" && continue
  t volume "$b" dynamic "^trace_" "$f"
  for na in 6 8 12; do t volume "$b" "NA$na-FB6" "^trace_" "$WORK/volume/fix-$na-6-$b"; done
done
chmod -R a+rX "$HERE/out"
wc -l "$CSV"
