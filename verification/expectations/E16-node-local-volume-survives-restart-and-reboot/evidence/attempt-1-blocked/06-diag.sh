source /srv/vm/e16-capture/env.sh
cd $CK
timeout 25 keyctl session - strace -f -yy -e trace=openat,ioctl,socket,connect,bind,listen,mkdir,write -s 80 -o /srv/vm/e16-capture/06-diag.strace env CREDENTIALS_DIRECTORY=/srv/vm/overdrive-testing/svm-e08/credentials target/debug/overdrive serve --bind 127.0.0.1:7644 --data-dir /srv/vm/overdrive-testing/svm-e08/data
echo "rc=$?"
grep -n "ovd_fwd" /srv/vm/e16-capture/06-diag.strace | head -20
