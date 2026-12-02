# notes.sh : host direct-I/O read of the sole volume device; records holders first
source /srv/vm/e16-capture/env.sh
date -u +%FT%TZ
dev=$(lvs --noheadings -o lv_path overdrive | sed "s/^ *//" | head -1)
echo "device: $dev  (LV count: $(lvs --noheadings overdrive | wc -l))"
lvs -o lv_name,lv_path,lv_size,lv_active overdrive
echo "== cloud-hypervisor processes (expect none):"; pgrep -a cloud-hypervisor || echo "(none)"
echo "== fuser on device (expect none):"; fuser -v "$dev" 2>&1 || echo "(no holder)"
echo "== readlink -f"; readlink -f "$dev"
echo "== dd if=$dev iflag=direct bs=512 count=16"
dd if="$dev" iflag=direct bs=512 count=16 status=none | tr -d "\000"
echo
echo "== first-sector sha256 (direct I/O)"; dd if="$dev" iflag=direct bs=512 count=1 status=none | sha256sum
echo "== first sector as text"; dd if="$dev" iflag=direct bs=512 count=1 status=none | tr -d "\000"
echo
echo "== note count: $(dd if="$dev" iflag=direct bs=512 count=16 status=none | tr -d "\000" | grep -c "^OVD-VOLUME-NOTE ")"
