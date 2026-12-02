# wait.sh ID [PREV_ALLOC] [TIMEOUT]: poll describe until Running + readiness last=pass; prints every describe sample with timestamp
source /srv/vm/e16-capture/attempt-2/env.sh
id=$1; prev=${2:-}; t=${3:-180}; end=$((SECONDS+t))
while [ $SECONDS -lt $end ]; do
  out=$(timeout 10 "$CK/target/debug/overdrive" workload describe $id 2>&1); rc=$?
  echo "--- $(date -u +%FT%TZ) describe rc=$rc"; echo "$out"
  cur=$(awk "/^Alloc[[:space:]]+State/{t=1;next} t && \$1 ~ /^alloc-/{print \$1;exit}" <<<"$out")
  st=$(awk "/^Alloc[[:space:]]+State/{t=1;next} t && \$1 ~ /^alloc-/{print \$2;exit}" <<<"$out")
  if [ "$st" = Running ] && [ -n "$cur" ] && [ "$cur" != "$prev" ] && grep -Eqi "readiness.*http.*18080.*last=pass" <<<"$out"; then echo "READY alloc=$cur"; exit 0; fi
  sleep 3
done
echo "TIMEOUT"; exit 1
