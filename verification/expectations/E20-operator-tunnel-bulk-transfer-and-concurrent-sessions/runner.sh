#!/usr/bin/env bash
# E20 capture: two 512 MiB files move in opposite directions at once through the
# tunnel byte-exactly (scp), stdin EOF completes `ssh herdr-box 'cat > file'`, and
# two ssh sessions run side by side. One run, fixed small case set.
#
# Black-box: built `overdrive` + stock OpenSSH client/scp + guest-side stock tools.
#   cargo xtask metal run --exclusive -- env OVERDRIVE_BPF_NATIVE=1 \
#     verification/harness/run-expectation.sh E20
set -uo pipefail

CAPTURE_ID=E20
# shellcheck source=../../harness/tunnel-capture-lib.sh
source "$REPO_ROOT/verification/harness/tunnel-capture-lib.sh"

readonly XFER="$OUTPUT_ROOT/xfer"
readonly SIZE_BYTES=$((512 * 1024 * 1024))
SPEC_MEMORY=4096MiB
lib_setup herdr-box
mkdir -p "$XFER"

deploy herdr-box "$(spec_for herdr-box herdr-box)"
wait_service_stable herdr-box 300 || die "herdr-box did not reach Running/Stable"
record ssh-guest-kernel ssh "${SSH_FLAGS[@]}" herdr-box 'uname -r; df -h /work | tail -1'

# --- source files with recorded digests -----------------------------------------
# Upload source: deterministic AES-CTR stream, generated on the host.
openssl enc -aes-256-ctr -nosalt \
  -K 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f \
  -iv 0f0e0d0c0b0a09080706050403020100 </dev/zero 2>/dev/null | head -c "$SIZE_BYTES" >"$XFER/up.bin"
UP_SHA="$(sha256sum "$XFER/up.bin" | awk '{print $1}')"
log "upload source up.bin bytes=$(stat -c %s "$XFER/up.bin") sha256=$UP_SHA"
# Download source: created in the guest, digest taken in the guest before transfer.
record guest-make-down ssh "${SSH_FLAGS[@]}" herdr-box \
  'head -c 536870912 /dev/urandom >/work/down.bin && sha256sum /work/down.bin && stat -c "%s bytes" /work/down.bin'
DOWN_SHA="$(ssh "${SSH_FLAGS[@]}" herdr-box 'sha256sum /work/down.bin' | awk '{print $1}')"
log "download source /work/down.bin sha256=$DOWN_SHA"

# --- 1. both directions at once -------------------------------------------------
record tunnel-procs-before bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
UP_START="$(now)"
( bounded 1500s scp "${SSH_FLAGS[@]}" "$XFER/up.bin" herdr-box:/work/up.bin >"$RUN_DIR/scp-up.out" 2>&1
  echo $? >"$RUN_DIR/scp-up.rc"; now >"$RUN_DIR/scp-up.end" ) &
UP_PID=$!
DOWN_START="$(now)"
( bounded 1500s scp "${SSH_FLAGS[@]}" herdr-box:/work/down.bin "$XFER/down.recv" >"$RUN_DIR/scp-down.out" 2>&1
  echo $? >"$RUN_DIR/scp-down.rc"; now >"$RUN_DIR/scp-down.end" ) &
DOWN_PID=$!
BG_PIDS+=("$UP_PID" "$DOWN_PID")
sleep 5
record tunnel-procs-during-transfer bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
record ss-ltn-during-transfer ss -ltn
wait "$UP_PID" "$DOWN_PID"
log "scp upload   start=$UP_START end=$(cat "$RUN_DIR/scp-up.end") rc=$(cat "$RUN_DIR/scp-up.rc")"
log "scp download start=$DOWN_START end=$(cat "$RUN_DIR/scp-down.end") rc=$(cat "$RUN_DIR/scp-down.rc")"
OVERLAP_START="$(awk -v a="$UP_START" -v b="$DOWN_START" 'BEGIN{print (a>b)?a:b}')"
OVERLAP_END="$(awk -v a="$(cat "$RUN_DIR/scp-up.end")" -v b="$(cat "$RUN_DIR/scp-down.end")" 'BEGIN{print (a<b)?a:b}')"
log "RESULT overlap seconds (both active)=$(elapsed "$OVERLAP_START" "$OVERLAP_END") up_duration=$(elapsed "$UP_START" "$(cat "$RUN_DIR/scp-up.end")")s down_duration=$(elapsed "$DOWN_START" "$(cat "$RUN_DIR/scp-down.end")")s"
cat "$RUN_DIR/scp-up.out" "$RUN_DIR/scp-down.out" | sed 's/^/    scp-output: /' >>"$LOG"
GUEST_UP_SHA="$(ssh "${SSH_FLAGS[@]}" herdr-box 'sha256sum /work/up.bin' | awk '{print $1}')"
HOST_DOWN_SHA="$(sha256sum "$XFER/down.recv" | awk '{print $1}')"
log "upload   source sha256=$UP_SHA"
log "upload   guest  sha256=$GUEST_UP_SHA  $([[ "$UP_SHA" == "$GUEST_UP_SHA" ]] && echo MATCH || echo MISMATCH)"
log "download guest  sha256=$DOWN_SHA"
log "download host   sha256=$HOST_DOWN_SHA  $([[ "$DOWN_SHA" == "$HOST_DOWN_SHA" ]] && echo MATCH || echo MISMATCH) size=$(stat -c %s "$XFER/down.recv")"
record tunnel-procs-after-transfer bash -c "pgrep -af '[o]verdrive tunnel' || echo none"

# --- 2. half-close: stdin EOF completes the remote command ----------------------
head -c 1048577 /dev/urandom >"$XFER/notes.txt"
NOTES_SHA="$(sha256sum "$XFER/notes.txt" | awk '{print $1}')"
log "notes.txt bytes=$(stat -c %s "$XFER/notes.txt") sha256=$NOTES_SHA"
T0="$(now)"
bounded 120s ssh "${SSH_FLAGS[@]}" herdr-box 'cat > /work/notes.txt' <"$XFER/notes.txt"
CAT_RC=$?
log "ssh 'cat > /work/notes.txt' < notes.txt returned rc=$CAT_RC after $(elapsed "$T0" "$(now)")s"
record guest-notes ssh "${SSH_FLAGS[@]}" herdr-box 'sha256sum /work/notes.txt; wc -c < /work/notes.txt'

# --- 3. two sessions side by side -----------------------------------------------
# Session A stays interactive and is pinged every 3 s until session B's transfer ends.
start_session A herdr-box \
  "n=0; while [ ! -e '$RUN_DIR/b-done' ]; do n=\$((n+1)); echo \"echo A-ping-\$n-\\\$(date +%s)\"; sleep 3; done; sleep 4; echo 'echo A-AFTER-B'; sleep 3; echo exit"
wait_typescript A 'A-ping-2-' 120 || log "WARN: session A not answering before B"
record tunnel-procs-A-only bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
B_START="$(now)"
( bounded 900s scp "${SSH_FLAGS[@]}" "$XFER/up.bin" herdr-box:/work/up-b.bin >"$RUN_DIR/scp-b.out" 2>&1
  echo $? >"$RUN_DIR/scp-b.rc"; now >"$RUN_DIR/scp-b.end"; touch "$RUN_DIR/b-done" ) &
BG_PIDS+=("$!")
sleep 1.5
record tunnel-procs-A-and-B bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
while [[ ! -e "$RUN_DIR/b-done" ]]; do sleep 1; done
log "session B scp start=$B_START end=$(cat "$RUN_DIR/scp-b.end") rc=$(cat "$RUN_DIR/scp-b.rc")"
A_RC="$(wait_session_exit A 120 || echo timeout)"
log "session A ssh exit status=$A_RC"
record guest-up-b ssh "${SSH_FLAGS[@]}" herdr-box 'sha256sum /work/up-b.bin'
record_file session-A-typescript "$RUN_DIR/session-A.typescript"
log "RESULT session A answered $(grep -ac 'A-ping-[0-9]*-[0-9]' "$RUN_DIR/session-A.typescript") pings; after-B marker present: $(grep -ac '^A-AFTER-B' "$RUN_DIR/session-A.typescript")"
sleep 1
record tunnel-procs-end bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
record_file tunnel-exit-log "$TUNNEL_EXIT_LOG"
log "=== E20 capture ends ==="
[[ "$UP_SHA" == "$GUEST_UP_SHA" && "$DOWN_SHA" == "$HOST_DOWN_SHA" && "$CAT_RC" == "0" ]]
