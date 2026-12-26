#!/usr/bin/env bash
# Capture the chunks `dst` generates by putting a recording `quint` shim first on PATH.
# usage: 01-capture.sh [SEEDS]
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
REAL="$(command -v quint)"
OUT="$HERE/out/chunks"
rm -rf "$OUT"; mkdir -p "$OUT" "$HERE/out/shim"
cat > "$HERE/out/shim/quint" <<SHIM
#!/usr/bin/env bash
if [ "\$1" = test ]; then
  f="\${@: -1}"
  d="\$(basename "\$(dirname "\$f")")"
  cp "\$f" "$OUT/\$d-\$(date +%s%N)-\$(basename "\$f")"
fi
exec "$REAL" "\$@"
SHIM
chmod +x "$HERE/out/shim/quint"
export PATH="$HERE/out/shim:$PATH"
cd "$HERE/../.."
SEEDS="${1:-16}"
uname -r; quint --version
for s in volume-data-survives-restart volume-no-drain-failure-charges-budget volume-single-writer gateway-application-generation-lifecycle-is-safe gateway-application-shutdown-converges; do
  echo "=== scenario $s seeds=$SEEDS"
  start=$(date +%s.%N)
  cargo run -q -p overdrive-sim --bin dst -- --seeds "$SEEDS" --validate-every 1 --only "$s" 2>&1 | grep -E "^(quint 0|dst:)"
  end=$(date +%s.%N)
  echo "wall_seconds=$(echo "$end - $start" | bc)"
done
echo "chunks captured: $(ls "$OUT" | wc -l)"
