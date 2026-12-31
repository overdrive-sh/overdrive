#!/usr/bin/env bash
# CONTRACT_SHAPE: bounded-change.
#
# O09 point-in-time capture. Invoked only by the expectation harness, on the
# native metal host, in exclusive mode:
#   cargo xtask metal run --exclusive -- env OVERDRIVE_O09_CONFIRM=1 \
#     verification/harness/run-expectation.sh O09
#
# BLACK-BOX ONLY. Drives the built default-feature `overdrive` binary (`serve`,
# `deploy`, `workload restart`, `workload describe`, `workload delete`) and
# observes the host through cgroupfs, ps, ip and nft. It links no overdrive-*
# crate and hand-writes no row, map or rule. Every evidence file is written once
# under a never-reused runs/<run-id>/ directory (append-only, testing.md
# "Diagnostic history"); a failed check is recorded and the capture goes on;
# cleanup always runs and preserves the first failure.
#
# THE SURFACE NAMED "alloc status". The CLI has no `alloc` verb: the allocation
# table the expectation speaks of is the one `overdrive workload describe <id>`
# renders (Service kind: Alloc / State / Restarts / Since; Job kind: Attempt /
# State / Exit / Started / Duration, which carries no allocation id). The
# runner captures describe for both kinds and records the difference; it does
# not judge it.
#
# Cases (README): A short name `a` restarted twice; D delete `a` and redeploy;
# L a ~120-character name restarted once; T a workload restarted eleven times;
# J one Job-kind workload restarted twice, for the Attempt column.
set -uo pipefail

[[ "${OVERDRIVE_O09_CONFIRM:-}" == "1" ]] || {
  echo "O09 pending: set OVERDRIVE_O09_CONFIRM=1 (this capture builds, serves, restarts and deletes workloads on the host)" >&2
  exit 75
}
[[ -n "${REPO_ROOT:-}" && -n "${EVIDENCE_DIR:-}" ]] || {
  echo "O09: expectation harness did not supply REPO_ROOT/EVIDENCE_DIR" >&2
  exit 2
}

readonly PREPARE="$REPO_ROOT/examples/service-kind-vm-workloads/prepare.sh"
readonly OUTPUT_ROOT="/srv/vm/overdrive-testing/svm-e08"
readonly CONFIG_DIR="$OUTPUT_ROOT/config"
readonly DATA_DIR="$OUTPUT_ROOT/data"
readonly CREDS_DIR="$OUTPUT_ROOT/credentials"
readonly BIN="$REPO_ROOT/target/debug/overdrive"
readonly BIND="127.0.0.1:7644"
readonly PIN_DIR="/sys/fs/bpf/overdrive"
readonly SLICE="/sys/fs/cgroup/overdrive.slice/workloads.slice"
readonly KERNEL_IMG="$OUTPUT_ROOT/kernel"
readonly ROOTFS_IMG="$OUTPUT_ROOT/rootfs.ext4"

RUN_ID="$(date -u +%Y%m%dT%H%M%S.%NZ)-$$"
readonly RUN_ID
readonly RUN_DIR="$EVIDENCE_DIR/runs/$RUN_ID"
readonly SPEC_DIR="$RUN_DIR/specs"
install -d -m 0755 "$EVIDENCE_DIR/runs"
mkdir -m 0755 -- "$RUN_DIR" || { echo "O09: $RUN_DIR exists; refusing to reuse it" >&2; exit 2; }
install -d -m 0755 "$SPEC_DIR"

ts() { date -u +%Y-%m-%dT%H:%M:%S.%NZ; }
log() { printf '%s %s\n' "$(ts)" "$*" | tee -a "$RUN_DIR/run-record" >&2; }

# cap NAME CMD...: run CMD, writing NAME.{cmd,start,out,err,exit,end}. A name is used once.
cap() {
  local n="$1"; shift
  if [[ -e "$RUN_DIR/$n.cmd" ]]; then echo "O09: evidence name reused: $n" >&2; return 3; fi
  printf '%s\n' "$*" >"$RUN_DIR/$n.cmd"
  ts >"$RUN_DIR/$n.start"
  "$@" >"$RUN_DIR/$n.out" 2>"$RUN_DIR/$n.err"
  local rc=$?
  echo "$rc" >"$RUN_DIR/$n.exit"
  ts >"$RUN_DIR/$n.end"
  return "$rc"
}

FAILED_CHECKS=0
# INFORMATIONAL=1 marks checks outside the README's four cases (the Job `attempt-job` block):
# they are recorded with an [informational] prefix and do not drive FAILED_CHECKS / the exit status.
INFORMATIONAL=0
check() { # check ID OBSERVED|NOT_OBSERVED DETAIL
  local detail="$3"
  [[ "$INFORMATIONAL" -eq 1 ]] && detail="[informational, outside the four cases] $detail"
  printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$(ts)" "$detail" >>"$RUN_DIR/checks.tsv"
  log "CHECK $1 $2 $detail"
  [[ "$2" == "OBSERVED" || "$INFORMATIONAL" -eq 1 ]] || FAILED_CHECKS=$((FAILED_CHECKS + 1))
}
expect() { # expect ID STATUS DETAIL (STATUS taken BEFORE any $(...) in DETAIL)
  local id="$1" rc="$2" detail="$3"
  if [[ "$rc" -eq 0 ]]; then check "$id" OBSERVED "$detail"; else check "$id" NOT_OBSERVED "$detail"; fi
}

odt() { # odt SECONDS ARGS...
  local secs="$1"; shift
  timeout --foreground --signal=TERM --kill-after=5s "${secs}s" \
    env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" "$@"
}

# --- describe parsing (Service: Alloc table; Job: Attempt table) -------------------
svc_rows() { awk '/^Alloc[[:space:]]+State[[:space:]]+/ { t = 1; next } t && /^[^[:space:]]/ && $1 !~ /^alloc-/ { exit } t && $1 ~ /^alloc-/ { print $1 " " $2 }'; }
svc_ids() { svc_rows | awk '{ print $1 }'; }
job_rows() { awk '/^Attempt[[:space:]]+State[[:space:]]+/ { t = 1; next } t && $1 ~ /^[0-9]+$/ { print $1 " " $2 }'; }

# wait_rows NAME ID KIND COUNT: poll describe until COUNT rows exist and the last row is
# Running. Every poll appends one line to NAME.poll; the last describe is NAME.out.
wait_rows() {
  local n="$1" id="$2" kind="$3" want="$4" limit=300
  if [[ -e "$RUN_DIR/$n.cmd" ]]; then echo "O09: evidence name reused: $n" >&2; return 3; fi
  printf 'wait_rows %s %s kind=%s rows=%s timeout=%ss\n' "$n" "$id" "$kind" "$want" "$limit" >"$RUN_DIR/$n.cmd"
  ts >"$RUN_DIR/$n.start"
  local deadline=$((SECONDS + limit)) out rc rows count last ok=1
  while :; do
    out="$(odt 20 workload describe "$id" 2>&1)"; rc=$?
    if [[ "$kind" == service ]]; then rows="$(svc_rows <<<"$out")"; else rows="$(job_rows <<<"$out")"; fi
    count="$(grep -c . <<<"$rows")"; last="$(tail -n 1 <<<"$rows" | awk '{ print $2 }')"
    printf '%s rc=%s rows=%s last_state=%s\n' "$(ts)" "$rc" "$count" "${last:--}" >>"$RUN_DIR/$n.poll"
    printf '%s\n' "$out" >"$RUN_DIR/$n.out.tmp"
    [[ "$rc" -eq 0 && "$count" -eq "$want" && "$last" == "Running" ]] && ok=0
    [[ "$ok" -eq 0 || "$SECONDS" -ge "$deadline" ]] && break
    sleep 1
  done
  mv "$RUN_DIR/$n.out.tmp" "$RUN_DIR/$n.out"
  echo "$ok" >"$RUN_DIR/$n.exit"; ts >"$RUN_DIR/$n.end"
  return "$ok"
}
wait_deleted() { # NAME ID
  local n="$1" id="$2" limit=300
  [[ -e "$RUN_DIR/$n.cmd" ]] && return 3
  printf 'wait_deleted %s %s timeout=%ss\n' "$n" "$id" "$limit" >"$RUN_DIR/$n.cmd"
  ts >"$RUN_DIR/$n.start"
  local deadline=$((SECONDS + limit)) out rc ok=1
  while :; do
    out="$(odt 20 workload describe "$id" 2>&1)"; rc=$?
    printf '%s rc=%s head=%s\n' "$(ts)" "$rc" "$(head -n 1 <<<"$out" | cut -c1-110)" >>"$RUN_DIR/$n.poll"
    printf '%s\n' "$out" >"$RUN_DIR/$n.out.tmp"
    [[ "$rc" -eq 0 ]] && grep -Eq '^Deleted +.* was deleted at ' <<<"$out" && ok=0
    [[ "$ok" -eq 0 || "$SECONDS" -ge "$deadline" ]] && break
    sleep 1
  done
  mv "$RUN_DIR/$n.out.tmp" "$RUN_DIR/$n.out"
  echo "$ok" >"$RUN_DIR/$n.exit"; ts >"$RUN_DIR/$n.end"
  return "$ok"
}

# --- specs (same shapes as examples/workload-deletion/retire-successor.toml and retire-job.toml)
write_service_spec() { # write_service_spec ID  -> prints path
  local id="$1" p="$SPEC_DIR/$1.toml"
  if [[ ! -e "$p" ]]; then
    cat >"$p" <<SPEC_EOF
[service]
id = "$id"
replicas = 1

[[listener]]
port = 18080
protocol = "tcp"

[[listener]]
port = 18081
protocol = "tcp"

[vm]
command = "/opt/overdrive/examples/svm/e08-server"
args = []
kernel = "$KERNEL_IMG"
rootfs = "$ROOTFS_IMG"

[resources]
cpu = "500m"
memory = "128MiB"

[[health_check.startup]]
type = "tcp"
host = "0.0.0.0"
port = 18081
interval_seconds = 1
timeout_seconds = 1
max_attempts = 30

[[health_check.readiness]]
type = "http"
path = "/ready"
port = 18080
interval_seconds = 1
timeout_seconds = 1
success_threshold = 1
SPEC_EOF
  fi
  printf '%s\n' "$p"
}
write_job_spec() {
  local id="$1" p="$SPEC_DIR/$1.toml"
  cat >"$p" <<SPEC_EOF
[job]
id = "$id"

[vm]
command = "/opt/overdrive/examples/svm/e08-server"
args = []
kernel = "$KERNEL_IMG"
rootfs = "$ROOTFS_IMG"

[resources]
cpu = "500m"
memory = "128MiB"
SPEC_EOF
  printf '%s\n' "$p"
}

# --- host observations ---------------------------------------------------------------
vmm_list() { ps -eo pid=,args= | awk '{ n = split($2, a, "/"); if (a[n] == "cloud-hypervisor") print }'; }
vmm_count() { vmm_list | wc -l; }
scopes() { ls -1 "$SLICE" 2>/dev/null | grep '^alloc-' || true; }
xdp_ifaces() { ip -details link show 2>/dev/null | awk '/^[0-9]+: / { n = $2; sub(/[:@].*$/, "", n) } /prog\/xdp/ { print n }' | sort -u; }
snapshot_body() {
  echo "== vmm processes"; vmm_list
  echo "== alloc scopes under $SLICE"; scopes
  echo "== /run/overdrive (top level)"; ls -1 /run/overdrive 2>&1
  echo "== nft tables"; nft list tables 2>&1
  echo "== named netns"; ip netns list 2>&1
  echo "== bpf pins in $PIN_DIR"; ls -1 "$PIN_DIR" 2>&1
}

# --- serve ---------------------------------------------------------------------------
start_serve() {
  printf 'setsid keyctl session - env OVERDRIVE_CONFIG_DIR=%s CREDENTIALS_DIRECTORY=%s %s serve --bind %s --data-dir %s\n' \
    "$CONFIG_DIR" "$CREDS_DIR" "$BIN" "$BIND" "$DATA_DIR" >"$RUN_DIR/serve.cmd"
  ts >"$RUN_DIR/serve.start"
  setsid keyctl session - env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" CREDENTIALS_DIRECTORY="$CREDS_DIR" \
    "$BIN" serve --bind "$BIND" --data-dir "$DATA_DIR" >"$RUN_DIR/serve.log" 2>&1 &
  local pid=$! attempts=120
  while [[ "$attempts" -gt 0 ]]; do
    if [[ -f "$CONFIG_DIR/.overdrive/config" ]] && (exec 3<>"/dev/tcp/127.0.0.1/7644") 2>/dev/null; then
      ts >"$RUN_DIR/serve.ready"; return 0
    fi
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.5; attempts=$((attempts - 1))
  done
  echo "serve did not become ready" >"$RUN_DIR/serve.notready"
  return 1
}
serve_pid() { pgrep -xf "$BIN serve --bind $BIND --data-dir $DATA_DIR" | head -n 1; }
stop_serve() {
  local n="$1" pid; pid="$(serve_pid)"
  [[ -n "$pid" ]] || { echo "no serve process" >"$RUN_DIR/$n.note"; return 0; }
  ts >"$RUN_DIR/$n.sigterm"; kill -TERM "$pid" 2>/dev/null
  local waited=0
  while kill -0 "$pid" 2>/dev/null && [[ "$waited" -lt 600 ]]; do sleep 0.1; waited=$((waited + 1)); done
  if kill -0 "$pid" 2>/dev/null; then ts >"$RUN_DIR/$n.sigkill"; kill -KILL "$pid" 2>/dev/null; fi
  ts >"$RUN_DIR/$n.exited"
}

# --- cleanup (always runs; preserves the first failure) -------------------------------
CLEANED=0; SERVE_UP=0; PREPARED=0; BASELINE=0
BASE_NFT=""; BASE_NETNS=""; BASE_PINS=""; BASE_XDP=""
DEPLOYED=()
RUN_DIR_BASE_EXISTS=0; RUN_DIR_BASE_MODE=""; RUN_DIR_VM_BASE_EXISTS=0
final_cleanup() {
  [[ "$CLEANED" -eq 0 ]] || return 0
  CLEANED=1; trap - EXIT HUP INT TERM
  [[ "$BASELINE" -eq 1 ]] || { log "cleanup: capture never started"; return 0; }
  log "cleanup begins"
  local id fam name t
  if [[ "$SERVE_UP" -eq 1 && -n "$(serve_pid)" ]]; then
    for id in "${DEPLOYED[@]}"; do
      # A delete the node refuses (already deleted, never admitted) is not waited on.
      if cap "90-cleanup-delete-$id" odt 60 workload delete --detach "$id"; then
        wait_deleted "91-cleanup-wait-$id" "$id" || true
      fi
    done
    cap 92-cleanup-snapshot-before-serve-stop snapshot_body || true
  fi
  stop_serve 93-cleanup-stop-serve || true
  if [[ "$PREPARED" -eq 1 ]]; then cap 94-cleanup-prepare-cleanup bash "$PREPARE" cleanup || true; fi
  cap 96-sweep-after-cleanup snapshot_body || true
  while read -r fam name; do
    [[ -n "$name" ]] || continue
    grep -qx "$fam $name" <<<"$BASE_NFT" && continue
    cap "97-cleanup-nft-$name" nft delete table "$fam" "$name" || true
  done < <(nft list tables 2>/dev/null | sed 's/^table //')
  while read -r t; do
    [[ -n "$t" ]] || continue
    grep -qx "$t" <<<"$BASE_NETNS" && continue
    cap "98-cleanup-netns-$t" ip netns del "$t" || true
  done < <(ip netns list 2>/dev/null | awk '{ print $1 }')
  if [[ -z "$BASE_PINS" || "$BASE_PINS" == *"No such file"* ]] && [[ -d "$PIN_DIR" ]]; then
    cap 98-cleanup-bpf-pins rm -rf -- "$PIN_DIR" || true
  fi
  while read -r t; do
    [[ -n "$t" ]] || continue
    grep -qx "$t" <<<"$BASE_XDP" && continue
    cap "98-cleanup-xdp-$t" bash -c 'for m in xdpgeneric xdpdrv xdp; do ip link set dev "$0" "$m" off 2>/dev/null; done; echo done' "$t" || true
  done < <(xdp_ifaces)
  if [[ "$RUN_DIR_VM_BASE_EXISTS" -eq 0 && -d /run/overdrive/vm ]]; then cap 98-cleanup-run-dir-vm rmdir /run/overdrive/vm || true; fi
  if [[ "$RUN_DIR_BASE_EXISTS" -eq 1 ]]; then cap 98-cleanup-run-dir-mode chmod "$RUN_DIR_BASE_MODE" /run/overdrive || true
  elif [[ -d /run/overdrive ]]; then cap 98-cleanup-run-dir rmdir /run/overdrive || true; fi
  cap 99-final-sweep snapshot_body || true
  if [[ "$(vmm_count)" -eq 0 ]]; then check X.1 OBSERVED "no VMM process remains after cleanup"
  else check X.1 NOT_OBSERVED "a VMM process remains (99-final-sweep.out)"; fi
  if [[ -z "$(scopes)" ]]; then check X.2 OBSERVED "no alloc-*.scope remains under $SLICE after cleanup"
  else check X.2 NOT_OBSERVED "an alloc scope remains (99-final-sweep.out)"; fi
  log "cleanup ends; failed_checks=$FAILED_CHECKS"
  printf 'run_id=%s phase=end failed_checks=%s timestamp=%s\n' "$RUN_ID" "$FAILED_CHECKS" "$(ts)" >>"$RUN_DIR/run-record"
}
on_exit() {
  local rc=$?
  final_cleanup
  if [[ "$rc" -eq 0 && "$FAILED_CHECKS" -ne 0 ]]; then exit 1; fi
  exit "$rc"
}
trap 'final_cleanup; exit 1' HUP INT TERM
trap on_exit EXIT
printf 'run_id=%s phase=start timestamp=%s\n' "$RUN_ID" "$(ts)" >>"$RUN_DIR/run-record"

# =====================================================================================
# 00 substrate, baseline, build, prepare, serve
# =====================================================================================
[[ "$(uname -s)" == "Linux" && "$(uname -m)" == "x86_64" ]] || { echo "O09: substrate must be Linux x86_64" >&2; exit 2; }
[[ "$(id -u)" -eq 0 ]] || { echo "O09: runner must execute as uid 0 (cargo xtask metal run --exclusive --)" >&2; exit 2; }
[[ -c /dev/kvm ]] || { echo "O09: /dev/kvm is not a character device" >&2; exit 2; }
[[ "$(systemd-detect-virt 2>/dev/null || true)" == "none" ]] || { echo "O09: not a native host" >&2; exit 2; }
for c in awk cargo cloud-hypervisor grep ip keyctl nft ps python3 rustc sha256sum setsid timeout; do
  command -v "$c" >/dev/null 2>&1 || { echo "O09: required tool is unavailable: $c" >&2; exit 2; }
done
[[ ! -e "$OUTPUT_ROOT" ]] || { echo "O09: refusing to overwrite a pre-existing materialization: $OUTPUT_ROOT" >&2; exit 2; }
[[ -z "$(serve_pid)" ]] || { echo "O09: an overdrive process is already running on this host" >&2; exit 2; }
[[ "$(vmm_count)" -eq 0 ]] || { echo "O09: a VMM process is already running on this host" >&2; exit 2; }

cap 00-platform bash -c 'echo "kernel=$(uname -r)"; echo "arch=$(uname -m)"; echo "virt=$(systemd-detect-virt)"; echo "boot_id=$(cat /proc/sys/kernel/random/boot_id)"; echo "sha=$(git -C "$0" rev-parse HEAD)"; git -C "$0" status --short | head -20; echo "uid=$(id -u)"' "$REPO_ROOT"
cap 00-baseline-snapshot snapshot_body
[[ -d /run/overdrive ]] && { RUN_DIR_BASE_EXISTS=1; RUN_DIR_BASE_MODE="$(stat -c %a /run/overdrive)"; }
[[ -d /run/overdrive/vm ]] && RUN_DIR_VM_BASE_EXISTS=1
BASE_NFT="$(nft list tables 2>/dev/null | sed 's/^table //')"
BASE_NETNS="$(ip netns list 2>/dev/null | awk '{ print $1 }')"
BASE_PINS="$(ls -1 "$PIN_DIR" 2>&1)"
BASE_XDP="$(xdp_ifaces)"
BASELINE=1

cap 01-bpf-build env OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build || { log "bpf-build failed"; exit 1; }
cap 01-build-product cargo build --locked --package overdrive-cli --bin overdrive || { log "product build failed"; exit 1; }
cap 01-binary bash -c 'sha256sum "$0"; "$0" --version 2>&1' "$BIN"
cap 01-cli-help bash -c '"$0" --help; echo ---; "$0" workload --help' "$BIN"
PREPARED=1
cap 02-prepare bash "$PREPARE" prepare || { log "prepare failed"; exit 1; }
cap 02-prepared-tree ls -la "$OUTPUT_ROOT"
umask 022
cap 02b-run-dir-appliance-modes bash -c 'install -d -m 0755 /run/overdrive /run/overdrive/vm && stat -c "%a %U:%G %n" /run/overdrive /run/overdrive/vm; echo "umask=$(umask)"'
start_serve || { log "serve did not start"; exit 1; }
SERVE_UP=1
cap 03-snapshot-serve-up snapshot_body

# =====================================================================================
# Service-kind case helpers
# =====================================================================================
declare -A ID_FIRST_SEEN   # id -> "workload|label"; an id seen again under another workload/label is reuse
REUSE_FAIL=0
note_ids() { # note_ids WORKLOAD LABEL IDFILE
  local wl="$1" label="$2" f="$3" id seen
  while read -r id; do
    [[ -n "$id" ]] || continue
    seen="${ID_FIRST_SEEN[$id]:-}"
    if [[ -z "$seen" ]]; then
      ID_FIRST_SEEN[$id]="$wl|$label"
    elif [[ "$seen" != "$wl|$label" ]]; then
      printf '%s first=%s again=%s|%s\n' "$id" "$seen" "$wl" "$label" >>"$RUN_DIR/id-reuse.tsv"; REUSE_FAIL=1
    fi
  done <"$f"
}

summarise_service() { # summarise_service LABEL ID RESTARTS NAMEFRAG
  local label="$1" id="$2" restarts="$3" frag="$4" want=$(( $3 + 1 )) i f idf prev="" n
  local ok_fmt=1 ok_prefix=1 ok_name=1 ok_cnt=1 ok_cur=1 ok_dup=1
  local trail="$RUN_DIR/$label-trail.tsv"
  : >"$trail"
  for ((i = 0; i < want; i++)); do
    f="$RUN_DIR/$label-$(printf %02d "$i")-describe.out"
    idf="$RUN_DIR/$label-$(printf %02d "$i").ids"
    svc_ids <"$f" >"$idf"
    note_ids "$id" "$label" "$idf"
    n="$(grep -c . "$idf")"
    printf '%s\t%s\t%s\n' "$i" "$n" "$(paste -sd, "$idf")" >>"$trail"
    [[ "$n" -eq $((i + 1)) ]] || ok_cnt=0
    if grep -Evq '^alloc-[0-9a-f]{32}$' "$idf"; then ok_fmt=0; fi
    awk '{ if (length($0) != 38) bad = 1 } END { exit bad }' "$idf" || ok_fmt=0
    [[ "$(sort "$idf" | uniq -d | wc -l)" -eq 0 ]] || ok_dup=0
    if [[ -n "$prev" ]]; then
      [[ "$(head -n "$i" "$idf")" == "$(cat "$prev")" ]] || ok_prefix=0
    fi
    prev="$idf"
    [[ "$(svc_rows <"$f" | tail -n 1 | awk '{ print $2 }')" == "Running" ]] || ok_cur=0
    [[ "$(svc_rows <"$f" | grep -c ' Running$')" -eq 1 ]] || ok_cur=0
  done
  if [[ -n "$frag" ]]; then
    if grep -Fq -- "$frag" "$RUN_DIR/$label"-*.ids; then ok_name=0; fi
  fi
  if [[ "$ok_cnt" -eq 1 ]]; then check "$label.rows" OBSERVED "after launch k the table lists k+1 rows, k=0..$restarts (trail: $label-trail.tsv)"
  else check "$label.rows" NOT_OBSERVED "row count did not grow by one per launch (trail: $label-trail.tsv)"; fi
  if [[ "$ok_fmt" -eq 1 ]]; then check "$label.id-format" OBSERVED "every listed id matches ^alloc-[0-9a-f]{32}\$ and is 38 bytes"
  else check "$label.id-format" NOT_OBSERVED "an id is not alloc- + 32 lowercase hex / 38 bytes (see $label-*.ids)"; fi
  if [[ "$ok_name" -eq 1 ]]; then check "$label.no-name" OBSERVED "no id contains the name fragment '${frag:-n/a (single-character name; the format check admits only alloc- plus hex)}'"
  else check "$label.no-name" NOT_OBSERVED "an id contains the workload name fragment"; fi
  if [[ "$ok_dup" -eq 1 ]]; then check "$label.no-dup-in-table" OBSERVED "no id repeats within any one table"
  else check "$label.no-dup-in-table" NOT_OBSERVED "an id repeats within a table"; fi
  if [[ "$ok_prefix" -eq 1 ]]; then check "$label.creation-order" OBSERVED "each table is the previous table plus one new id appended last (oldest first)"
  else check "$label.creation-order" NOT_OBSERVED "a table was not the previous table plus one id appended last"; fi
  if [[ "$ok_cur" -eq 1 ]]; then check "$label.newest-is-current" OBSERVED "in every table exactly one row is Running and it is the last (newest) row"
  else check "$label.newest-is-current" NOT_OBSERVED "a table had zero or several Running rows, or the Running row was not last"; fi
  if [[ "$REUSE_FAIL" -eq 0 ]]; then check "$label.no-id-reuse" OBSERVED "no id seen so far appeared under a different workload or incarnation"
  else check "$label.no-id-reuse" NOT_OBSERVED "an id repeated across workloads/incarnations (id-reuse.tsv)"; fi
}

svc_launch_and_restart() { # svc_launch_and_restart LABEL ID RESTARTS
  local label="$1" id="$2" restarts="$3" spec i nn
  spec="$(write_service_spec "$id")"
  DEPLOYED+=("$id")
  cap "$label-deploy" odt 120 deploy --detach "$spec"
  log "$label deploy exit=$(cat "$RUN_DIR/$label-deploy.exit")"
  wait_rows "$label-00-describe-wait" "$id" service 1
  expect "$label.launch-0" "$?" "the first allocation of $id is Running"
  cp "$RUN_DIR/$label-00-describe-wait.out" "$RUN_DIR/$label-00-describe.out"
  for ((i = 1; i <= restarts; i++)); do
    nn="$(printf %02d "$i")"
    cap "$label-restart-$nn" odt 120 workload restart "$id"
    wait_rows "$label-$nn-describe-wait" "$id" service $((i + 1))
    expect "$label.launch-$i" "$?" "after restart $i the table lists $((i + 1)) rows and the last is Running"
    cp "$RUN_DIR/$label-$nn-describe-wait.out" "$RUN_DIR/$label-$nn-describe.out"
  done
  cap "$label-final-describe" odt 20 workload describe "$id"
}
svc_delete() { # LABEL ID
  cap "$1-delete" odt 600 workload delete "$2"
  wait_deleted "$1-delete-wait" "$2"
  expect "$1.deleted" "$?" "$2 ends as 'Deleted ... was deleted at'"
  cap "$1-describe-after-delete" odt 20 workload describe "$2"
}

# ---- A: short name, restarted twice ---------------------------------------------------
svc_launch_and_restart A a 2
summarise_service A a 2 ""
A_IDS="$RUN_DIR/A-02.ids"

# ---- D: delete and redeploy the same id ----------------------------------------------
svc_delete D-first a
cap D-snapshot-after-delete snapshot_body
cap D-redeploy odt 120 deploy --detach "$(write_service_spec a)"
wait_rows D-00-describe-wait a service 1
D_WAIT_RC=$?
cap D-describe-final odt 20 workload describe a
svc_ids <"$RUN_DIR/D-describe-final.out" >"$RUN_DIR/D-final.ids"
echo "rows listed after redeploy: $(grep -c . "$RUN_DIR/D-final.ids"); of those from the earlier incarnation: $(grep -Fxf "$A_IDS" "$RUN_DIR/D-final.ids" | wc -l)" >"$RUN_DIR/D-earlier-rows-listed.out"
NEW_ID="$(svc_rows <"$RUN_DIR/D-describe-final.out" | tail -n 1 | awk '{ print $1 }')"
NEW_STATE="$(svc_rows <"$RUN_DIR/D-describe-final.out" | tail -n 1 | awk '{ print $2 }')"
[[ "$D_WAIT_RC" -eq 0 || "$NEW_STATE" == "Running" ]]
expect D.launch "$?" "the redeployed 'a' reaches a Running allocation (D-00-describe-wait.poll)"
if grep -Evq '^alloc-[0-9a-f]{32}$' "$RUN_DIR/D-final.ids"; then D_FMT=1; else D_FMT=0; fi
expect D.id-format "$D_FMT" "every id listed after the redeploy matches ^alloc-[0-9a-f]{32}\$ (exit 0 here means format ok)"
D_FMT_OK=1; grep -Evq '^alloc-[0-9a-f]{32}$' "$RUN_DIR/D-final.ids" || D_FMT_OK=0
[[ "$D_FMT_OK" -eq 0 && -n "$NEW_ID" ]]
expect D.new-id "$?" "the newest row after redeploy has a well-formed id ${NEW_ID:-?}"
! grep -qx "${NEW_ID:-none}" "$A_IDS"
expect D.new-id-not-an-earlier-id "$?" "the new id ${NEW_ID:-?} is not among case A's ids ($(paste -sd, "$A_IDS"))"
[[ "$NEW_STATE" == "Running" ]]
expect D.new-is-current "$?" "the last row after the redeploy is '$NEW_STATE' (id ${NEW_ID:-?})"
note_ids a D "$RUN_DIR/D-final.ids"
[[ "$REUSE_FAIL" -eq 0 ]]
expect D.no-id-reuse "$?" "no id seen so far appeared under a different incarnation (id-reuse.tsv)"
svc_delete D-second a

# ---- L: ~120-character name, restarted once ------------------------------------------
LONG_NAME="long-name-$(printf 'abcdefghij%.0s' $(seq 1 11))-end"
printf '%s %s\n' "${#LONG_NAME}" "$LONG_NAME" >"$RUN_DIR/L-name.out"
LONG_SPEC="$(write_service_spec "$LONG_NAME")"
DEPLOYED+=("$LONG_NAME")
cap L-deploy odt 120 deploy --detach "$LONG_SPEC"
L_RC="$(cat "$RUN_DIR/L-deploy.exit")"
log "L deploy exit=$L_RC"
if [[ "$L_RC" -eq 0 ]]; then
  wait_rows L-00-describe-wait "$LONG_NAME" service 1
  expect L.launch-0 "$?" "the ${#LONG_NAME}-character workload's first allocation is Running"
  cp "$RUN_DIR/L-00-describe-wait.out" "$RUN_DIR/L-00-describe.out"
  cap L-restart-01 odt 120 workload restart "$LONG_NAME"
  wait_rows L-01-describe-wait "$LONG_NAME" service 2
  expect L.launch-1 "$?" "after the restart the table lists 2 rows and the last is Running"
  cp "$RUN_DIR/L-01-describe-wait.out" "$RUN_DIR/L-01-describe.out"
  cap L-final-describe odt 20 workload describe "$LONG_NAME"
  summarise_service L "$LONG_NAME" 1 "${LONG_NAME:0:24}"
else
  check L.deploy NOT_OBSERVED "deploy of the ${#LONG_NAME}-character name exited $L_RC (L-deploy.out / L-deploy.err hold the verbatim refusal)"
fi
svc_delete L "$LONG_NAME"

# ---- T: eleven restarts ----------------------------------------------------------------
svc_launch_and_restart T b 11
summarise_service T b 11 ""
T_LAST="$(svc_rows <"$RUN_DIR/T-11-describe.out" | tail -n 1 | awk '{ print $1 " " $2 }')"
[[ "$(svc_ids <"$RUN_DIR/T-11-describe.out" | wc -l)" -eq 12 && "${T_LAST#* }" == "Running" ]]
expect T.twelve-rows-twelfth-current "$?" "twelve rows listed; the twelfth row is '$T_LAST'"
svc_delete T b

# ---- J: Job kind, restarted twice (the Attempt column) ---------------------------------
INFORMATIONAL=1
JOB_ID="attempt-job"
JOB_SPEC="$(write_job_spec "$JOB_ID")"
DEPLOYED+=("$JOB_ID")
cap J-deploy odt 120 deploy --detach "$JOB_SPEC"
wait_rows J-00-describe-wait "$JOB_ID" job 1
expect J.launch-0 "$?" "the Job's first attempt is Running"
for i in 1 2; do
  cap "J-restart-0$i" odt 120 workload restart "$JOB_ID"
  wait_rows "J-0$i-describe-wait" "$JOB_ID" job $((i + 1))
  expect "J.launch-$i" "$?" "after restart $i the Attempt table lists $((i + 1)) rows and the last is Running"
done
cap J-final-describe odt 20 workload describe "$JOB_ID"
job_rows <"$RUN_DIR/J-final-describe.out" | awk '{ print $1 }' >"$RUN_DIR/J-attempts.out"
[[ "$(paste -sd, "$RUN_DIR/J-attempts.out")" == "1,2,3" ]]
expect J.attempt-column "$?" "the Attempt column reads: $(paste -sd, "$RUN_DIR/J-attempts.out") (expected 1,2,3)"
if grep -Eq 'alloc-[0-9a-f]{32}' "$RUN_DIR/J-final-describe.out"; then echo "job describe lists allocation ids: yes" >"$RUN_DIR/J-ids-in-job-describe.out"
else echo "job describe lists allocation ids: no" >"$RUN_DIR/J-ids-in-job-describe.out"; fi
svc_delete J "$JOB_ID"
INFORMATIONAL=0

log "capture body ends; failed_checks=$FAILED_CHECKS"
exit 0
