// One weakened rule for each protocol decision modeled here, P2 and P5.
module runner_bugOrdinaryExclusive {
  import runner_protocol(OFF = Set("ordinaryExclusive"), REC = false).* from "../runner_protocol"
}
module runner_bugCollectAtTerminal {
  import runner_protocol(OFF = Set("collectAtTerminal"), REC = false).* from "../runner_protocol"
}
// MAINT-DEADLINE off: the maintainer's wait has no deadline, so a selected command that never
// ends holds the shared barrier and the maintainer waits for ever.
module runner_bugNoMaintDeadline {
  import runner_protocol(OFF = Set("noMaintDeadline"), REC = false).* from "../runner_protocol"
}
