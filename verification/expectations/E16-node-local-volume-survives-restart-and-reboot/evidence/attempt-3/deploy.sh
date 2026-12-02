source /srv/vm/e16-capture/attempt-3/env.sh
cd $CK
od deploy --detach "$1"; echo "rc=$?"
