// -*- mode: Bluespec; -*-
// One weakened rule per decision of the termination-history spec (../termination_history.qnt), each its own instance;
// the expected verdicts are in ../checks.toml.
//   D1  (recordInSeparateStep):        the record is a separate store step after the terminal row; a crash between them loses it.
//   D2  (mintSkips):                   the mint takes its ordinal from a counter of every ordinal issued, so an issue that never
//                                      yields a row leaves a gap and the derived count overshoots.
//   D3  (noEviction):                  the write does not evict beyond the bound.
//   D4  (deleteBeforeTransaction):     the previous order: the history is deleted while the head is still Deleting, then the head
//                                      transaction; the Deleting workload shows a history missing records it had.
//   D6  (refusalCountedAsTermination): a refused placement appends a termination record and an ended allocation.
//   D8  (mintOverPending):             the mint ignores a Pending current whose dispatch returned Err (the outstanding launch).
//   D10/D11 (visibleFromPhysical):     a reader decides visibility from the physical record set (no incarnation identity, no
//                                      newest-N cut): after the head transaction, before the reclaim, the finished incarnation's
//                                      history shows. D10 and D11 share this one hazard.
//   D14 (noLostExecutionEnd):          nothing ends a Running row whose execution no longer exists: ReclaimLost is disabled, so a
//                                      fail-closed helper's failed end write leaves the row Running for good (liveness).
//   D15 (reclaimIgnoresRecordedEnd):   the reclamation of a lost execution writes the platform cause whatever the stopper recorded.
module th_bugRecordInSeparateStep {
  import termination_history(OFF = Set("recordInSeparateStep"), REC = false, RET = 2, MAXORD = 4, MAXC = 2, MAXREF = 0, MAXREC = 4, MAXINC = 2).* from "../termination_history"
}
module th_bugMintSkips {
  import termination_history(OFF = Set("mintSkips"), REC = false, RET = 2, MAXORD = 4, MAXC = 2, MAXREF = 0, MAXREC = 4, MAXINC = 2).* from "../termination_history"
}
module th_bugNoEviction {
  import termination_history(OFF = Set("noEviction"), REC = false, RET = 2, MAXORD = 4, MAXC = 2, MAXREF = 0, MAXREC = 4, MAXINC = 2).* from "../termination_history"
}
module th_bugDeleteBeforeTransaction {
  import termination_history(OFF = Set("deleteBeforeTransaction"), REC = false, RET = 2, MAXORD = 3, MAXC = 1, MAXREF = 1, MAXREC = 4, MAXINC = 2).* from "../termination_history"
}
module th_bugRefusalCountedAsTermination {
  import termination_history(OFF = Set("refusalCountedAsTermination"), REC = false, RET = 2, MAXORD = 3, MAXC = 1, MAXREF = 1, MAXREC = 4, MAXINC = 2).* from "../termination_history"
}
module th_bugMintOverPending {
  import termination_history(OFF = Set("mintOverPending"), REC = false, RET = 2, MAXORD = 4, MAXC = 2, MAXREF = 0, MAXREC = 4, MAXINC = 2).* from "../termination_history"
}
module th_bugVisibleFromPhysical {
  import termination_history(OFF = Set("visibleFromPhysical"), REC = false, RET = 1, MAXORD = 2, MAXC = 0, MAXREF = 0, MAXREC = 4, MAXINC = 2).* from "../termination_history"
}
module th_bugNoLostExecutionEnd {
  import termination_history(OFF = Set("noLostExecutionEnd"), REC = false, RET = 1, MAXORD = 2, MAXC = 1, MAXREF = 0, MAXREC = 4, MAXINC = 2).* from "../termination_history"
}
module th_bugReclaimIgnoresRecordedEnd {
  import termination_history(OFF = Set("reclaimIgnoresRecordedEnd"), REC = false, RET = 2, MAXORD = 2, MAXC = 1, MAXREF = 0, MAXREC = 4, MAXINC = 2).* from "../termination_history"
}
