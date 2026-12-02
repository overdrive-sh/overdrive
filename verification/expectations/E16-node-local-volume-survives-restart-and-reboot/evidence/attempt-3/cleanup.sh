source /srv/vm/e16-capture/attempt-3/env.sh
cd $CK
date -u +%FT%TZ
echo "== serve-2 log: fail-stop/mismatch lines (expect 0): $(grep -a -c -E "fail-stop|postcondition mismatch|bounded recovery|RecoveryDeadline" /srv/vm/e16-capture/attempt-3/43-serve-2-post-reboot.out)"
echo "== SIGTERM serve"; pkill -TERM -f "overdrive serve --bind"; sleep 8; pgrep -af "overdrive serve --bind" | grep -v "bash -c"; echo "serve still running rc=$?"
tail -3 /srv/vm/e16-capture/attempt-3/43-serve-2-post-reboot.out | cut -c1-200
echo "== run-example.sh cleanup"; examples/node-local-volume/run-example.sh cleanup; echo "cleanup rc=$?"
echo "== after cleanup"; ls -la /srv/vm/overdrive-testing/ /srv/vm/overdrive-testing/svm-e08 2>&1
pgrep -af "overdrive serve|^cloud-hypervisor " | grep -v "bash -c"; echo "pgrep rc=$?"
ls /sys/fs/cgroup/overdrive.slice/workloads.slice 2>&1 | head; ls /run/overdrive 2>&1
lvs -o lv_name,lv_size,lv_active,lv_attr overdrive; echo "lv count: $(lvs --noheadings overdrive | wc -l)"; ls -la /dev/mapper
