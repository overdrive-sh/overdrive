bash -c pgrep -af "^cloud-hypervisor " | grep -o -- "--disk .*serial=ovd-volume"
