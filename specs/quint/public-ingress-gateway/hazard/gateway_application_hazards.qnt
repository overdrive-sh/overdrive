// -*- mode: Bluespec; -*-
// Teeth for ../gateway_application.qnt: the approved rule set with ONE decision's rule switched off.
// Expected verdicts are in ../checks.toml.

// ADR-0222: a Draining generation is retired while connections still hold leases on it
module app_bugRetireWhileLeased { import gateway_application(OFF = Set("retireWhileLeased"), REC = false).* from "../gateway_application" }

// R-65: `stage` ignores the recorded failed Route generation and re-stages a candidate that failed the gate
module app_bugRestageFailed { import gateway_application(OFF = Set("restageFailed"), REC = false).* from "../gateway_application" }

// Owner restart: an owner restart leaves the admission leases in place (the shutdown does not end the admitted connections), so a lease
// outlives the generation it retains
module app_bugRestartKeepsLeases { import gateway_application(OFF = Set("restartKeepsLeases"), REC = false).* from "../gateway_application" }
