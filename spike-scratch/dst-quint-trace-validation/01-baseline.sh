#!/usr/bin/env bash
# Probe 01 baseline.
# Hypothesis:        quint 0.32 on the box can typecheck shared_guest.qnt, run a guest_conf named run with
#                    `quint test`, and `quint compile --target tlaplus` the guest_conf main; TLC is obtainable.
# Predicted outcome: all four succeed; test < 10 s; compile emits a TLA+ module; a tla2tools jar appears
#                    somewhere under ~/.quint or ~/.cache after a `quint verify --backend tlc`.
# Falsification:     any command exits nonzero, or no TLC jar can be located after a tlc-backed verify.
set -u
cd "$(dirname "$0")/../.."
SPEC=specs/quint/shared-guest-owner/shared_guest.qnt
OUT=spike-scratch/dst-quint-trace-validation/out/01
mkdir -p $OUT
t() { local s=$(date +%s.%N); "$@"; local rc=$?; echo "[time] $(echo "$(date +%s.%N) - $s" | bc) s rc=$rc :: $*"; }
t quint typecheck $SPEC
t quint test --main guest_conf --match happy_path_three_clients_share_one_guest $SPEC
t quint compile --target tlaplus --main guest_conf $SPEC --out $OUT/guest_conf.tla
ls -la $OUT; head -60 $OUT/guest_conf.tla
# a tlc-backed verify of a tiny invariant to make quint fetch TLC
t quint verify --backend tlc --main guest_conf --invariant I_OWNER_UNIQUE --max-steps 4 $SPEC
find / -name 'tla2tools*.jar' 2>/dev/null
ls -R ~/.quint | head -30
