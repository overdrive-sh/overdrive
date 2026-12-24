// One weakened rule per protocol decision of the workload-deletion spec, each in its own small instance:
//   DD-2 (unguarded):      the lifecycle transitions carry no `Require` on the head (a commit lands on a head that changed
//                          since the handler read it).
//   DD-4 (noFloor):        completion does not raise the alloc floor, so a new incarnation sees the old incarnation's rows.
//   DD-5 (completeEarly):  `CompleteWorkloadDeletion` is emitted without waiting for the stages (completion is not last).
//   DD-6 (latch):          the VIP release is emitted once (the act-once View marker), not retried from allocator state.
//   DD-7 (reclaimNoGuard): the volume erase has neither the live-allocation gate nor the kernel claim.
//   DD-1 (bodyAtDelete):   the declaration (body and /stop) is removed at the delete commit instead of in the completion
//                          transaction: ServiceLifecycle hydrates empty and the backend row is never purged.
// DD-3, DD-8 and DD-9 have no protocol rule.
module wd_bugUnguarded {
  import workload_deletion(OFF = Set("unguarded"), REC = false, ORD = true,
    OPS = Set("create", "stop", "restart", "delete"), SPECS = Set(0), NA = 2, NINC = 2, FB = 0).*
    from "../workload_deletion"
}
module wd_bugNoFloor {
  import workload_deletion(OFF = Set("noFloor"), REC = false, ORD = true,
    OPS = Set("create", "delete"), SPECS = Set(0), NA = 3, NINC = 2, FB = 0).*
    from "../workload_deletion"
}
module wd_bugCompleteEarly {
  import workload_deletion(OFF = Set("completeEarly"), REC = false, ORD = true,
    OPS = Set("create", "delete"), SPECS = Set(3), NA = 2, NINC = 1, FB = 0).*
    from "../workload_deletion"
}
module wd_bugLatch {
  import workload_deletion(OFF = Set("latch"), REC = false, ORD = true,
    OPS = Set("create", "delete", "relFail"), SPECS = Set(2), NA = 2, NINC = 1, FB = 1).*
    from "../workload_deletion"
}
module wd_bugReclaimNoGuard {
  import workload_deletion(OFF = Set("reclaimNoGuard"), REC = false, ORD = true,
    OPS = Set("create", "delete"), SPECS = Set(1), NA = 2, NINC = 1, FB = 0).*
    from "../workload_deletion"
}
module wd_bugBodyAtDelete {
  import workload_deletion(OFF = Set("bodyAtDelete"), REC = false, ORD = true,
    OPS = Set("create", "delete"), SPECS = Set(2), NA = 2, NINC = 1, FB = 0).*
    from "../workload_deletion"
}
