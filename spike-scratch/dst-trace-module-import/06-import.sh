#!/usr/bin/env bash
# (b) the trace module imported from the spec: shapes, verdict markers, non-transitivity, and the same captured traces
# converted to the new chunk shape (timings and pass counts against the dynamic-import chunks of 02/05).
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
cd "$HERE"
quint --version; uname -r
q() { quint test --main dst_chunk --match '^trace_' "$@" 2>&1 | cut -c1-160; }

echo; echo "################ volume chunk (scratch/chunk-vol.qnt)"; (cd scratch; q chunk-vol.qnt)
echo; echo "################ gateway chunk (scratch/chunk-app.qnt)"; (cd scratch; q chunk-app.qnt)
echo; echo "################ non-transitive: names of the spec through import vol_trace.*"; (cd scratch; q chunk-vol-nontransitive.qnt)
for v in a b1 b2 c1 c2 c3 d1 d3 e; do
  echo; echo "################ variant $v: $(head -1 variants/$v/vol_trace.qnt)"; (cd variants/$v; q chunk.qnt | head -16)
done

mkdir -p out/conv
CSV=out/conv.csv; echo "label,chunk,seconds,exit,passing,failed" > $CSV
now() { date +%s.%N; }
for f in out/chunks/volume-*.qnt out/chunks/gateway-*.qnt; do
  base="$(basename "$f")"; case "$base" in *-chunk-1.qnt) continue ;; esac
  label="${base%%-*}"
  if [ "$label" = volume ]; then
    sed -E -e 's#^  import node_volume.*#  import vol_trace.* from "../../scratch/vol_trace"#' \
      -e 's/= init\.then\(/= start_trace.then(/' -e 's/\.then\(([A-Z])/.then(t_\1/g' \
      -e 's/\.expect\(st\.active == (true|false) and \(st\.claim != 0\) == (true|false) and Safety\)/.expect(vol_projects(\1, \2))/' \
      "$f" > "out/conv/$base"
  else
    sed -E -e 's#^  import gateway.*#  import app_trace.* from "../../scratch/app_trace"#' \
      -e 's/= init$/= start_trace/' -e 's/\.then\(([a-z_]+)/.then(t_\1/g' \
      -e 's/\.expect\(st\.current\.map\(o => o\.gid\) == (Set\([0-9, ]*\)) and st\.draining\.map\(o => o\.gid\) == (Set\([0-9, ]*\)) and Safety\)/.expect(app_projects(\1, \2))/' \
      "$f" > "out/conv/$base"
  fi
  if grep -q "st\.\|Safety" "out/conv/$base"; then echo "UNCONVERTED $base"; fi
  s=$(now); out=$(quint test --main dst_chunk --match '^trace_' "out/conv/$base" 2>&1); ex=$?; e=$(now)
  echo "$label,$base,$(echo "$e - $s" | bc),$ex,$(echo "$out" | sed -n 's/^ *\([0-9]*\) passing.*/\1/p' | head -1),$(echo "$out" | sed -n 's/^ *\([0-9]*\) failed.*/\1/p' | head -1)" >> $CSV
done
chmod -R a+rX out; wc -l $CSV
