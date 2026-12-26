// Scratch stand-in for the approved `app_trace` module (gateway_application, no caps: its constants are OFF and REC).
module app_trace {
  import gateway_application(OFF = Set(), REC = true).* from "../../../specs/quint/public-ingress-gateway/gateway_application"
  action start_trace = init
  action t_route_declare = route_declare
  action t_route_withdraw = route_withdraw
  action t_stage = stage
  action t_probe_result(tok: int, ok: bool): bool = probe_result(tok, ok)
  action t_retire(gid: int): bool = retire(gid)
  action t_open_connection = open_connection
  action t_close_connection(gid: int): bool = close_connection(gid)
  def app_projects(current: Set[int], draining: Set[int]): bool =
    st.current.map(o => o.gid) == current and st.draining.map(o => o.gid) == draining and Safety
}
