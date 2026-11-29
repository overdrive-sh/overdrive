#!/usr/bin/env bash
# V2/V3 probe driver. Run on metal: cargo xtask metal run -- spike-scratch/operator-tunnel-upgrade/run.sh
set -u
cd "$(dirname "$0")"
HERE=$(pwd)
E="$HERE/evidence"
rm -rf "$E"; mkdir -p "$E"
exec > >(tee "$E/run.log") 2>&1

echo "=== uname -r: $(uname -r)"; uname -a
echo "=== compile"
cargo build --release --manifest-path "$HERE/Cargo.toml" --locked || { echo BUILD FAILED; exit 1; }
BIN="$HERE/target/release/probe"
echo "=== pinned versions (cargo tree)"
cargo tree --manifest-path "$HERE/Cargo.toml" --locked --prefix none 2>&1 \
  | grep -E "^(axum|axum-server|hyper|hyper-util|reqwest|rustls|tokio-rustls|tokio) v" | sort -u

start_server() { # name
  local d="$E/$1"; mkdir -p "$d"
  "$BIN" server "$d" > "$d/server.log" 2>&1 &
  SPID=$!
  for i in $(seq 1 50); do [ -s "$d/port" ] && break; sleep 0.1; done
  echo "server $1 pid=$SPID port=$(cat "$d/port")"
}
client() { # name scenario args...
  local name=$1; shift
  "$BIN" client "$E/$name" "$@"
}
section() { echo; echo "################ $*"; }

section "S1 V2a: idle-then-active, total timeout 30s vs none (90s idle) + h2-default upgrade attempt"
start_server s1; P1=$SPID
client s1 idle with 90    > "$E/s1/client-idle-with.log" 2>&1 &
C1=$!
client s1 idle without 90 > "$E/s1/client-idle-without.log" 2>&1 &
C2=$!
client s1 h2default       > "$E/s1/client-h2default.log" 2>&1
wait $C1 $C2
kill $P1 2>/dev/null; wait $P1 2>/dev/null
for f in client-h2default client-idle-with client-idle-without; do echo "--- $f"; cat "$E/s1/$f.log"; done
echo "--- s1 server.log"; cat "$E/s1/server.log"

section "S2 V2b: server drop / shutdown / halfclose observations"
start_server s2; P2=$SPID
client s2 ev drop            > "$E/s2/client-drop.log" 2>&1
client s2 ev drop unread     > "$E/s2/client-drop-unread.log" 2>&1
client s2 ev shutdown        > "$E/s2/client-shutdown.log" 2>&1
client s2 halfclose          > "$E/s2/client-halfclose.log" 2>&1
kill $P2 2>/dev/null; wait $P2 2>/dev/null
for f in client-drop client-drop-unread client-shutdown client-halfclose; do echo "--- $f"; cat "$E/s2/$f.log"; done
echo "--- s2 server.log"; cat "$E/s2/server.log"

section "S3 V2b: server process SIGKILL (a: client heartbeating, b: client quiet)"
for variant in beat quiet; do
  start_server s3$variant; PK=$SPID
  client s3$variant hold $variant > "$E/s3$variant/client-hold.log" 2>&1 &
  CH=$!
  sleep 5
  echo "$(date +%T.%3N) harness: kill -9 $PK ($variant)" | tee -a "$E/s3$variant/harness.log"
  kill -9 $PK; wait $PK 2>/dev/null
  wait $CH
  echo "--- s3$variant client"; cat "$E/s3$variant/client-hold.log"
  echo "--- s3$variant server.log"; cat "$E/s3$variant/server.log"
done

section "S4 V3: production-shaped graceful shutdown with a live upgraded tunnel"
start_server s4; P4=$SPID
client s4 hold beat > "$E/s4/client-hold.log" 2>&1 &
CH=$!
sleep 5
echo "$(date +%T.%3N) harness: GET /admin/shutdown" | tee -a "$E/s4/harness.log"
curl -s --cacert "$E/s4/ca.pem" "https://localhost:$(cat "$E/s4/port")/admin/shutdown" -w " http=%{http_code}\n"
wait $CH
wait $P4 2>/dev/null
echo "--- s4 client"; cat "$E/s4/client-hold.log"
echo "--- s4 server.log"; cat "$E/s4/server.log"
echo "=== ALL DONE"
