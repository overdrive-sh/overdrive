#!/usr/bin/env bash
# Probe 12: Route A batch scaling.
# Hypothesis: `quint test` evaluation time is linear in the number of generated runs (~0.1 s/trace as at N=10).
# Predicted: N=25 -> ~2.5 s eval, N=50 -> ~5 s eval.  (Probe 10 measured 71.6 s for N=100 = 0.72 s/trace: superlinear,
#            or host contention from other workspaces.)
# Falsification: eval per trace grows with N (not linear), or N=100 re-measured is ~10 s.
set -u
cd "$(dirname "$0")/../.."
for n in 10 25 50 100 100; do
  bash spike-scratch/dst-quint-trace-validation/10-run.sh $n Abatch 0 > /tmp/scaling_$n.out 2>&1
  echo "N=$n :: $(grep 'Route A batch' /tmp/scaling_$n.out) :: $(grep 'passing' /tmp/scaling_$n.out)"
done
echo "load: $(cat /proc/loadavg)"
