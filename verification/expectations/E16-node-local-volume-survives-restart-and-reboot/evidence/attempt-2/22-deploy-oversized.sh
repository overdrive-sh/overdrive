source /srv/vm/e16-capture/attempt-2/env.sh
cd $CK
od deploy --detach examples/node-local-volume/volume-oversized.toml; echo "rc=$?"
