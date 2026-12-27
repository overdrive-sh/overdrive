#!/usr/bin/env bash
# Throwaway spike (dst-seed-exploration, Decision 8): quint test throughput on the metal host.
# usage: measure.sh [smoke]
#   capture real chunks from the dst binary through a recording quint shim, re-pack their runs into chunks of
#   1/10/20/30/40 runs, time `quint test` per size, then K concurrent chunks of 10 (K = 1,2,4,8,16).
# No probe crate: the renderer under test is the dst binary's own, untouched; the shim records its output.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
MODE="${1:-full}"
RES="$HERE/results"
mkdir -p "$RES"
{
  echo "mode=$MODE"; date -u +%FT%TZ
  echo "uname -r: $(uname -r)"; echo "nproc: $(nproc)"; echo "quint: $(quint --version 2>&1)"
  echo "node: $(node --version 2>&1)"; echo "python3: $(python3 --version 2>&1)"
  grep -m1 'model name' /proc/cpuinfo; grep MemTotal /proc/meminfo
  echo "git: $(cd "$ROOT" && git rev-parse HEAD) dirty_files=$(cd "$ROOT" && git status --porcelain 2>/dev/null | wc -l)"
  echo "systemd-detect-virt: $(systemd-detect-virt 2>&1)"
} | tee "$RES/environment.txt"
cd "$ROOT" || exit 1
if [ "$MODE" = smoke ]; then SEEDS=24; else SEEDS=600; fi
bash "$HERE/01-capture.sh" "$SEEDS" 2>&1 | tee "$RES/capture.txt"
python3 "$HERE/02-pack.py" 2>&1 | tee "$RES/pack.txt"
python3 "$HERE/03-measure.py" "$MODE" 2>&1 | tee "$RES/measure.txt"
echo "measure.sh done"
