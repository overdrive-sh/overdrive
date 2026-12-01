#!/usr/bin/env bash
# E22 capture: four endings of an open ssh session through the tunnel (Service
# stop, serve shutdown, guest-initiated poweroff) plus a tunnel after
# `workload restart` landing on the new instance. One run of each ending.
#
# Black-box: built `overdrive` + stock OpenSSH client + guest-side stock tools.
#   cargo xtask metal run --exclusive -- env OVERDRIVE_BPF_NATIVE=1 \
#     verification/harness/run-expectation.sh E22
set -uo pipefail

CAPTURE_ID=E22
# shellcheck source=../../harness/tunnel-capture-lib.sh
source "$REPO_ROOT/verification/harness/tunnel-capture-lib.sh"

lib_setup herdr-stop herdr-serve herdr-poweroff herdr-guestclose herdr-box

up_feed='sleep 5; echo "echo UP-\$(cat /proc/sys/kernel/random/boot_id)"; sleep 900'

summarize_ending() { # name trigger_epoch
  local name="$1" t0="$2" rc at
  rc="$(wait_session_exit "$name" 60 || echo timeout)"
  at="$(cat "$RUN_DIR/session-$name.exit.at" 2>/dev/null || echo 0)"
  log "RESULT $name: ssh exit status=$rc; trigger->ssh-exit=$(elapsed "$t0" "$at")s"
  log "RESULT $name: tunnel stderr lines in the terminal:"
  grep -a 'overdrive tunnel:' "$RUN_DIR/session-$name.typescript" | sed 's/^/    /' | tee -a "$LOG"
  record_file "$name-typescript" "$RUN_DIR/session-$name.typescript"
  record "$name-tunnel-procs-after" bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
}

# --- 1. Service stop ------------------------------------------------------------
deploy herdr-stop "$(spec_for herdr-stop herdr-box)"
wait_service_stable herdr-stop 300 || die "herdr-stop did not reach Running/Stable"
start_session stop herdr-stop "$up_feed"
wait_typescript stop '^UP-[0-9a-f]\{8\}-' 120 || die "stop session did not come up"
T_TRIG="$(now)"
record stop-trigger cli job stop herdr-stop
T_TERM="$(wait_service_terminated herdr-stop 60 || echo 0)"
log "herdr-stop first observed Terminated at $T_TERM (trigger->terminated=$(elapsed "$T_TRIG" "$T_TERM")s)"
summarize_ending stop "$T_TRIG"
log "RESULT stop: terminated->ssh-exit=$(elapsed "$T_TERM" "$(cat "$RUN_DIR/session-stop.exit.at" 2>/dev/null || echo 0)")s"

# --- 2. serve shutdown and restart ----------------------------------------------
deploy herdr-serve "$(spec_for herdr-serve herdr-box)"
wait_service_stable herdr-serve 300 || die "herdr-serve did not reach Running/Stable"
start_session serve herdr-serve "$up_feed"
wait_typescript serve '^UP-[0-9a-f]\{8\}-' 120 || die "serve session did not come up"
find "$DATA_DIR" -type f | sort >"$RUN_DIR/data-files-before-serve-stop.txt"
T_TRIG="$(now)"
stop_serve
summarize_ending serve "$T_TRIG"
start_serve
sleep 5
record job-list-after-restart cli job list
record ss-ltn-after-serve-restart ss -ltn
record tunnel-procs-after-serve-restart bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
find "$DATA_DIR" -type f | sort >"$RUN_DIR/data-files-after-serve-restart.txt"
diff "$RUN_DIR/data-files-before-serve-stop.txt" "$RUN_DIR/data-files-after-serve-restart.txt" | sed 's/^/    data-files-diff: /' | tee -a "$LOG"
record_file serve-log-new "$EVIDENCE_DIR/serve-$RUN_TS-$SERVE_N.log"

# --- 3. guest-initiated close ---------------------------------------------------
deploy herdr-poweroff "$(spec_for herdr-poweroff herdr-box)"
wait_service_stable herdr-poweroff 300 || die "herdr-poweroff did not reach Running/Stable"
start_session poweroff herdr-poweroff \
  "sleep 5; echo 'echo UP-\$(cat /proc/sys/kernel/random/boot_id)'; sleep 6; echo 'poweroff'; sleep 15; echo 'echo STILL-ALIVE-AFTER-PLAIN-POWEROFF'; sleep 4; echo 'poweroff -f'; sleep 900"
wait_typescript poweroff '^UP-[0-9a-f]\{8\}-' 120 || die "poweroff session did not come up"
T_TRIG="$(now)"
log "guest poweroff commands typed into the session: poweroff (graceful), then after 15 s poweroff -f"
summarize_ending poweroff "$T_TRIG"
log "RESULT poweroff: platform-fault lines present? guest-reset=$(grep -ac 'the guest reset the connection' "$RUN_DIR/session-poweroff.typescript") allocation-ended=$(grep -ac 'the instance was stopped' "$RUN_DIR/session-poweroff.typescript") serve-gone=$(grep -ac 'overdrive serve is shutting down\|lost the connection to overdrive serve' "$RUN_DIR/session-poweroff.typescript")"

# --- 3b. a guest-initiated close that is not a VM power-off --------------------
# The guest side of the SSH connection ends (the sshd session process that is the
# login shell's parent is terminated); the VM and the Service stay up.
deploy herdr-guestclose "$(spec_for herdr-guestclose herdr-box)"
wait_service_stable herdr-guestclose 300 || die "herdr-guestclose did not reach Running/Stable"
start_session guestclose herdr-guestclose \
  "sleep 5; echo 'echo UP-\$(cat /proc/sys/kernel/random/boot_id)'; sleep 6; echo 'kill \$PPID'; sleep 900"
wait_typescript guestclose '^UP-[0-9a-f]\{8\}-' 120 || die "guestclose session did not come up"
T_TRIG="$(now)"
log "guest-side close: 'kill \$PPID' typed into the session (the sshd session process)"
summarize_ending guestclose "$T_TRIG"
describe_to herdr-guestclose "$RUN_DIR/describe-guestclose-after.txt"
record_file describe-guestclose-after "$RUN_DIR/describe-guestclose-after.txt"

# --- 4. replacement instance ----------------------------------------------------
deploy herdr-box "$(spec_for herdr-box herdr-box)"
wait_service_stable herdr-box 300 || die "herdr-box did not reach Running/Stable"
describe_to herdr-box "$RUN_DIR/describe-box-before-restart.txt"
OLD_ALLOC="$(svc_alloc_id <"$RUN_DIR/describe-box-before-restart.txt")"
log "old allocation id=$OLD_ALLOC"
BOOT1="$(bounded 60s ssh "${SSH_FLAGS[@]}" herdr-box 'cat /proc/sys/kernel/random/boot_id')"
log "boot_id before restart: $BOOT1"
record restart cli workload restart herdr-box
NEW_ALLOC=""
deadline=$((SECONDS + 300))
while [[ "$SECONDS" -lt "$deadline" ]]; do
  describe_to herdr-box "$RUN_DIR/describe-box-after-restart.txt"
  cand="$(awk '/^Alloc[[:space:]]+State[[:space:]]+/{t=1;next} t&&$1~/^alloc-/&&$2=="Running"{print $1}' "$RUN_DIR/describe-box-after-restart.txt" | grep -v "^$OLD_ALLOC$" | head -1 || true)"
  if [[ -n "$cand" && "$(svc_terminal <"$RUN_DIR/describe-box-after-restart.txt")" == "Stable" ]]; then NEW_ALLOC="$cand"; break; fi
  sleep 1
done
record_file describe-box-after-restart "$RUN_DIR/describe-box-after-restart.txt"
[[ -n "$NEW_ALLOC" ]] || die "no new Running/Stable instance after restart"
log "new allocation id=$NEW_ALLOC"
BOOT2="$(bounded 60s ssh "${SSH_FLAGS[@]}" herdr-box 'cat /proc/sys/kernel/random/boot_id')"
log "boot_id after restart:  $BOOT2"
[[ "$BOOT1" != "$BOOT2" ]] && log "RESULT boot_id differs: second session is on the new instance" || log "RESULT boot_id SAME"
log "[old-alloc-refusal] \$ overdrive tunnel herdr-box 22 --alloc $OLD_ALLOC </dev/null"
bounded 60s env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" tunnel herdr-box 22 --alloc "$OLD_ALLOC" </dev/null \
  >"$RUN_DIR/old-alloc.stdout" 2>"$RUN_DIR/old-alloc.stderr"
log "[old-alloc-refusal] exit=$? stdout_bytes=$(wc -c <"$RUN_DIR/old-alloc.stdout" | tr -d ' ') stderr: $(cat "$RUN_DIR/old-alloc.stderr")"
record_file tunnel-exit-log "$TUNNEL_EXIT_LOG"
log "=== E22 capture ends ==="
[[ "$BOOT1" != "$BOOT2" ]]
