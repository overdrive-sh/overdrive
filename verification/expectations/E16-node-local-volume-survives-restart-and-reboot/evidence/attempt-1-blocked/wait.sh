# wait.sh ID PREV_ALLOC : poll describe until Running + readiness pass + alloc != PREV; prints every poll with timestamp
source /srv/vm/e16-capture/env.sh
id=$1; prev=${2:-}
end=$((SECONDS+170))
while [ $SECONDS -lt $end ]; do
  out="$(timeout 10 "$CK/target/debug/overdrive" workload describe $id 2>&1)"
  echo "##### poll $(date -u +%FT%TZ)"; echo "$out"
  a=$(awk "/^Alloc[[:space:]]+State/{t=1;next} t&&\$1~/^alloc-/{print \$1;exit}" <<<"$out")
  s=$(awk "/^Alloc[[:space:]]+State/{t=1;next} t&&\$1~/^alloc-/{print \$2;exit}" <<<"$out")
  if [ "$s" = Running ] && [ -n "$a" ] && [ "$a" != "$prev" ] && grep -Eqi "readiness.*http.*18080.*last=pass" <<<"$out"; then echo "READY alloc=$a"; exit 0; fi
  sleep 3
done
echo "TIMEOUT waiting for ready"; exit 1
