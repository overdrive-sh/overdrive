// -*- mode: Bluespec; -*-
// Hazard instances of owner_flows (../owner_flows.qnt), CFG "att": the shim's activation attempt (ACT-1). Expected verdicts
// are in ../checks.toml.

// the design (ADR-0380) without its deadline backstop: the parked shim waits on events only; a guest that hangs after READY with the
// VMM still up never produces one
module flows_att_a_no_deadline { import owner_flows(OFF = Set("attA", "attNoDeadline"), CFG = "att", REC = false).* from "../owner_flows" }
