module dst_chunk {
  import vol_trace.* from "./vol_trace"
  run trace_1 = trace_start.then(Declare)
    .expect(vol_projects(false, false))
    .then(WlStart(1))
    .then(LaunchEnsureCreate(1))
    .then(LaunchEnsureActivate(1))
    .then(LaunchCheck(1))
    .then(VmmSpawn(1))
    .then(GuestReady(1))
    .expect(vol_projects(true, true))
}
