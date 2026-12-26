// Variant B1: unnamed instance imported with .*, then re-exported by the module name.
module vol_trace {
  import node_volume(OFF = Set(), REC = true, OPS = Set("stop", "restart", "shutdown", "storeAbsent", "poolFull"), NA = 6, FB = 4, LIMIT = 6, DVMAX = 2, BOOTBOUND = true, TIMEFREE = false).* from "../../../../specs/quint/node-local-volume/node_volume"
  export node_volume.*
  action trace_start = init
  def vol_projects(active: bool, held: bool): bool = st.active == active and (st.claim != 0) == held and Safety
}
