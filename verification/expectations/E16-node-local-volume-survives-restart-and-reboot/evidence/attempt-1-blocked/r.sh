#!/usr/bin/env bash
# r.sh NAME "shell command" : runs as root with env, capture via cap.sh (append-only)
n="$1"; c="$2"
exec sudo -n /srv/vm/e16-capture/cap.sh "$n" bash -c "source /srv/vm/e16-capture/env.sh; cd \$CK; $c"
