#!/usr/bin/env bash
# CONTRACT_SHAPE: bounded-change.
#
# E24 point-in-time capture. Invoked only by the expectation harness, on the
# native metal host, in exclusive mode:
#   cargo xtask metal run --exclusive -- env OVERDRIVE_E24_CONFIRM=1 \
#     verification/harness/run-expectation.sh E24-gateway-refusal-event-is-visible-at-default-verbosity
# It drives only the built default-feature `overdrive` binary (serve, deploy,
# workload describe, workload delete) and `curl`. It links no overdrive-* crate,
# hand-programs no map, rule, row or address, and sets no log-level override.
# Every evidence file is append-only within a run; a failed check is recorded and
# the capture goes on; cleanup always runs.
set -uo pipefail

[[ "${OVERDRIVE_E24_CONFIRM:-}" == "1" ]] || {
  echo "E24 pending: set OVERDRIVE_E24_CONFIRM=1 (this capture builds, serves and deletes workloads on the host)" >&2
  exit 75
}
[[ -n "${REPO_ROOT:-}" && -n "${EVIDENCE_DIR:-}" ]] || { echo "E24: harness did not supply REPO_ROOT/EVIDENCE_DIR" >&2; exit 2; }

readonly EXAMPLE="$REPO_ROOT/examples/public-ingress-gateway"
readonly PREPARE="$EXAMPLE/prepare.sh"
readonly BIN="$REPO_ROOT/target/debug/overdrive"
readonly STAGING="/srv/vm/overdrive-testing"
readonly SCRATCH="$STAGING/e24-scratch"
readonly CONFIG_DIR="$SCRATCH/config"
readonly DATA_DIR="$SCRATCH/data"
readonly CREDS_DIR="$SCRATCH/credentials"
readonly CA_DIR="$SCRATCH/public-pki"
readonly OPER_DIR="$SCRATCH/operator-mtls"
readonly SPECS="$SCRATCH/specs"
readonly HOSTNAME_PUBLIC="pay.example.test"
readonly GATEWAY_ADDR="127.0.0.1"
readonly BEARER="e24-bearer-7f3a9c51d2"
readonly CUSTOMER="cus_8841337"
readonly SENSITIVE_PATH="/customers/$CUSTOMER/exact"

RUN_ID="$(date -u +%Y%m%dT%H%M%S.%NZ)-$$"
readonly RUN_ID
readonly RUN_DIR="$EVIDENCE_DIR/runs/$RUN_ID"
install -d -m 0755 "$EVIDENCE_DIR/runs"
mkdir -m 0755 -- "$RUN_DIR" || { echo "E24: $RUN_DIR exists" >&2; exit 2; }

ts() { date -u +%Y-%m-%dT%H:%M:%S.%NZ; }
log() { printf '%s %s\n' "$(ts)" "$*" | tee -a "$RUN_DIR/run-record" >&2; }

# cap NAME CMD...: run CMD, writing NAME.{cmd,start,out,exit,end}. A name is used once.
cap() {
  local n="$1"; shift
  if [[ -e "$RUN_DIR/$n.cmd" ]]; then echo "E24: evidence name reused: $n" >&2; return 3; fi
  printf '%s\n' "$*" >"$RUN_DIR/$n.cmd"
  ts >"$RUN_DIR/$n.start"
  "$@" >"$RUN_DIR/$n.out" 2>&1
  local rc=$?
  echo "$rc" >"$RUN_DIR/$n.exit"
  ts >"$RUN_DIR/$n.end"
  return "$rc"
}
FAILED_CHECKS=0
check() {
  printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$(ts)" "$3" >>"$RUN_DIR/checks.tsv"
  log "CHECK $1 $2 $3"
  [[ "$2" == "OBSERVED" ]] || FAILED_CHECKS=$((FAILED_CHECKS + 1))
}
expect() { local id="$1" rc="$2" detail="$3"; if [[ "$rc" -eq 0 ]]; then check "$id" OBSERVED "$detail"; else check "$id" NOT_OBSERVED "$detail"; fi; }

odt() { local secs="$1"; shift; timeout --foreground --signal=TERM --kill-after=5s "${secs}s" env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" "$BIN" "$@"; }
first_alloc_state() { awk '/^Alloc[[:space:]]+State[[:space:]]+/ { t = 1; next } t && $1 ~ /^alloc-/ { print $2; exit }'; }
vip_of() { awk '/^VIP:/ { print $2; exit }'; }

serve_pid() { pgrep -xf "$BIN serve --bind 127.0.0.1:0 --data-dir $DATA_DIR --gateway-address $GATEWAY_ADDR --gateway-certified-key-id api-origin --gateway-certificate-chain $CA_DIR/api-origin-chain.pem --gateway-private-key $CA_DIR/api-origin-key.pem" | head -n 1; }

# wait_running NAME ID: poll describe until the first allocation is Running; every poll appended.
wait_running() {
  local n="$1" id="$2" limit="${3:-150}" deadline out rc
  deadline=$((SECONDS + limit))
  printf 'wait_running %s %s timeout=%ss\n' "$n" "$id" "$limit" >"$RUN_DIR/$n.cmd"; ts >"$RUN_DIR/$n.start"
  while :; do
    out="$(odt 20 workload describe "$id" 2>&1)"; rc=$?
    printf '%s rc=%s state=%s\n' "$(ts)" "$rc" "$(first_alloc_state <<<"$out")" >>"$RUN_DIR/$n.poll"
    printf '%s\n' "$out" >"$RUN_DIR/$n.out"
    if [[ "$rc" -eq 0 && "$(first_alloc_state <<<"$out")" == "Running" ]]; then echo 0 >"$RUN_DIR/$n.exit"; ts >"$RUN_DIR/$n.end"; return 0; fi
    [[ "$SECONDS" -ge "$deadline" ]] && break
    sleep 1
  done
  echo 1 >"$RUN_DIR/$n.exit"; ts >"$RUN_DIR/$n.end"; return 1
}

operator_curl() { # METHOD PATH
  local method="$1" path="$2"
  timeout --foreground 15s curl --silent --show-error --request "$method" \
    --cacert "$OPER_DIR/ca.pem" --cert "$OPER_DIR/client.pem" --key "$OPER_DIR/client-key.pem" \
    "$(<"$OPER_DIR/endpoint")$path"
}

# req NAME PATH: one public HTTPS request, with an Authorization header. Writes
# NAME.{cmd,start,headers,body,verbose,timing,exit,end}; NAME is used once.
req() {
  local n="$1" path="$2"
  [[ ! -e "$RUN_DIR/$n.cmd" ]] || { echo "E24: evidence name reused: $n" >&2; return 3; }
  printf 'curl --silent --show-error --verbose --tlsv1.3 --tls-max 1.3 --http1.1 --cacert %s --resolve %s:443:%s -H "Authorization: Bearer %s" https://%s%s\n' \
    "$CA_DIR/test-ca.pem" "$HOSTNAME_PUBLIC" "$GATEWAY_ADDR" "$BEARER" "$HOSTNAME_PUBLIC" "$path" >"$RUN_DIR/$n.cmd"
  ts >"$RUN_DIR/$n.start"
  timeout --foreground --kill-after=5s 30s curl --silent --show-error --verbose \
    --tlsv1.3 --tls-max 1.3 --http1.1 --cacert "$CA_DIR/test-ca.pem" \
    --resolve "$HOSTNAME_PUBLIC:443:$GATEWAY_ADDR" \
    -H "Authorization: Bearer $BEARER" \
    --dump-header "$RUN_DIR/$n.headers" --output "$RUN_DIR/$n.body" \
    --write-out 'http_code=%{http_code} ssl_verify_result=%{ssl_verify_result}\n' \
    "https://$HOSTNAME_PUBLIC$path" >"$RUN_DIR/$n.timing" 2>"$RUN_DIR/$n.verbose"
  local rc=$?
  echo "$rc" >"$RUN_DIR/$n.exit"; ts >"$RUN_DIR/$n.end"
  return "$rc"
}
http_code_of() { sed -n 's/^http_code=\([0-9]*\) .*/\1/p' "$RUN_DIR/$1.timing"; }

CLEANED=0; SERVE_UP=0; PREPARED=0; ROUTE_UP=0; BASELINE=0
stop_serve() {
  local pid; pid="$(serve_pid)"
  [[ -n "$pid" ]] || { echo "no serve process" >"$RUN_DIR/$1.note"; return 0; }
  ts >"$RUN_DIR/$1.sigterm"; kill -TERM "$pid" 2>/dev/null
  local w=0; while kill -0 "$pid" 2>/dev/null && [[ "$w" -lt 600 ]]; do sleep 0.1; w=$((w + 1)); done
  if kill -0 "$pid" 2>/dev/null; then ts >"$RUN_DIR/$1.sigkill"; kill -KILL "$pid" 2>/dev/null; fi
  ts >"$RUN_DIR/$1.exited"
}
sweep() {
  echo "== vmm processes"; ps -eo pid=,args= | awk '{ n = split($2, a, "/"); if (a[n] == "cloud-hypervisor") print }'
  echo "== alloc scopes"; ls -1 /sys/fs/cgroup/overdrive.slice/workloads.slice 2>/dev/null | grep '^alloc-' || true
  echo "== nft tables"; nft list tables 2>&1
  echo "== netns"; ip netns list 2>&1
  echo "== 443 sockets"; ss -Htan 'sport = :443' 2>&1
}

final_cleanup() {
  [[ "$CLEANED" -eq 0 ]] || return 0
  CLEANED=1; trap - EXIT HUP INT TERM
  [[ "$BASELINE" -eq 1 ]] || { log "cleanup: capture never started"; return 0; }
  log "cleanup begins"
  if [[ "$SERVE_UP" -eq 1 && -n "$(serve_pid)" ]]; then
    [[ "$ROUTE_UP" -eq 1 ]] && { cap 90-cleanup-route-delete operator_curl DELETE "/v1/routes/pay-route" || true; }
    for id in docs-site pay-api; do
      cap "91-cleanup-delete-$id" odt 120 workload delete --detach "$id" || true
    done
    sleep 15
    cap 92-cleanup-sweep-before-serve-stop sweep || true
  fi
  stop_serve 93-cleanup-stop-serve || true
  [[ "$PREPARED" -eq 1 ]] && { cap 94-cleanup-prepare-cleanup timeout 60 "$PREPARE" cleanup || true; }
  [[ -d "$SCRATCH" && "$SCRATCH" == "$STAGING/e24-scratch" ]] && { cap 95-cleanup-remove-scratch rm -rf -- "$SCRATCH" || true; }
  cap 99-final-sweep sweep || true
  log "cleanup ends; failed_checks=$FAILED_CHECKS"
  printf 'run_id=%s phase=end failed_checks=%s timestamp=%s\n' "$RUN_ID" "$FAILED_CHECKS" "$(ts)" >>"$RUN_DIR/run-record"
}
on_exit() { local rc=$?; final_cleanup; if [[ "$rc" -eq 0 && "$FAILED_CHECKS" -ne 0 ]]; then exit 1; fi; exit "$rc"; }
trap 'final_cleanup; exit 1' HUP INT TERM
trap on_exit EXIT
printf 'run_id=%s phase=start timestamp=%s\n' "$RUN_ID" "$(ts)" >>"$RUN_DIR/run-record"

# 00 substrate
[[ "$(uname -s)" == "Linux" && "$(uname -m)" == "x86_64" ]] || { echo "E24: substrate must be Linux x86_64" >&2; exit 2; }
[[ "$(id -u)" -eq 0 ]] || { echo "E24: must run as uid 0" >&2; exit 2; }
[[ -c /dev/kvm ]] || { echo "E24: no /dev/kvm" >&2; exit 2; }
[[ "$(systemd-detect-virt 2>/dev/null || true)" == "none" ]] || { echo "E24: not a native host" >&2; exit 2; }
for c in awk cargo cloud-hypervisor curl grep ip keyctl nft openssl pgrep python3 setsid ss timeout; do
  command -v "$c" >/dev/null 2>&1 || { echo "E24: required tool unavailable: $c" >&2; exit 2; }
done
[[ ! -e "$SCRATCH" ]] || { echo "E24: refusing pre-existing scratch $SCRATCH" >&2; exit 2; }
[[ ! -e "$STAGING/pig-example" ]] || { echo "E24: refusing pre-existing $STAGING/pig-example (run its prepare.sh cleanup)" >&2; exit 2; }
[[ -z "$(pgrep -x overdrive || true)" ]] || { echo "E24: an overdrive process is already running" >&2; exit 2; }
cap 00-platform bash -c 'echo "kernel=$(uname -r)"; echo "arch=$(uname -m)"; echo "virt=$(systemd-detect-virt)"; echo "boot_id=$(cat /proc/sys/kernel/random/boot_id)"; echo "sha=$(git -C "$0" rev-parse HEAD)"; git -C "$0" status --short | head -20; echo "uid=$(id -u)"; echo "RUST_LOG=${RUST_LOG-<unset>}"' "$REPO_ROOT"
cap 00-baseline-sweep sweep
BASELINE=1

# 01 build + prepare
cap 01-bpf-build env OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build || { log "bpf-build failed"; exit 1; }
cap 01-build-product cargo build --locked --package overdrive-cli --bin overdrive || { log "product build failed"; exit 1; }
cap 01-binary bash -c 'sha256sum "$0"; "$0" --version 2>&1' "$BIN"
install -d -m 0711 "$SCRATCH" "$DATA_DIR"
install -d -m 0700 "$CONFIG_DIR" "$CREDS_DIR" "$CA_DIR" "$OPER_DIR" "$SPECS"
PREPARED=1
cap 02-prepare timeout 300 "$PREPARE" prepare || { log "prepare failed"; exit 1; }
cap 02-prepare-check timeout 60 "$PREPARE" check || { log "prepare check failed"; exit 1; }
for kek in overdrive-ca-root overdrive-public-certified-key; do head -c 32 /dev/urandom >"$CREDS_DIR/$kek"; chmod 0400 "$CREDS_DIR/$kek"; done
cap 02-test-ca "$EXAMPLE/prepare-test-ca.sh" "$CA_DIR" "$HOSTNAME_PUBLIC" || { log "test CA failed"; exit 1; }
sed 's/^id = "api"$/id = "pay-api"/' "$EXAMPLE/service.toml" >"$SPECS/pay-api.toml"
sed 's/^id = "api"$/id = "docs-site"/' "$EXAMPLE/service.toml" >"$SPECS/docs-site.toml"
cat >"$SPECS/pay-route.toml" <<ROUTE
[route]
id = "pay-route"
hostname = "$HOSTNAME_PUBLIC"
path = "/"
path_match = "segment_prefix"
certified_key = "api-origin"

[route.target]
service = "pay-api"
port = 8080
protocol = "tcp"
ROUTE
cap 02-specs bash -c 'for f in "$0"/*.toml; do echo "=== $f"; cat "$f"; done' "$SPECS"
umask 022
install -d -m 0755 /run/overdrive /run/overdrive/vm

# 03 serve: the four gateway flags, no verbosity flag, no RUST_LOG
{ env | grep -E '^(RUST_LOG|OVERDRIVE_LOG)=' || echo "(no log-level variable in the capture environment)"; } >"$RUN_DIR/03-serve-env-log-vars.out"
printf 'setsid keyctl session - env OVERDRIVE_CONFIG_DIR=%s CREDENTIALS_DIRECTORY=%s %s serve --bind 127.0.0.1:0 --data-dir %s --gateway-address %s --gateway-certified-key-id api-origin --gateway-certificate-chain %s --gateway-private-key %s\n' \
  "$CONFIG_DIR" "$CREDS_DIR" "$BIN" "$DATA_DIR" "$GATEWAY_ADDR" "$CA_DIR/api-origin-chain.pem" "$CA_DIR/api-origin-key.pem" >"$RUN_DIR/03-serve.cmd"
ts >"$RUN_DIR/03-serve.start"
setsid keyctl session - env OVERDRIVE_CONFIG_DIR="$CONFIG_DIR" CREDENTIALS_DIRECTORY="$CREDS_DIR" \
  "$BIN" serve --bind 127.0.0.1:0 --data-dir "$DATA_DIR" --gateway-address "$GATEWAY_ADDR" \
  --gateway-certified-key-id api-origin --gateway-certificate-chain "$CA_DIR/api-origin-chain.pem" \
  --gateway-private-key "$CA_DIR/api-origin-key.pem" >"$RUN_DIR/03-serve.stdout" 2>"$RUN_DIR/03-serve.stderr" &
SPID=$!
SERVE_UP=1
for _ in $(seq 1 120); do
  [[ -s "$CONFIG_DIR/.overdrive/config" ]] && break
  kill -0 "$SPID" 2>/dev/null || break
  sleep 0.5
done
[[ -s "$CONFIG_DIR/.overdrive/config" ]] || { log "serve did not produce operator config"; exit 1; }
ts >"$RUN_DIR/03-serve.ready"
python3 -I - "$CONFIG_DIR/.overdrive/config" "$OPER_DIR" <<'PY' || { log "operator credential extraction failed"; exit 1; }
import base64, pathlib, sys, tomllib
data = tomllib.loads(pathlib.Path(sys.argv[1]).read_text())
out = pathlib.Path(sys.argv[2])
c = next(c for c in data["contexts"] if c["name"] == data["current-context"])
(out / "endpoint").write_text(c["endpoint"])
for f, n in (("ca", "ca.pem"), ("crt", "client.pem"), ("key", "client-key.pem")):
    (out / n).write_bytes(base64.b64decode(c[f], validate=True))
PY
chmod 0600 "$OPER_DIR/client-key.pem"

# P  pay-api + Route
cap P1-deploy-pay-api odt 90 deploy --detach "$SPECS/pay-api.toml"
wait_running P2-pay-api-running pay-api
expect P.1 "$?" "pay-api is Running"
PAY_VIP="$(vip_of <"$RUN_DIR/P2-pay-api-running.out")"
cap P3-deploy-route odt 60 deploy --detach "$SPECS/pay-route.toml"
ROUTE_UP=1
for _ in $(seq 1 120); do
  operator_curl GET /v1/gateway/status >"$RUN_DIR/P4-gateway-status.last" 2>&1
  printf '%s %s\n' "$(ts)" "$(cat "$RUN_DIR/P4-gateway-status.last")" >>"$RUN_DIR/P4-gateway-status.poll"
  grep -Fq '"listener_bound":true' "$RUN_DIR/P4-gateway-status.last" && break
  sleep 0.5
done
grep -Fq '"listener_bound":true' "$RUN_DIR/P4-gateway-status.last"
expect P.2 "$?" "gateway status reports listener_bound after the Route is declared"

# C  control: the same Route while pay-api serves normally (one Route per node)
CTRL_OK=1
for i in $(seq 1 60); do
  req "C1-control-exact-attempt-$(printf %02d "$i")" /exact
  [[ "$(http_code_of "C1-control-exact-attempt-$(printf %02d "$i")")" == "200" ]] && { CTRL_OK=0; break; }
  sleep 1
done
expect C.1 "$CTRL_OK" "control GET https://$HOSTNAME_PUBLIC/exact with Authorization header while pay-api serves returns 200 (attempts: $i)"
req C2-control-sensitive-path "$SENSITIVE_PATH"
CTRL2="$(http_code_of C2-control-sensitive-path)"
[[ "$CTRL2" == "404" || "$CTRL2" == "200" ]]
expect C.2 "$?" "control GET $SENSITIVE_PATH with the same header reaches the guest and is answered by it (http_code=$CTRL2; the guest 404s unknown paths)"
sleep 3
cap C3-serve-streams-after-controls bash -c 'echo "== stdout"; cat "$0"; echo "== stderr"; cat "$1"' "$RUN_DIR/03-serve.stdout" "$RUN_DIR/03-serve.stderr"
CTRL_EVENTS="$(cat "$RUN_DIR/03-serve.stdout" "$RUN_DIR/03-serve.stderr" | grep -c -e 'gateway.upstream.identity_refused' -e "upstream identity is not the Route's Service")"
[[ "$CTRL_EVENTS" -eq 0 ]]
expect C.3 "$?" "serve stdout+stderr carry $CTRL_EVENTS refusal-event lines (event name or its message text) after the control requests"

# D  delete pay-api (Route stays), deploy docs-site onto the freed VIP
cap D1-delete-pay-api odt 600 workload delete pay-api
expect D.1 "$?" "workload delete pay-api completed"
cap D2-describe-pay-api-after-delete odt 20 workload describe pay-api
cap D3-deploy-docs-site odt 90 deploy --detach "$SPECS/docs-site.toml"
wait_running D4-docs-site-running docs-site
expect D.2 "$?" "docs-site is Running"
DOCS_VIP="$(vip_of <"$RUN_DIR/D4-docs-site-running.out")"
[[ -n "$PAY_VIP" && "$PAY_VIP" == "$DOCS_VIP" ]]
expect D.3 "$?" "docs-site's VIP ($DOCS_VIP) equals the VIP pay-api held ($PAY_VIP)"
cap D5-gateway-status-after-delete operator_curl GET /v1/gateway/status

# T  the request that provokes the refusal; retried until the gateway answers 502 so a
#    not-yet-programmed backend (503) is not mistaken for the refusal. Every attempt kept.
REFUSED=1
for i in $(seq 1 40); do
  n="T1-refused-request-attempt-$(printf %02d "$i")"
  req "$n" "$SENSITIVE_PATH"
  code="$(http_code_of "$n")"
  [[ "$code" == "502" ]] && { REFUSED=0; break; }
  sleep 1
done
expect T.1 "$REFUSED" "request to https://$HOSTNAME_PUBLIC$SENSITIVE_PATH with Authorization header answered 502 (attempts: $i, last http_code=${code:-?})"
sleep 3
cap T2-serve-streams-after-refusal bash -c 'echo "== stdout"; cat "$0"; echo "== stderr"; cat "$1"' "$RUN_DIR/03-serve.stdout" "$RUN_DIR/03-serve.stderr"
# The default formatter prints the event's message and fields; attempt 1 grepped the event
# name (gateway.upstream.identity_refused) and found nothing because the name is not printed.
# Attempt 2+ selects the refusal line by its message text and records the name check apart.
cat "$RUN_DIR/03-serve.stdout" "$RUN_DIR/03-serve.stderr" | grep -F "upstream identity is not the Route's Service" >"$RUN_DIR/T3-event-lines.out" || true
cat "$RUN_DIR/03-serve.stdout" "$RUN_DIR/03-serve.stderr" | grep -F 'gateway.upstream.identity_refused' >"$RUN_DIR/T3-event-name-lines.out" || true
cat "$RUN_DIR/03-serve.stdout" "$RUN_DIR/03-serve.stderr" | grep -E ' (WARN|ERROR) ' >"$RUN_DIR/T3-all-warn-error-lines.out" || true
cap T5-describe-docs-site-after odt 20 workload describe docs-site

# Verdict inputs, derived from the raw files (the reviewer judges the text itself).
EV_N="$(wc -l <"$RUN_DIR/T3-event-lines.out" | tr -d ' ')"
[[ "$EV_N" -eq 1 ]]; expect V.1 "$?" "$EV_N serve output line(s) carry the refusal message text with no log-level override (T3-event-lines.out)"
[[ -s "$RUN_DIR/T3-event-name-lines.out" ]]; expect V.0 "$?" "the literal event name gateway.upstream.identity_refused appears in serve output (T3-event-name-lines.out)"
grep -Eq 'WARN' "$RUN_DIR/T3-event-lines.out"; expect V.2 "$?" "the event line is at WARN level"
grep -Fq 'pay-route' "$RUN_DIR/T3-event-lines.out" && grep -Fq 'pay-api' "$RUN_DIR/T3-event-lines.out" && grep -Fq 'docs-site' "$RUN_DIR/T3-event-lines.out"
expect V.3 "$?" "the event line names pay-route, pay-api and docs-site"
! grep -Fq -e "$BEARER" -e "$CUSTOMER" -e "customers" "$RUN_DIR/T3-event-lines.out"
expect V.4 "$?" "the event line contains neither the bearer value, the customer id, nor the path"
! cat "$RUN_DIR/03-serve.stdout" "$RUN_DIR/03-serve.stderr" | grep -Fq -e "$BEARER" -e "$CUSTOMER"
expect V.5 "$?" "neither the bearer value nor the customer id appears anywhere in the serve stdout/stderr"
