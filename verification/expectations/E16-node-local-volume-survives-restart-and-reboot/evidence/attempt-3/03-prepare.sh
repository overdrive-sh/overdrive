source /srv/vm/e16-capture/attempt-3/env.sh
cd $CK
date -u +%FT%TZ
examples/node-local-volume/run-example.sh prepare
echo "prepare rc=$?"
ls -laR /srv/vm/overdrive-testing/svm-e08 | head -40
