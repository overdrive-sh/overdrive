echo "scope procs: $(cat /sys/fs/cgroup/overdrive.slice/workloads.slice/alloc-volume-notes-1.scope/cgroup.procs | wc -l)"
rmdir /sys/fs/cgroup/overdrive.slice/workloads.slice/alloc-volume-notes-1.scope; echo "rmdir scope rc=$?"
rm -rf /run/overdrive/vm/alloc-volume-notes-1; echo "rm run dir rc=$?"
lvs -o lv_name,lv_active overdrive
lvremove -f overdrive; echo "lvremove rc=$?"
lvs overdrive; vgs overdrive
ls /sys/fs/cgroup/overdrive.slice/workloads.slice | grep ^alloc- || echo "(no alloc scopes)"
ls /run/overdrive/vm
