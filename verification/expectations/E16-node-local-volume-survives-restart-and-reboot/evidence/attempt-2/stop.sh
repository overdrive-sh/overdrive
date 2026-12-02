source /srv/vm/e16-capture/attempt-2/env.sh
timeout 30 "$CK/target/debug/overdrive" job stop "$1"; echo "stop rc=$?"
end=$((SECONDS+90)); while [ $SECONDS -lt $end ]; do
  out=$(timeout 10 "$CK/target/debug/overdrive" workload describe "$1" 2>&1)
  echo "--- $(date -u +%FT%TZ)"; echo "$out" | sed -n 1,10p
  st=$(awk "/^Alloc[[:space:]]+State/{t=1;next} t && \$1 ~ /^alloc-/{print \$2;exit}" <<<"$out")
  [ "$st" = Terminated ] && { echo TERMINATED; exit 0; }; sleep 2; done; echo TIMEOUT; exit 1
