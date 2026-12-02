source /srv/vm/e16-capture/attempt-3/env.sh
cd $CK
date -u +%FT%TZ; echo "boot_id: $(cat /proc/sys/kernel/random/boot_id)"; uptime -s
echo "== git rev-parse HEAD (box)"; git rev-parse HEAD
echo "== git status (box)"; git status --short | head -40
echo "== uname -r"; uname -r; uname -m
echo "== systemd-detect-virt"; systemd-detect-virt; echo "rc=$?"
echo "== lvs overdrive"; lvs -o lv_name,lv_size,lv_active,lv_attr overdrive; echo "lvs rc=$?"; vgs overdrive
echo "== autoactivation flag on VG"; vgs -o vg_name,autoactivation overdrive 2>&1; lvs -o lv_name,lv_autoactivation overdrive 2>&1
echo "== /dev/mapper"; ls -la /dev/mapper
echo "== processes"; pgrep -a "overdrive|cloud-hyp"; echo "pgrep rc=$?"
echo "== lsmod"; lsmod | grep -E "ovd_fwd|vhost_vsock|vsock_loopback"; cat /sys/module/ovd_fwd/version
echo "== mount"; findmnt /srv/vm
echo "== lvm.conf auto_activation"; grep -rn auto_activation /etc/lvm/ 2>&1 | head
echo "== svm-e08"; ls -la /srv/vm/overdrive-testing/ /srv/vm/overdrive-testing/svm-e08 2>&1
echo "== keyctl"; command -v keyctl
