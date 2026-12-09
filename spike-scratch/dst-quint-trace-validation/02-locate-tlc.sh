#!/usr/bin/env bash
# Probe 02: where is Apalache/TLC on the box, and what does a compiled TLA+ file look like?
# Hypothesis: TLC 2.19 ships inside the Apalache distribution quint uses; direct `java -cp <jar> tlc2.TLC` works.
# Predicted: a jar (apalache*.jar) contains tlc2/TLC.class; the compiled .tla needs a generated .cfg to run.
# Falsification: no jar with tlc2.TLC found.
set -u
cd "$(dirname "$0")/../.."
find / \( -name 'apalache*' -o -name 'tla2*' \) -not -path '/proc/*' -not -path '*/overdrive-worktrees/*' 2>/dev/null | head -20
ls -la /tmp | head -30
which apalache-mc 2>&1
ls -la spike-scratch/dst-quint-trace-validation/out/01/ 2>&1
