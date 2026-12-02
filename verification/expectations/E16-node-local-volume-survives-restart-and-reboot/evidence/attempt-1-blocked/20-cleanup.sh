source /srv/vm/e16-capture/env.sh
cd $CK
echo "== hypervisor processes before"; pgrep -af cloud-hypervisor | grep -v pgrep || echo "(none)"
echo "== serve processes"; pgrep -af "overdrive serve" | grep -v pgrep || echo "(none)"
echo "== run-example.sh cleanup"; examples/node-local-volume/run-example.sh cleanup; echo "cleanup rc=$?"
echo "== residue: scopes"; ls /sys/fs/cgroup/overdrive.slice/workloads.slice | grep ^alloc- || echo "(none)"
echo "== residue: run dirs"; ls /run/overdrive/vm 2>&1
echo "== svm-e08 dir"; ls /srv/vm/overdrive-testing/svm-e08 2>&1
bash /srv/vm/e16-capture/snap.sh
