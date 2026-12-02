source /srv/vm/e16-capture/attempt-3/env.sh
id=$1; t=${2:-90}; end=$((SECONDS+t))
while [ $SECONDS -lt $end ]; do
  out=$(timeout 10 "$CK/target/debug/overdrive" workload describe $id 2>&1)
  st=$(awk "/^Alloc[[:space:]]+State/{t=1;next} t && \$1 ~ /^alloc-/{print \$2;exit}" <<<"$out")
  echo "--- $(date -u +%FT%TZ) newest alloc state=$st"
  if [ "$st" = Terminated ]; then echo "$out"; echo TERMINATED; exit 0; fi
  sleep 2
done
echo "$out"; echo TIMEOUT; exit 1
