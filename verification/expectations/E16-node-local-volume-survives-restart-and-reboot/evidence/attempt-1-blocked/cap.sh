#!/usr/bin/env bash
# cap.sh NAME CMD... : append-only capture. Writes /srv/vm/e16-capture/NAME.{cmd,out,exit,start,end}; never overwrites.
D=/srv/vm/e16-capture; n="$1"; shift
[[ -e $D/$n.cmd ]] && { echo "exists: $n" >&2; exit 3; }
printf "%s\n" "$*" > $D/$n.cmd; date -u +%FT%TZ > $D/$n.start
"$@" > $D/$n.out 2>&1; rc=$?
echo $rc > $D/$n.exit; date -u +%FT%TZ > $D/$n.end; exit $rc
