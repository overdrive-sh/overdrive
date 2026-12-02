source /srv/vm/e16-capture/attempt-3/env.sh
date -u +%FT%TZ; echo "boot_id: $(cat /proc/sys/kernel/random/boot_id)"; uptime -s; uname -r
echo "== serve process"; pgrep -af "overdrive serve" | cut -c1-200
echo "== cloud-hypervisor"; pgrep -af "^cloud-hypervisor " | cut -c1-120
echo "== describe volume-notes"; timeout 15 "$CK/target/debug/overdrive" workload describe volume-notes
echo "== lvs"; lvs -o lv_name,lv_size,lv_active,lv_attr,devices overdrive; echo "lv count: $(lvs --noheadings overdrive | wc -l)"
echo "== dmsetup"; dmsetup info -c
echo "== prep dir"; ls -la /srv/vm/overdrive-testing/svm-e08
echo "== mount"; findmnt /srv/vm
echo "== ovd_fwd"; cat /sys/module/ovd_fwd/version
echo "== notes written so far: seq=1,2 host-read at 29-hostread + seq=3 (third start, alloc-volume-notes-2); a running VMM holds the device so no host read is possible now"
echo "== serve log: fail-stop/mismatch lines (expect 0): $(grep -a -c -E "fail-stop|postcondition mismatch|bounded recovery|RecoveryDeadline" /srv/vm/e16-capture/attempt-3/04-serve-1.out)"
sync
