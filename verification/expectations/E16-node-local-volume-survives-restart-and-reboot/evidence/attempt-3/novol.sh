source /srv/vm/e16-capture/attempt-3/env.sh
cd $CK
( for i in $(seq 1 600); do pgrep -af "^cloud-hypervisor " ; sleep 0.2; done ) > $A/31-chv-samples-novol.raw 2>&1 &
sp=$!
echo "== deploy $(date -u +%FT%TZ)"
od deploy --detach examples/service-kind-vm-workloads/service.toml; echo "rc=$?"
for t in 15 30 30 30; do
  sleep $t
  echo "======== describe at $(date -u +%FT%TZ)"
  timeout 15 "$CK/target/debug/overdrive" workload describe service-vm-e08; echo "rc=$?"
  echo "-- lv count: $(lvs --noheadings overdrive | wc -l)"
done
wait $sp
echo "== distinct VMM command lines; --disk flag count per distinct line"
sed "s/^[0-9]* //" $A/31-chv-samples-novol.raw | sort -u | while read -r l; do echo "$(grep -o -- '--disk' <<<"$l" | wc -l) --disk flag(s): ${l:0:400}"; done
echo "lines containing ovd-volume: $(grep -c ovd-volume $A/31-chv-samples-novol.raw)"
