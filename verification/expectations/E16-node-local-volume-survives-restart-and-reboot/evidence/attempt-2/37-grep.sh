cd /srv/vm/e16-capture/attempt-2
echo "lines containing ovd-volume: $(grep -c ovd-volume 36-chv-samples.raw)"
echo "disk portion of a sampled line:"; grep -m1 -o -- "--disk .*--serial" 36-chv-samples.raw
