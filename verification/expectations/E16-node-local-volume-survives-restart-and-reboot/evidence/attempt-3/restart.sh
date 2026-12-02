source /srv/vm/e16-capture/attempt-3/env.sh
timeout 30 "$CK/target/debug/overdrive" workload restart "$1"; echo "restart rc=$?"
