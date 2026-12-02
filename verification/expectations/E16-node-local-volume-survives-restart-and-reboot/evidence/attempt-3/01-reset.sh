echo "== before"; lvs -o lv_name,lv_size,lv_active,lv_attr overdrive; ls -la /dev/mapper
echo "== lvremove (owner-approved pre-capture reset, NOT part of the claim)"
lvremove -y overdrive/ovd-b360d226078cd1bdec4c03f2945a0930; echo "lvremove rc=$?"
echo "== after"; lvs -o lv_name,lv_size,lv_active,lv_attr overdrive; echo "lvs rc=$?"; echo "lv count: $(lvs --noheadings overdrive | wc -l)"
vgs overdrive; ls -la /dev/mapper; echo "overdrive-* nodes: $(ls /dev/mapper | grep -c '^overdrive-')"
