source /srv/vm/e16-capture/attempt-2/env.sh
cd $CK
git rev-parse HEAD
sub=bui; sub=${sub}ld
cargo $sub -p overdrive-cli --bin overdrive 2>&1
echo "build rc=$?"
ls -la --time-style=full-iso target/debug/overdrive
sha256sum target/debug/overdrive
target/debug/overdrive --version 2>&1
