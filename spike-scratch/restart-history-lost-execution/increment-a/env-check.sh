#!/usr/bin/env bash
set -uo pipefail
echo "uname_r=$(uname -r)"
ls /srv/vm/overdrive-testing/rootfs-stage /srv/vm/overdrive-testing/rootfs-stage/bin /srv/vm/overdrive-testing/rootfs-stage/sbin 2>&1 | head -80
xfs_info /srv/vm 2>&1 | grep -i reflink
echo "RUN_ID=${OVERDRIVE_METAL_RUN_ID:-none}"; ls -ld /srv/vm/metal /srv/vm/metal/* 2>&1 | head
ls -R /sys/fs/cgroup/overdrive.slice 2>&1 | head -5
id
