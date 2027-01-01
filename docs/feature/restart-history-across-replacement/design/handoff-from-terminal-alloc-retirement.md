# Handoff from terminal-alloc-retirement to restart-history-across-replacement

Delivery order. Retirement deletes superseded allocation rows. It cannot land until restart-history delivers two slices:
- Termination records (D1, D2, D5: ADR-0427, 0428, 0432), appended in the same mutation as a row's first terminal write.
- Incarnation identity (D4, D11: ADR-0431, 0437), including incarnation stamped on every allocation row.
Deliver those two slices first. Until they exist a retired row's end cause and restart count are lost. Retirement's own test reads restart-history's record accessors, so it cannot compile before the records exist.

One clause in retire_workload_history(workload_id, below). In the same single mutation it must also remove every retired-SVID-failures cell of the workload whose incarnation is below `below`. The cells live in the new row family observation_workload_retired_svid_issue_failures, keyed workload_id || 0x00 || incarnation (u64 BE) || node_id || 0x00 (the shape of the placement-refusal tally cell). Terminal-alloc-retirement adds the table and the clause in its own DELIVER step. Restart-history only keeps the method's postcondition open to a third family, and keeps the method called by completion after the head transaction and by the boot step.

Write basis (ruling 5, Y2). Terminal-alloc-retirement owns and lands WriteBasis { Create | Supersede } on write_alloc_lifecycle before its first row deletion (ADR-0434, accepted). "An absent superseded row reads as a first write" stays exact until then. Once rows can be deleted, a retried exit write under D13/R27 arrives as Supersede and does nothing over a retired row; without the basis it would append a duplicate termination record. Use Supersede for the observer's retained end write.

The incarnation floor is removed (X3). ADR-0420 removes alloc_floor from the workload head in place; a redeployed workload issues ordinal 1. Both features change the head in place, so whichever lands second regenerates the head fixtures. Keep incarnation on the head.

View pruning. WorkloadLifecycle and ServiceLifecycle drop every per-allocation View entry for allocations hydration no longer returns. probe_kill_emissions is rebuilt each evaluation and needs no prune. Any new per-allocation View collection must be keyed by AllocationId so the same retain covers it. Whichever feature lands second updates the list of collections.

No impact on R16, R24 or the intents. Retirement touches no intent key and never retires a Pending row. This holds as long as retirement never becomes the thing that clears an intent.
