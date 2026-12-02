# snap.sh : prints pool state + time
source /srv/vm/e16-capture/env.sh
date -u +%FT%TZ
echo "== lvs overdrive"; lvs -o lv_name,lv_path,lv_size,lv_active overdrive
echo "== LV count: $(lvs --noheadings overdrive | wc -l)"
