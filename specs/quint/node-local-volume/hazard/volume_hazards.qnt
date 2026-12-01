// One weakened rule per protocol decision of the volume spec: VD-8 (noWait: the launch treats the VMM process exit as the
// claim free), VD-9 (recreate: ensure creates unconditionally instead of create-if-absent), VD-2 (stopDeletes: stop deletes
// the volume), SD-1 to SD-5 (noInterrupt: a signalled launch is not abandoned: raising the signal only records it
// and the signal-guards are gone). SD-6 belongs to specs/quint/restart-generation/.
// VD-3 (the backing choice) is not a protocol rule and has no hazard.
module vol_bugNoWait {
  import node_volume(OFF = Set("noWait"), REC = false, OPS = Set(), NA = 3, FB = 1, LIMIT = 3, DVMAX = 1, BOOTBOUND = false, TIMEFREE = false).*
    from "../node_volume"
}
module vol_bugRecreate {
  import node_volume(OFF = Set("recreate"), REC = false, OPS = Set(), NA = 3, FB = 1, LIMIT = 3, DVMAX = 1, BOOTBOUND = false, TIMEFREE = false).*
    from "../node_volume"
}
module vol_bugStopDeletes {
  import node_volume(OFF = Set("stopDeletes"), REC = false, OPS = Set("stop"), NA = 2, FB = 0, LIMIT = 3, DVMAX = 1, BOOTBOUND = false, TIMEFREE = false).*
    from "../node_volume"
}
module vol_bugNoInterrupt {
  import node_volume(OFF = Set("noInterrupt"), REC = false, OPS = Set("stop"), NA = 2, FB = 0, LIMIT = 3,
    DVMAX = 1, BOOTBOUND = false, TIMEFREE = false).* from "../node_volume"
}
// The two Overdrive deadlines the liveness property rests on, each removed (liveness teeth, no decision of their own).
// noBootDeadline: no VM_BOOT_DEADLINE, a guest that never sends READY holds the launch for ever.
module vol_bugNoBootDeadline {
  import node_volume(OFF = Set("noBootDeadline"), REC = false, OPS = Set(), NA = 4, FB = 2, LIMIT = 2, DVMAX = 1, BOOTBOUND = true, TIMEFREE = true).*
    from "../node_volume"
}
// noClaimBound: no VOLUME_CLAIM_BOUND, a claim that never drains holds the launch for ever.
module vol_bugNoClaimBound {
  import node_volume(OFF = Set("noClaimBound"), REC = false, OPS = Set(), NA = 4, FB = 2, LIMIT = 2, DVMAX = 1, BOOTBOUND = true, TIMEFREE = true).*
    from "../node_volume"
}
