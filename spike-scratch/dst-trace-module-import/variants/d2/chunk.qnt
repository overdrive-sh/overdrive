module dst_chunk {
  import vol_trace from "./vol_trace"
  run trace_1 = vol_trace::trace_start.then(vol_trace::nv::Declare)
    .expect(vol_trace::vol_projects(false, false))
    .then(vol_trace::nv::WlStart(1))
    .then(vol_trace::nv::LaunchEnsureCreate(1))
    .then(vol_trace::nv::LaunchEnsureActivate(1))
    .then(vol_trace::nv::LaunchCheck(1))
    .then(vol_trace::nv::VmmSpawn(1))
    .then(vol_trace::nv::GuestReady(1))
    .expect(vol_trace::vol_projects(true, true))
}
