#!/usr/bin/env bash
# Time `quint test` per captured chunk: the chunk as dst generated it (dynamic NA/FB), and the
# same chunk with NA/FB rewritten to a fixed cap. Needs out/chunks from 01-capture.sh.
# usage: 02-time.sh [REPS]
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
REPS="${1:-2}"
ROOT="$(cd "$HERE/../.." && pwd)"
WORK="$HERE/out/work"
CSV="$HERE/out/timing.csv"
rm -rf "$WORK"; mkdir -p "$WORK/volume" "$WORK/gateway"
echo "label,chunk,variant,rep,seconds,exit,passing,failed" > "$CSV"
uname -r; quint --version; nproc
now() { date +%s.%N; }
run_one() { # label chunkname variant file
  local label="$1" name="$2" variant="$3" file="$4" rep s e out ex pass fail
  for rep in $(seq 1 "$REPS"); do
    s=$(now)
    out=$(quint test --main dst_chunk --match '^trace_' "$file" 2>&1); ex=$?
    e=$(now)
    pass=$(echo "$out" | sed -n 's/^ *\([0-9]*\) passing.*/\1/p' | head -1)
    fail=$(echo "$out" | sed -n 's/^ *\([0-9]*\) failed.*/\1/p' | head -1)
    echo "$label,$name,$variant,$rep,$(echo "$e - $s" | bc),$ex,${pass:-0},${fail:-0}" >> "$CSV"
  done
}
for f in "$HERE"/out/chunks/volume-*.qnt "$HERE"/out/chunks/gateway-*.qnt; do
  base="$(basename "$f")"
  case "$base" in *-chunk-1.qnt) continue ;; esac   # the probe canaries
  label="${base%%-*}"
  rel="$(realpath --relative-to="$WORK/$label" "$ROOT/specs")"
  # the dst chunk sits four levels under the root; rewrite its relative path to this dir
  sed "s#\"\(\.\./\)\{4\}specs/#\"$rel/#" "$f" > "$WORK/$label/dyn-$base"
  run_one "$label" "$base" dynamic "$WORK/$label/dyn-$base"
  if [ "$label" = volume ]; then
    for na in 6 8 12; do for fb in 2 4 6; do
      sed "s/NA = [0-9]*, FB = [0-9]*/NA = $na, FB = $fb/" "$WORK/$label/dyn-$base" > "$WORK/$label/fix-$na-$fb-$base"
      run_one "$label" "$base" "NA$na-FB$fb" "$WORK/$label/fix-$na-$fb-$base"
    done; done
  fi
done
wc -l "$CSV"
