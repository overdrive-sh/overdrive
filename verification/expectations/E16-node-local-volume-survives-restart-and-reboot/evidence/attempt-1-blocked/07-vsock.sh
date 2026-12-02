echo "BEFORE: $(lsmod | grep -c vsock_loopback) vsock_loopback loaded"
modprobe -v vsock_loopback; echo "modprobe rc=$?"
lsmod | grep vsock
