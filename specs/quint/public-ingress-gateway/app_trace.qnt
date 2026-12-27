// Trace validation (dst-seed-exploration, ADR-0422): the instance the generated chunks import. It adds no invariant and
// no check beyond typecheck. A Quint import is not transitive, so the instance is imported here (not exported) and every spec
// action a recorded effect maps to is wrapped as `t_<Name>`; the generated run calls only the wrappers, `start_trace` and
// `app_projects`. The bounds MAXR, MAXG and MAXC stay in gateway_application.
module app_trace {
  import gateway_application(OFF = Set(), REC = true).* from "./gateway_application"

  action start_trace = init
  action t_route_declare: bool = route_declare
  action t_route_withdraw: bool = route_withdraw
  action t_stage: bool = stage
  action t_probe_result(tok: int, ok: bool): bool = probe_result(tok, ok)
  action t_retire(gid: int): bool = retire(gid)
  action t_open_connection: bool = open_connection
  action t_close_connection(gid: int): bool = close_connection(gid)
  action t_restart_owner: bool = restart_owner

  def app_projects(current: Set[int], draining: Set[int]): bool =
    st.current.map(o => o.gid) == current and st.draining.map(o => o.gid) == draining and Safety
}
