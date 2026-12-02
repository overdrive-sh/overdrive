bash -c source /srv/vm/e16-capture/env.sh; cd $CK; bash /srv/vm/e16-capture/snap.sh; ls /sys/fs/cgroup/overdrive.slice/workloads.slice 2>&1; ls /run/overdrive/vm 2>&1; nft list tables 2>&1
