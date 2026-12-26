// C3: .* import of the instance, then export of the defs actually used (named exports).
module vol_trace {
  import node_volume(OFF = Set(), REC = true, OPS = Set("stop", "restart", "shutdown", "storeAbsent", "poolFull"), NA = 6, FB = 4, LIMIT = 6, DVMAX = 2, BOOTBOUND = true, TIMEFREE = false).* from "../../../../specs/quint/node-local-volume/node_volume"
  action trace_start = init
  def vol_projects(active: bool, held: bool): bool = st.active == active and (st.claim != 0) == held and Safety
}
module vol_trace_all {
  import vol_trace.*
  export vol_trace.*
}
