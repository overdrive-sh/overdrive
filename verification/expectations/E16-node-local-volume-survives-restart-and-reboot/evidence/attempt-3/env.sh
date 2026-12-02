export HOME=/home/ubuntu PATH=/home/ubuntu/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export CK=/home/ubuntu/overdrive-worktrees/9d340a8ca57d5ca89b626cece0d62d03770aa9cd213856dc63ec27e31d3a81cc
export OVERDRIVE_CONFIG_DIR=/srv/vm/overdrive-testing/svm-e08/config
export A=/srv/vm/e16-capture/attempt-3
od() { "$CK/target/debug/overdrive" "$@"; }
