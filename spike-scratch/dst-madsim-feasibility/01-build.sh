#!/usr/bin/env bash
# Spike: does overdrive-sim build under --cfg madsim with tokio -> madsim-tokio?
# Never touches crates/: works on an rsync copy under out/ws.
# Usage: 01-build.sh [control|madsim|test]
set -u
MODE="${1:-madsim}"
case "$MODE" in *-p1) PATCH=1; MODE="${MODE%-p1}";; esac
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
OUT="$HERE/out"
WS="$OUT/ws"
mkdir -p "$OUT"
echo "uname: $(uname -a)"; rustc --version; cargo --version
if [ ! -d "$WS/crates" ]; then
  mkdir -p "$WS"
  rsync -a --exclude target --exclude .git --exclude spike-scratch --exclude docs \
    --exclude website --exclude node_modules --exclude vendors --exclude verification \
    --exclude benchmarks --exclude perf-baseline --exclude mutants-baseline \
    "$ROOT"/ "$WS"/
fi
# BPF object for overdrive-dataplane build.rs (override contract)
if [ -z "${OVERDRIVE_BPF_OBJECT:-}" ]; then
  if [ ! -f "$ROOT/target/bpf/overdrive_bpf.o" ]; then
    echo "== building BPF object in checkout"; (cd "$ROOT" && OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build) || echo "bpf-build failed"
  fi
  export OVERDRIVE_BPF_OBJECT="$ROOT/target/bpf/overdrive_bpf.o"
fi
export CARGO_TARGET_DIR="$OUT/target-$MODE"
cd "$WS"
if [ "${PATCH:-0}" = 1 ]; then bash "$HERE/patches.sh" "$WS"; fi
LOGN="$MODE${PATCH:+-p$PATCH}"
if [ "$MODE" != "control" ] && ! grep -q madsim-tokio Cargo.toml; then
  sed -i 's|^tokio           = { version = "1", features = \["full"\] }|tokio           = { version = "0.2", package = "madsim-tokio", features = ["full"] }|' Cargo.toml
  grep -n "^tokio " Cargo.toml
fi
case "$MODE" in
  control) unset RUSTFLAGS; CMD="cargo check -p overdrive-sim --lib --bins --keep-going --message-format short" ;;
  madsim)  export RUSTFLAGS="--cfg madsim"; CMD="cargo check -p overdrive-sim --lib --bins --keep-going --message-format short" ;;
  test)    export RUSTFLAGS="--cfg madsim"; CMD="cargo test -p overdrive-sim --test harness_determinism" ;;
esac
echo "== RUSTFLAGS=${RUSTFLAGS:-} $CMD"
$CMD > "$OUT/$LOGN.log" 2>&1; rc=$?
echo "exit=$rc"
echo "errors: $(grep -c '^error' "$OUT/$LOGN.log")  (error[E…]: $(grep -c '^error\[E' "$OUT/$LOGN.log"))"
head -c 0 /dev/null
grep -E '^error' "$OUT/$LOGN.log" | sed -E 's/^(.*\.rs):[0-9]+:[0-9]+: /\1: /' | sort | uniq -c | sort -rn | head -60
tail -30 "$OUT/$LOGN.log"
exit 0
