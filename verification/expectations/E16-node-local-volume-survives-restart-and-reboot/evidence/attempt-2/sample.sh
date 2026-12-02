# sample cloud-hypervisor command lines for 25 s while the no-volume Service is (re)started
source /srv/vm/e16-capture/attempt-2/env.sh
( for i in $(seq 1 125); do pgrep -af "^cloud-hypervisor " ; sleep 0.2; done ) > $A/36-chv-samples.raw 2>&1 &
sp=$!
timeout 30 "$CK/target/debug/overdrive" workload restart service-vm-e08; echo "restart rc=$?"
wait $sp
echo "== distinct cloud-hypervisor command lines observed"
sort -u -k2 $A/36-chv-samples.raw | sed "s/^[0-9]* //" | sort -u
echo "== count of --disk occurrences per distinct line"
sed "s/^[0-9]* //" $A/36-chv-samples.raw | sort -u | while read -r l; do echo "$(grep -o -- "--disk" <<<"$l" | wc -l) --disk flag(s): ${l:0:60}..."; done
timeout 10 "$CK/target/debug/overdrive" job stop service-vm-e08; echo "stop rc=$?"
