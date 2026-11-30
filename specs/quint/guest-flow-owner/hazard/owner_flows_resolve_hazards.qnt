// -*- mode: Bluespec; -*-
// Teeth for the host-resolution liveness properties of owner_flows (../owner_flows.qnt). Expected verdicts are in
// ../checks.toml.

// the owner never processes the loss of a session whose VM is gone: a dead session (and its claim) is never resolved
module flows_sess_bugDeadLossUnprocessed { import owner_flows(OFF = Set("deadLossUnprocessed"), CFG = "sess", REC = false).* from "../owner_flows" }
// the driver never reads the READY of an accepted beacon connection: it is never resolved
module flows_beacon_bugReadStalls { import owner_flows(OFF = Set("beaconReadStalls"), CFG = "beacon", REC = false).* from "../owner_flows" }
