// -*- mode: Bluespec; -*-
// Hazard instances of owner_flows (../owner_flows.qnt), CFG "att": the shim's activation attempt (ACT-1). Expected verdicts
// are in ../checks.toml.

// TODAY's `activate_guest_network` (action_shim/mod.rs): on ControlSessionPending / QuiescenceLatched it yields and
// retries, with no bound, no deadline and no event (no `attA`, no `attB`). A guest that never opens its session, or a VMM
// that exited, keeps the attempt (and the reconcile tick holding the lane) running forever.
module flows_att_today { import owner_flows(OFF = Set(), CFG = "att", REC = false).* from "../owner_flows" }
// candidate A without its deadline backstop: the parked shim waits on events only; a guest that hangs after READY with the
// VMM still up never produces one
module flows_att_a_no_deadline { import owner_flows(OFF = Set("attA", "attNoDeadline"), CFG = "att", REC = false).* from "../owner_flows" }
