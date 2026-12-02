source /srv/vm/e16-capture/attempt-3/env.sh
date -u +%FT%TZ; echo "boot_id: $(cat /proc/sys/kernel/random/boot_id)"; uptime -s; uname -r; systemd-detect-virt; echo "detect-virt rc=$?"
echo "== /srv/vm mounted"; findmnt /srv/vm
echo "== preparation dir present"; ls -la /srv/vm/overdrive-testing/svm-e08
echo "== modules"; lsmod | grep -E "ovd_fwd|vhost_vsock|vsock_loopback"; cat /sys/module/ovd_fwd/version; systemctl is-active overdrive-ovd-fwd.service
echo "== processes (expect no serve, no cloud-hypervisor)"; pgrep -af "overdrive serve|^cloud-hypervisor "; echo "pgrep rc=$?"
echo "== lvs (volume present; Active column shows inactive after boot?)"; lvs -o lv_name,lv_path,lv_size,lv_active,lv_attr,devices overdrive; echo "lv count: $(lvs --noheadings overdrive | wc -l)"
echo "== vg autoactivation (blank = off)"; vgs -o vg_name,autoactivation overdrive
echo "== /dev/mapper"; ls -la /dev/mapper
echo "== dmsetup"; dmsetup info -c
echo "== vgs / pvs"; vgs overdrive; pvs
echo "== io controller"; cat /sys/fs/cgroup/cgroup.subtree_control
