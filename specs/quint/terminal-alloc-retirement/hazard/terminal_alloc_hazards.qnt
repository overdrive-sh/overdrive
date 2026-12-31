// -*- mode: Bluespec; -*-
// One weakened rule per decision of terminal_alloc.qnt (../terminal_alloc.qnt), each its own instance; the expected
// verdicts are in ../checks.toml. D8 (floor removed) has no hazard of its own: it rests on D7's.
//   D4 ADR-0415 (lateProbeCreatesRow):   write_probe_result upserts: a probe write for an absent alloc row creates a probe row
//   D5 ADR-0434 (supersedeCreatesRow):   a Supersede write over an absent row creates the row
//   D3 ADR-0416 (retireIgnoresHolder):   the planner names rows that hold a lease or a scope
//   D2 ADR-0417 (retireCountBasis):      the settled count basis (proposed revision R1, README) is not retained
//   D6 ADR-0418 (pruneHydratedKey):      ServiceLifecycle drops the dedup marker of an allocation that is still hydrated and live
//   D7 ADR-0419 (completeBeforeRetire):  no RetiringAllocations stage: CompleteWorkloadDeletion before the rows are retired
//   D8 ADR-0420: same main (no completion stage, so rows of the deleted incarnation survive a redeclare), invariant OrdinalNeverRegresses
module tar_bugLateProbeCreatesRow { import terminal_alloc(OFF = Set("lateProbeCreatesRow"), REC = false, NI = 3, MAXORD = 3).* from "../terminal_alloc" }
module tar_bugSupersedeCreatesRow { import terminal_alloc(OFF = Set("supersedeCreatesRow"), REC = false, NI = 3, MAXORD = 3).* from "../terminal_alloc" }
module tar_bugRetireIgnoresHolder { import terminal_alloc(OFF = Set("retireIgnoresHolder"), REC = false, NI = 3, MAXORD = 3).* from "../terminal_alloc" }
module tar_bugRetireCountBasis { import terminal_alloc(OFF = Set("retireCountBasis"), REC = false, NI = 3, MAXORD = 3).* from "../terminal_alloc" }
module tar_bugPruneHydratedKey { import terminal_alloc(OFF = Set("pruneHydratedKey"), REC = false, NI = 3, MAXORD = 3).* from "../terminal_alloc" }
module tar_bugCompleteBeforeRetire { import terminal_alloc(OFF = Set("completeBeforeRetire"), REC = false, NI = 3, MAXORD = 3).* from "../terminal_alloc" }
