#!/usr/bin/env bash
# E18 capture: one `overdrive serve`, two `overdrive deploy`s (nested-probe, plain-probe),
# the guest console and the operator's view recorded verbatim.
#
# Black-box: drives the built `overdrive` binary only. Installs no resolver,
# route or rule in the guest or on the host; reads the host's resolver file and
# never writes it. Every observation is appended to $EVIDENCE_DIR/capture.log
# (append-only, timestamped) or written to a uniquely named file.
#
# Prerequisites on the metal box (separate commands):
#   cargo xtask metal run -- cargo xtask guest-kit-prepare
# Run:
#   cargo xtask metal run --exclusive -- \
#     verification/harness/run-expectation.sh \
#     E18-opted-in-vm-guest-creates-a-vm-and-a-plain-guest-has-no-virtualization
set -uo pipefail

: "${EVIDENCE_DIR:?run through verification/harness/run-expectation.sh}"
: "${EXPECTATION_DIR:?}"
: "${REPO_ROOT:?}"
readonly OUTPUT_ROOT="/srv/vm/overdrive-testing/svm-e08"
readonly CONFIG_DIR="$OUTPUT_ROOT/config"
readonly DATA_DIR="$OUTPUT_ROOT/data"
readonly CREDS_DIR="$OUTPUT_ROOT/credentials"
readonly BIN="$REPO_ROOT/target/debug/overdrive"
readonly BIND="127.0.0.1:7644"
readonly PREPARE="$EXPECTATION_DIR/prepare.sh"
readonly NODE_CONFIG="$EXPECTATION_DIR/node.toml"
readonly SPEC_NESTED="$EXPECTATION_DIR/nested-probe.toml"
readonly SPEC_PLAIN="$EXPECTATION_DIR/plain-probe.toml"
readonly VM_RUN_ROOT="/run/overdrive/vm"
RUN_TS="$(date -u +%Y%m%dT%H%M%SZ)"
readonly RUN_TS
readonly LOG="$EVIDENCE_DIR/capture.log"
readonly SNAP_DIR="$EVIDENCE_DIR/console-snapshots-$RUN_TS"
readonly GUEST_PEER_HOST="$REPO_ROOT/target/x86_64-unknown-linux-musl/release/overdrive-guest-peer"

SERVE_PID=""
PREPARED=0

log() { printf '%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%S.%3NZ)" "$*" >>"$LOG"; printf '%s\n' "$*"; }
die() { log "FATAL: $*"; exit 1; }
bounded() { local d="$1"; shift; timeout --foreground --signal=TERM --kill-after=5s "$d" "$@"; }
cli() { bounded 30s env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" "$@"; }

# Run a command, appending its command line, stdout+stderr and exit status.
record() {
  local label="$1"; shift
  log "[$label] \$ $*"
  local out rc
  out="$("$@" 2>&1)"; rc=$?
  printf '%s\n' "$out" | sed 's/^/    /' >>"$LOG"
  printf '%s\n' "$out"
  log "[$label] exit=$rc"
  return "$rc"
}

# The state of the first attempt row of a Job's `workload describe`.
alloc_state() {
  awk '/^Attempt[[:space:]]+State[[:space:]]+/ { t = 1; next } t && $1 ~ /^[0-9]+$/ { print $2; exit }'
}

start_serve() {
  setsid keyctl session - env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" \
    CREDENTIALS_DIRECTORY="$CREDS_DIR" "$BIN" serve --bind "$BIND" --data-dir "$DATA_DIR" --node-config "$NODE_CONFIG" \
    >"$EVIDENCE_DIR/serve-$RUN_TS.log" 2>&1 &
  SERVE_PID=$!
  log "serve started pid=$SERVE_PID bind=$BIND"
  local attempts=60
  while [[ "$attempts" -gt 0 ]]; do
    [[ -f "$CONFIG_DIR/.overdrive/config" ]] && kill -0 "$SERVE_PID" 2>/dev/null && return 0
    kill -0 "$SERVE_PID" 2>/dev/null || break
    sleep 0.5; attempts=$((attempts - 1))
  done
  die "serve did not become ready within 30 seconds (see serve-$RUN_TS.log)"
}

stop_serve() {
  [[ -n "$SERVE_PID" ]] || return 0
  kill -- "-$SERVE_PID" 2>/dev/null || kill "$SERVE_PID" 2>/dev/null || true
  local attempts=50
  while kill -0 "$SERVE_PID" 2>/dev/null && [[ "$attempts" -gt 0 ]]; do sleep 0.1; attempts=$((attempts - 1)); done
  kill -KILL -- "-$SERVE_PID" 2>/dev/null || true
  wait "$SERVE_PID" 2>/dev/null || true
  log "serve stopped"
  SERVE_PID=""
}

cleanup() {
  local rc=$?
  trap - EXIT HUP INT TERM
  local failed=0
  if [[ -n "$SERVE_PID" ]]; then cli job stop nested-probe >/dev/null 2>&1 || true; cli job stop plain-probe >/dev/null 2>&1 || true; fi
  stop_serve || failed=1
  if [[ "$PREPARED" -eq 1 ]]; then bounded 45s "$PREPARE" cleanup || failed=1; log "cleanup done failed=$failed"; fi
  [[ "$rc" -ne 0 || "$failed" -eq 0 ]] || exit 1
  exit "$rc"
}

# Copy every VM console that has grown to a new uniquely named file (never
# overwriting an earlier snapshot).
snapshot_consoles() {
  local f alloc size last
  for f in "$VM_RUN_ROOT"/*/console.log; do
    [[ -f "$f" ]] || continue
    alloc="$(basename "$(dirname "$f")")"
    size="$(stat -c %s "$f")"
    last="$(cat "$SNAP_DIR/.last-$alloc" 2>/dev/null || echo 0)"
    if [[ "$size" -gt "$last" ]]; then
      cp "$f" "$SNAP_DIR/$alloc.$(date -u +%H%M%S.%3N).console"
      echo "$size" >"$SNAP_DIR/.last-$alloc"
      log "console snapshot alloc=$alloc bytes=$size"
    fi
  done
}

# --- preconditions and pins ---------------------------------------------------
mkdir -p "$SNAP_DIR"
log "=== E18 capture $RUN_TS ==="
log "source sha=${EXPECTATION_SOURCE_SHA:-unknown} dirty=${EXPECTATION_SOURCE_DIRTY:-unknown}"
[[ "$(uname -s)" == "Linux" && "$(uname -m)" == "x86_64" ]] || die "requires native x86_64 Linux"
[[ "$(id -u)" -eq 0 ]] || die "requires root (run through cargo xtask metal run --exclusive --)"
[[ -c /dev/kvm ]] || die "/dev/kvm is not a character device"
record host-uname uname -a
record host-kernel-release uname -r
record host-virt systemd-detect-virt
record host-resolv-conf cat /etc/resolv.conf
if command -v resolvectl >/dev/null 2>&1; then record host-resolvectl resolvectl status; fi
[[ ! -e "$OUTPUT_ROOT" ]] || die "refusing to overwrite pre-existing materialization: $OUTPUT_ROOT"
[[ -x "$GUEST_PEER_HOST" ]] \
  || die "guest kit not prepared (cargo xtask metal run -- cargo xtask guest-kit-prepare)"
record guest-peer-sha256 sha256sum "$GUEST_PEER_HOST"
record spec-nested cat "$SPEC_NESTED"
record spec-plain cat "$SPEC_PLAIN"
record node-config cat "$NODE_CONFIG"
record host-kvm-amd-nested cat /sys/module/kvm_amd/parameters/nested
record host-nft-before nft list ruleset
record host-ip-rule-before ip rule show
record host-ip-route-before ip route show table all

trap cleanup EXIT
trap 'exit 130' HUP INT TERM
record product-build bounded 900s cargo build -p overdrive-cli --bin overdrive || die "product build failed"
record binary-sha256 sha256sum "$BIN"
PREPARED=1
record prepare bounded 300s "$PREPARE" prepare || die "prepare failed"
start_serve

# The VM run directory (and with it console.log) is removed when the allocation
# ends, so follow each allocation's console from byte 0 into a file of its own
# before deploying. `tail -F` keeps its descriptor on the file after the unlink.
TAIL_PIDS=()
for alloc in alloc-nested-probe-0 alloc-plain-probe-0; do
  tail -n +1 -s 0.05 -F "$VM_RUN_ROOT/$alloc/console.log" >"$SNAP_DIR/$alloc.stream" 2>"$SNAP_DIR/$alloc.stream.err" &
  TAIL_PIDS+=("$!")
done
log "console streams started pids=${TAIL_PIDS[*]}"

# --- deploy and observe -------------------------------------------------------
record deploy-nested cli deploy --detach "$SPEC_NESTED" || die "nested deploy failed"
record deploy-plain cli deploy --detach "$SPEC_PLAIN" || die "plain deploy failed"
declare -A STATE
for job in nested-probe plain-probe; do
  deadline=$((SECONDS + 120))
  STATE[$job]=""; out=""
  while [[ "$SECONDS" -lt "$deadline" ]]; do
    snapshot_consoles
    out="$(bounded 10s env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" workload describe "$job" 2>&1 || true)"
    STATE[$job]="$(alloc_state <<<"$out")"
    log "poll $job describe state=${STATE[$job]:-none}"
    case "${STATE[$job]}" in Terminated|Failed) break ;; esac
    sleep 1
  done
  snapshot_consoles
  printf '%s\n' "$out" >"$EVIDENCE_DIR/describe-$job-$RUN_TS.txt"
  log "final $job alloc state=${STATE[$job]:-none}"
done
state="${STATE[nested-probe]}"

record host-nft-after nft list ruleset
record host-ip-rule-after ip rule show
record host-ip-route-after ip route show table all
record host-resolv-conf-after cat /etc/resolv.conf
sleep 1
kill "${TAIL_PIDS[@]}" 2>/dev/null || true
log "console streams stopped"
log "=== capture ends; consoles in $SNAP_DIR ==="
# Exit 0 means the capture completed; the verdict is the reviewer's.
true
