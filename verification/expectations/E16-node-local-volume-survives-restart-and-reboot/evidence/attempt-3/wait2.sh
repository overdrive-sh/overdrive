# wait2.sh ID PREV_ALLOC TIMEOUT: ready = some alloc row (any, not PREV) is Running AND readiness last=pass (latest readiness line)
source /srv/vm/e16-capture/attempt-3/env.sh
id=$1; prev=${2:-}; t=${3:-180}; end=$((SECONDS+t))
while [ $SECONDS -lt $end ]; do
  out=$(timeout 10 "$CK/target/debug/overdrive" workload describe $id 2>&1); rc=$?
  echo "--- $(date -u +%FT%TZ) describe rc=$rc"; echo "$out"
  cur=$(awk "/^Alloc[[:space:]]+State/{t=1;next} t && \$1 ~ /^alloc-/ && \$2==\"Running\"{print \$1}" <<<"$out" | tail -1)
  last=$(grep -Ei "readiness.*http.*18080" <<<"$out" | tail -1)
  if [ -n "$cur" ] && [ "$cur" != "$prev" ] && grep -q "last=pass" <<<"$last"; then echo "READY alloc=$cur"; exit 0; fi
  sleep 3
done
echo "TIMEOUT"; exit 1
