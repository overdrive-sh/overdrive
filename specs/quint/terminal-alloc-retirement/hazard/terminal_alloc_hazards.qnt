// -*- mode: Bluespec; -*-
// Teeth for terminal allocation retirement (../terminal_alloc.qnt): one hazard per decision D6-D10 (D11 rests on D10's).
// Expected verdicts are in ../checks.toml.

// D6: write_probe_result upserts, so a late probe write recreates a probe row for a retired id
module retire_bugLateProbeCreatesRow { import terminal_alloc(OFF = Set("probeUpsert"), REC = false, WIN = 2, SL = "store").* from "../terminal_alloc" }
// D7: the planner ignores the lease when choosing what to retire
module retire_bugRetireIgnoresLease { import terminal_alloc(OFF = Set("ignoreLease"), REC = false, WIN = 2, SL = "store").* from "../terminal_alloc" }
// D8: the planner keeps one row more than the retention window
module retire_bugWindowTooLarge { import terminal_alloc(OFF = Set("windowTooLarge"), REC = false, WIN = 2, SL = "store").* from "../terminal_alloc" }
// D9: ServiceLifecycle prunes its View against an Unread listing
module retire_bugPruneUngated { import terminal_alloc(OFF = Set("pruneUngated"), REC = false, WIN = 2, SL = "views").* from "../terminal_alloc" }
// D10: no RetiringAllocations stage; CompleteWorkloadDeletion is emitted before the rows are retired
module retire_bugCompleteBeforeRetire { import terminal_alloc(OFF = Set("completeBeforeRetire"), REC = false, WIN = 2, SL = "store").* from "../terminal_alloc" }
