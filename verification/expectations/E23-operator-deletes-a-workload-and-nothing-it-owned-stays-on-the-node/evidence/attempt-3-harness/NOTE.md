Attempt 3 (run 20261224T232807.370643159Z-4007166, metal run 277a6391ce4b42f1c4ec1a37): 29 of the 30 checks in checks.tsv OBSERVED (26 of the 27 capture checks and the 3 cleanup checks);
one check, N.after-serve-restart, was NOT_OBSERVED. Cause: a capture bug. After the serve restart `describe volume-notes` lists the earlier Terminated
allocation (alloc-volume-notes-0) before the relaunched Running one (alloc-volume-notes-1); the runner's poll read the first row, so it never saw "Running". The evidence
itself (D9-neighbour-ready-after-restart.out) shows alloc-volume-notes-1 Running, "Replicas (desired/running): 1/1", VIP 10.96.0.2 and the readiness probe last=pass.
The runner's alloc parsing was corrected (the Running row, and the LAST readiness line) and the capture re-run as attempt 4. Attempt 3 is kept whole.
Also recorded here: in attempt 3 the first poll after the restart (D6-wait-deleted-after-restart.poll line 1, 23:28:45.685Z) was `rc=1 control plane returned HTTP 404:
not_found (workloads/retire-volume)`, 85 ms after the head's deleted_at (45.600Z); the next poll, 1.1 s later, answered the Deleted line. The old runner reported the first
successful answer as "first post-restart answer", which hid the 404; the runner now reports the first poll.
