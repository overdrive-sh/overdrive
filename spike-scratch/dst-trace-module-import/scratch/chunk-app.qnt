// Generated-style chunk over the gateway spec: trace_1 is a real dst trace, trace_2 a wrong projection, trace_3 an action
// that is not enabled (a probe result before any stage), trace_4/trace_5 the canaries.
module dst_chunk {
  import app_trace.* from "./app_trace"
  run trace_1 = start_trace
    .then(t_route_declare)
    .then(t_stage)
    .then(t_probe_result(1, true))
    .expect(app_projects(Set(1), Set()))
    .then(t_route_declare)
    .then(t_stage)
    .then(t_probe_result(2, true))
    .expect(app_projects(Set(2), Set()))
  run trace_2 = start_trace
    .then(t_route_declare)
    .then(t_stage)
    .then(t_probe_result(1, true))
    .expect(app_projects(Set(2), Set()))
  run trace_3 = start_trace
    .then(t_probe_result(1, true))
    .expect(app_projects(Set(1), Set()))
  run trace_4 = start_trace.expect(true)
  run trace_5 = start_trace.expect(false)
}
