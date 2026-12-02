source /srv/vm/e16-capture/env.sh
cd $CK
echo "== git rev-parse HEAD"; git rev-parse HEAD
echo "== git status --short"; git status --short
echo "== uname -r"; uname -r; uname -m
echo "== systemd-detect-virt"; systemd-detect-virt; echo "rc=$?"
echo "== lvs overdrive"; lvs overdrive; echo "== vgs"; vgs overdrive
echo "== lsmod"; lsmod | grep -E "ovd_fwd|vhost_vsock"
echo "== mounts"; findmnt /srv/vm
echo "== ls guest base"; ls -la /srv/vm/overdrive-testing
echo "== keyctl"; command -v keyctl
echo "== ls /srv/vm/overdrive-testing/svm-e08"; ls -la /srv/vm/overdrive-testing/svm-e08 2>&1
echo "== binary before build"; ls -la --time-style=full-iso target/debug/overdrive
