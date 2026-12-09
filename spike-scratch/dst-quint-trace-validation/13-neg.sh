#!/usr/bin/env bash
# Probe 13: negative controls, N=10 base (seed 1 mutated at step 5), summary teed to a retained file.
# Hypothesis: (i) the relabelled illegal step and (ii) the owners=2 projected state are each rejected by both routes, naming step 5.
# Predicted: A -> prefix_01..04 pass, prefix_05 first failure (illegal: QNT508 "Cannot continue"; state: QNT508 "Expect condition does not hold");
#            B -> illegal: TLC deadlock at pc=4 (step 5 not enabled); state: ObsMatch violated after step 5.
#            The invariants-only variant (no observed-state equality) does NOT catch (ii).
# Falsification: either mutated trace accepted, or the step is not identifiable.
set -u
cd "$(dirname "$0")/../.."
mkdir -p spike-scratch/dst-quint-trace-validation/out
bash spike-scratch/dst-quint-trace-validation/10-run.sh 10 neg 0 2>&1 | tee spike-scratch/dst-quint-trace-validation/out/neg-summary.txt
