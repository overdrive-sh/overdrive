#!/usr/bin/env bash
# Shared capture helpers for the operator-tunnel expectations E19-E22. Sourced
# by each expectation's runner.sh; never executed on its own.
#
# Black-box: drives the BUILT `overdrive` binary and stock OpenSSH / scp / herdr;
# links no overdrive-* crate. Every observation is appended to
# $EVIDENCE_DIR/capture.log (append-only, timestamped) or written to a uniquely
# named file under $RUN_DIR.
#
# The ssh client is invoked as the stock `ssh` with `-F <config>` whose only
# content is one ProxyCommand stanza per Service name. The identity file, the
# known_hosts file and strict host-key checking are passed as command-line
# options because the capture runs as root on a shared box whose /root/.ssh must
# not be touched; they are the operator's "already set up" key material, not an
# addition to the stanza under test. `overdrive` on the ProxyCommand's PATH is a
# thin shim that runs the built binary with stdio untouched and appends its exit
# status to $TUNNEL_EXIT_LOG.

: "${EVIDENCE_DIR:?run through verification/harness/run-expectation.sh}"
: "${EXPECTATION_DIR:?}"
: "${REPO_ROOT:?}"

readonly OUTPUT_ROOT="/srv/vm/overdrive-testing/svm-e08"
readonly CONFIG_DIR="$OUTPUT_ROOT/config"
readonly DATA_DIR="$OUTPUT_ROOT/data"
readonly CREDS_DIR="$OUTPUT_ROOT/credentials"
readonly SSH_DIR="$OUTPUT_ROOT/ssh"
readonly HOST_BIN="$OUTPUT_ROOT/bin"
readonly BIN="$REPO_ROOT/target/debug/overdrive"
readonly BIND="127.0.0.1:7644"
readonly IMAGE_DIR="$REPO_ROOT/verification/harness/ssh-guest-image"
readonly PREPARE="$IMAGE_DIR/prepare.sh"
readonly VM_RUN_ROOT="/run/overdrive/vm"
RUN_TS="$(date -u +%Y%m%dT%H%M%SZ)"
readonly RUN_TS
readonly RUN_DIR="$EVIDENCE_DIR/run-$RUN_TS"
readonly LOG="$EVIDENCE_DIR/capture.log"
readonly TUNNEL_EXIT_LOG="$RUN_DIR/tunnel-exits.log"
readonly SSH_CFG="$RUN_DIR/ssh_config"

SERVE_PID=""
SERVE_N=0
PREPARED=0
DEPLOYED_IDS=()
BG_PIDS=()
WATCHER_PID=""

log() { printf '%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%S.%3NZ)" "$*" >>"$LOG"; printf '%s\n' "$*"; }
die() { log "FATAL: $*"; exit 1; }
now() { date +%s.%N; }
elapsed() { awk -v a="$1" -v b="$2" 'BEGIN{printf "%.2f", b-a}'; }
bounded() { local d="$1"; shift; timeout --foreground --signal=TERM --kill-after=5s "$d" "$@"; }
cli() { bounded 60s env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" "$@"; }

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

# Append a file's content to the capture log, indented, under a label.
record_file() {
  log "[$1] file $2"
  sed 's/^/    /' "$2" >>"$LOG"
}

# --- describe parsing ---------------------------------------------------------
svc_alloc_row() { awk '/^Alloc[[:space:]]+State[[:space:]]+/ {t=1; next} t && /^[-[:space:]]+$/ {next} t && $1 ~ /^alloc-/ {print; exit}'; }
svc_alloc_id() { svc_alloc_row | awk '{print $1}'; }
svc_alloc_state() { svc_alloc_row | awk '{print $2}'; }
svc_terminal() { awk '/^    terminal: / {sub(/^    terminal: /,""); print; exit}'; }
job_state() { awk '/^Attempt[[:space:]]+State[[:space:]]+/ {t=1; next} t && $1 ~ /^[0-9]+$/ {print $2; exit}'; }

describe_to() { # id file
  bounded 20s env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" workload describe "$1" >"$2" 2>&1 || true
}

# --- serve --------------------------------------------------------------------
start_serve() {
  SERVE_N=$((SERVE_N + 1))
  local slog="$EVIDENCE_DIR/serve-$RUN_TS-$SERVE_N.log"
  setsid keyctl session - env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" \
    CREDENTIALS_DIRECTORY="$CREDS_DIR" "$BIN" serve --bind "$BIND" --data-dir "$DATA_DIR" \
    >"$slog" 2>&1 &
  SERVE_PID=$!
  log "serve #$SERVE_N started pid=$SERVE_PID bind=$BIND log=$slog"
  local attempts=120
  while [[ "$attempts" -gt 0 ]]; do
    if [[ -f "$CONFIG_DIR/.overdrive/config" ]] && kill -0 "$SERVE_PID" 2>/dev/null \
       && bounded 10s env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" job list >/dev/null 2>&1; then
      log "serve #$SERVE_N answering"
      return 0
    fi
    kill -0 "$SERVE_PID" 2>/dev/null || break
    sleep 0.5; attempts=$((attempts - 1))
  done
  die "serve did not become ready (see $slog)"
}

# SIGTERM the serve process group (graceful shutdown), wait, escalate only if it
# does not stop. Returns once the group is gone.
stop_serve() {
  [[ -n "$SERVE_PID" ]] || return 0
  log "serve shutdown requested pid=$SERVE_PID at $(now)"
  kill -- "-$SERVE_PID" 2>/dev/null || kill "$SERVE_PID" 2>/dev/null || true
  local attempts=300
  while kill -0 "$SERVE_PID" 2>/dev/null && [[ "$attempts" -gt 0 ]]; do sleep 0.1; attempts=$((attempts - 1)); done
  if kill -0 "$SERVE_PID" 2>/dev/null; then
    log "serve did not stop within 30 s; escalating to SIGKILL"
    kill -KILL -- "-$SERVE_PID" 2>/dev/null || true
  fi
  wait "$SERVE_PID" 2>/dev/null || true
  log "serve stopped at $(now)"
  SERVE_PID=""
}

# --- guest consoles -----------------------------------------------------------
# A VM's run directory (and console.log) goes away with its allocation, so stream
# every console from byte 0 into a file of its own for as long as the run lasts.
console_watch() {
  local dir="$RUN_DIR/consoles"
  mkdir -p "$dir"
  (
    declare -A seen=()
    while true; do
      for f in "$VM_RUN_ROOT"/*/console.log; do
        [[ -f "$f" ]] || continue
        alloc="$(basename "$(dirname "$f")")"
        [[ -n "${seen[$alloc]:-}" ]] && continue
        seen[$alloc]=1
        tail -n +1 -F "$f" >"$dir/$alloc.console" 2>"$dir/$alloc.console.err" &
        echo $! >>"$dir/.tail-pids"
      done
      sleep 0.3
    done
  ) &
  WATCHER_PID=$!
}

stop_console_watch() {
  [[ -n "$WATCHER_PID" ]] && kill "$WATCHER_PID" 2>/dev/null || true
  if [[ -f "$RUN_DIR/consoles/.tail-pids" ]]; then
    xargs -r kill <"$RUN_DIR/consoles/.tail-pids" 2>/dev/null || true
  fi
  WATCHER_PID=""
}

# --- deploy / wait ------------------------------------------------------------
# Write a copy of a spec template with a different workload id.
spec_for() { # id template -> path
  local out="$RUN_DIR/spec-$1.toml"
  sed -e "s/^id = \"[^\"]*\"/id = \"$1\"/" -e "s/^memory = .*/memory = \"${SPEC_MEMORY:-1024MiB}\"/" "$IMAGE_DIR/specs/$2.toml" >"$out"
  printf '%s' "$out"
}

deploy() { # id spec
  DEPLOYED_IDS+=("$1")
  record "deploy-$1" cli deploy --detach "$2"
}

wait_service_stable() { # id timeout_s
  local id="$1" deadline=$((SECONDS + $2)) f
  f="$RUN_DIR/describe-$1-$(date -u +%H%M%S).txt"
  while [[ "$SECONDS" -lt "$deadline" ]]; do
    describe_to "$id" "$f"
    if [[ "$(svc_alloc_state <"$f")" == "Running" && "$(svc_terminal <"$f")" == "Stable" ]]; then
      log "service $id Running/Stable alloc=$(svc_alloc_id <"$f")"
      record_file "describe-$id" "$f"
      return 0
    fi
    sleep 1
  done
  record_file "describe-$id-not-stable" "$f"
  return 1
}

wait_job_running() { # id timeout_s
  local id="$1" deadline=$((SECONDS + $2)) f
  f="$RUN_DIR/describe-$1-$(date -u +%H%M%S).txt"
  while [[ "$SECONDS" -lt "$deadline" ]]; do
    describe_to "$id" "$f"
    if [[ "$(job_state <"$f")" == "Running" ]]; then
      log "job $id Running"
      record_file "describe-$id" "$f"
      return 0
    fi
    sleep 1
  done
  record_file "describe-$id-not-running" "$f"
  return 1
}

# Echoes the epoch at which the allocation was first seen Terminated/Failed.
wait_service_terminated() { # id timeout_s
  local id="$1" deadline=$((SECONDS + $2)) f
  f="$RUN_DIR/describe-$1-stop-$(date -u +%H%M%S).txt"
  while [[ "$SECONDS" -lt "$deadline" ]]; do
    describe_to "$id" "$f"
    case "$(svc_alloc_state <"$f")" in
      Terminated|Failed) now; return 0 ;;
    esac
    sleep 0.25
  done
  return 1
}

# --- ssh ----------------------------------------------------------------------
# One ProxyCommand stanza per Service name, nothing else in the file.
write_ssh_config() { # names...
  : >"$SSH_CFG"
  local n
  for n in "$@"; do
    printf 'Host %s\n  ProxyCommand overdrive tunnel %s 22\n\n' "$n" "$n" >>"$SSH_CFG"
  done
  : >"$RUN_DIR/known_hosts"
  for n in "$@"; do printf '%s %s\n' "$n" "$(cat "$SSH_DIR/host_key.pub")" >>"$RUN_DIR/known_hosts"; done
}

# The `overdrive` the ProxyCommand finds on PATH: the built binary, stdio
# untouched, exit status appended to $TUNNEL_EXIT_LOG.
install_overdrive_shim() {
  local shim_dir="$RUN_DIR/shim"
  mkdir -p "$shim_dir"
  # ssh ends a ProxyCommand with a signal, which would kill a plain wrapper before
  # it could log; this wrapper forwards HUP/TERM to the tunnel, waits for it, and
  # records the status the tunnel process itself returned. Stdio is the wrapper's
  # own (stdin is passed explicitly: a background child would otherwise read
  # /dev/null).
  cat >"$shim_dir/overdrive" <<'SHIM'
#!/bin/bash
@BIN@ "$@" <&0 &
pid=$!
if [ -n "${TUNNEL_SHIM_NO_FORWARD:-}" ]; then
  # Observation mode: let the tunnel end on its own after ssh is gone.
  trap ':' HUP TERM
else
  trap 'kill -HUP $pid 2>/dev/null' HUP
  trap 'kill -TERM $pid 2>/dev/null' TERM
fi
while :; do
  wait $pid; rc=$?
  kill -0 $pid 2>/dev/null || break
done
printf '%s tunnel-exit pid=%s argv=%s rc=%s\n' "$(date -u +%Y-%m-%dT%H:%M:%S.%3NZ)" "$$" "$*" "$rc" >>"@LOG@"
exit $rc
SHIM
  sed -i "s|@BIN@|\"$BIN\"|; s|@LOG@|$TUNNEL_EXIT_LOG|" "$shim_dir/overdrive"
  chmod 755 "$shim_dir/overdrive"
  export PATH="$shim_dir:$PATH"
  export OVERDRIVE_CONFIG_DIR="$CONFIG_DIR"
}

# Flags the stock client needs on this root-owned shared box (see header).
SSH_FLAGS=()
init_ssh_flags() {
  SSH_FLAGS=(-F "$SSH_CFG" -i "$SSH_DIR/id_ed25519" -o IdentitiesOnly=yes
    -o "UserKnownHostsFile=$RUN_DIR/known_hosts" -o StrictHostKeyChecking=yes
    -o BatchMode=yes -o ConnectTimeout=30 -o ServerAliveInterval=20)
}

tunnel_procs() { pgrep -af '[o]verdrive tunnel' || true; }

# A session on a pty, driven by a feed: $3 is a shell snippet whose output is the
# session's keystrokes. Runs in the background; the typescript (everything the
# terminal showed, including ssh and tunnel stderr) and ssh's exit status land in
# files named by $1.
start_session() { # name host feed-snippet
  local name="$1" host="$2" feed="$3"
  local ts="$RUN_DIR/session-$name.typescript" rcf="$RUN_DIR/session-$name.exit"
  local fifo="$RUN_DIR/session-$name.feed"
  mkfifo "$fifo"
  (
    bash -c "$feed" >"$fifo" &
    local fp=$!
    script -qefc "ssh -tt ${SSH_FLAGS[*]} $host" "$ts" <"$fifo" >/dev/null 2>&1
    echo "$?" >"$rcf"
    now >"$rcf.at"
    pkill -P "$fp" 2>/dev/null; kill "$fp" 2>/dev/null
  ) &
  BG_PIDS+=("$!")
  log "session $name started host=$host at $(now) typescript=$ts"
}

wait_typescript() { # name pattern timeout_s
  local ts="$RUN_DIR/session-$1.typescript" deadline=$((SECONDS + $3))
  while [[ "$SECONDS" -lt "$deadline" ]]; do
    grep -aq "$2" "$ts" 2>/dev/null && return 0
    sleep 0.5
  done
  return 1
}

wait_session_exit() { # name timeout_s ; prints exit status
  local rcf="$RUN_DIR/session-$1.exit" deadline=$((SECONDS + $2))
  while [[ "$SECONDS" -lt "$deadline" ]]; do
    [[ -f "$rcf.at" ]] && { cat "$rcf"; return 0; }
    sleep 0.2
  done
  return 1
}

# --- host pins ----------------------------------------------------------------
pin_host() {
  log "source sha=${EXPECTATION_SOURCE_SHA:-unknown} dirty=${EXPECTATION_SOURCE_DIRTY:-unknown}"
  [[ "$(uname -s)" == "Linux" && "$(uname -m)" == "x86_64" ]] || die "requires native x86_64 Linux"
  [[ "$(id -u)" -eq 0 ]] || die "requires root (run through cargo xtask metal run --exclusive --)"
  [[ -c /dev/kvm ]] || die "/dev/kvm is not a character device"
  record host-uname uname -a
  record host-kernel-release uname -r
  record host-virt systemd-detect-virt
  record ssh-client-version ssh -V
}

lib_setup() { # ssh host names...
  mkdir -p "$RUN_DIR"
  log "=== $CAPTURE_ID capture $RUN_TS ==="
  pin_host
  [[ ! -e "$OUTPUT_ROOT" ]] || die "refusing to overwrite pre-existing materialization: $OUTPUT_ROOT"
  [[ -x "$REPO_ROOT/target/x86_64-unknown-linux-musl/release/overdrive-init" ]] \
    || die "guest kit not prepared (cargo xtask metal run -- cargo xtask guest-kit-prepare)"
  trap lib_cleanup EXIT
  trap 'exit 130' HUP INT TERM
  record product-build bounded 1800s cargo build -p overdrive-cli --bin overdrive || die "product build failed"
  record binary-sha256 sha256sum "$BIN"
  PREPARED=1
  record image-prepare bounded 900s "$PREPARE" prepare || die "image prepare failed"
  record_file guest-packages "$OUTPUT_ROOT/guest-packages"
  record_file guest-sshd-version "$OUTPUT_ROOT/guest-sshd-version"
  record_file guest-df "$OUTPUT_ROOT/guest-df"
  record host-herdr-sha256 sha256sum "$HOST_BIN/herdr"
  write_ssh_config "$@"
  install_overdrive_shim
  init_ssh_flags
  record_file ssh-config "$SSH_CFG"
  record host-ss-ltn-baseline ss -ltn
  console_watch
  start_serve
}

lib_cleanup() {
  local rc=$?
  trap - EXIT HUP INT TERM
  local failed=0
  log "cleanup begins (rc=$rc)"
  local p id
  for p in "${BG_PIDS[@]:-}"; do [[ -n "$p" ]] && kill "$p" 2>/dev/null || true; done
  pkill -f "ssh -tt ${SSH_FLAGS[*]:-NOMATCH}" 2>/dev/null || true
  if [[ -n "$SERVE_PID" ]]; then
    for id in "${DEPLOYED_IDS[@]:-}"; do [[ -n "$id" ]] && cli job stop "$id" >/dev/null 2>&1 || true; done
    sleep 3
  fi
  stop_serve || failed=1
  stop_console_watch
  record leftover-tunnel-procs bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
  record leftover-cloud-hypervisor bash -c "pgrep -af '[c]loud-hypervisor' || echo none"
  record leftover-ss-ltn ss -ltn
  if [[ "$PREPARED" -eq 1 ]]; then bounded 120s "$PREPARE" cleanup || failed=1; log "image cleanup done failed=$failed"; fi
  [[ "$rc" -ne 0 || "$failed" -eq 0 ]] || exit 1
  exit "$rc"
}
