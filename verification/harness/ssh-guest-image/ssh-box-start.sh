#!/bin/sh
# Guest-side start command of the E19-E22 sshd image: the one process the
# overdrive guest init runs (PID 1 is overdrive-init). It mounts devpts, because
# the guest init mounts proc, sysfs and devtmpfs but not devpts, and then
# replaces itself with sshd in the foreground, logging to the console.
set -eu
/bin/mkdir -p /dev/pts /run/sshd /var/empty
/bin/mount -t devpts -o gid=5,mode=620,ptmxmode=666 devpts /dev/pts
/bin/ln -sf pts/ptmx /dev/ptmx
/bin/mkdir -p /work
echo "ssh-box-start: devpts mounted, starting sshd"
exec /usr/sbin/sshd -D -e
