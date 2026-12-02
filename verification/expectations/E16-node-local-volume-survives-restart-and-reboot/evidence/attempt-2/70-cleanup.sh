source /srv/vm/e16-capture/attempt-2/env.sh
cd $CK
date -u +%FT%TZ
examples/node-local-volume/run-example.sh cleanup; echo "cleanup rc=$?"
echo "== after cleanup"; ls -la /srv/vm/overdrive-testing/ /srv/vm/overdrive-testing/svm-e08 2>&1
pgrep -af "overdrive serve|^cloud-hypervisor " | grep -v "bash -c"; echo "pgrep rc=$?"
ls /sys/fs/cgroup/overdrive.slice/workloads.slice 2>&1 | head; ls /run/overdrive 2>&1
lvs -o lv_name,lv_size,lv_active,lv_attr overdrive; lvs --noheadings overdrive | wc -l; ls -la /dev/mapper
