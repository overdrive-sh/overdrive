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
//   D13 (observerSkipsStopExit):      the observer consumes the exit of a destroyed ordinal with a standing intent and writes
//                                      nothing (the exit is suppressed because a stop was requested): the row stays Running and
//                                      only the lost-execution rule ends it, as "lost".
//   D14 (destroyBeforeIntent):         the destroying effects run with no stop intent standing (the destroy precedes the record):
//                                      a destroyed execution has no intent, and a crash before the record leaves a cause-less end.
//   D15 (exitUnderIntentIsTheStop):    the join classes every exit under a standing intent as the intent: a crash during a stop is
//                                      recorded as the stop.
//   D16 (surfaceDecidesTheEnd):        the end is decided by the presence of a surface (the rule ADR-0442 replaces): EndBy reclaim does
//                                      not read `gone` and ReclaimLost is enabled only for an ordinal with no surface. A destroyed
//                                      execution with a leftover surface is recorded as a platform kill (PlatformIntentNamesLiveExecution)
//                                      and is never ended as lost (L_LOST_ENDED).
//   D17 (noOwedCompletion):            a standing intent is not owed its completion under workload intent Run: after a crash that
//                                      loses the emitted stop, nothing re-plans it (liveness).
//   D20 (withdrawIsBareClear):         the probe-kill withdrawal is a bare clear of the key: it ignores the commit state, so it
//                                      clears a Committed intent after a partial destruction and leaves a held slot over a Running
//                                      row with no intent. (R29, R30 are clauses of D20: the two runs OperatorStopSupersedes-
//                                      RecordedProbeIntent and DeletingWorkloadCompletesOverRecordedProbeIntent carry their teeth.)
//   D15 / X-1 (joinTrustsGuestClaim):  the join trusts the guest's claim of delivery without the host's stop mark: a workload that
//                                      crashes before the host's stop reached it and claims delivery is recorded as the stop's
//                                      explained end (CrashNeverLaunderedAsStop).
//   D19 (clearBeforeRow):              the writer of the ended row clears the intent key before its row is durable (clear first,
//                                      row second): a row write that then fails has already lost the intent, and the end carries
//                                      no intent although the intent destroyed the execution (EndCarriesDestroyingIntent).
//   (D16's second property check, th-hazard-platform-intent-over-gone-execution, reads PlatformIntentNamesLiveExecution on the
//   th_bugSurfaceDecidesTheEnd main: the same hazard, a second property.)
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
module th_bugObserverSkipsStopExit {
  import termination_history(OFF = Set("observerSkipsStopExit"), REC = false, RET = 1, MAXORD = 2, MAXC = 0, MAXREF = 0, MAXREC = 2, MAXINC = 2).* from "../termination_history"
}
module th_bugDestroyBeforeIntent {
  import termination_history(OFF = Set("destroyBeforeIntent"), REC = false, RET = 1, MAXORD = 2, MAXC = 0, MAXREF = 0, MAXREC = 2, MAXINC = 2).* from "../termination_history"
}
module th_bugExitUnderIntentIsTheStop {
  import termination_history(OFF = Set("exitUnderIntentIsTheStop"), REC = false, RET = 1, MAXORD = 2, MAXC = 0, MAXREF = 0, MAXREC = 2, MAXINC = 2).* from "../termination_history"
}
module th_bugSurfaceDecidesTheEnd {
  import termination_history(OFF = Set("surfaceDecidesTheEnd"), REC = false, RET = 1, MAXORD = 2, MAXC = 1, MAXREF = 0, MAXREC = 2, MAXINC = 2).* from "../termination_history"
}
module th_bugNoOwedCompletion {
  import termination_history(OFF = Set("noOwedCompletion"), REC = false, RET = 1, MAXORD = 2, MAXC = 1, MAXREF = 0, MAXREC = 2, MAXINC = 2).* from "../termination_history"
}
module th_bugWithdrawIsBareClear {
  import termination_history(OFF = Set("withdrawIsBareClear"), REC = false, RET = 1, MAXORD = 2, MAXC = 1, MAXREF = 0, MAXREC = 2, MAXINC = 2).* from "../termination_history"
}
module th_bugJoinTrustsGuestClaim {
  import termination_history(OFF = Set("joinTrustsGuestClaim"), REC = false, RET = 1, MAXORD = 2, MAXC = 0, MAXREF = 0, MAXREC = 2, MAXINC = 2).* from "../termination_history"
}
module th_bugClearBeforeRow {
  import termination_history(OFF = Set("clearBeforeRow"), REC = false, RET = 1, MAXORD = 2, MAXC = 1, MAXREF = 0, MAXREC = 2, MAXINC = 2).* from "../termination_history"
}
