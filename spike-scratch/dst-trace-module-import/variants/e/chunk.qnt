module dst_chunk {
  import vol_trace.* from "./vol_trace"
  run trace_1 = trace_start.then(t_Declare)
    .expect(vol_projects(false, false))
    .then(t_WlStart(1))
    .then(t_LaunchEnsureCreate(1))
    .then(t_LaunchEnsureActivate(1))
    .then(t_LaunchCheck(1))
    .then(t_VmmSpawn(1))
    .then(t_GuestReady(1))
    .expect(vol_projects(true, true))
}
