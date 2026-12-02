source /srv/vm/e16-capture/attempt-2/env.sh
dev=$(lvs --noheadings -o lv_path overdrive | sed "s/^ *//" | head -1); echo "device: $dev -> $(readlink -f $dev)"; date -u +%FT%TZ
echo "== holders: cloud-hypervisor processes (expect none)"; pgrep -af "^cloud-hypervisor "; echo "pgrep rc=$?"
echo "== fuser (expect none)"; fuser -v "$dev" 2>&1; echo "fuser rc=$?"
echo "== dmsetup Open count (expect 0)"; dmsetup info -c --noheadings -o name,open
echo "== O_DIRECT read via python3 (aligned mmap buffer)"
python3 -I /srv/vm/e16-capture/attempt-2/hostread2.py "$dev"; echo "py rc=$?"
echo "== (for the record) dd iflag=direct bs=512 count=16 with uutils dd"
dd --version | head -1
dd if="$dev" iflag=direct bs=512 count=16 status=none | tr -d "\000"; echo "dd rc=${PIPESTATUS[0]}"
