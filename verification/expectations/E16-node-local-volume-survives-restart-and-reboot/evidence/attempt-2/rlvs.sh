lvs -o lv_name,lv_path,lv_size,lv_active,lv_attr,devices overdrive; echo "lvs rc=$?"
lvs --noheadings overdrive | wc -l
ls -la /dev/mapper
