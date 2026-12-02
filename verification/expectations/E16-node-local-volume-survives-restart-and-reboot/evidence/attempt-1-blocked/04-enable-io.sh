echo "BEFORE root subtree_control: $(cat /sys/fs/cgroup/cgroup.subtree_control)"
echo "+io" > /sys/fs/cgroup/cgroup.subtree_control; echo "write rc=$?"
echo "AFTER  root subtree_control: $(cat /sys/fs/cgroup/cgroup.subtree_control)"
echo "overdrive.slice controllers: $(cat /sys/fs/cgroup/overdrive.slice/cgroup.controllers)"
