#!/usr/bin/env bash
# CONTRACT_SHAPE: bounded-change.
#
# E23 point-in-time capture. Invoked only by the expectation harness, on the
# native metal host, in exclusive mode:
#   cargo xtask metal run --exclusive -- env OVERDRIVE_E23_CONFIRM=1 \
#     verification/harness/run-expectation.sh E23
# It drives only the built default-feature `overdrive` binary and observes the
# kernel through `bpftool`, `lvs`, `ps`, cgroupfs and `ip`/`nft`. It links no
# overdrive-* crate, hand-programs no map, rule or row, and appends to (never
# overwrites) every evidence file it writes. A failed check is recorded and the
# capture goes on; cleanup always runs and preserves the first failure.
set -uo pipefail

[[ "${OVERDRIVE_E23_CONFIRM:-}" == "1" ]] || {
  echo "E23 pending: set OVERDRIVE_E23_CONFIRM=1 (this capture builds, serves and deletes workloads on the host)" >&2
  exit 75
}
[[ -n "${REPO_ROOT:-}" && -n "${EVIDENCE_DIR:-}" ]] || {
  echo "E23: expectation harness did not supply REPO_ROOT/EVIDENCE_DIR" >&2
  exit 2
}

readonly EXAMPLES="$REPO_ROOT/examples"
readonly VOLUME_EXAMPLE="$EXAMPLES/node-local-volume/run-example.sh"
readonly OUTPUT_ROOT="/srv/vm/overdrive-testing/svm-e08"
readonly CONFIG_DIR="$OUTPUT_ROOT/config"
readonly DATA_DIR="$OUTPUT_ROOT/data"
readonly CREDS_DIR="$OUTPUT_ROOT/credentials"
readonly BIN="$REPO_ROOT/target/debug/overdrive"
readonly BIND="127.0.0.1:7644"
readonly POOL_VG="overdrive"
readonly PIN_DIR="/sys/fs/bpf/overdrive"
readonly SLICE="/sys/fs/cgroup/overdrive.slice/workloads.slice"

# One never-reused directory per run.
RUN_ID="$(date -u +%Y%m%dT%H%M%S.%NZ)-$$"
readonly RUN_ID
readonly RUN_DIR="$EVIDENCE_DIR/runs/$RUN_ID"
install -d -m 0755 "$EVIDENCE_DIR/runs"
mkdir -m 0755 -- "$RUN_DIR" || { echo "E23: $RUN_DIR exists; refusing to reuse it" >&2; exit 2; }

ts() { date -u +%Y-%m-%dT%H:%M:%S.%NZ; }
log() { printf '%s %s\n' "$(ts)" "$*" | tee -a "$RUN_DIR/run-record" >&2; }

# cap NAME CMD...: run CMD, writing NAME.{cmd,start,out,exit,end}. A name is used once.
cap() {
  local n="$1"; shift
  if [[ -e "$RUN_DIR/$n.cmd" ]]; then echo "E23: evidence name reused: $n" >&2; return 3; fi
  printf '%s\n' "$*" >"$RUN_DIR/$n.cmd"
  ts >"$RUN_DIR/$n.start"
  "$@" >"$RUN_DIR/$n.out" 2>&1
  local rc=$?
  echo "$rc" >"$RUN_DIR/$n.exit"
  ts >"$RUN_DIR/$n.end"
  return "$rc"
}

# check ID OBSERVED|NOT_OBSERVED DETAIL: one line per check, appended.
FAILED_CHECKS=0
check() {
  printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$(ts)" "$3" >>"$RUN_DIR/checks.tsv"
  log "CHECK $1 $2 $3"
  [[ "$2" == "OBSERVED" ]] || FAILED_CHECKS=$((FAILED_CHECKS + 1))
}
expect() { # expect ID STATUS DETAIL; STATUS is the condition's exit status, taken BEFORE any $(...) in DETAIL
  local id="$1" rc="$2" detail="$3"
  if [[ "$rc" -eq 0 ]]; then check "$id" OBSERVED "$detail"; else check "$id" NOT_OBSERVED "$detail"; fi
}

# --- the product, always through the built binary --------------------------------
odt() { # odt SECONDS ARGS...
  local secs="$1"; shift
  timeout --foreground --signal=TERM --kill-after=5s "${secs}s" \
    env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" "$@"
}

alloc_ids() { awk '/^Alloc[[:space:]]+State[[:space:]]+/ { t = 1; next } t && $1 ~ /^alloc-/ { print $1 }'; }
alloc_id() { alloc_ids | head -n 1; }
# The allocation that is Running now: after a restart the table lists the earlier, Terminated
# allocation first (attempt 3: reading the first row made a relaunched neighbour look not Running).
alloc_running_id() {
  awk '/^Alloc[[:space:]]+State[[:space:]]+/ { t = 1; next } t && $1 ~ /^alloc-/ && $2 == "Running" { print $1; exit }'
}
alloc_state() {
  awk '/^Alloc[[:space:]]+State[[:space:]]+/ { t = 1; next } t && $1 ~ /^alloc-/ { print $2; exit }'
}
vip_of() { awk '/^VIP:/ { print $2; exit }'; }
# A Job describes as an attempt table (Attempt State Exit Started Duration), not an alloc table.
job_rows() { awk '/^Attempt[[:space:]]+State[[:space:]]+/ { t = 1; next } t && $1 ~ /^[0-9]+$/ { n++ } END { print n + 0 }'; }
job_state() { awk '/^Attempt[[:space:]]+State[[:space:]]+/ { t = 1; next } t && $1 ~ /^[0-9]+$/ { print $2; exit }'; }
job_row() { awk '/^Attempt[[:space:]]+State[[:space:]]+/ { t = 1; next } t && $1 ~ /^[0-9]+$/ { print; exit }'; }

# poll_describe NAME ID MODE TIMEOUT [PREVIOUS_ALLOC]
# MODE running | ready | deleted. Every poll appends one line to NAME.poll; the first
# successful describe is kept in NAME.first.out and the last in NAME.out.
poll_describe() {
  local n="$1" id="$2" mode="$3" limit="$4" prev="${5:-}"
  if [[ -e "$RUN_DIR/$n.cmd" ]]; then echo "E23: evidence name reused: $n" >&2; return 3; fi
  printf 'poll_describe %s %s mode=%s timeout=%ss previous_alloc=%s\n' "$n" "$id" "$mode" "$limit" "$prev" \
    >"$RUN_DIR/$n.cmd"
  ts >"$RUN_DIR/$n.start"
  local deadline=$((SECONDS + limit)) out rc cur state ok=1 first=0
  while :; do
    out="$(odt 20 workload describe "$id" 2>&1)"; rc=$?
    cur="$(alloc_id <<<"$out")"; state="$(alloc_state <<<"$out")"
    if [[ "$mode" != deleted && -n "$(alloc_running_id <<<"$out")" ]]; then
      cur="$(alloc_running_id <<<"$out")"; state="Running"
    fi
    if [[ -z "$state" ]]; then state="$(job_state <<<"$out")"; [[ -z "$state" ]] || cur="attempt-$(job_rows <<<"$out")"; fi
    printf '%s rc=%s state=%s alloc=%s head=%s\n' "$(ts)" "$rc" "${state:--}" "${cur:--}" \
      "$(head -n 1 <<<"$out" | cut -c1-110)" >>"$RUN_DIR/$n.poll"
    if [[ "$rc" -eq 0 && "$first" -eq 0 ]]; then printf '%s\n' "$out" >"$RUN_DIR/$n.first.out"; first=1; fi
    printf '%s\n' "$out" >"$RUN_DIR/$n.out.tmp"
    case "$mode" in
      running) [[ "$rc" -eq 0 && "$state" == "Running" && -n "$cur" && "$cur" != "$prev" ]] && ok=0 ;;
      ready) [[ "$rc" -eq 0 && "$state" == "Running" && -n "$cur" && "$cur" != "$prev" ]] \
        && grep -Ei 'readiness.*http.*18080' <<<"$out" | tail -n 1 | grep -Eqi 'last=pass' && ok=0 ;;
      deleted) [[ "$rc" -eq 0 ]] && grep -Eq '^Deleted +.* was deleted at ' <<<"$out" && ok=0 ;;
    esac
    [[ "$ok" -eq 0 || "$SECONDS" -ge "$deadline" ]] && break
    sleep 1
  done
  mv "$RUN_DIR/$n.out.tmp" "$RUN_DIR/$n.out"
  echo "$ok" >"$RUN_DIR/$n.exit"
  ts >"$RUN_DIR/$n.end"
  return "$ok"
}

# --- kernel and host observations -------------------------------------------------
vmm_list() { ps -eo pid=,args= | awk '{ n = split($2, a, "/"); if (a[n] == "cloud-hypervisor") print }'; }
vmm_count() { vmm_list | wc -l; }
scopes() { ls -1 "$SLICE" 2>/dev/null | grep '^alloc-' || true; }
lv_table() { lvs --noheadings --units b --nosuffix -o lv_name,lv_size,lv_active,lv_attr "$POOL_VG" 2>&1; }
lv_names() { lvs --noheadings -o lv_name "$POOL_VG" 2>/dev/null | sed 's/^ *//; s/ *$//' | sort; }
map_show() { bpftool map show 2>&1; }
xdp_ifaces() { ip -details link show 2>/dev/null | awk '/^[0-9]+: / { n = $2; sub(/[:@].*$/, "", n) } /prog\/xdp/ { print n }' | sort -u; }

snapshot_body() {
  echo "== vmm processes"; vmm_list
  echo "== alloc scopes under $SLICE"; scopes
  echo "== lvs $POOL_VG"; lv_table
  echo "== /run/overdrive (top level)"; ls -1 /run/overdrive 2>&1
  echo "== nft tables"; nft list tables 2>&1
  echo "== named netns"; ip netns list 2>&1
  echo "== bpf pins in $PIN_DIR"; ls -1 "$PIN_DIR" 2>&1
}
dump_service_map() { bpftool map dump pinned "$PIN_DIR/SERVICE_MAP" 2>&1; }
dump_reverse_nat() { bpftool map dump name REVERSE_NAT_MAP 2>&1; }
dump_backend() { bpftool map dump name BACKEND_MAP 2>&1; }
dump_map_names() { map_show | grep -E 'name (SERVICE_MAP|BACKEND_MAP|REVERSE_NAT_MAP)' || echo "(none of the three maps listed)"; }

# The map keys and values are host-order (x86: little-endian); bpftool prints the bytes.
vip_pattern() { python3 -I -c 'import socket,sys; print(" ".join("%02x" % b for b in socket.inet_aton(sys.argv[1])[::-1]))' "$1"; }
# vip_lines FILE VIP -> number of dump lines carrying the VIP's four host-order bytes anywhere
# (a SERVICE_MAP key starts with them; a REVERSE_NAT_MAP value starts with them).
vip_lines() { local c; c="$(grep -cF "$(vip_pattern "$2")" "$1" 2>/dev/null)"; echo "${c:-0}"; }

# --- serve -------------------------------------------------------------------------
SERVE_N=0
start_serve() {
  SERVE_N=$((SERVE_N + 1))
  local n="serve-$SERVE_N"
  printf 'setsid keyctl session - env OVERDRIVE_CONFIG_DIR=%s CREDENTIALS_DIRECTORY=%s %s serve --bind %s --data-dir %s\n' \
    "$CONFIG_DIR" "$CREDS_DIR" "$BIN" "$BIND" "$DATA_DIR" >"$RUN_DIR/$n.cmd"
  ts >"$RUN_DIR/$n.start"
  setsid keyctl session - env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" CREDENTIALS_DIRECTORY="$CREDS_DIR" \
    "$BIN" serve --bind "$BIND" --data-dir "$DATA_DIR" >"$RUN_DIR/$n.log" 2>&1 &
  local pid=$! attempts=120
  while [[ "$attempts" -gt 0 ]]; do
    if [[ -f "$CONFIG_DIR/.overdrive/config" ]] && (exec 3<>"/dev/tcp/127.0.0.1/7644") 2>/dev/null; then
      ts >"$RUN_DIR/$n.ready"
      return 0
    fi
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.5; attempts=$((attempts - 1))
  done
  echo "serve did not become ready" >"$RUN_DIR/$n.notready"
  return 1
}
serve_pid() { pgrep -xf "$BIN serve --bind $BIND --data-dir $DATA_DIR" | head -n 1; }
stop_serve() { # SIGTERM, bounded wait, SIGKILL as the last resort (recorded)
  local n="$1" pid
  pid="$(serve_pid)"
  [[ -n "$pid" ]] || { echo "no serve process" >"$RUN_DIR/$n.note"; return 0; }
  ts >"$RUN_DIR/$n.sigterm"; kill -TERM "$pid" 2>/dev/null
  local waited=0
  while kill -0 "$pid" 2>/dev/null && [[ "$waited" -lt 600 ]]; do sleep 0.1; waited=$((waited + 1)); done
  if kill -0 "$pid" 2>/dev/null; then
    ts >"$RUN_DIR/$n.sigkill"; kill -KILL "$pid" 2>/dev/null
  fi
  ts >"$RUN_DIR/$n.exited"
}

# --- state held by the cleanup trap ------------------------------------------------
CLEANED=0
SERVE_UP=0
PREPARED=0
BYS_LV=""; RV_LV=""
BASE_NFT=""; BASE_NETNS=""; BASE_PINS=""; BASE_LVS=""; BASE_XDP=""
BASELINE=0
RUN_DIR_BASE_EXISTS=0; RUN_DIR_BASE_MODE=""; RUN_DIR_VM_BASE_EXISTS=0

final_cleanup() {
  [[ "$CLEANED" -eq 0 ]] || return 0
  CLEANED=1
  trap - EXIT HUP INT TERM
  if [[ "$BASELINE" -eq 0 ]]; then log "cleanup: the capture never started; nothing to clean"; return 0; fi
  log "cleanup begins"
  local id
  if [[ "$SERVE_UP" -eq 1 && -n "$(serve_pid)" ]]; then
    for id in volume-notes retire-volume retire-successor service-vm-e08 retire-job; do
      # A delete the node refuses (an id never declared) is not waited on.
      if cap "90-cleanup-delete-$id" odt 60 workload delete --volumes --detach "$id"; then
        poll_describe "91-cleanup-wait-$id" "$id" deleted 240 || true
      fi
    done
    cap 92-cleanup-snapshot-before-serve-stop snapshot_body || true
  fi
  stop_serve 93-cleanup-stop-serve || true
  if [[ "$PREPARED" -eq 1 ]]; then
    cap 94-cleanup-run-example bash "$VOLUME_EXAMPLE" cleanup || true
  fi
  # Anything of this run's own that a delete did not remove.
  local lv
  for lv in $RV_LV $BYS_LV; do
    if lv_names | grep -qx "$lv"; then
      cap "95-cleanup-lvremove-$lv" lvremove -y "$POOL_VG/$lv" || true
    fi
  done
  # New host state relative to the pre-run baseline (removed only if the baseline lacked it).
  cap 96-sweep-after-cleanup snapshot_body || true
  local t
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
  # Leave /run/overdrive as the run found it.
  if [[ "$RUN_DIR_VM_BASE_EXISTS" -eq 0 && -d /run/overdrive/vm ]]; then
    cap 98-cleanup-run-dir-vm rmdir /run/overdrive/vm || true
  fi
  if [[ "$RUN_DIR_BASE_EXISTS" -eq 1 ]]; then
    cap 98-cleanup-run-dir-mode chmod "$RUN_DIR_BASE_MODE" /run/overdrive || true
  elif [[ -d /run/overdrive ]]; then
    cap 98-cleanup-run-dir rmdir /run/overdrive || true
  fi
  cap 99-final-sweep snapshot_body || true
  cap 99-final-xdp-links bash -c 'ip -details link show | grep -E "xdp" || echo "(no xdp attachment on any link)"' || true
  cap 99-final-maps map_show || true
  lv_names >"$RUN_DIR/99-final-lv-names.out" 2>&1
  [[ "$(lv_names)" == "$BASE_LVS" ]] \
    && check "X.1" OBSERVED "after cleanup the pool holds exactly the logical volumes it held before the run" \
    || check "X.1" NOT_OBSERVED "the pool differs from its pre-run set (99-final-lv-names.out vs 00-baseline-lv-names.out)"
  [[ "$(vmm_count)" -eq 0 ]] \
    && check "X.2" OBSERVED "no VMM process remains after cleanup" \
    || check "X.2" NOT_OBSERVED "a VMM process remains (99-final-sweep.out)"
  [[ -z "$(scopes)" ]] \
    && check "X.3" OBSERVED "no alloc-*.scope remains under $SLICE after cleanup" \
    || check "X.3" NOT_OBSERVED "an alloc scope remains (99-final-sweep.out)"
  log "cleanup ends; failed_checks=$FAILED_CHECKS"
  {
    printf 'run_id=%s phase=end failed_checks=%s timestamp=%s\n' "$RUN_ID" "$FAILED_CHECKS" "$(ts)"
  } >>"$RUN_DIR/run-record"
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
# 00 substrate and baseline
# =====================================================================================
[[ "$(uname -s)" == "Linux" && "$(uname -m)" == "x86_64" ]] || { echo "E23: substrate must be Linux x86_64" >&2; exit 2; }
[[ "$(id -u)" -eq 0 ]] || { echo "E23: runner must execute as uid 0 (cargo xtask metal run --exclusive --)" >&2; exit 2; }
[[ -c /dev/kvm ]] || { echo "E23: /dev/kvm is not a character device" >&2; exit 2; }
[[ "$(systemd-detect-virt 2>/dev/null || true)" == "none" ]] || { echo "E23: not a native host" >&2; exit 2; }
for c in awk bpftool cargo cloud-hypervisor grep ip keyctl lvs nft ps python3 rustc sha256sum setsid timeout; do
  command -v "$c" >/dev/null 2>&1 || { echo "E23: required tool is unavailable: $c" >&2; exit 2; }
done
lvs --noheadings "$POOL_VG" >/dev/null 2>&1 || { echo "E23: no volume pool (volume group $POOL_VG)" >&2; exit 2; }
[[ ! -e "$OUTPUT_ROOT" ]] || { echo "E23: refusing to overwrite a pre-existing materialization: $OUTPUT_ROOT" >&2; exit 2; }
[[ -z "$(serve_pid)" ]] || { echo "E23: an overdrive process is already running on this host" >&2; exit 2; }
[[ "$(vmm_count)" -eq 0 ]] || { echo "E23: a VMM process is already running on this host" >&2; exit 2; }

cap 00-platform bash -c 'echo "umask=$(umask)"; echo "kernel=$(uname -r)"; echo "arch=$(uname -m)"; echo "virt=$(systemd-detect-virt)"; echo "boot_id=$(cat /proc/sys/kernel/random/boot_id)"; echo "sha=$(git -C "$0" rev-parse HEAD)"; git -C "$0" status --short | head -20; echo "uid=$(id -u)"; findmnt /srv/vm' "$REPO_ROOT"
cap 00-baseline-snapshot snapshot_body
cap 00-baseline-run-dir-modes bash -c 'stat -c "%a %U:%G %n" /run/overdrive /run/overdrive/vm /run/netns 2>&1'
[[ -d /run/overdrive ]] && { RUN_DIR_BASE_EXISTS=1; RUN_DIR_BASE_MODE="$(stat -c %a /run/overdrive)"; }
[[ -d /run/overdrive/vm ]] && RUN_DIR_VM_BASE_EXISTS=1
cap 00-baseline-maps map_show
BASE_NFT="$(nft list tables 2>/dev/null | sed 's/^table //')"
BASE_NETNS="$(ip netns list 2>/dev/null | awk '{ print $1 }')"
BASE_PINS="$(ls -1 "$PIN_DIR" 2>&1)"
BASE_LVS="$(lv_names)"
lv_names >"$RUN_DIR/00-baseline-lv-names.out"
BASE_XDP="$(xdp_ifaces)"
printf '%s\n' "$BASE_XDP" >"$RUN_DIR/00-baseline-xdp-ifaces.out"
BASELINE=1

# =====================================================================================
# 01 build and prepare (default-feature product; the example's own preparation)
# =====================================================================================
cap 01-bpf-build env OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build || { log "bpf-build failed"; exit 1; }
cap 01-build-product cargo build --locked --package overdrive-cli --bin overdrive || { log "product build failed"; exit 1; }
cap 01-binary bash -c 'sha256sum "$0"; "$0" --version 2>&1' "$BIN"
PREPARED=1
cap 02-prepare bash "$VOLUME_EXAMPLE" prepare || { log "prepare failed"; exit 1; }
cap 02-prepared-tree ls -la "$OUTPUT_ROOT"

# Serve runs on the appliance under systemd's default UMask=0022, so the run directories it
# creates are traversable by the confined VMM identity. The metal run's own umask is
# restrictive and the host may already carry /run/overdrive at 0750 (left by a wrapper
# run); the VMM, which runs as an unprivileged uid, then cannot reach its run dir and
# Cloud Hypervisor refuses the launch (attempt 2). Give serve the appliance's environment.
umask 022
cap 02b-run-dir-appliance-modes bash -c 'install -d -m 0755 /run/overdrive /run/overdrive/vm && stat -c "%a %U:%G %n" /run/overdrive /run/overdrive/vm; echo "umask=$(umask)"'
start_serve || { log "serve did not start"; exit 1; }
SERVE_UP=1
cap 03-snapshot-serve-up snapshot_body
cap 03-maps-serve-up map_show

# =====================================================================================
# S  the neighbour: volume-notes, a Service with a volume, must be untouched by every delete
# =====================================================================================
cap S1-deploy-neighbour odt 60 deploy --detach "$EXAMPLES/node-local-volume/volume-service.toml"
poll_describe S2-neighbour-ready volume-notes ready 240
expect SETUP.1 "$?" "the neighbour volume-notes is Running with its readiness probe passing"
NEIGH_ALLOC="$(alloc_id <"$RUN_DIR/S2-neighbour-ready.out")"
NEIGH_VIP="$(vip_of <"$RUN_DIR/S2-neighbour-ready.out")"
cap S3-lvs-neighbour lv_table
BYS_LV="$(comm -13 <(printf '%s\n' "$BASE_LVS") <(lv_names) | sed '/^$/d' | head -n 1)"
BYS_LV_ROW="$(lv_table | awk -v n="$BYS_LV" '$1 == n { print $1, $2 }')"
printf 'neighbour_alloc=%s neighbour_vip=%s neighbour_lv=%s neighbour_lv_row=%s\n' \
  "$NEIGH_ALLOC" "$NEIGH_VIP" "$BYS_LV" "$BYS_LV_ROW" >"$RUN_DIR/S4-neighbour-identity.out"
cap S5-maps-neighbour-service-map dump_service_map
cap S5-maps-neighbour-names dump_map_names
[[ -n "$NEIGH_VIP" && "$(vip_lines "$RUN_DIR/S5-maps-neighbour-service-map.out" "${NEIGH_VIP:-0.0.0.0}")" -ge 1 ]]
expect SETUP.2 "$?" "the neighbour's VIP ${NEIGH_VIP:-?} has a SERVICE_MAP entry before any delete (control for the purge checks)"
cap S6-snapshot-neighbour snapshot_body
VMM_BASE="$(vmm_count)"

# check_neighbour LABEL: the neighbour is exactly as before, read from the node and the CLI.
check_neighbour() {
  local label="$1" n="N-$1" out
  cap "$n-describe" odt 20 workload describe volume-notes
  out="$(cat "$RUN_DIR/$n-describe.out")"
  cap "$n-service-map" dump_service_map
  cap "$n-lvs" lv_table
  local alloc state lvrow keylines
  alloc="$(alloc_id <<<"$out")"; state="$(alloc_state <<<"$out")"
  lvrow="$(lv_table | awk -v n="$BYS_LV" '$1 == n { print $1, $2 }')"
  keylines="$(vip_lines "$RUN_DIR/$n-service-map.out" "${NEIGH_VIP:-0.0.0.0}")"
  [[ "$alloc" == "$NEIGH_ALLOC" && "$state" == "Running" && "$lvrow" == "$BYS_LV_ROW" && "$keylines" -ge 1 ]]
  expect "N.$label" "$?" "neighbour after $label: alloc=$alloc (was $NEIGH_ALLOC) state=$state, SERVICE_MAP lines carrying ${NEIGH_VIP:-?}=$keylines, volume row '$lvrow' (was '$BYS_LV_ROW')"
}

# =====================================================================================
# A  delete a volume-less Job; it ends deleted; the id is then a first deploy
# =====================================================================================
cap A1-deploy-job odt 60 deploy --detach "$EXAMPLES/workload-deletion/retire-job.toml"
poll_describe A2-job-running retire-job running 180
expect A.1 "$?" "retire-job (a volume-less Job) is Running before the delete"
JOB_ROW_OLD="$(job_row <"$RUN_DIR/A2-job-running.out")"
cap A3-snapshot-job-running snapshot_body
JOB_SCOPE_BEFORE="$(scopes | grep -c 'alloc-retire-job-' || true)"
VMM_JOB_UP="$(vmm_count)"

cap A4-delete-job-stream odt 600 workload delete retire-job
A_RC="$(cat "$RUN_DIR/A4-delete-job-stream.exit")"
[[ "$A_RC" -eq 0 ]] && grep -Fq "Deleting workload 'retire-job'." "$RUN_DIR/A4-delete-job-stream.out" \
  && grep -Fq "Deleted workload 'retire-job'." "$RUN_DIR/A4-delete-job-stream.out"
expect A.2 "$?" "the streaming delete printed the accepted line and ended with \"Deleted workload 'retire-job'.\", exit $A_RC"
cap A5-describe-job-after-delete odt 20 workload describe retire-job
grep -Eq "^Deleted +retire-job was deleted at " "$RUN_DIR/A5-describe-job-after-delete.out"
expect A.3 "$?" "describe afterwards answers exactly one 'Deleted  retire-job was deleted at <time>' line"
cap A6-snapshot-job-deleted snapshot_body
JOB_SCOPE_AFTER="$(scopes | grep -c 'alloc-retire-job-' || true)"
[[ "$JOB_SCOPE_BEFORE" -ge 1 && "$JOB_SCOPE_AFTER" -eq 0 && "$(vmm_count)" -eq $((VMM_JOB_UP - 1)) ]]
expect A.4 "$?" "retire-job's allocation scope existed before ($JOB_SCOPE_BEFORE) and is gone after ($JOB_SCOPE_AFTER); VMM processes $VMM_JOB_UP -> $(vmm_count)"
check_neighbour after-job-delete

cap A7-redeploy-job odt 60 deploy --detach "$EXAMPLES/workload-deletion/retire-job.toml"
A7_RC="$(cat "$RUN_DIR/A7-redeploy-job.exit")"
poll_describe A8-job-redeployed-running retire-job running 180
A8_RC=$?
JOB_ROWS="$(job_rows <"$RUN_DIR/A8-job-redeployed-running.out")"
JOB_ROW_NEW="$(job_row <"$RUN_DIR/A8-job-redeployed-running.out")"
[[ "$A7_RC" -eq 0 && "$A8_RC" -eq 0 && "$JOB_ROWS" -eq 1 ]] \
  && ! grep -Eq 'restarts: [1-9]' "$RUN_DIR/A8-job-redeployed-running.out"
expect A.5 "$?" "redeploying the same spec after the delete: deploy exit $A7_RC, Running, $JOB_ROWS attempt row (before the delete: '$JOB_ROW_OLD'; now: '$JOB_ROW_NEW'), no restarts line"
cap A9-delete-job-again odt 600 workload delete retire-job

cap A10-delete-unknown odt 30 workload delete retire-jbo
A10_RC="$(cat "$RUN_DIR/A10-delete-unknown.exit")"
[[ "$A10_RC" -ne 0 ]] && grep -Fq 'retire-jbo' "$RUN_DIR/A10-delete-unknown.out" \
  && grep -Fq 'volume-notes' "$RUN_DIR/A10-delete-unknown.out"
expect A.6 "$?" "deleting the never-declared id 'retire-jbo' exits non-zero ($A10_RC), names it and lists the declared workloads"

# =====================================================================================
# B  delete a Service: dataplane entries go, the VIP returns to the pool
# =====================================================================================
cap B1-deploy-service odt 60 deploy --detach "$EXAMPLES/service-kind-vm-workloads/service.toml"
poll_describe B2-service-ready service-vm-e08 ready 240
expect B.1 "$?" "service-vm-e08 (a volume-less Service) is Running with its readiness probe passing"
SVC_VIP="$(vip_of <"$RUN_DIR/B2-service-ready.out")"
cap B3-service-map-before dump_service_map
cap B3-reverse-nat-before dump_reverse_nat
cap B3-backend-before dump_backend
cap B3-snapshot-before snapshot_body
SVC_KEYS_BEFORE="$(vip_lines "$RUN_DIR/B3-service-map-before.out" "${SVC_VIP:-0.0.0.0}")"
SVC_RN_BEFORE="$(vip_lines "$RUN_DIR/B3-reverse-nat-before.out" "${SVC_VIP:-0.0.0.0}")"
[[ -n "$SVC_VIP" && "$SVC_VIP" != "$NEIGH_VIP" && "$SVC_KEYS_BEFORE" -ge 1 ]]
expect B.2 "$?" "control: the Service's VIP ${SVC_VIP:-?} (neighbour has ${NEIGH_VIP:-?}) has $SVC_KEYS_BEFORE SERVICE_MAP key line(s) and $SVC_RN_BEFORE REVERSE_NAT_MAP line(s) before the delete"
VMM_SVC_UP="$(vmm_count)"

cap B4-delete-service-stream odt 600 workload delete service-vm-e08
B_RC="$(cat "$RUN_DIR/B4-delete-service-stream.exit")"
[[ "$B_RC" -eq 0 ]] && grep -Fq "Deleting workload 'service-vm-e08'." "$RUN_DIR/B4-delete-service-stream.out" \
  && grep -Fq "Deleted workload 'service-vm-e08'." "$RUN_DIR/B4-delete-service-stream.out"
expect B.3 "$?" "the streaming delete of the Service ended with \"Deleted workload 'service-vm-e08'.\", exit $B_RC"
cap B5-describe-service-after odt 20 workload describe service-vm-e08
grep -Eq "^Deleted +service-vm-e08 was deleted at " "$RUN_DIR/B5-describe-service-after.out"
expect B.4 "$?" "describe afterwards answers one 'Deleted  service-vm-e08 was deleted at <time>' line"
cap B6-service-map-after dump_service_map
cap B6-reverse-nat-after dump_reverse_nat
cap B6-backend-after dump_backend
cap B6-snapshot-after snapshot_body
SVC_KEYS_AFTER="$(vip_lines "$RUN_DIR/B6-service-map-after.out" "${SVC_VIP:-0.0.0.0}")"
SVC_RN_AFTER="$(vip_lines "$RUN_DIR/B6-reverse-nat-after.out" "${SVC_VIP:-0.0.0.0}")"
SVC_ANY_AFTER="$(vip_lines "$RUN_DIR/B6-service-map-after.out" "${SVC_VIP:-0.0.0.0}")"
[[ "$SVC_KEYS_BEFORE" -ge 1 && "$SVC_KEYS_AFTER" -eq 0 && "$SVC_ANY_AFTER" -eq 0 && "$SVC_RN_AFTER" -eq 0 ]]
expect B.5 "$?" "after the delete SERVICE_MAP holds $SVC_KEYS_AFTER key line(s) ($SVC_ANY_AFTER anywhere) and REVERSE_NAT_MAP $SVC_RN_AFTER line(s) for ${SVC_VIP:-?} (before: $SVC_KEYS_BEFORE / $SVC_RN_BEFORE)"
SVC_SCOPES="$(scopes | grep -c 'alloc-service-vm-e08-' || true)"
[[ "$SVC_SCOPES" -eq 0 && "$(vmm_count)" -eq $((VMM_SVC_UP - 1)) ]]
expect B.6 "$?" "no alloc-service-vm-e08-* scope remains ($SVC_SCOPES); VMM processes $VMM_SVC_UP -> $(vmm_count)"
check_neighbour after-service-delete

cap B7-deploy-successor odt 60 deploy --detach "$EXAMPLES/workload-deletion/retire-successor.toml"
poll_describe B8-successor-ready retire-successor ready 240
B8_RC=$?
SUCC_VIP="$(vip_of <"$RUN_DIR/B8-successor-ready.out")"
[[ "$B8_RC" -eq 0 && -n "$SUCC_VIP" && "$SUCC_VIP" == "$SVC_VIP" ]]
expect B.7 "$?" "a different Service deployed afterwards (retire-successor) is given VIP ${SUCC_VIP:-?}; the deleted Service's was ${SVC_VIP:-?} (the allocator hands out the first free address, so a leaked VIP would give the next one)"

# =====================================================================================
# C  a workload with a volume: refused without --volumes
# =====================================================================================
cap C1-deploy-volume odt 60 deploy --detach "$EXAMPLES/workload-deletion/retire-volume.toml"
poll_describe C2-volume-ready retire-volume ready 240
expect C.0 "$?" "retire-volume (a Service with a 1GiB volume) is Running with its readiness probe passing"
RV_ALLOC="$(alloc_id <"$RUN_DIR/C2-volume-ready.out")"
cap C3-lvs-with-volume lv_table
RV_LV="$(comm -13 <(printf '%s\n' "$BASE_LVS" "$BYS_LV" | sed '/^$/d' | sort) <(lv_names) | sed '/^$/d' | head -n 1)"
RV_LV_ROW="$(lv_table | awk -v n="$RV_LV" '$1 == n { print $1, $2 }')"
printf 'retire_volume_alloc=%s retire_volume_lv=%s row=%s\n' "$RV_ALLOC" "$RV_LV" "$RV_LV_ROW" >"$RUN_DIR/C3-volume-identity.out"
[[ -n "$RV_LV" ]]
expect C.1 "$?" "retire-volume has its own logical volume ${RV_LV:-?} next to the neighbour's ${BYS_LV:-?}"

cap C4-delete-without-flag odt 60 workload delete retire-volume
C_RC="$(cat "$RUN_DIR/C4-delete-without-flag.exit")"
[[ "$C_RC" -ne 0 ]] && grep -Fq 'declares a volume; pass --volumes to delete it' "$RUN_DIR/C4-delete-without-flag.out"
expect C.2 "$?" "deleting retire-volume without --volumes exits non-zero ($C_RC) with the text 'workload retire-volume declares a volume; pass --volumes to delete it'"
cap C5-describe-after-refusal odt 20 workload describe retire-volume
cap C5-lvs-after-refusal lv_table
[[ "$(alloc_state <"$RUN_DIR/C5-describe-after-refusal.out")" == "Running" && "$(alloc_id <"$RUN_DIR/C5-describe-after-refusal.out")" == "$RV_ALLOC" ]] \
  && ! grep -Eq '^Deleting ' "$RUN_DIR/C5-describe-after-refusal.out" \
  && [[ "$(lv_table | awk -v n="$RV_LV" '$1 == n { print $1, $2 }')" == "$RV_LV_ROW" ]]
expect C.3 "$?" "the refusal changed nothing: retire-volume is still Running on $RV_ALLOC, no Deleting line, its volume row is '$RV_LV_ROW'"
check_neighbour after-refused-delete

# =====================================================================================
# D  delete with --volumes, with one serve restart before it can finish
# =====================================================================================
cap D1-snapshot-before snapshot_body
cap D2-delete-detach odt 60 workload delete --volumes --detach retire-volume
D2_RC="$(cat "$RUN_DIR/D2-delete-detach.exit")"
# Nothing between the acceptance and the stop. This does not guarantee the delete is unfinished: the erase can complete during serve's shutdown drain (attempt 4 did).
stop_serve D3-serve-1-stop
SERVE_UP=0
D3_EXITED="$(cat "$RUN_DIR/D3-serve-1-stop.exited" 2>/dev/null || true)"
cap D4-snapshot-serve-down snapshot_body
cap D4-lvs-serve-down lv_table
[[ "$D2_RC" -eq 0 ]] && grep -Fq "Accepted the deletion of workload 'retire-volume' and the erasure of its volumes." "$RUN_DIR/D2-delete-detach.out"
expect D.1 "$?" "delete --volumes --detach was accepted (exit $D2_RC, 'Accepted the deletion ... and the erasure of its volumes.') and serve was then stopped by SIGTERM (exited $D3_EXITED)"

start_serve || { log "serve restart failed"; exit 1; }
SERVE_UP=1
cap D5-snapshot-serve-2-up snapshot_body
# No delete verb is run from here on: the poll only reads.
poll_describe D6-wait-deleted-after-restart retire-volume deleted 360
D6_RC=$?
D6_FIRST="$(head -n 1 "$RUN_DIR/D6-wait-deleted-after-restart.poll" 2>/dev/null | cut -c1-200)"
printf 'first post-restart poll: %s\n' "$D6_FIRST" >"$RUN_DIR/D6-first-answer.note"
expect D.2 "$D6_RC" "after serve restarted, with no further delete verb, describe reached 'Deleted  retire-volume was deleted at <time>'; first post-restart poll (every poll is in D6-wait-deleted-after-restart.poll): $D6_FIRST"
cap D7-lvs-after lv_table
cap D7-snapshot-after snapshot_body
! lv_names | grep -qx "$RV_LV" && lv_names | grep -qx "$BYS_LV" \
  && [[ "$(lv_table | awk -v n="$BYS_LV" '$1 == n { print $1, $2 }')" == "$BYS_LV_ROW" ]]
expect D.3 "$?" "retire-volume's logical volume ${RV_LV:-?} is gone from the pool; the neighbour's ${BYS_LV:-?} is still there with the same size"
grep -Eq 'Deleted workload|already deleted' "$RUN_DIR/D6-wait-deleted-after-restart.out" || true
cap D8-serve-1-log-tail tail -n 40 "$RUN_DIR/serve-1.log"
cap D8-serve-2-log-head head -n 60 "$RUN_DIR/serve-2.log"

# the neighbour is relaunched by the restarted serve; its volume and VIP are still its own
poll_describe D9-neighbour-ready-after-restart volume-notes ready 240 "$NEIGH_ALLOC"
D9_RC=$?
cap D10-service-map-after-restart dump_service_map
NEIGH_VIP2="$(vip_of <"$RUN_DIR/D9-neighbour-ready-after-restart.out")"
[[ "$D9_RC" -eq 0 && "$NEIGH_VIP2" == "$NEIGH_VIP" && "$(vip_lines "$RUN_DIR/D10-service-map-after-restart.out" "$NEIGH_VIP")" -ge 1 ]]
expect N.after-serve-restart "$?" "the neighbour is Running and ready again after the restart with VIP ${NEIGH_VIP2:-?} (was ${NEIGH_VIP:-?}) and a SERVICE_MAP entry; its volume ${BYS_LV:-?} was checked in D.3"

# =====================================================================================
# E  without a restart: streaming delete --volumes of a running workload with a volume
# =====================================================================================
cap E1-delete-neighbour-volumes-stream odt 900 workload delete --volumes volume-notes
E_RC="$(cat "$RUN_DIR/E1-delete-neighbour-volumes-stream.exit")"
cap E2-lvs-after lv_table
cap E2-describe-after odt 20 workload describe volume-notes
[[ "$E_RC" -eq 0 ]] && grep -Fq "Deleting workload 'volume-notes' and erasing its volumes." "$RUN_DIR/E1-delete-neighbour-volumes-stream.out" \
  && grep -Fq "Deleted workload 'volume-notes'." "$RUN_DIR/E1-delete-neighbour-volumes-stream.out" \
  && ! lv_names | grep -qx "$BYS_LV" \
  && grep -Eq "^Deleted +volume-notes was deleted at " "$RUN_DIR/E2-describe-after.out"
expect E.1 "$?" "streaming delete --volumes of the running volume-notes (no restart): exit $E_RC, ended Deleted, its volume ${BYS_LV:-?} is gone, describe says deleted; stream lines are in E1-delete-neighbour-volumes-stream.out"

log "capture steps done; cleanup follows"
exit 0
