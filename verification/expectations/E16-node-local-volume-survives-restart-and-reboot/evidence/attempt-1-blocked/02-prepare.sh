source /srv/vm/e16-capture/env.sh
cd $CK
examples/node-local-volume/run-example.sh prepare
echo "prepare rc=$?"
ls -laR /srv/vm/overdrive-testing/svm-e08 | head -50
