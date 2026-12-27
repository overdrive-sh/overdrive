#!/usr/bin/env bash
# Capture the chunks `dst` renders, via a recording `quint` shim first on PATH. The shim answers a real
# `quint test` only for the canary chunk (the startup probe needs a real verdict); every other chunk is copied
# and answered with a fake all-pass report, so capture costs no Quint time.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
SEEDS="${1:-100}"
REAL="$(command -v quint)"
OUT="$HERE/out/chunks"
rm -rf "$OUT" "$HERE/out/shim"; mkdir -p "$OUT" "$HERE/out/shim"
cat > "$HERE/out/shim/quint" <<SHIM
#!/usr/bin/env bash
if [ "\$1" = test ]; then
  f="\${@: -1}"
  if grep -q '\.expect(false)' "\$f"; then exec "$REAL" "\$@"; fi
  d="\$(basename "\$(dirname "\$f")")"
  cp "\$f" "$OUT/\$d-\$(date +%s%N)-\$(basename "\$f")"
  grep -o 'run trace_[0-9]*' "\$f" | while read -r _ n; do echo "  ok \$n passed 1ms (1 sample(s))"; done
  exit 0
fi
exec "$REAL" "\$@"
SHIM
chmod +x "$HERE/out/shim/quint"
export PATH="$HERE/out/shim:$PATH"
cd "$ROOT" || exit 1
for s in volume-data-survives-restart volume-no-drain-failure-charges-budget volume-single-writer gateway-application-generation-lifecycle-is-safe gateway-application-shutdown-converges; do
  echo "=== scenario $s seeds=$SEEDS"
  start=$(date +%s.%N)
  cargo run -q -p overdrive-sim --bin dst -- --seeds "$SEEDS" --validate-every 1 --only "$s" 2>&1 | grep -E "^(quint |dst:)" | head -5
  end=$(date +%s.%N)
  echo "wall_seconds=$(echo "$end - $start" | bc)"
done
echo "chunks captured: $(ls "$OUT" | wc -l)"
