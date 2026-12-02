source /srv/vm/e16-capture/attempt-3/env.sh
for i in $(seq 1 240); do echo "$(date -u +%FT%T.%3NZ) $(lvs --noheadings -o lv_name,lv_attr overdrive 2>&1 | tr -s ' ' | tr '\n' ';')"; sleep 0.5; done
