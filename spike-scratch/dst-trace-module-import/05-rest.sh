#!/usr/bin/env bash
# The chunks 02-time.sh did not reach: every gateway chunk (dynamic) and the remaining volume chunks.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"; WORK="$HERE/out/work"; CSV="$HERE/out/timing3.csv"
mkdir -p "$WORK/volume" "$WORK/gateway"
echo "label,chunk,variant,seconds,exit,passing,failed" > "$CSV"
quint --version
now() { date +%s.%N; }
t() { local s e ex out
  s=$(now); out=$(quint test --main dst_chunk --match '^trace_' "$4" 2>&1); ex=$?; e=$(now)
  echo "$1,$2,$3,$(echo "$e - $s" | bc),$ex,$(echo "$out" | sed -n 's/^ *\([0-9]*\) passing.*/\1/p' | head -1),$(echo "$out" | sed -n 's/^ *\([0-9]*\) failed.*/\1/p' | head -1)" >> "$CSV"; }
for f in "$HERE"/out/chunks/gateway-*.qnt "$HERE"/out/chunks/volume-*.qnt; do
  base="$(basename "$f")"; case "$base" in *-chunk-1.qnt) continue ;; esac
  label="${base%%-*}"
  if [ "$label" = volume ] && grep -q ",$base," "$HERE/out/timing.csv"; then continue; fi
  rel="$(realpath --relative-to="$WORK/$label" "$ROOT/specs")"
  sed "s#\"\(\.\./\)\{4\}specs/#\"$rel/#" "$f" > "$WORK/$label/dyn-$base"
  t "$label" "$base" dynamic "$WORK/$label/dyn-$base"
  if [ "$label" = volume ]; then for na in 6 8 12; do
    sed "s/NA = [0-9]*, FB = [0-9]*/NA = $na, FB = 6/" "$WORK/$label/dyn-$base" > "$WORK/$label/fix-$na-6-$base"
    t "$label" "$base" "NA$na-FB6" "$WORK/$label/fix-$na-6-$base"; done; fi
done
chmod -R a+rX "$HERE/out"; wc -l "$CSV"
