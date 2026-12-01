#!/usr/bin/env bash
# E21 capture: `herdr --remote herdr-box` attaches to the herdr server in the VM
# guest through the one ProxyCommand stanza (herdr runs the stock `ssh`).
#
# herdr is the pinned upstream static release (sha256 in prepare.sh), installed in
# the guest at /usr/local/bin/herdr and on the host under $HOST_BIN. Because the
# capture runs as root on a shared box, an `ssh` shim earlier on PATH adds only
# the same -F/-i/-o flags the other captures pass; the stanza under test is
# unchanged. herdr's own state lives under a private HOME.
#   cargo xtask metal run --exclusive -- env OVERDRIVE_BPF_NATIVE=1 \
#     verification/harness/run-expectation.sh E21
set -uo pipefail

CAPTURE_ID=E21
# shellcheck source=../../harness/tunnel-capture-lib.sh
source "$REPO_ROOT/verification/harness/tunnel-capture-lib.sh"

SPEC_MEMORY=2048MiB
lib_setup herdr-box

deploy herdr-box "$(spec_for herdr-box herdr-box)"
wait_service_stable herdr-box 300 || die "herdr-box did not reach Running/Stable"

# ssh shim for herdr (it invokes `ssh` itself).
cat >"$RUN_DIR/shim/ssh" <<SHIM
#!/bin/bash
exec /usr/bin/ssh ${SSH_FLAGS[*]} "\$@"
SHIM
chmod 755 "$RUN_DIR/shim/ssh"
HERDR_HOME="$OUTPUT_ROOT/home"
mkdir -p "$HERDR_HOME/.ssh"
cp "$SSH_CFG" "$HERDR_HOME/.ssh/config"
chmod 700 "$HERDR_HOME/.ssh"; chmod 600 "$HERDR_HOME/.ssh/config"
record_file shim-ssh "$RUN_DIR/shim/ssh"
record host-herdr-version env HOME="$HERDR_HOME" "$HOST_BIN/herdr" --version
record guest-herdr-version ssh "${SSH_FLAGS[@]}" herdr-box '/usr/local/bin/herdr --version; uname -r'

ss -ltn >"$RUN_DIR/ss-ltn-before.txt"
record_file ss-ltn-before "$RUN_DIR/ss-ltn-before.txt"

# herdr draws a full-screen UI and queries the terminal (colours, cursor), so it
# runs inside a detached tmux session (a real terminal emulator, 140x40); the
# rendered pane is recorded with capture-pane. The runner samples `ss -ltn`
# mid-attach and detaches with herdr's prefix key (ctrl+b q).
TMUX_SOCK="e21-$RUN_TS"
tm() { tmux -L "$TMUX_SOCK" -f /dev/null "$@"; }
T0="$(now)"
tm new-session -d -s e21 -x 140 -y 40 \
  "env HOME=$HERDR_HOME TERM=xterm-256color PATH=$PATH $HOST_BIN/herdr --remote herdr-box; echo HERDR-EXIT=\$? >$RUN_DIR/herdr-attach.exit; sleep 600"
log "herdr attach started in tmux socket $TMUX_SOCK at $T0"
for i in 1 2 3 4 5 6; do
  sleep 5
  tm capture-pane -p -t e21 >"$RUN_DIR/herdr-pane-t$((i*5))s.txt" 2>&1 || true
  log "captured pane t+$((i*5))s ($(wc -l <"$RUN_DIR/herdr-pane-t$((i*5))s.txt") lines)"
done
ss -ltn >"$RUN_DIR/ss-ltn-during.txt"
record_file ss-ltn-during "$RUN_DIR/ss-ltn-during.txt"
record tunnel-procs-during bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
record guest-herdr-procs-during ssh "${SSH_FLAGS[@]}" herdr-box 'ps | grep [h]erdr || echo none'
tm capture-pane -p -t e21 >"$RUN_DIR/herdr-pane-final-attached.txt" 2>&1 || true
record_file herdr-pane-final-attached "$RUN_DIR/herdr-pane-final-attached.txt"
# Dismiss herdr's first-run welcome dialog, then run guest-only commands in the
# attached remote pane (the guest's Alpine release file and sshd banner file).
tm send-keys -t e21 Enter
sleep 4
tm capture-pane -p -t e21 >"$RUN_DIR/herdr-pane-after-welcome.txt" 2>&1 || true
record_file herdr-pane-after-welcome "$RUN_DIR/herdr-pane-after-welcome.txt"
tm send-keys -t e21 'cat /etc/alpine-release /etc/ssh/banner; uname -r' Enter
sleep 4
tm capture-pane -p -t e21 >"$RUN_DIR/herdr-pane-guest-command.txt" 2>&1 || true
record_file herdr-pane-guest-command "$RUN_DIR/herdr-pane-guest-command.txt"
tm send-keys -t e21 C-b q
sleep 5
tm capture-pane -p -t e21 >"$RUN_DIR/herdr-pane-after-detach.txt" 2>&1 || true
record_file herdr-pane-after-detach "$RUN_DIR/herdr-pane-after-detach.txt"
log "herdr attach exit marker: $(cat "$RUN_DIR/herdr-attach.exit" 2>/dev/null || echo 'not exited')"
tm kill-server 2>/dev/null || true
sleep 1
ss -ltn >"$RUN_DIR/ss-ltn-after.txt"
record_file ss-ltn-after "$RUN_DIR/ss-ltn-after.txt"
if diff -q "$RUN_DIR/ss-ltn-before.txt" "$RUN_DIR/ss-ltn-during.txt" >/dev/null \
   && diff -q "$RUN_DIR/ss-ltn-before.txt" "$RUN_DIR/ss-ltn-after.txt" >/dev/null; then
  log "RESULT ss-ltn: before, during and after are byte-identical"
else
  log "RESULT ss-ltn: samples DIFFER"
fi
record guest-herdr-procs-after ssh "${SSH_FLAGS[@]}" herdr-box 'ps | grep [h]erdr || echo none'
record tunnel-procs-after bash -c "pgrep -af '[o]verdrive tunnel' || echo none"
record_file tunnel-exit-log "$TUNNEL_EXIT_LOG"
log "=== E21 capture ends ==="
