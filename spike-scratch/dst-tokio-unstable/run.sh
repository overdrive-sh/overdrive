#!/usr/bin/env bash
# V-7 probe. Run: cargo xtask metal run -- bash spike-scratch/dst-tokio-unstable/run.sh
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); cd "$ROOT"
D=spike-scratch/dst-tokio-unstable
export CARGO_TARGET_DIR_BASE=${TMPDIR:-/tmp}/v7-$$
mkdir -p "$CARGO_TARGET_DIR_BASE"
echo "== env"; uname -srm; cargo -V; rustc -V; command -v mold || echo "mold: absent"
echo "-- root cargo config rustflags:"; grep -n rustflags .cargo/config.toml
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS CARGO_TARGET_DIR
flags() { # show tokio's rustc line cfg/linker flags
  grep -E "Running.*--crate-name tokio " | head -1 | grep -oE -- "--cfg tokio_unstable|link-arg=-fuse-ld=mold" | sort -u | tr '\n' ' '; echo; }
try() { # name, target-dir, cargo args...
  local name=$1 td=$2; shift 2
  echo "== case $name"
  cargo "$@" check -p tokio -v --target-dir "$CARGO_TARGET_DIR_BASE/$td" 2>&1 | tee "$CARGO_TARGET_DIR_BASE/$td.log" | tail -3 >/dev/null
  echo -n "tokio flags seen: "; flags < "$CARGO_TARGET_DIR_BASE/$td.log"
  grep -E "^error" "$CARGO_TARGET_DIR_BASE/$td.log" | head -3
}
try A_build.rustflags            tA --config 'build.rustflags=["--cfg","tokio_unstable"]'
try B_target.triple.rustflags    tB --config 'target.x86_64-unknown-linux-gnu.rustflags=["-C","link-arg=-fuse-ld=mold","--cfg","tokio_unstable"]'
try C_target_cfgunix tC --config "target.'cfg(unix)'.rustflags=['--cfg','tokio_unstable']"
echo "== case D_RUSTFLAGS env"
RUSTFLAGS="--cfg tokio_unstable" cargo check -p tokio -v --target-dir "$CARGO_TARGET_DIR_BASE/tD" 2>&1 > "$CARGO_TARGET_DIR_BASE/tD.log"
echo -n "tokio flags seen: "; flags < "$CARGO_TARGET_DIR_BASE/tD.log"

echo "== real dst bin, form C, separate target dir"
cargo --config "target.'cfg(unix)'.rustflags=['--cfg','tokio_unstable']" check -p overdrive-sim --bin dst -v --target-dir "$CARGO_TARGET_DIR_BASE/tdst" > "$CARGO_TARGET_DIR_BASE/tdst.log" 2>&1
echo "exit=$?"; grep -E "^error" "$CARGO_TARGET_DIR_BASE/tdst.log" | head; tail -2 "$CARGO_TARGET_DIR_BASE/tdst.log"
echo -n "tokio flags: "; flags < "$CARGO_TARGET_DIR_BASE/tdst.log"
echo -n "overdrive-sim crate flags: "; grep -E "Running.*--crate-name overdrive_sim " "$CARGO_TARGET_DIR_BASE/tdst.log" | head -1 | grep -oE -- "--cfg tokio_unstable" | head -1

echo "== cache isolation: normal tree before/after"
cargo check -p overdrive-sim --bin dst > "$CARGO_TARGET_DIR_BASE/n1.log" 2>&1; echo "normal warm exit=$?"
cargo check -p overdrive-sim --bin dst > "$CARGO_TARGET_DIR_BASE/n2.log" 2>&1
echo "normal recheck #1 Compiling lines: $(grep -c Compiling "$CARGO_TARGET_DIR_BASE/n2.log")"
cargo --config "target.'cfg(unix)'.rustflags=['--cfg','tokio_unstable']" check -p overdrive-sim --bin dst --target-dir "$CARGO_TARGET_DIR_BASE/tdst" >/dev/null 2>&1
cargo check -p overdrive-sim --bin dst > "$CARGO_TARGET_DIR_BASE/n3.log" 2>&1
echo "normal recheck after cfg build, Compiling lines: $(grep -c Compiling "$CARGO_TARGET_DIR_BASE/n3.log")"; tail -1 "$CARGO_TARGET_DIR_BASE/n3.log"
echo "== NEGATIVE: same cfg build WITHOUT separate target dir invalidates normal tree?"
cargo --config "target.'cfg(unix)'.rustflags=['--cfg','tokio_unstable']" check -p overdrive-sim --bin dst >/dev/null 2>&1
cargo check -p overdrive-sim --bin dst > "$CARGO_TARGET_DIR_BASE/n4.log" 2>&1
echo "normal recheck after SHARED-dir cfg build, Compiling lines: $(grep -c Compiling "$CARGO_TARGET_DIR_BASE/n4.log")"

echo "== probe: aliases (cwd=$D)"
cd "$D"
for a in dst-a dst-b; do echo "-- cargo $a"; cargo $a 2>&1 | tail -4; done
echo "-- probe via form C, explicit"
cargo --config "target.'cfg(unix)'.rustflags=['--cfg','tokio_unstable']" run --manifest-path probe/Cargo.toml --target-dir "$CARGO_TARGET_DIR_BASE/tprobe" 2>&1 | tail -4
echo "-- probe without cfg (control)"
cargo run --manifest-path probe/Cargo.toml --target-dir "$CARGO_TARGET_DIR_BASE/tprobe0" 2>&1 | tail -3
rm -rf target-dst target-dst-b
