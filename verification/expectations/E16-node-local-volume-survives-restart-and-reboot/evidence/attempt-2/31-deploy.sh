source /srv/vm/e16-capture/attempt-2/env.sh
cd $CK
od deploy --detach examples/service-kind-vm-workloads/service.toml; echo "rc=$?"
