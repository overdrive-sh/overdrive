#!/usr/bin/env bash
# E19 capture: stock OpenSSH reaches a shell in a VM Service through one
# `ProxyCommand overdrive tunnel herdr-box 22` stanza; the node's listener set is
# unchanged; five refusals are captured verbatim from the same node.
#
# Black-box: the built `overdrive` binary, the stock ssh client and guest-side
# stock tools only. Run:
#   cargo xtask metal run --exclusive -- env OVERDRIVE_BPF_NATIVE=1 \
#     verification/harness/run-expectation.sh E19
set -uo pipefail

CAPTURE_ID=E19
# shellcheck source=../../harness/tunnel-capture-lib.sh
source "$REPO_ROOT/verification/harness/tunnel-capture-lib.sh"

lib_setup herdr-box

# --- deployments: the dev box, plus the fixtures the refusal cases need ---------
deploy herdr-box "$(spec_for herdr-box herdr-box)"
wait_service_stable herdr-box 300 || die "herdr-box did not reach Running/Stable"
deploy herdr-silent "$(spec_for herdr-silent herdr-silent)"
wait_service_stable herdr-silent 300 || die "herdr-silent did not reach Running/Stable"
deploy herdr-job "$IMAGE_DIR/specs/herdr-job.toml"
wait_job_running herdr-job 200 || die "herdr-job did not reach Running"
deploy herdr-parked "$(spec_for herdr-parked herdr-box)"
wait_service_stable herdr-parked 300 || die "herdr-parked did not reach Running/Stable"
record stop-parked cli job stop herdr-parked
wait_service_terminated herdr-parked 120 >/dev/null || die "herdr-parked did not stop"
record_file node-workloads-before "$(describe_to herdr-box "$RUN_DIR/d-box-before.txt"; echo "$RUN_DIR/d-box-before.txt")"

# --- 1+2. a shell through the one stanza; ss -ltn before / during / after -------
ss -ltn >"$RUN_DIR/ss-ltn-before.txt"
record_file ss-ltn-before "$RUN_DIR/ss-ltn-before.txt"
record tunnel-procs-before bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
T_OPEN="$(now)"
start_session happy herdr-box \
  'sleep 6; echo "uname -r"; sleep 6; echo "echo SESSION-LIVE-MARKER"; sleep 10; echo "exit"'
wait_typescript happy SESSION-LIVE-MARKER 120 || log "WARN: session marker not seen"
ss -ltn >"$RUN_DIR/ss-ltn-during.txt"
record_file ss-ltn-during "$RUN_DIR/ss-ltn-during.txt"
record tunnel-procs-during bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
HAPPY_RC="$(wait_session_exit happy 90 || echo timeout)"
T_CLOSE="$(now)"
log "happy session ssh exit status=$HAPPY_RC elapsed=$(elapsed "$T_OPEN" "$T_CLOSE")s"
sleep 1
ss -ltn >"$RUN_DIR/ss-ltn-after.txt"
record_file ss-ltn-after "$RUN_DIR/ss-ltn-after.txt"
record tunnel-procs-after bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
record_file happy-typescript "$RUN_DIR/session-happy.typescript"
record_file tunnel-exit-log "$TUNNEL_EXIT_LOG"
if diff -q "$RUN_DIR/ss-ltn-before.txt" "$RUN_DIR/ss-ltn-during.txt" >/dev/null \
   && diff -q "$RUN_DIR/ss-ltn-before.txt" "$RUN_DIR/ss-ltn-after.txt" >/dev/null; then
  log "RESULT ss-ltn: before, during and after are byte-identical"
else
  log "RESULT ss-ltn: samples DIFFER"
  diff "$RUN_DIR/ss-ltn-before.txt" "$RUN_DIR/ss-ltn-during.txt" | sed 's/^/    /' | tee -a "$LOG"
  diff "$RUN_DIR/ss-ltn-before.txt" "$RUN_DIR/ss-ltn-after.txt" | sed 's/^/    /' | tee -a "$LOG"
fi

# A non-interactive command with a plain pipe, for the stdout-only-bytes evidence
# that the ssh protocol exchange worked end to end without a tty.
record ssh-uname-no-tty ssh "${SSH_FLAGS[@]}" herdr-box 'uname -r; echo NO-TTY-OK'


# The ProxyCommand child normally dies to ssh's own HUP before it can exit by
# itself (the shim then logs rc=129). Observation run: the shim ignores HUP/TERM,
# so the tunnel's own exit status after ssh has gone is what gets logged.
log "natural-end observation: TUNNEL_SHIM_NO_FORWARD=1, ssh herdr-box 'echo NATURAL-END-OK'"
TUNNEL_SHIM_NO_FORWARD=1 record ssh-natural-end ssh "${SSH_FLAGS[@]}" herdr-box 'echo NATURAL-END-OK'
for _ in $(seq 1 20); do
  pgrep -f '[o]verdrive tunnel herdr-box 22' >/dev/null || break
  sleep 0.5
done
record tunnel-procs-after-natural-end bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
pkill -f '[o]verdrive tunnel herdr-box 22' 2>/dev/null || true

# --- 3+4. the refusals, each on its own, stdin closed ---------------------------
refuse() { # label workload port
  local label="$1" out="$RUN_DIR/refusal-$1.stdout" err="$RUN_DIR/refusal-$1.stderr" rc
  log "[refusal-$label] \$ overdrive tunnel $2 $3 </dev/null"
  bounded 60s env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" tunnel "$2" "$3" </dev/null >"$out" 2>"$err"
  rc=$?
  log "[refusal-$label] exit=$rc stdout_bytes=$(wc -c <"$out" | tr -d ' ') stderr_lines=$(wc -l <"$err" | tr -d ' ')"
  log "[refusal-$label] stderr: $(cat "$err")"
  [[ "$(head -c 18 "$err")" == "overdrive tunnel: " ]] && log "[refusal-$label] prefix ok" || log "[refusal-$label] PREFIX ABSENT"
  return "$rc"
}
refuse unknown-service herdr-nope 22
refuse undeclared-port herdr-box 2222
refuse non-vm-workload herdr-job 22
refuse stopped-service herdr-parked 22
refuse guest-refuses herdr-silent 2222

log "RESULT refusal distinctness: $(cat "$RUN_DIR"/refusal-*.stderr | sort -u | wc -l) distinct stderr texts of 5"
record tunnel-procs-after-refusals bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
ss -ltn >"$RUN_DIR/ss-ltn-after-refusals.txt"
diff -q "$RUN_DIR/ss-ltn-before.txt" "$RUN_DIR/ss-ltn-after-refusals.txt" >/dev/null \
  && log "RESULT ss-ltn after refusals: identical to before" || log "RESULT ss-ltn after refusals: DIFFERS"
for id in herdr-box herdr-silent herdr-parked; do
  describe_to "$id" "$RUN_DIR/describe-$id-after.txt"
  record_file "describe-$id-after-refusals" "$RUN_DIR/describe-$id-after.txt"
done
describe_to herdr-job "$RUN_DIR/describe-herdr-job-after.txt"
record_file describe-herdr-job-after-refusals "$RUN_DIR/describe-herdr-job-after.txt"
log "=== E19 capture ends ==="
[[ "$HAPPY_RC" == "0" ]]
