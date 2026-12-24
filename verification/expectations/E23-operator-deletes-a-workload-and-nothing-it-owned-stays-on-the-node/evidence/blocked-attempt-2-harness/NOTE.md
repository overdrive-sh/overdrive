Attempt 2 (run 20261224T225803.118763509Z-3844405, metal run 7d970e06d65dc8affa633245): the capture ran to the end but no workload ever
started: every allocation of every workload went Failed within milliseconds with
`Cloud Hypervisor exited ... Path "/run/overdrive/vm/alloc-<id>-<n>" provided in landlock-rules does not exist`
(runs/.../S2-neighbour-ready.out). The delete verb itself worked on those Failed workloads (A.2, A.3, B.3, B.4, D.1-D.3, E.1 observed), but
every check that needs a Running workload was NOT_OBSERVED, so this attempt carries no verdict on the claim.

Cause (read-only inspection after the run): /run/overdrive and /run/overdrive/vm were mode 0750 root:root; the VMM runs as the unprivileged
uid ovdvmm (999), which cannot traverse them, so Cloud Hypervisor's landlock-rule path check fails. /run/overdrive already existed, empty,
before the run (runs/20261224T224518.735528419Z-3790219/00-baseline-snapshot.out); the runner's umask was not recorded (it now is, 00-platform).
Classification: a capture-environment defect (the runner let serve inherit the metal run's restrictive modes), not evidence of a product
defect in the delete path. Attempt 3 gives serve the appliance's environment (umask 022, directories 0755) and records it (02b-run-dir-appliance-modes).
Observation for the reviewer, not a claim: serve creates /run/overdrive/vm with the ambient umask and does not make it VMM-traversable.
