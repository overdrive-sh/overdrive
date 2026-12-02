source /srv/vm/e16-capture/attempt-2/env.sh
( for i in $(seq 1 100); do pgrep -af "^cloud-hypervisor " ; sleep 0.2; done ) > $A/40-chv-samples-volume.raw 2>&1 &
sp=$!
timeout 30 "$CK/target/debug/overdrive" workload restart volume-notes; echo "restart rc=$?"
wait $sp
echo "disk portion of a sampled volume-workload VMM line:"; grep -m1 -o -- "--disk .*--serial" $A/40-chv-samples-volume.raw
echo "lines containing ovd-volume: $(grep -c ovd-volume $A/40-chv-samples-volume.raw)"
