source /srv/vm/e16-capture/attempt-3/env.sh
lvs -o lv_name,lv_path,lv_size,lv_active,lv_attr,devices overdrive; echo "lvs rc=$?"; echo "lv count: $(lvs --noheadings overdrive | wc -l)"
echo "== /dev/mapper"; ls -la /dev/mapper
