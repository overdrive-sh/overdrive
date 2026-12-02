source /srv/vm/e16-capture/attempt-2/env.sh
cd $CK
date -u +%FT%TZ
exec examples/node-local-volume/run-example.sh serve
