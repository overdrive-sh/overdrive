// -*- mode: Bluespec; -*-
// One weakened rule per decision of the termination-history spec (../termination_history.qnt), each its own instance;
// the expected verdicts are in ../checks.toml.
//   D1  (recordInSeparateStep):        the record is a separate store step after the terminal row; a crash between them loses it.
//   D2  (mintSkips):                   the mint takes its ordinal from a counter of every ordinal issued, so an issue that never
//                                      yields a row leaves a gap and the derived count overshoots.
//   D3  (noEviction):                  the write does not evict beyond the bound.
//   D4  (completeBeforeRetire):        deletion completes without retiring the history.
//   D6  (refusalCountedAsTermination): a refused placement appends a termination record and an ended allocation.
//   D8  (mintOverPending):             the mint ignores a Pending current whose dispatch returned Err (the outstanding launch).
//   D9  (lateWriteCreates):            a terminal write over a retired (absent) row recreates the row and appends a record.
//   D10 (visibleFromPhysical):         a replica reads its physical record set (no floor, no newest-N cut).
module th_bugRecordInSeparateStep {
  import termination_history(OFF = Set("recordInSeparateStep"), REC = false, RET = 2, RETREF = 1, MAXORD = 4, MAXC = 2, MAXREF = 0,
    RETIRE = false, GOSSIP = false, TRACK = false).* from "../termination_history"
}
module th_bugMintSkips {
  import termination_history(OFF = Set("mintSkips"), REC = false, RET = 2, RETREF = 1, MAXORD = 4, MAXC = 2, MAXREF = 0,
    RETIRE = false, GOSSIP = false, TRACK = false).* from "../termination_history"
}
module th_bugNoEviction {
  import termination_history(OFF = Set("noEviction"), REC = false, RET = 2, RETREF = 1, MAXORD = 4, MAXC = 2, MAXREF = 0,
    RETIRE = false, GOSSIP = false, TRACK = false).* from "../termination_history"
}
module th_bugCompleteBeforeRetire {
  import termination_history(OFF = Set("completeBeforeRetire"), REC = false, RET = 2, RETREF = 1, MAXORD = 4, MAXC = 2, MAXREF = 0,
    RETIRE = false, GOSSIP = false, TRACK = false).* from "../termination_history"
}
module th_bugRefusalCountedAsTermination {
  import termination_history(OFF = Set("refusalCountedAsTermination"), REC = false, RET = 2, RETREF = 1, MAXORD = 3, MAXC = 1, MAXREF = 1,
    RETIRE = false, GOSSIP = false, TRACK = false).* from "../termination_history"
}
module th_bugMintOverPending {
  import termination_history(OFF = Set("mintOverPending"), REC = false, RET = 2, RETREF = 1, MAXORD = 4, MAXC = 2, MAXREF = 0,
    RETIRE = false, GOSSIP = false, TRACK = false).* from "../termination_history"
}
module th_bugLateWriteCreates {
  import termination_history(OFF = Set("lateWriteCreates"), REC = false, RET = 2, RETREF = 1, MAXORD = 4, MAXC = 2, MAXREF = 0,
    RETIRE = true, GOSSIP = false, TRACK = false).* from "../termination_history"
}
module th_bugVisibleFromPhysical {
  import termination_history(OFF = Set("visibleFromPhysical"), REC = false, RET = 1, RETREF = 1, MAXORD = 3, MAXC = 0, MAXREF = 0,
    RETIRE = false, GOSSIP = true, TRACK = true).* from "../termination_history"
}
