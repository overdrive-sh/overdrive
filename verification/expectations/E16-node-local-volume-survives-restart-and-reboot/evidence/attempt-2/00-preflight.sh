source /srv/vm/e16-capture/attempt-2/env.sh
cd $CK
echo "== git rev-parse HEAD"; git rev-parse HEAD
echo "== uname -r"; uname -r; uname -m
echo "== systemd-detect-virt"; systemd-detect-virt; echo "rc=$?"
echo "== lvs overdrive"; lvs overdrive; echo "lvs rc=$?"; echo "== vgs"; vgs overdrive
echo "== /dev/mapper"; ls -la /dev/mapper
echo "== processes"; pgrep -a "overdrive|cloud-hyp"; echo "pgrep rc=$?"
echo "== lsmod"; lsmod | grep -E "ovd_fwd|vhost_vsock|vsock_loopback"
echo "== ovd_fwd version"; cat /sys/module/ovd_fwd/version
echo "== io controller"; cat /sys/fs/cgroup/cgroup.subtree_control
echo "== mount"; findmnt /srv/vm
echo "== pool partition"; lsblk -o NAME,LABEL,PARTLABEL,SIZE,FSTYPE
echo "== guest base"; ls -la /srv/vm/overdrive-testing
echo "== keyctl"; command -v keyctl
echo "== svm-e08"; ls -la /srv/vm/overdrive-testing/svm-e08 2>&1
echo "== ovd-fwd unit"; systemctl is-active overdrive-ovd-fwd.service
