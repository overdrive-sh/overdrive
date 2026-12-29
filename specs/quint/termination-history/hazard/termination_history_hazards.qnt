// -*- mode: Bluespec; -*-
// One weakened rule per decision of the termination-history spec (../termination_history.qnt), each its own instance;
// the expected verdicts are in ../checks.toml.
//   D1 (recordInSeparateStep): the record is a separate store step after the terminal row; a crash between them loses it.
//   D2 (mintSkips):            the mint takes its ordinal from a counter of every ordinal issued, so an issue that never
//                              yields a row leaves a gap and the derived count overshoots.
//   D2 (countFromRetained):    the count is the number of retained records (the rejected alternative of ADR-0428).
//   D3 (noEviction):           the write does not evict beyond the bound.
//   D4 (completeBeforeRetire): deletion completes without retiring the history.
module th_bugRecordInSeparateStep {
  import termination_history(OFF = Set("recordInSeparateStep"), REC = false, RET = 2, MAXORD = 4, MAXC = 2).* from "../termination_history"
}
module th_bugMintSkips {
  import termination_history(OFF = Set("mintSkips"), REC = false, RET = 2, MAXORD = 4, MAXC = 2).* from "../termination_history"
}
module th_bugCountFromRetained {
  import termination_history(OFF = Set("countFromRetained"), REC = false, RET = 2, MAXORD = 4, MAXC = 2).* from "../termination_history"
}
module th_bugNoEviction {
  import termination_history(OFF = Set("noEviction"), REC = false, RET = 2, MAXORD = 4, MAXC = 2).* from "../termination_history"
}
module th_bugCompleteBeforeRetire {
  import termination_history(OFF = Set("completeBeforeRetire"), REC = false, RET = 2, MAXORD = 4, MAXC = 2).* from "../termination_history"
}
